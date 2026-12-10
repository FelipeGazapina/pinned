//! Delivers the events that wake the global Orchestrator, stored in `orchestrator_events`, to the
//! machine that hosts it. With no host online an event waits. A delivered event is done once the
//! host's tabs show its turn ended: no tab names its key in `woken` or `wakes`.

use crate::db::{Audit, OrchestratorEvent};
use crate::hub::{Account, Hub, Unanswered};
use futures_util::future::join_all;
use pinned_core::global_orchestrator::{is_not_restored, WakeEvent};
use pinned_core::link::is_unknown_command;
use pinned_core::surface::{summary, ActorRole, AuditOutcome};
use pinned_core::wire::{Call, MachineId, TabView};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// How long a claim holds before another pass may claim the event again.
const LEASE_SECS: i64 = 120;
/// How long a delivered event's turn may run before the event is delivered again.
const REDELIVER_SECS: i64 = 900;
/// The deliveries an event gets before it is marked failed.
const MAX_TRIES: i32 = 5;
/// The most events one delivery reads of an account.
const BATCH: i64 = 20;
/// How long the host has to take an event.
const WAIT: Duration = Duration::from_secs(30);
/// How often a pass delivers what waits on every account.
const EVERY: Duration = Duration::from_secs(30);
/// How often done and failed events older than `KEEP_DAYS` are deleted.
const PRUNE_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const KEEP_DAYS: i64 = 30;

/// Where an account's events go now.
enum Seat {
    Machine(MachineId),
    Wait,
}

/// The machine that hosts the account's global Orchestrator, else `Wait`.
async fn seat(hub: &Hub, account: &Account) -> Seat {
    match crate::relay::host(hub, account).await {
        Ok((machine, _)) => Seat::Machine(machine),
        Err(_) => Seat::Wait,
    }
}

/// Runs `pass` every `EVERY` and prunes old events at boot and every `PRUNE_EVERY`.
pub fn spawn(hub: &Arc<Hub>) {
    let weak = Arc::downgrade(hub);
    tokio::spawn(async move {
        let mut pruned: Option<tokio::time::Instant> = None;
        loop {
            let Some(hub) = weak.upgrade() else { break };
            if pruned.is_none_or(|at| at.elapsed() >= PRUNE_EVERY) {
                match hub.db.prune_orchestrator_events(KEEP_DAYS).await {
                    Ok(_) => pruned = Some(tokio::time::Instant::now()),
                    Err(e) => eprintln!("pinned-server: could not prune the orchestrator's old wake events: {e}"),
                }
            }
            if let Err(e) = pass(&hub).await {
                eprintln!("pinned-server: the orchestrator's wake pass failed: {e}");
            }
            drop(hub);
            tokio::time::sleep(EVERY).await;
        }
    });
}

/// Delivers what waits on each account this hub holds. An account no app of which is connected
/// here has no host online here, so its events wait.
pub async fn pass(hub: &Arc<Hub>) -> Result<(), String> {
    let accounts = hub.db.accounts_with_claimable_orchestrator_events(REDELIVER_SECS).await?;
    join_all(accounts.into_iter().filter_map(|id| hub.loaded(id)).map(|account| deliver(hub.clone(), account))).await;
    Ok(())
}

/// Claims each event of the account a pass may claim for the host and hands it over with
/// `Call::OrchestratorWake`. One whose `MAX_TRIES` are spent is marked failed instead, which Agent
/// activity shows. An app too old to know the call takes a Captain report as
/// `Call::OrchestratorReport`. That refusal, a host that has not restored its tabs yet, or a host
/// gone offline, puts the event back to waiting with its try given back.
pub async fn deliver(hub: Arc<Hub>, account: Arc<Account>) {
    let events = match hub.db.claimable_orchestrator_events(account.id, REDELIVER_SECS, BATCH).await {
        Ok(events) if !events.is_empty() => events,
        Ok(_) => return,
        Err(e) => return eprintln!("pinned-server: could not read account {}'s wake events: {e}", account.id),
    };
    let Seat::Machine(machine) = seat(&hub, &account).await else { return };
    for event in events {
        match hub.db.fail_spent_orchestrator_event(account.id, event.id, REDELIVER_SECS, MAX_TRIES).await {
            Ok(Some(spent)) => {
                audit_spent(&hub, &account, &spent).await;
                continue;
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!("pinned-server: could not mark wake event {} of account {} failed: {e}", event.id, account.id);
                continue;
            }
        }
        let claimed = match hub.db.claim_orchestrator_event(account.id, event.id, &machine, LEASE_SECS, REDELIVER_SECS, MAX_TRIES).await {
            Ok(Some(claimed)) => claimed,
            Ok(None) => continue,
            Err(e) => {
                eprintln!("pinned-server: could not claim wake event {} of account {}: {e}", event.id, account.id);
                continue;
            }
        };
        let wake: WakeEvent = match serde_json::from_value(claimed.body.clone()) {
            Ok(wake) => wake,
            Err(e) => {
                eprintln!("pinned-server: wake event {} of account {} does not read: {e}", claimed.id, account.id);
                continue;
            }
        };
        let request_id = format!("ev:{}:{}", claimed.id, claimed.tries);
        let call = Call::OrchestratorWake { request_id: request_id.clone(), key: claimed.key.clone(), event: wake.clone() };
        match hub.call_machine(&account, &machine, call, WAIT).await {
            Ok(answer) => {
                let Some(tab) = answer["tab"].as_str() else { continue };
                match hub.db.delivered_orchestrator_event(account.id, claimed.id, tab, &machine).await {
                    // The turn may have ended before the event was marked delivered.
                    Ok(true) => {
                        settle(&hub, &account, &machine, &account.tabs_of(&machine).unwrap_or_default()).await;
                    }
                    Ok(false) => {}
                    Err(e) => eprintln!("pinned-server: could not mark wake event {} of account {} delivered: {e}", claimed.id, account.id),
                }
            }
            Err(Unanswered::Refused(e)) if is_unknown_command(&e) || is_not_restored(&e) || !account.is_online(&machine) => {
                let handed = is_unknown_command(&e) && report_to_older_app(&hub, &account, &machine, claimed.id, &request_id, &wake).await;
                if !handed {
                    if let Err(e) = hub.db.release_orchestrator_event(account.id, claimed.id).await {
                        eprintln!("pinned-server: could not put wake event {} of account {} back to waiting: {e}", claimed.id, account.id);
                    }
                }
            }
            // Its lease runs out and a later pass tries again, counting this try.
            Err(Unanswered::Refused(e) | Unanswered::Lost(e)) => eprintln!("pinned-server: machine {machine} did not take wake event {} of account {}: {e}", claimed.id, account.id),
        }
    }
}

/// Marks done each event delivered to `machine` that no tab in `tabs` names any more, and delivers
/// what waits behind it. Called with each tab list of a machine that has the global
/// Orchestrator's tab open.
pub async fn tabs_changed(hub: Arc<Hub>, account: Arc<Account>, machine: MachineId, tabs: Vec<TabView>) {
    if settle(&hub, &account, &machine, &tabs).await {
        deliver(hub, account).await;
    }
}

/// Hands a Captain report to an app too old for `Call::OrchestratorWake`, as `Call::OrchestratorReport`,
/// the call every app knows. Such an app never shows its turn as `woken`, so an answer that names a
/// tab marks the event delivered and done at once. A reminder and a pull request's news have no such
/// call: they wait until the app updates. Returns whether the app took the report: a `false` leaves the caller to release the claim.
async fn report_to_older_app(hub: &Hub, account: &Account, machine: &str, id: Uuid, request_id: &str, wake: &WakeEvent) -> bool {
    let report = match wake {
        WakeEvent::Report { report } => report,
        WakeEvent::Reminder { .. } | WakeEvent::PullRequest { .. } => return false,
    };
    let call = Call::OrchestratorReport { request_id: request_id.to_owned(), report: report.clone() };
    let Ok(answer) = hub.call_machine(account, machine, call, WAIT).await else { return false };
    let Some(tab) = answer["tab"].as_str().filter(|tab| !tab.is_empty()) else { return false };
    match hub.db.delivered_orchestrator_event(account.id, id, tab, machine).await {
        Ok(true) => {
            if let Err(e) = hub.db.done_orchestrator_event(account.id, id).await {
                eprintln!("pinned-server: could not mark wake event {id} of account {} done: {e}", account.id);
            }
        }
        Ok(false) => {}
        Err(e) => eprintln!("pinned-server: could not mark wake event {id} of account {} delivered: {e}", account.id),
    }
    true
}

/// Writes the Agent activity row that says `event` ran out of deliveries, so the person sees what never
/// woke the Orchestrator: a report under the Capitão that sent it, any other event under the global
/// Orchestrator of the machine it last went to.
async fn audit_spent(hub: &Hub, account: &Account, event: &OrchestratorEvent) {
    let wake: Option<WakeEvent> = serde_json::from_value(event.body.clone()).ok();
    let (machine, tab, role, action, args) = match &wake {
        Some(WakeEvent::Report { report }) => (report.machine.clone(), report.tab.clone(), ActorRole::Captain, "report_to_orchestrator", json!({ "project": report.project, "text": report.text })),
        _ => (event.machine.clone().unwrap_or_default(), event.tab.clone().unwrap_or_default(), ActorRole::GlobalOrchestrator, "wake_orchestrator", json!({ "key": event.key, "event": wake.as_ref().map(WakeEvent::line) })),
    };
    let detail = format!("the global Orchestrator never took it: its {MAX_TRIES} deliveries ran out");
    let Ok(machine) = Uuid::parse_str(&machine) else {
        return eprintln!("pinned-server: wake event {} of account {} failed, {detail}", event.id, account.id);
    };
    let args = summary(&args);
    let row = Audit { account: account.id, machine, tab: &tab, role, action, args: &args, outcome: AuditOutcome::Failed, detail: &detail, request_id: Some(&event.key), task: None };
    if let Err(e) = hub.db.audit(&row).await {
        eprintln!("pinned-server: wake event {} of account {} failed, and its activity row was not written: {e}", event.id, account.id);
    }
}

/// Marks done each event delivered to `machine` that no tab in `tabs` names, once `tabs` holds the
/// global Orchestrator's tab: whether any was. A restart gives that tab a new id, so the event's own
/// tab may be gone.
async fn settle(hub: &Hub, account: &Account, machine: &str, tabs: &[TabView]) -> bool {
    if !tabs.iter().any(|t| t.orchestrator_global) {
        return false;
    }
    let delivered = match hub.db.delivered_orchestrator_events(account.id, machine).await {
        Ok(delivered) => delivered,
        Err(e) => {
            eprintln!("pinned-server: could not read account {}'s delivered wake events: {e}", account.id);
            return false;
        }
    };
    let mut done = false;
    for event in delivered {
        let named = tabs.iter().any(|t| t.woken.as_deref() == Some(&event.key) || t.wakes.contains(&event.key));
        if named {
            continue;
        }
        match hub.db.done_orchestrator_event(account.id, event.id).await {
            Ok(()) => done = true,
            Err(e) => eprintln!("pinned-server: could not mark wake event {} of account {} done: {e}", event.id, account.id),
        }
    }
    done
}

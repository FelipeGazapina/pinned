//! The hub's side of what agents do as the user (`pinned_core::surface`): each act is checked
//! against the manifest, run as the account that owns the session's machine, written to the audit
//! trail, and a `confirm` action waits for the user's approval in the app.

use crate::boxes::{ExtendTurn, Opener};
use crate::db::{Audit, Held};
use crate::hub::{Account, Hub};
use pinned_core::surface::{self, ActAnswer, Action, ActorRole, AgentAct, AuditOutcome, Class, Confirmation, Decided, Decision, Parsed, Side};
use pinned_core::connectors::{Connector, Placement, RunsOn};
use pinned_core::pinned_lines;
use pinned_core::schedule::{self, Actor};
use pinned_core::taste;
use pinned_core::wire::{Call, HubCall, RunStarted, TabView, ToClient};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// Under the minute a machine waits on the hub, so the session hears why a slow machine failed.
const ACT_WAIT: Duration = Duration::from_secs(50);
const NOTICE_WAIT: Duration = Duration::from_secs(20);
/// After a machine connects, when to try the notices it missed again: its tabs come back after
/// the link, once the app restores them, and a notice finds its session only then.
const NOTICE_TRIES: [Duration; 4] = [Duration::from_secs(3), Duration::from_secs(10), Duration::from_secs(30), Duration::from_secs(90)];
/// Why a Write act of a turn a wake event started is refused without its `reason`.
const WOKEN_WRITE_NEEDS_REASON: &str = "a wake event started this turn and no one asked you: pass reason, why you act alone, with every Write act";
/// Why an approval a hub stopped in the middle of reads as failed: it may have run.
const INTERRUPTED: &str = "the hub restarted before it could tell whether this ran; check before asking again";
/// Longer than any decision takes to run. Younger ones without an outcome may still be running on
/// the hub a deploy is replacing.
pub const DECIDING_AT_MOST: Duration = Duration::from_secs(5 * 60);

/// The session that acts, as its machine last reported its tab.
struct Caller {
    machine: Uuid,
    tab: String,
    known: bool,
    role: ActorRole,
    session: Option<String>,
    title: String,
    /// It may hand on Full access, read as the node reads it for a child: a Captain, the global
    /// orchestrator or a session the user opened, whose session skips its own permission prompts. A
    /// session in plan mode, or in a mode its node does not know yet, does not.
    bypass: bool,
    /// The key of the wake event whose turn the session runs: the global orchestrator acting alone.
    woken: Option<String>,
}

impl Caller {
    fn actor(&self) -> Actor {
        Actor::Agent { role: self.role, machine: self.machine.to_string(), tab: self.tab.clone(), session_title: self.title.clone() }
    }

    async fn of(hub: &Hub, account: &Account, machine: &str, tab: &str) -> Result<Caller, String> {
        let id = Uuid::parse_str(machine).map_err(|_| format!("this account has no machine {machine}"))?;
        let view = account.tab(machine, tab);
        let role = view.as_ref().map_or(ActorRole::Session, ActorRole::of);
        let bypass = match &view {
            Some(view) => hands_on_full(hub, account, machine, view).await,
            None => false,
        };
        Ok(Caller {
            machine: id,
            tab: tab.to_owned(),
            known: view.is_some(),
            role,
            session: view.as_ref().and_then(|v| v.session.clone()),
            bypass,
            woken: view.as_ref().and_then(|v| v.woken.clone()),
            title: view.and_then(|v| v.title.or(v.prompt_title)).unwrap_or_default(),
        })
    }
}

/// Whether the session in `tab` of `machine`, as that machine last reported it, may hand on Full
/// access: `full_by_right`, and for the global orchestrator only while `relay::only_host` says
/// `machine` hosts it.
pub async fn hands_on_full(hub: &Hub, account: &Account, machine: &str, tab: &TabView) -> bool {
    full_by_right(tab)
        && (!matches!(ActorRole::of(tab), ActorRole::GlobalOrchestrator) || crate::relay::only_host(hub, account, &crate::relay::Source::Machine(machine), "hand on Full access").await.is_ok())
}

/// Whether the session in `tab`, as its machine last reported it, is one that may hand on Full
/// access wherever it runs: a Captain, the global orchestrator or a session the user opened (no
/// thread of a delegated task, nor a tab an agent opened) whose session skips its own permission prompts.
pub fn full_by_right(tab: &TabView) -> bool {
    let by_right = match ActorRole::of(tab) {
        ActorRole::Captain | ActorRole::GlobalOrchestrator => true,
        ActorRole::Session => tab.spawned_by.is_none() && tab.opened_by.is_none(),
        _ => false,
    };
    by_right && tab.bypass && !tab.read_only
}

/// One act's audit rows: who asked what, with the arguments as the trail keeps them.
struct Trail<'a> {
    hub: &'a Hub,
    account: Uuid,
    machine: Uuid,
    tab: &'a str,
    role: ActorRole,
    action: &'a str,
    args: String,
    request_id: Option<&'a str>,
    /// The scheduled task the act is about, known once it has run.
    task: std::sync::Mutex<Option<String>>,
}

impl Trail<'_> {
    async fn write(&self, outcome: AuditOutcome, detail: &str) -> Result<(), String> {
        let task = self.task.lock().unwrap().clone();
        let row = Audit { account: self.account, machine: self.machine, tab: self.tab, role: self.role, action: self.action, args: &self.args, outcome, detail, request_id: self.request_id, task: task.as_deref() };
        self.hub.db.audit(&row).await
    }

    /// The row of something that already ran. Failing to write it is logged, not answered, so the
    /// session doesn't run the action again.
    async fn ran(&self, outcome: AuditOutcome, detail: &str) {
        if let Err(e) = self.write(outcome, detail).await {
            eprintln!("pinned-server: account {}'s {} ran, and its audit row was not written: {e}", self.account, self.action);
        }
    }
}

fn json<T: serde::Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

/// How many characters of a session's reason the owner reads, before the "…" `flat` adds.
const REASON_CHARS: usize = 200;

/// Why a session asks, as a held act keeps it: on one line, without invisible characters, secrets
/// masked, then cut at `REASON_CHARS`, so a cut never leaves part of a key unmasked. None when
/// nothing is left.
fn held_reason(reason: Option<&str>) -> Option<String> {
    let masked = surface::mask_secrets(&pinned_lines::flat(reason?, usize::MAX));
    Some(pinned_lines::flat(&masked, REASON_CHARS)).filter(|reason| !reason.is_empty())
}

/// Runs `act` for the session in tab `act.tab` of `origin`, a machine of `account`, or holds it
/// for the user's approval. Every outcome but a repeat or a busy refusal writes one audit row.
/// `boxed`: whether the connection the act came on signed in as a box (`box_gate::is_box`).
pub async fn act(hub: &Arc<Hub>, account: &Arc<Account>, origin: &str, boxed: bool, act: AgentAct) -> Result<Value, String> {
    // An extend's wait counts from here, its own start, so its reads before its turn count in it.
    let deadline = ExtendTurn::deadline();
    let caller = Caller::of(hub, account, origin, &act.tab).await?;
    let request_id = act.request_id.as_deref().filter(|id| !id.is_empty());
    let trail = Trail { hub, account: account.id, machine: caller.machine, tab: &caller.tab, role: caller.role, action: &act.action, args: surface::summary(&act.args), request_id, task: Default::default() };
    if let Some(id) = request_id {
        // An extend's repeat check counts in its 2 s too: one that has not answered by then is busy, and writes no row.
        let earlier = if act.action == "extend_box" {
            tokio::time::timeout_at(deadline, hub.db.audited(account.id, caller.machine, &caller.tab, &act.action, id)).await.map_err(|_| crate::db::BUSY.to_owned())??
        } else {
            hub.db.audited(account.id, caller.machine, &caller.tab, &act.action, id).await?
        };
        match earlier {
            Some((AuditOutcome::Pending, _)) | None => {}
            Some((earlier, at)) => return json(ActAnswer::Repeat { earlier, at }),
        }
    }
    let mut admitted = match admit(hub, account, origin, boxed, &caller, &act, deadline).await {
        Ok(admitted) => admitted,
        // Refused for a busy lock, nothing was done: no row, so the same request_id asks again.
        Err(busy) if busy == crate::db::BUSY => return Err(busy),
        Err(refusal) => {
            let refusal = surface::mask_secrets(&refusal);
            trail.write(AuditOutcome::Refused, &refusal).await?;
            return Err(refusal);
        }
    };
    let turn = admitted.turn.take();
    let alone = admitted.alone.take();
    // A schedule act whose task cannot be read is refused here, before anything runs.
    let why = match schedule_needs_ok(hub, account, &admitted.call).await {
        Ok(why) => why,
        Err(refusal) => {
            let refusal = surface::mask_secrets(&refusal);
            trail.write(AuditOutcome::Refused, &refusal).await?;
            return Err(refusal);
        }
    };
    // The confirmation holds the public text, scrubbed with what this session's tab and the account know.
    let held_args = if admitted.action.name == "report_issue" {
        let cwd = account.tab(origin, &caller.tab).map(|tab| tab.cwd).unwrap_or_default();
        match crate::reports::prepare(hub, account, origin, &cwd, &act.args).await {
            Ok(args) => args,
            Err(refusal) => {
                let refusal = surface::mask_secrets(&refusal);
                trail.write(AuditOutcome::Refused, &refusal).await?;
                return Err(refusal);
            }
        }
    } else {
        act.args.clone()
    };
    if surface::held_for_owner(admitted.action) || why.is_some() {
        let asked = Confirmation {
            id: String::new(),
            at: 0,
            machine: origin.to_owned(),
            machine_name: String::new(),
            tab: caller.tab.clone(),
            title: caller.title.clone(),
            role: caller.role,
            action: admitted.action.name.to_owned(),
            about: why.as_deref().map(surface::mask_secrets).unwrap_or_default(),
            args: match surface::without_asked(admitted.action, &held_args) {
                Value::Null => Value::Object(Default::default()),
                // The held copy is listed to every app of the account, and an approval runs it, so a
                // schedule act holds what the user sees: the stored task is masked the same way.
                args if matches!(&admitted.call, Parsed::Hub(call) if schedule::is_schedule_call(call)) => surface::mask_values(args),
                args => args,
            },
            target: (!admitted.on_origin).then(|| admitted.target.clone()),
            request_id: request_id.map(str::to_owned),
            decision: None,
            decided_at: None,
            outcome: None,
            reason: held_reason(act.reason.as_deref()),
        };
        // An extend is held only while its turn's locks are: nothing was done, so no row.
        if let Some(turn) = &turn {
            turn.held().await?;
        }
        let (id, held) = hub.db.hold_confirmation(account.id, caller.machine, caller.session.as_deref(), &asked).await?;
        end_turn(turn).await;
        if held {
            if let Some(ended) = extend_ended(hub, account, &admitted.call, id).await {
                trail.write(AuditOutcome::Refused, &ended).await?;
                return Err(ended);
            }
        }
        if !held {
            let earlier = hub.db.confirmation(account.id, id).await?.map(|held| held.confirmation);
            if let Some(Confirmation { decision: Some(decision), decided_at, .. }) = earlier {
                let earlier = if decision == Decision::Approved { AuditOutcome::Approved } else { AuditOutcome::Denied };
                return json(ActAnswer::Repeat { earlier, at: decided_at.unwrap_or_default() });
            }
            return json(ActAnswer::Pending { id: id.to_string(), next: surface::PENDING_NEXT.into() });
        }
        note_task(&trail, &act.action, &act.args, &Value::Null, String::new());
        trail.write(AuditOutcome::Pending, &asked.reason.as_deref().map(|reason| format!("Reason: {reason}")).unwrap_or_default()).await?;
        push_confirmations(hub, account).await;
        return json(ActAnswer::Pending { id: id.to_string(), next: surface::PENDING_NEXT.into() });
    }
    let widened = surface::widening(&admitted.call).unwrap_or_default();
    let ran = if surface::HUB_LIMITS.contains(&admitted.action.name) {
        limited(hub, account, &caller, admitted.action, admitted.call).await
    } else {
        run(hub, account, &caller.tab, caller.bypass, caller.actor(), admitted.call, &admitted.target, admitted.on_origin).await
    };
    end_turn(turn).await;
    match ran {
        Ok(result) => {
            let widened = note_task(&trail, act.action.as_str(), &act.args, &result, widened);
            let detail = match alone {
                Some(alone) if !widened.is_empty() => format!("{alone} · {widened}"),
                Some(alone) => alone,
                None => widened,
            };
            trail.ran(AuditOutcome::Done, &detail).await;
            json(ActAnswer::Done { result: surface::redact(result, admitted.action.hides) })
        }
        Err(error) => {
            let error = surface::mask_secrets(&error);
            trail.ran(AuditOutcome::Failed, &error).await;
            Err(error)
        }
    }
}

/// An act the manifest lets run: its action, its call, and the machine a `Call` runs on.
struct Admitted {
    action: &'static Action,
    call: Parsed,
    target: String,
    on_origin: bool,
    /// An extend's box turn, held until the extend waits for the owner or has run.
    turn: Option<ExtendTurn>,
    /// A Write act of a woken turn: its audit detail, `alone · <event key> · <reason>`.
    alone: Option<String>,
}

async fn end_turn(turn: Option<ExtendTurn>) {
    if let Some(turn) = turn {
        turn.end().await;
    }
}

/// Refuses a call that changes a review or escalation setting or Manage only, which only the user makes on the Way of
/// working page, approved or not and whoever sends it. The user's own app calls the hub's SetTaste directly, so this is not in its way.
pub fn refuse_review_setting(call: &HubCall) -> Result<(), String> {
    match call {
        HubCall::SetTaste { patch, .. } => taste::refuse_review_settings(patch.review_settings()),
        HubCall::ResetTasteField { field, .. } => taste::refuse_review_settings(field.review_setting()),
        _ => Ok(()),
    }
}

/// The act as it may run, or why it may not, checked in the order the contract lists.
async fn admit(hub: &Hub, account: &Account, origin: &str, boxed: bool, caller: &Caller, act: &AgentAct, deadline: tokio::time::Instant) -> Result<Admitted, String> {
    if !caller.known {
        let name = account.name_of(origin).unwrap_or_else(|| origin.to_owned());
        return Err(format!("{name} runs no session {}", caller.tab));
    }
    let name = act.action.as_str();
    let action = surface::find(name).ok_or_else(|| format!("no action {name}; call actions to list them"))?;
    if action.class == Class::Excluded {
        return Err(format!("{name} is not open to agents: {}", action.about));
    }
    if !action.wired {
        let class = serde_json::to_value(action.class).ok().and_then(|c| c.as_str().map(str::to_owned)).unwrap_or_default();
        return Err(format!("{name} is a {class} action that is not wired yet"));
    }
    if let Some(field) = surface::secret_arg(&act.args, action.sends) {
        return Err(format!("{}: {field}. The user enters it in the app.", surface::SECRET_REFUSAL));
    }
    // In a turn a wake event started, no one asked: a Write act runs only with the reason the
    // Agent activity shows it under.
    let alone = match (&caller.woken, action.class) {
        (Some(key), Class::Write) => Some(format!("alone · {key} · {}", held_reason(act.reason.as_deref()).ok_or(WOKEN_WRITE_NEEDS_REASON)?)),
        _ => None,
    };
    let call = surface::parse(action, &surface::with_blank_asks(action, &act.args))?;
    // Only the user changes a review setting, approved or not: an agent's change to one is refused here, before
    // any confirmation is held. The user's own app calls the hub's SetTaste directly and is not an agent's act.
    if let Parsed::Hub(hub_call) = &call {
        refuse_review_setting(hub_call)?;
    }
    // A call that acts through a workflow's Linear and Slack connections comes only from the
    // session that runs that workflow on that subject: the tab its machine names, which the node
    // does not yet vouch for.
    if let Parsed::Hub(hub_call) = &call {
        if let Some((connector, subject)) = crate::http::run_work(hub_call) {
            if !account.runs_in_tab(&connector, &subject, origin, &caller.tab) {
                return Err("only the session that runs this workflow can do that".into());
            }
        }
    }
    if surface::skips_prompts(&call) && !caller.bypass {
        return Err(format!("{name} would run a session that skips its permission prompts, and your own session asks for them"));
    }
    if matches!(call, Parsed::Node(Call::OpenTab { bypass: true, .. } | Call::OpenScratch { bypass: true })) && !caller.bypass {
        return Err(format!("{name} with bypass opens a session that skips its permission prompts, and only a Captain, the global orchestrator or a session the user opened, in Full access, may open one"));
    }
    if let Parsed::Hub(HubCall::SaveConnector { connector }) = &call {
        let connectors = hub.connectors(account).await?;
        // A save with no graph keeps the stored one, which then runs on the trigger this save sets.
        if let Some(graph) = connectors.kept_graph(connector).filter(|_| !caller.bypass) {
            let kept = Parsed::Hub(HubCall::SaveConnector { connector: Connector { graph: Some(graph), ..connector.clone() } });
            if surface::skips_prompts(&kept) {
                return Err(format!("{name} would keep this workflow's session that skips its permission prompts, and your own session asks for them"));
            }
        }
        // A called workflow opens its session from its own stored setup, on this save's trigger.
        let skips = |target: &Connector| surface::skips_prompts(&Parsed::Hub(HubCall::SaveConnector { connector: target.clone() }));
        if !caller.bypass && connectors.calls_any(connector, skips) {
            return Err(format!("{name} would call a workflow whose session skips its permission prompts, or one pinned cannot read, and your own session asks for them"));
        }
        check_connector_widening(&connectors, connector, name)?;
    }
    let asked = act.machine.as_deref().map(str::trim).filter(|m| !m.is_empty() && action.side == Side::Node);
    let target = match asked {
        Some(asked) => crate::remote::resolve(hub, account, asked).await?.0,
        None => origin.to_owned(),
    };
    let on_origin = target == origin;
    if action.elsewhere && on_origin {
        return Err(format!("{name} reads files on another machine of the account: on your own machine use your own shell and files"));
    }
    if action.starts_work && !on_origin {
        return Err(format!("{name} starts work only on this session's own machine for now"));
    }
    // A box may only pull the account's files: its sessions' acts are held to `box_gate` as its
    // own calls are, and on the account's other machines they only read.
    if crate::box_gate::is_box(boxed, account, origin) {
        crate::box_gate::box_may_act(origin, &call, on_origin, action.class == Class::Read)?;
    }
    // An extend that cannot run is refused now, with the text its run would give, so the owner is
    // never asked for it. Its run after the approval checks again. A repeat of an ask this session
    // made is answered as that ask, when it is held, and not checked again. The check and the hold
    // happen in the box's turn and then the account's, so two asks are never both checked before
    // either waits, and the account never has more than `MAX_WAITING_EXTENDS_PER_ACCOUNT` waiting.
    let mut turn = None;
    if let Parsed::Hub(HubCall::ExtendBox { machine, extra_usd }) = &call {
        let machine = Uuid::parse_str(machine).map_err(|_| format!("this account has no machine {machine}"))?;
        // An ask that could be no extend, or that the account's cap refuses already, is refused
        // before it takes a turn and its connection. The cap is counted again in the turn.
        // These reads share the ask's wait: one that has not answered by its deadline is busy, as its turn would be.
        tokio::time::timeout_at(deadline, crate::boxes::extend_of(hub, account, machine, *extra_usd)).await.map_err(|_| crate::db::BUSY.to_owned())??;
        let capped = tokio::time::timeout_at(deadline, async {
            Ok::<bool, String>(!asked_before(hub, account, caller, act).await? && hub.db.waiting_extends(account.id).await? >= MAX_WAITING_EXTENDS_PER_ACCOUNT as i64)
        })
        .await
        .map_err(|_| crate::db::BUSY.to_owned())??;
        if capped {
            return Err(TOO_MANY_EXTENDS.into());
        }
        let held = ExtendTurn::ask(hub, account.id, machine, deadline).await?;
        // The reads before the turn is held share the ask's wait too: one that has not answered by its deadline is busy.
        if !tokio::time::timeout_at(deadline, asked_before(hub, account, caller, act)).await.map_err(|_| crate::db::BUSY.to_owned())?? {
            let waiting = tokio::time::timeout_at(deadline, waiting_extends(hub, account)).await.map_err(|_| crate::db::BUSY.to_owned())??;
            let live = tokio::time::timeout_at(deadline, hub.db.live_boxes(account.id)).await.map_err(|_| crate::db::BUSY.to_owned())??;
            if waiting.iter().filter(|(of, _, _)| of.is_some_and(|of| live.contains(&of))).count() >= MAX_WAITING_EXTENDS_PER_ACCOUNT {
                return Err(TOO_MANY_EXTENDS.into());
            }
            let since = (pinned_core::connectors::unix_millis() / 1000).saturating_sub(EXTENDS_COUNTED_FOR.as_secs()) as i64;
            let for_box = waiting.iter().filter(|(of, _, at)| *of == Some(machine) && *at > since).map(|(_, usd, _)| usd).sum();
            tokio::time::timeout_at(deadline, crate::boxes::extended(hub, account, machine, *extra_usd, for_box)).await.map_err(|_| crate::db::BUSY.to_owned())??;
        }
        turn = Some(held);
    }
    Ok(Admitted { action, call, target, on_origin, turn, alone })
}

/// Why the extend just stored as `id` can never run: its box ended between the ask's check and its
/// store, after the end closed what waited. It closes the asks still waiting for the box, this one
/// among them, whose session hears the refusal and no notice. None for any other act, or a box that runs.
/// A database error here is logged, not answered: the ask is stored and waits as any ask does, so
/// the act answers it pending as it would have. The error text is the database's generic one.
async fn extend_ended(hub: &Hub, account: &Arc<Account>, call: &Parsed, id: Uuid) -> Option<String> {
    let Parsed::Hub(HubCall::ExtendBox { machine, .. }) = call else { return None };
    // `admit` parsed the machine already, so it parses here too.
    let machine = Uuid::parse_str(machine).ok()?;
    match ended_extend(hub, account, machine, id).await {
        Ok(ended) => ended,
        Err(e) => {
            eprintln!("pinned-server: account {}'s extend {id} was stored, but its box could not be checked: {e}", account.id);
            None
        }
    }
}

async fn ended_extend(hub: &Hub, account: &Arc<Account>, machine: Uuid, id: Uuid) -> Result<Option<String>, String> {
    let Err(ended) = crate::boxes::still_open(hub.db.box_of(account.id, machine).await?) else { return Ok(None) };
    let closed = hub.db.close_extends(account.id, machine).await?;
    hub.db.notified(account.id, id).await?;
    closed_extends(hub, account, closed, Some(id)).await;
    Ok(Some(ended))
}

/// Tells the account's apps what waits now that a box's end closed the extend asks `closed`, and
/// each asking session that its box ended. `asked` is the ask the act that found the end answers
/// itself: its refusal is the act's, so it gets no notice, though the apps hear of the end all the
/// same. A session no tab runs gets its notice once its machine connects (`deliver_notices`).
pub async fn closed_extends(hub: &Hub, account: &Arc<Account>, closed: Vec<Uuid>, asked: Option<Uuid>) {
    if closed.is_empty() {
        return;
    }
    push_confirmations(hub, account).await;
    let Some(hub) = hub.arc() else { return };
    let account = account.clone();
    tokio::spawn(async move {
        for id in closed.into_iter().filter(|id| Some(*id) != asked) {
            let told = match hub.db.confirmation(account.id, id).await {
                Ok(Some(held)) => {
                    if let Err(e) = closed_row(&hub, account.id, &held.confirmation).await {
                        eprintln!("pinned-server: the extend {id} closed with its box has no denied row in account {}'s trail: {e}", account.id);
                    }
                    notify(&hub, &account, &held).await.map(drop)
                }
                Ok(None) => Ok(()),
                Err(e) => Err(e),
            };
            if let Err(e) = told {
                eprintln!("pinned-server: the session whose extend {id} closed with its box gets its notice later: {e}");
            }
        }
    });
}

/// The trail row of an extend ask that the box's end closed: denied with the box's end, as the
/// owner's decision writes a denied ask's row.
async fn closed_row(hub: &Hub, account: Uuid, asked: &Confirmation) -> Result<(), String> {
    let machine = Uuid::parse_str(&asked.machine).map_err(|e| e.to_string())?;
    let trail = Trail { hub, account, machine, tab: &asked.tab, role: asked.role, action: &asked.action, args: surface::summary(&asked.args), request_id: asked.request_id.as_deref(), task: Default::default() };
    trail.write(AuditOutcome::Denied, crate::db::EXTEND_BOX_ENDED).await
}

/// Whether the session already asked this act with its `request_id`, so the hold answers it.
async fn asked_before(hub: &Hub, account: &Account, caller: &Caller, act: &AgentAct) -> Result<bool, String> {
    let Some(request_id) = act.request_id.as_deref().filter(|id| !id.is_empty()) else { return Ok(false) };
    Ok(hub.db.asked_confirmation(account.id, caller.machine, &caller.tab, &act.action, request_id).await?.is_some())
}

/// How long an extend that waits for the owner counts against new asks for its box. An older one
/// no longer blocks them; its approval checks the box again, so it cannot pass the Box budget. It
/// still counts toward the account's cap: the owner still sees it waiting.
const EXTENDS_COUNTED_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// How many extend asks of all of an account's boxes may wait for the owner at once, counted as
/// `waiting_extends` counts them. One more is refused before it waits. An ask for a box that has
/// ended, ending or gone, can never extend anything and does not count; the owner still sees it.
const MAX_WAITING_EXTENDS_PER_ACCOUNT: usize = 10;

const TOO_MANY_EXTENDS: &str = "too many box extends are waiting for the owner; answer some first";

/// The account's extends that wait for the owner, as the machine each is for, what it adds and
/// when it was asked (unix seconds): each above zero, as `Db::waiting_extends` counts them.
async fn waiting_extends(hub: &Hub, account: &Account) -> Result<Vec<(Option<Uuid>, f64, i64)>, String> {
    Ok(hub
        .db
        .confirmations(account.id)
        .await?
        .iter()
        .filter(|asked| asked.decision.is_none() && asked.action == "extend_box")
        .filter_map(|asked| Some((asked.args["machine"].as_str().and_then(|m| Uuid::parse_str(m).ok()), asked.args["extra_usd"].as_f64()?, asked.at)))
        .filter(|(_, usd, _)| *usd > 0.0)
        .collect())
}

/// Runs the call as the app runs it: a `HubCall` through the hub's own path, a `Call` on its
/// machine, where the origin machine hears which session asked. Another machine hears the hub's
/// word on it instead: `full`, it may hand on Full access, and whether it is the user's global
/// orchestrator in Full access on the machine that hosts it.
async fn run(hub: &Arc<Hub>, account: &Arc<Account>, caller_tab: &str, full: bool, actor: Actor, call: Parsed, target: &str, on_origin: bool) -> Result<Value, String> {
    match call {
        Parsed::Hub(call) if schedule::is_schedule_call(&call) => Box::pin(hub.schedule_call(account, call, actor)).await,
        // An agent's Unarchive only reopens the tab: starting a session is `start_claude`'s, under its limits.
        Parsed::Hub(HubCall::UnarchiveSession { session }) => json(hub.unarchive_session(account, &session, false).await?),
        // An idea made by an agent says which one.
        Parsed::Hub(HubCall::SaveIdea { id, title, text, project, status }) => json(hub.save_idea(account, actor, id.as_deref(), &title, &text, project.as_deref(), status).await?),
        // What an agent reads of a report is where it is, and a report it sends says so.
        // A search leaves out the words of the asking session's folder, as its report would.
        Parsed::Hub(HubCall::Reports { ask }) => {
            let cwd = match &actor {
                Actor::Agent { machine, tab, .. } => account.tab(machine, tab).map(|tab| tab.cwd).unwrap_or_default(),
                _ => String::new(),
            };
            hub.reports_ask(account, crate::reports::with_cwd(ask, &cwd), true).await
        }
        Parsed::Hub(HubCall::ReportIssue { draft, shown, draft_id, request_id }) => hub.report_issue(account, draft, shown, draft_id, request_id, true).await,
        Parsed::Hub(call) => Box::pin(hub.hub_call(account, call)).await,
        Parsed::Node(Call::RemoveAccount { account: removed, token_only, .. }) => hub.remove_account(account, target, removed, token_only, ACT_WAIT, |call| stamped(call, caller_tab, false, false, on_origin)).await,
        Parsed::Node(call) => {
            let global = match &actor {
                Actor::Agent { role: ActorRole::GlobalOrchestrator, machine, .. } if full && !on_origin => crate::relay::only_host(hub, account, &crate::relay::Source::Machine(machine), "").await.is_ok(),
                _ => false,
            };
            let call = stamped(call, caller_tab, full, global, on_origin)?;
            hub.call_machine(account, target, call, ACT_WAIT).await.map_err(String::from)
        }
    }
}

/// How a machine hears an agent's `Call`: as `act_for`, the one place a machine decides what an
/// agent may do to a tab. On the origin machine it names the asking session; elsewhere it names
/// none and carries the hub's word on it, `full` and `global`. A read changes no tab, and a call
/// the owner approved is the owner's: either goes to another machine bare, as to one with no `act_for`.
fn stamped(call: Call, caller_tab: &str, full: bool, global: bool, on_origin: bool) -> Result<Call, String> {
    let bare = surface::of_cmd(Side::Node, &surface::cmd_of(&call)).is_some_and(|action| matches!(action.class, Class::Read | Class::Confirm));
    Ok(match (on_origin, bare) {
        (true, _) => Call::ActFor { caller: caller_tab.to_owned(), call: json(&call)?, full: false, global: false },
        (false, true) => call,
        (false, false) => Call::ActFor { caller: String::new(), call: json(&call)?, full, global },
    })
}

/// Runs a hub action that starts work (`surface::HUB_LIMITS`) through the limits the hub holds it
/// to, for the session that asked. One with no path here is refused, never run unheld.
async fn limited(hub: &Arc<Hub>, account: &Arc<Account>, caller: &Caller, action: &Action, call: Parsed) -> Result<Value, String> {
    match call {
        Parsed::Hub(HubCall::OpenBox { repo, size, budget_usd }) => {
            let opener = Opener { machine: caller.machine, tab: caller.tab.clone(), role: caller.role };
            json(hub.boxes.open_session(hub, account, repo, size, budget_usd, Some(opener)).await?)
        }
        Parsed::Hub(HubCall::RunWorkflow { id }) => json(run_workflow(hub, account, caller, &id).await?),
        _ => Err(format!("{} starts work on the hub, and nothing holds it to the limits there", action.name)),
    }
}

/// An agent's Run now of workflow `id`: on its own machine, as its own task, held to the limits it
/// runs under (`Call::RunNow` inside `ActFor`), and never with wider permissions than its own.
async fn run_workflow(hub: &Arc<Hub>, account: &Arc<Account>, caller: &Caller, id: &str) -> Result<RunStarted, String> {
    if account.team {
        return Err(crate::hub::TEAM_RUNS.into());
    }
    let title = if caller.title.is_empty() { caller.tab.clone() } else { caller.title.clone() };
    let by = format!("{} {title:?} through run_workflow", caller.role.label());
    let run = hub.connectors(account).await?.run_now(id, &by)?;
    let origin = caller.machine.to_string();
    let elsewhere = match &run.runs_on {
        RunsOn::FreshBox(_) => Some("an Upstash Box".to_owned()),
        RunsOn::Machine(machine) if machine != &origin => Some(account.name_of(machine).unwrap_or_else(|| machine.clone())),
        RunsOn::Machine(_) | RunsOn::Any => None,
    };
    if let Some(elsewhere) = elsewhere {
        return Err(format!("run_workflow starts work only on this session's own machine for now, and this workflow runs on {elsewhere}"));
    }
    let spec = hub.run_spec(account, &run).await;
    if !caller.bypass && spec.args.windows(2).any(|pair| pair[0] == "--permission-mode" && pair[1] == "bypassPermissions") {
        return Err("run_workflow would run a session that skips its permission prompts, and your own session asks for them".into());
    }
    let call = Call::ActFor { caller: caller.tab.clone(), call: json(crate::hub::run_call(spec, &run.subject))?, full: false, global: false };
    let tab = hub.call_machine(account, &origin, call, ACT_WAIT).await.map_err(String::from)?;
    let tab = tab.as_str().ok_or("the machine started the session without a tab id")?.to_owned();
    Ok(account.started(id, Placement { machine: origin, tab }))
}

/// The user's decision on confirmation `id`, from a signed-in client of `account`. `entered` is
/// what they typed in the app for a credential action. It never reaches the trail, the stored
/// confirmation, the notice or an error, and a credential action whose run fails waits again.
/// `_reason` is why the user said no, when they said; U2 shows it to the session that asked.
pub async fn decide(hub: &Arc<Hub>, account: &Arc<Account>, id: &str, approve: bool, entered: BTreeMap<String, String>, _reason: Option<String>) -> Result<Value, String> {
    let unknown = || format!("no confirmation {id} waits");
    let hide = |error: &str| surface::hide_entered(error, &entered);
    let key = Uuid::parse_str(id).map_err(|_| unknown())?;
    // An extend's decision is marked and its budget set in its box's turn, so no ask is checked in
    // between, when the extend no longer waits and the box does not have it yet. It needs no turn of
    // the account's: a decision only takes an extend off what waits, never puts one back (an extend
    // asks for nothing typed, so it is never reopened), so it cannot lift the account past its cap.
    let turn = match hub.db.confirmation(account.id, key).await?.map(|held| held.confirmation) {
        Some(asked) if asked.action == "extend_box" && asked.decision.is_none() => match asked.args["machine"].as_str().and_then(|m| Uuid::parse_str(m).ok()) {
            Some(machine) => Some(ExtendTurn::take(hub, account.id, machine).await?),
            None => None,
        },
        _ => None,
    };
    let typed = if approve { typed_args(hub, account, key, &entered).await.map_err(|e| hide(&e))? } else { None };
    let held = hub.db.decide_confirmation(account.id, key, approve).await?.ok_or_else(unknown)?;
    let asked = &held.confirmation;
    let machine = Uuid::parse_str(&asked.machine).map_err(|e| e.to_string())?;
    let trail = Trail { hub, account: account.id, machine, tab: &asked.tab, role: asked.role, action: &asked.action, args: surface::summary(&asked.args), request_id: asked.request_id.as_deref(), task: Default::default() };
    trail.write(if approve { AuditOutcome::Approved } else { AuditOutcome::Denied }, "").await?;
    let action = surface::find(&asked.action);
    let (decision, outcome, result) = match (approve, action) {
        (false, _) => (Decision::Denied, "denied".to_owned(), denied_kept(hub, account, asked).await),
        (true, None) => (Decision::Approved, format!("failed: no action {} any more", asked.action), Value::Null),
        (true, Some(action)) => match rerun(hub, account, action, asked, typed.as_ref().unwrap_or(&asked.args)).await {
            Ok(result) => (Decision::Approved, "done".to_owned(), result),
            // A key the service refused: the user types another, so it waits again, with no notice.
            Err(e) if !action.asks.is_empty() => {
                let error = hide(&e);
                trail.ran(AuditOutcome::Failed, &error).await;
                hub.db.reopen_confirmation(account.id, key).await?;
                push_confirmations(hub, account).await;
                return Err(error);
            }
            Err(e) => (Decision::Approved, format!("failed: {}", hide(&e)), Value::Null),
        },
    };
    end_turn(turn).await;
    note_task(&trail, &asked.action, &asked.args, &result, String::new());
    if decision == Decision::Approved {
        match outcome.strip_prefix("failed: ") {
            Some(error) => trail.ran(AuditOutcome::Failed, error).await,
            None => trail.ran(AuditOutcome::Done, "").await,
        }
    }
    let shown = surface::hide_entered_in(surface::redact(result.clone(), action.map_or(&[][..], |a| a.hides)), &entered);
    hub.db.finish_confirmation(account.id, key, &outcome, &shown).await?;
    push_confirmations(hub, account).await;
    let decided = Held { confirmation: Confirmation { decision: Some(decision), outcome: Some(outcome.clone()), ..asked.clone() }, session: held.session.clone(), result: shown };
    let (hub_for_notice, account_for_notice) = (hub.clone(), account.clone());
    tokio::spawn(async move {
        match notify(&hub_for_notice, &account_for_notice, &decided).await {
            Ok(true) => {}
            Ok(false) => eprintln!("pinned-server: no tab runs the session that asked for confirmation {}; it gets its notice once its machine connects with it", decided.confirmation.id),
            Err(e) => eprintln!("pinned-server: the session that asked for confirmation {} gets its notice later: {e}", decided.confirmation.id),
        }
    });
    json(Decided { decision, outcome, result })
}

/// Gives each confirmation a hub that stopped between the decision and its outcome left one: a
/// denial is denied, an approval failed with `INTERRUPTED` and a `failed` audit row. Then tells its
/// session, or leaves the notice to `deliver_notices` once its machine connects.
pub async fn finish_interrupted(hub: &Arc<Hub>) -> Result<(), String> {
    for (account, held) in hub.db.finish_interrupted(&format!("failed: {INTERRUPTED}"), DECIDING_AT_MOST).await? {
        let asked = &held.confirmation;
        if asked.decision == Some(Decision::Approved) {
            let machine = Uuid::parse_str(&asked.machine).map_err(|e| e.to_string())?;
            let trail = Trail { hub, account, machine, tab: &asked.tab, role: asked.role, action: &asked.action, args: surface::summary(&asked.args), request_id: asked.request_id.as_deref(), task: Default::default() };
            trail.ran(AuditOutcome::Failed, INTERRUPTED).await;
            eprintln!("pinned-server: confirmation {} was approved when a hub stopped; it reads as failed", asked.id);
        }
        if !matches!(notify(hub, &*hub.account(account).await?, &held).await, Ok(true)) {
            eprintln!("pinned-server: the session that asked for confirmation {} gets its notice once its machine connects", asked.id);
        }
    }
    Ok(())
}

/// What a denial keeps of the request: an agent's report, already scrubbed, becomes a draft of the account its agents
/// saved, and the agent hears so. Null when nothing is kept.
async fn denied_kept(hub: &Hub, account: &Account, asked: &Confirmation) -> Value {
    if asked.action != "report_issue" {
        return Value::Null;
    }
    match hub.keep_denied_report(account, &asked.args).await {
        Ok(()) => Value::String(DENIED_REPORT_KEPT.into()),
        Err(e) => {
            eprintln!("pinned-server: the report of confirmation {} was denied and could not be kept as a draft: {e}", asked.id);
            Value::Null
        }
    }
}

/// What the agent hears when the person denies its report and the hub keeps it as a draft.
const DENIED_REPORT_KEPT: &str = "Not sent. Saved as a draft in My reports.";

/// The arguments an approval runs with when the user typed some in the app: the stored ones with
/// `entered`, checked before the confirmation is taken, so one that lacks a field still waits.
/// None runs the stored ones, for an action that asks nothing.
async fn typed_args(hub: &Hub, account: &Account, key: Uuid, entered: &BTreeMap<String, String>) -> Result<Option<Value>, String> {
    let waiting = hub.db.confirmation(account.id, key).await?.filter(|held| held.confirmation.decision.is_none());
    let Some(asked) = waiting.map(|held| held.confirmation) else { return Ok(None) };
    let Some(action) = surface::find(&asked.action) else { return Ok(None) };
    if action.asks.is_empty() && entered.is_empty() {
        return Ok(None);
    }
    let args = surface::with_entered(action, &asked.args, entered)?;
    surface::parse(action, &args)?;
    Ok(Some(args))
}

/// Runs an approved confirmation with `args` for the session that asked, on the machine it named.
async fn rerun(hub: &Arc<Hub>, account: &Arc<Account>, action: &'static Action, asked: &Confirmation, args: &Value) -> Result<Value, String> {
    let call = surface::parse(action, args)?;
    // A confirmation held before the refusal of review settings changes nothing when approved now: it ends as failed.
    if let Parsed::Hub(hub_call) = &call {
        refuse_review_setting(hub_call)?;
    }
    let target = match asked.target.as_deref() {
        Some(named) => crate::remote::resolve(hub, account, named).await?.0,
        None => asked.machine.clone(),
    };
    let on_origin = target == asked.machine;
    let actor = Actor::Agent { role: asked.role, machine: asked.machine.clone(), tab: asked.tab.clone(), session_title: asked.title.clone() };
    run(hub, account, &asked.tab, false, actor, call, &target, on_origin).await
}

/// Tells the session that asked what the user decided, through the queue its worker reports use.
/// False when no tab on its machine runs that session, so the notice waits.
async fn notify(hub: &Hub, account: &Account, held: &Held) -> Result<bool, String> {
    let asked = &held.confirmation;
    let call = Call::Notice { tab: asked.tab.clone(), session: held.session.clone(), text: surface::notice_text(asked, &held.result), id: asked.id.clone() };
    let queued = hub.call_machine(account, &asked.machine, call, NOTICE_WAIT).await.map_err(String::from)?;
    if queued != Value::Bool(true) {
        return Ok(false);
    }
    let id = Uuid::parse_str(&asked.id).map_err(|e| e.to_string())?;
    hub.db.notified(account.id, id).await.map(|()| true)
}

/// Sends the notices a machine missed while it was offline, once it is back, and again while its
/// tabs come back.
pub async fn deliver_notices(hub: Arc<Hub>, account: Arc<Account>, machine: String) {
    let Ok(id) = Uuid::parse_str(&machine) else { return };
    for wait in NOTICE_TRIES {
        tokio::time::sleep(wait).await;
        let missed = match hub.db.unnotified(account.id, id).await {
            Ok(missed) => missed,
            Err(e) => return eprintln!("pinned-server: could not read the notices machine {machine} missed: {e}"),
        };
        let mut waiting = false;
        for held in missed {
            match notify(&hub, &account, &held).await {
                Ok(queued) => waiting |= !queued,
                Err(e) => return eprintln!("pinned-server: machine {machine} did not take the notice of confirmation {}: {e}", held.confirmation.id),
            }
        }
        if !waiting {
            return;
        }
    }
}

/// The confirmations that wait, to every client of the account.
pub async fn push_confirmations(hub: &Hub, account: &Account) {
    match waiting(hub, account).await {
        Ok(items) => {
            eprintln!("pinned-server: account {} pushes {} waiting confirmation(s) to its clients", account.id, items.len());
            account.broadcast(&ToClient::Confirmations { items })
        }
        Err(e) => eprintln!("pinned-server: could not read account {}'s confirmations: {e}", account.id),
    }
}

/// The confirmations that wait, to one client that just signed in.
pub async fn send_confirmations(hub: &Hub, account: &Account, client: u64) {
    match waiting(hub, account).await {
        Ok(items) => account.to_client(client, &ToClient::Confirmations { items }),
        Err(e) => eprintln!("pinned-server: could not read account {}'s confirmations for client {client}: {e}", account.id),
    }
}

async fn waiting(hub: &Hub, account: &Account) -> Result<Vec<Confirmation>, String> {
    Ok(hub.db.confirmations(account.id).await?.into_iter().filter(|c| c.decision.is_none()).collect())
}

/// Why an agent's schedule act waits for the user although its action is a Write, or None when it
/// runs at once. Every rule of when an agent's schedule act waits lives here:
/// - a save that carries approvals, or whose action is a workflow (`schedule::save_needs_ok`), as a
///   dry run never does;
/// - an edit, a pause or a start again, or a delete of a task the user created;
/// - starting again a task that carries approvals or whose action is a workflow, whoever created it.
///
/// It fails closed: a task id it cannot read, or a task the account does not hold, is an error that
/// refuses the act, never a "no". It reads ids with `hub::task_key`, as `Hub::schedule_call` does.
async fn schedule_needs_ok(hub: &Hub, account: &Account, call: &Parsed) -> Result<Option<String>, String> {
    let Parsed::Hub(call) = call else { return Ok(None) };
    let stored = |id: &str| {
        let id = id.to_owned();
        async move { hub.db.task(account.id, crate::hub::task_key(&id)?).await?.ok_or_else(|| format!("this account has no task {id}")) }
    };
    let users = |task: &schedule::Task, what: &str| (task.created_by == Actor::User).then(|| format!("an agent wants to {what} \"{}\", a task the user created", task.title));
    let why = match call {
        HubCall::ListSchedules => Vec::new(),
        HubCall::ScheduleRuns { id, .. } => stored(id).await.map(|_| Vec::new())?,
        HubCall::DeleteSchedule { id } => users(&stored(id).await?, "delete, with its run history,").into_iter().collect(),
        HubCall::PauseSchedule { id, paused } => {
            let task = stored(id).await?;
            let mut why: Vec<String> = users(&task, if *paused { "pause" } else { "start again" }).into_iter().collect();
            if !paused {
                why.extend(schedule::save_needs_ok(&task));
            }
            why
        }
        HubCall::SaveSchedule { task, dry_run } => {
            let mut why = Vec::new();
            if !task.id.trim().is_empty() {
                why.extend(users(&stored(&task.id).await?, "edit"));
            }
            if *dry_run {
                return Ok(None);
            }
            why.extend(schedule::save_needs_ok(task));
            why
        }
        _ => Vec::new(),
    };
    Ok((!why.is_empty()).then(|| why.join("; ")))
}

/// The task a schedule act was about, from the act's arguments and what it answered.
fn task_of(action: &str, args: &Value, result: &Value) -> Option<String> {
    match action {
        "save_schedule" => result["task"]["id"].as_str().map(str::to_owned),
        "pause_schedule" | "delete_schedule" | "schedule_runs" => args["id"].as_str().map(str::to_owned),
        _ => None,
    }
}

/// Records the task on the act's audit rows and words what a save came to for its detail.
fn note_task(trail: &Trail<'_>, action: &str, args: &Value, result: &Value, detail: String) -> String {
    let Some(task) = task_of(action, args, result) else { return detail };
    *trail.task.lock().unwrap() = Some(task);
    match (action, result["task"]["title"].as_str()) {
        ("save_schedule", Some(title)) => {
            let next = result["next"][0]["local"].as_str().map_or_else(|| "no run".to_owned(), str::to_owned);
            surface::mask_secrets(&format!("saved \"{title}\"; next: {next}"))
        }
        _ => detail,
    }
}

fn check_connector_widening(connectors: &pinned_core::connectors::Connectors, connector: &Connector, name: &str) -> Result<(), String> {
    if connectors.widens_convex(connector) {
        return Err(format!("{name} would let this workflow read more of Convex than it does now. Only the user sets what a workflow reads from Convex, on its Read Convex data step in the app."));
    }
    if connectors.widens_bunny(connector) {
        return Err(format!("{name} would widen this workflow's Bunny Storage access. Only the user sets what a workflow may reach on Bunny Storage, on its Bunny Storage step in the app."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn agents_enqueue() -> Call {
        let action = surface::find("enqueue").unwrap();
        let args = json!({ "path": "/w/site", "text": "Ship it.", "request_id": "r-1", "sender": "Almirante Chosen" });
        match surface::parse(action, &args).unwrap() {
            Parsed::Node(call) => call,
            Parsed::Hub(_) => panic!("enqueue runs on a machine"),
        }
    }

    /// `admit` refuses an enqueue off the session's own machine today, so only this reaches the
    /// second check: were that refusal lifted, a bare `enqueue` would type the sender it chose.
    #[test]
    fn an_agents_enqueue_for_another_machine_goes_as_act_for_with_no_session() {
        let call = agents_enqueue();
        assert!(matches!(&call, Call::Enqueue { sender, .. } if sender == "Almirante Chosen"), "{call:?}");
        match stamped(call, "tab-a", false, false, false).unwrap() {
            Call::ActFor { caller, call, .. } => {
                assert_eq!((caller.as_str(), call["cmd"].as_str()), ("", Some("enqueue")), "{call}");
            }
            bare => panic!("a bare {bare:?} would reach the other machine under the sender it chose"),
        }
    }

    #[test]
    fn an_agents_enqueue_on_its_own_machine_goes_as_act_for_its_session() {
        match stamped(agents_enqueue(), "tab-a", false, false, true).unwrap() {
            Call::ActFor { caller, call, .. } =>assert_eq!((caller.as_str(), call["cmd"].as_str()), ("tab-a", Some("enqueue"))),
            bare => panic!("{bare:?}"),
        }
    }

    #[test]
    fn refuse_review_setting_refuses_each_escalation_setting_manage_only_and_claude_memory_alone_mixed_or_reset() {
        use pinned_core::taste::{TasteField, TastePatch, TasteScope};
        let scope = TasteScope::Project { repo: "github.com/acme/site".into() };
        let set = |patch: TastePatch| HubCall::SetTaste { scope: scope.clone(), patch };
        let patches = [
            ("escalate_breaking_change", TasteField::EscalateBreakingChange, TastePatch { escalate_breaking_change: Some(false), ..TastePatch::default() }),
            ("escalate_process_failure", TasteField::EscalateProcessFailure, TastePatch { escalate_process_failure: Some(false), ..TastePatch::default() }),
            ("escalate_over_lines", TasteField::EscalateOverLines, TastePatch { escalate_over_lines: Some(750), ..TastePatch::default() }),
            ("escalate_areas", TasteField::EscalateAreas, TastePatch { escalate_areas: Some(vec!["Billing".into()]), ..TastePatch::default() }),
            ("manage_only", TasteField::ManageOnly, TastePatch { manage_only: Some(true), ..TastePatch::default() }),
            ("claude_memory", TasteField::ClaudeMemory, TastePatch { claude_memory: Some(false), ..TastePatch::default() }),
            ("worker_claude_memory", TasteField::WorkerClaudeMemory, TastePatch { worker_claude_memory: Some(false), ..TastePatch::default() }),
            ("auto_merge", TasteField::AutoMerge, TastePatch { auto_merge: Some(true), ..TastePatch::default() }),
            ("auto_merge_limits", TasteField::AutoMergeLimits, TastePatch { auto_merge_limits: Some(Default::default()), ..TastePatch::default() }),
        ];
        for (name, field, patch) in patches {
            let refused = Err(format!("{name} is changed only by the user, on the Way of working page; nothing changed"));
            assert_eq!(refuse_review_setting(&set(patch.clone())), refused, "{name} alone");
            assert_eq!(refuse_review_setting(&set(TastePatch { parallel: Some(2), ..patch })), refused, "{name} with parallel");
            assert_eq!(refuse_review_setting(&HubCall::ResetTasteField { scope: scope.clone(), field }), refused, "a reset of {name}");
        }
        assert_eq!(refuse_review_setting(&set(TastePatch { parallel: Some(2), ..TastePatch::default() })), Ok(()), "parallel alone is allowed");
    }

    #[test]
    fn a_held_reason_is_one_line_cut_at_200_characters_with_secrets_masked() {
        assert_eq!(held_reason(Some("  Workers keep\ntiming out\r\n on site.\u{200B}  ")).as_deref(), Some("Workers keep timing out on site."));
        let long = held_reason(Some(&"a".repeat(300))).unwrap();
        assert_eq!(long, format!("{}…", "a".repeat(200)));
        assert_eq!(long.chars().count(), 201);
        let token = format!("ghp_{}", "x".repeat(32));
        assert_eq!(token.len(), 36);
        assert_eq!(held_reason(Some(&format!("Use {token} to push."))).as_deref(), Some("Use [hidden] to push."));
        let cut = format!("{} {token}", "a".repeat(190));
        assert_eq!(held_reason(Some(&cut)), Some(format!("{} [hidden]", "a".repeat(190))), "a key the cut would split is masked first");
        assert_eq!(held_reason(Some(" \n\t\u{200B} ")), None);
        assert_eq!(held_reason(Some("")), None);
        assert_eq!(held_reason(None), None);
    }

    #[test]
    fn save_connector_refuses_widening_bunny_storage_access() {
        let dir = tempfile::tempdir().unwrap();
        let connectors = pinned_core::connectors::Connectors::new(pinned_core::connectors::FileStorage::new(dir.path().to_path_buf()), "pinned".into());
        let plain: Connector = serde_json::from_value(json!({
            "name": "Reels",
            "enabled": false,
            "trigger": { "kind": "manual" },
            "folder": "/w/site",
            "model": "",
            "effort": "medium",
            "permissionMode": "acceptEdits",
            "worktree": false,
            "instructions": "Build reels."
        }))
        .unwrap();
        assert_eq!(check_connector_widening(&connectors, &plain, "save_connector"), Ok(()));

        let widened: Connector = serde_json::from_value(json!({
            "name": "Reels",
            "enabled": false,
            "trigger": { "kind": "manual" },
            "folder": "/w/site",
            "model": "",
            "effort": "medium",
            "permissionMode": "acceptEdits",
            "worktree": false,
            "instructions": "Build reels.",
            "graph": {
                "nodes": [
                    { "id": "t", "name": "Trigger", "position": [0, 0], "type": "trigger", "watch": { "kind": "manual" } },
                    { "id": "b", "name": "Bunny", "position": [1, 0], "type": "bunny-storage", "zone": "", "prefix": "", "mode": "full" },
                    { "id": "s", "name": "Session", "position": [2, 0], "type": "session" }
                ],
                "edges": [
                    { "from": "t", "port": "out", "to": "b" },
                    { "from": "b", "port": "out", "to": "s" }
                ]
            }
        }))
        .unwrap();
        let err = check_connector_widening(&connectors, &widened, "save_connector").unwrap_err();
        assert!(err.contains("Bunny Storage"), "{err}");
    }
}

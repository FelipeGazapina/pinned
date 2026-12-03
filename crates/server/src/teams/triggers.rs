//! Triggers: what the team account's own pollers and tab wakes find (`Hub::open_found`). A trigger
//! of a team's workflow starts a run only through its bot (`bots::start_reserved`), and only while the
//! bot is on, through its waiting line (`queue::ask`). An event for a bot that is off, a draft, or
//! gone is consumed: one log line and a count on the bot, never queued, never replayed. A manual
//! workflow is never started here: it runs only by Run now.

use super::bots::{self, Start};
use super::{db, queue};
use crate::hub::{Account, Hub};
use pinned_core::agent::Subject;
use pinned_core::connectors::{Admission, Admitted, Delivery, Event, Pending, Placement, Replies, Run, Trigger, Work};
use pinned_core::github::PrEvent;
use pinned_core::teams::SkipReason;
use std::sync::Arc;
use uuid::Uuid;

/// Takes what a poller of team `team` found. A run starts through the bot of its workflow; new
/// thread messages go only to the bot's live run on that thread; a prompt is refused.
pub async fn fired(hub: &Arc<Hub>, team: Uuid, work: Work) -> Result<Option<Placement>, String> {
    let team = hub.account(team).await?;
    match work {
        Work::Run(run) => run_fired(hub, &team, run).await,
        Work::Delivery(delivery) => deliver(hub, &team, delivery).await,
        Work::Prompt { .. } => {
            eprintln!("pinned-server: team {}: a workflow's prompt for a live session was refused: a team's sessions are its bots' runs", team.id);
            Err("a team's workflow types into no session".into())
        }
    }
}

/// The trigger kind a run of `trigger` is started by: `trigger:<kind>`.
fn kind(trigger: &Trigger) -> &'static str {
    match trigger {
        Trigger::LinearLabel { .. } => "linear_label",
        Trigger::SlackMention { .. } => "slack_mention",
        Trigger::SlackMessage { .. } => "slack_message",
        Trigger::Called => "called",
        // Refused before a start: a manual workflow runs only by Run now.
        Trigger::Manual => "manual",
        Trigger::LinearStatus { .. } => "linear_status",
        Trigger::LinearAssigned { .. } => "linear_assigned",
        Trigger::Schedule { .. } => "schedule",
        Trigger::GithubIssue { .. } => "github_issue",
        Trigger::GithubPr { on, .. } => match on {
            PrEvent::Opened => "github_pr_opened",
            PrEvent::ChecksPassed => "github_pr_checks_passed",
            PrEvent::ChecksFailed => "github_pr_checks_failed",
            PrEvent::ChangesRequested => "github_pr_changes_requested",
            PrEvent::Approved => "github_pr_approved",
            PrEvent::Merged => "github_pr_merged",
        },
        // Refused before a start: a team bot can't have it yet.
        Trigger::Observability { .. } => "observability",
    }
}

async fn run_fired(hub: &Arc<Hub>, team: &Arc<Account>, work: Run) -> Result<Option<Placement>, String> {
    let id = work.connector.clone();
    // The place THIS event holds is the one its admission reserved or its claim took
    // (`Run::reservation`), never one the subject's history or another event holds.
    // - Its place ended before its session opened (the backstop, a stop, a failed start): the
    //   event is consumed, never started anew. It was counted once, by the path that ended it
    //   (`calls::end_reservation` counts `NeverStarted`, a failed start `StartFailed`; a stop is
    //   not counted), never again here. A new event on the same subject has a place of its own.
    // - Its place's session opened (a graph's later session): it goes on as a run with no place.
    // - With no place of its own, it never starts in a place another event holds: a run still
    //   reserved on the subject is still starting, and the next check tries again.
    let reserved = match work.reservation.as_deref() {
        Some(own) => {
            let own = Uuid::parse_str(own).map_err(|e| e.to_string())?;
            match db::reservation_of(&hub.db, team.id, own).await? {
                db::Reservation::Held => Some(own),
                db::Reservation::Opened(_) => None,
                db::Reservation::Ended => {
                    eprintln!("pinned-server: team {} workflow {id}: an admitted event's place ended before its session opened: the event is consumed", team.id);
                    return Ok(None);
                }
            }
        }
        None => {
            if db::reserved_run_for(&hub.db, team.id, &id, &work.subject).await?.is_some() {
                return Err(format!("the bot of workflow {id} has a run on this {} that is still starting; the next check tries again", subject_name(&work.subject)));
            }
            None
        }
    };
    if let Some(reason) = queue::skip_reason(hub, team, &id, true).await? {
        // Turned off after its event was admitted: the place it held is freed.
        queue::release(hub, team, &id, &work.subject).await?;
        return consumed(hub, team, &id, reason).await;
    }
    // Its event was admitted before anything outside pinned heard of it (`queue::admit`): the
    // session opens in the place it holds, with no second decision.
    if let Some(run) = reserved {
        return bots::start_reserved(hub, team, run, work).await.map(Some);
    }
    let workflow = hub.connectors(team).await?.get_settings().connectors.into_iter().find(|c| c.id == id).ok_or("the workflow is gone")?;
    // A poller that sends a subject's run again while the bot's run on it lives starts no second
    // one: the run's tab takes it, as `place_run` answers for a person. A run whose box has not
    // placed it yet is still starting, so the subject is given back for the next check.
    if db::live_run_for(&hub.db, team.id, &id, &work.subject).await?.is_some() {
        if let Some((machine, tab)) = team.placed(&id, &work.subject) {
            return Ok(Some(Placement { machine, tab }));
        }
        return Err(format!("the bot of workflow {id} already has a live run on this {} that is still starting; the next check tries again", subject_name(&work.subject)));
    }
    let start = Start::Trigger { kind: kind(&workflow.trigger).to_owned(), work };
    match queue::ask(hub, team, &id, start).await {
        Ok(queue::Asked::Started(_, placed)) => Ok(Some(placed)),
        // Waiting: answered as consumed, so nothing outside pinned hears of it until it starts.
        Ok(queue::Asked::Waiting { .. }) => Ok(None),
        // Turned off between the check above and the start.
        Err(e) if e == bots::IS_A_DRAFT => consumed(hub, team, &id, SkipReason::Off).await,
        Err(e) => Err(e),
    }
}

/// An event of bot `id` that starts no run for `reason`: counted, and answered as consumed.
async fn consumed(hub: &Arc<Hub>, team: &Arc<Account>, id: &str, reason: SkipReason) -> Result<Option<Placement>, String> {
    eprintln!("pinned-server: team {} workflow {id} is {}: its trigger's event is consumed", team.id, reason.as_str());
    db::count_skipped(&hub.db, team.id, id, reason, 1).await?;
    Ok(None)
}

/// New messages of a Slack thread go in only while the bot has a live run on that thread, and
/// never start one.
async fn deliver(hub: &Arc<Hub>, team: &Arc<Account>, delivery: Delivery) -> Result<Option<Placement>, String> {
    let subject = Subject::SlackThread { channel: delivery.channel.clone(), thread: delivery.thread.clone() };
    if db::live_run_for(&hub.db, team.id, &delivery.connector, &subject).await?.is_none() {
        eprintln!("pinned-server: team {} workflow {}: new thread messages dropped: its bot has no live run on the thread", team.id, delivery.connector);
        return Ok(None);
    }
    hub.open_placed(team.id, Work::Delivery(delivery)).await
}

/// A team's admission (`pinned_core::connectors::Admission`): every event of the team's pollers
/// asks it first, before its Ask step, any graph step, or any Linear or Slack call.
pub struct TeamAdmission {
    pub hub: std::sync::Weak<Hub>,
    pub team: Uuid,
}

impl Admission for TeamAdmission {
    fn admit(&self, event: Event) -> Pending<Result<Admitted, String>> {
        let (hub, team) = (self.hub.upgrade(), self.team);
        Box::pin(async move {
            let hub = hub.ok_or("the hub is stopping")?;
            let team = hub.account(team).await?;
            let workflow = hub.connectors(&team).await?.get_settings().connectors.into_iter().find(|c| c.id == event.connector()).map(|c| c.trigger);
            let kind = workflow.as_ref().map_or("manual", kind);
            queue::admit(&hub, &team, kind, event).await
        })
    }

    fn replies(&self, delivery: Delivery) -> Pending<Result<Replies, String>> {
        let (hub, team) = (self.hub.upgrade(), self.team);
        Box::pin(async move {
            let hub = hub.ok_or("the hub is stopping")?;
            queue::keep_replies(&hub, &hub.account(team).await?, &delivery).await
        })
    }

    fn granted(&self) -> Pending<Result<Vec<i64>, String>> {
        let (hub, team) = (self.hub.upgrade(), self.team);
        Box::pin(async move { db::granted(&hub.ok_or("the hub is stopping")?.db, team).await })
    }

    fn peek(&self, id: i64) -> Pending<Result<Option<Event>, String>> {
        let (hub, team) = (self.hub.upgrade(), self.team);
        Box::pin(async move {
            let hub = hub.ok_or("the hub is stopping")?;
            queue::peek(&hub, &hub.account(team).await?, id).await
        })
    }

    fn claim(&self, id: i64) -> Pending<Result<Option<(Event, Option<String>)>, String>> {
        let (hub, team) = (self.hub.upgrade(), self.team);
        Box::pin(async move {
            let hub = hub.ok_or("the hub is stopping")?;
            queue::claim(&hub, &hub.account(team).await?, id).await
        })
    }

    fn release(&self, connector: String, subject: Subject) -> Pending<()> {
        let (hub, team) = (self.hub.upgrade(), self.team);
        Box::pin(async move {
            let Some(hub) = hub else { return };
            let released = async { queue::release(&hub, &hub.account(team).await?, &connector, &subject).await };
            if let Err(e) = released.await {
                eprintln!("pinned-server: team {team} workflow {connector}: the place of a run that opened no session was not freed: {e}");
            }
        })
    }

    fn drop_granted(&self, connector: String, subject: Subject) -> Pending<()> {
        let (hub, team) = (self.hub.upgrade(), self.team);
        Box::pin(async move {
            let Some(hub) = hub else { return };
            let dropped = async { queue::drop_granted(&hub, &hub.account(team).await?, &connector, &subject).await };
            if let Err(e) = dropped.await {
                eprintln!("pinned-server: team {team} workflow {connector}: a dropped waiting event was not freed or counted: {e}");
            }
        })
    }
}

fn subject_name(subject: &Subject) -> &'static str {
    if pinned_core::connectors::is_github_pr(subject) {
        return "pull request";
    }
    if pinned_core::connectors::is_scheduled(subject) {
        return "scheduled time";
    }
    match subject {
        Subject::LinearIssue { .. } => "issue",
        Subject::SlackThread { .. } => "thread",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_names_github_issue_trigger() {
        assert_eq!(kind(&Trigger::GithubIssue { repo: "acme/app".into(), label: "bug".into() }), "github_issue");
    }

    #[test]
    fn kind_names_github_pr_triggers() {
        for (on, expected) in [
            (PrEvent::Opened, "github_pr_opened"),
            (PrEvent::ChecksPassed, "github_pr_checks_passed"),
            (PrEvent::ChecksFailed, "github_pr_checks_failed"),
            (PrEvent::ChangesRequested, "github_pr_changes_requested"),
            (PrEvent::Approved, "github_pr_approved"),
            (PrEvent::Merged, "github_pr_merged"),
        ] {
            let trigger = Trigger::GithubPr {
                repo: "acme/app".into(),
                on,
                base: String::new(),
                label: String::new(),
                drafts: false,
                forks: false,
            };
            assert_eq!(kind(&trigger), expected);
        }
    }

    #[test]
    fn subject_name_handles_github_pr_issues_and_threads() {
        assert_eq!(subject_name(&Subject::LinearIssue { issue: "github-pr:acme/app#42:opened".into() }), "pull request");
        assert_eq!(subject_name(&Subject::LinearIssue { issue: "github:acme/app#7".into() }), "issue");
        assert_eq!(subject_name(&Subject::LinearIssue { issue: "ENG-123".into() }), "issue");
        assert_eq!(subject_name(&Subject::LinearIssue { issue: "schedule:c1:trigger:1796299200".into() }), "scheduled time");
        assert_eq!(subject_name(&Subject::SlackThread { channel: "C1".into(), thread: "1.2".into() }), "thread");
    }
}

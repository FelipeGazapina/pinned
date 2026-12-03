//! Schedule triggers: the cron times that came due, and the sessions they open.

use super::{claude_args, proof_of_work, settle_graph, Connector, Connectors, PendingStart, Run, TriggerInput, CATCH_UP, RUN_NOW_NOTE, TAB_NAME_CHARS};
use crate::agent::Subject;
use crate::graph::runner::{Session, Status};
use crate::graph::{NodeId, Watch};
use crate::schedule::{self, Schedule};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

/// The subject prefix of a scheduled run. Like a Run now's, it names no Linear issue.
const PREFIX: &str = "schedule:";

/// Whether `subject` is a scheduled run's, which a cron time started.
pub fn is_scheduled(subject: &Subject) -> bool {
    series(subject).is_some()
}

/// What every run of one schedule trigger shares: its subject without the time it was due.
pub fn series(subject: &Subject) -> Option<&str> {
    let Subject::LinearIssue { issue } = subject else { return None };
    issue.starts_with(PREFIX).then(|| issue.rsplit_once(':').map(|(series, _)| series)).flatten()
}

/// Whether the time of a scheduled run is recent enough to start it still (`CATCH_UP`).
pub(super) fn still_due(subject: &Subject, now: DateTime<Utc>) -> bool {
    let Subject::LinearIssue { issue } = subject else { return false };
    let due = issue.rsplit_once(':').and_then(|(_, due)| due.parse::<i64>().ok());
    due.is_some_and(|due| now.timestamp() - due < CATCH_UP.as_secs() as i64)
}

struct Due {
    workflow: String,
    trigger: NodeId,
    watch: Watch,
    at: i64,
    expr: String,
    tz: String,
}

impl Due {
    /// Its fire's key, and what its run's subject names.
    fn id(&self) -> String {
        format!("{PREFIX}{}:{}:{}", self.workflow, self.trigger.0, self.at)
    }

    fn start(&self, now: DateTime<Utc>) -> Result<PendingStart, String> {
        let id = self.id();
        let input = TriggerInput::Scheduled { id: id.clone(), at: schedule::local_minute(&self.tz, self.at)?, cron: self.expr.clone(), tz: self.tz.clone() };
        Ok(PendingStart {
            subject: Subject::LinearIssue { issue: id.clone() },
            id,
            input: serde_json::to_value(input).map_err(|e| e.to_string())?,
            entry: self.trigger.clone(),
            issue_seed: None,
            fire: None,
            queued_at: now.to_rfc3339(),
        })
    }
}

/// The schedule triggers of `c` with a time between their `since` and `now`, each at its latest one:
/// times missed while pinned was away come to one run, and none older than `CATCH_UP`.
fn due(c: &Connector, now: DateTime<Utc>, errors: &mut Vec<String>) -> Vec<Due> {
    let mut found = vec![];
    for (trigger, _, watch) in c.effective_triggers() {
        let Watch::Schedule { schedule: Schedule::Cron { expr }, tz } = &watch else { continue };
        let oldest = now - CATCH_UP;
        let since = DateTime::parse_from_rfc3339(c.since_for(&trigger.0)).map_or(oldest, |since| since.with_timezone(&Utc).max(oldest));
        match schedule::last_due(&Schedule::Cron { expr: expr.clone() }, tz, since.timestamp(), now.timestamp()) {
            Ok(Some(at)) => found.push(Due { workflow: c.id.clone(), trigger, at, expr: expr.clone(), tz: tz.clone(), watch }),
            Ok(None) => {}
            Err(e) => errors.push(format!("{}: {e}", c.name)),
        }
    }
    found
}

/// The session a cron time opens, whose text `input` (`trigger_text`) is pinned's own. The digest
/// keeps apart the worktrees of two schedules due in the same minute.
pub(super) fn opening(c: &Connector, id: &str, at: &str, input: &str, exe: &str) -> Run {
    let digest: [u8; 32] = Sha256::digest(id.as_bytes()).into();
    let minute: String = at.chars().filter(char::is_ascii_digit).take(12).collect();
    let when: String = at.chars().take("2026-12-03 09:00".len()).collect();
    let name: String = c.name.chars().take(TAB_NAME_CHARS - when.len() - " · ".chars().count()).collect();
    let mut args = claude_args(c, &format!("cron-{minute}-{:02x}{:02x}{:02x}", digest[0], digest[1], digest[2]), format!("{name} · {when}"));
    let mut prompt = c.instructions.trim().to_owned();
    if c.proof {
        prompt += &proof_of_work(exe);
    }
    prompt += c.box_note();
    prompt += &format!("\n\n{input} {RUN_NOW_NOTE}");
    args.push(prompt);
    let subject = Subject::LinearIssue { issue: id.to_owned() };
    Run { cwd: c.folder.clone(), repo: c.repo(), args, connector: c.id.clone(), subject, mentioned: vec![], account: c.account(), runs_on: c.runs_on.clone(), input: input.to_owned(), reservation: None }
}

impl Connectors {
    /// Queues one start for each schedule trigger that came due, for `drain_pending_starts`. The
    /// start and the trigger's new `since` are one save, and a save that fails leaves both for the
    /// next check, whose claim of the same time this `Connectors` wins again. A time that comes
    /// while an earlier one of its trigger has opened no session yet is part of that one.
    pub(super) fn queue_scheduled(&self, now: DateTime<Utc>, admits: Option<fn(&Connector) -> bool>, errors: &mut Vec<String>) {
        let watching: Vec<Connector> = {
            let store = self.store.lock().unwrap();
            store.connectors.iter().filter(|c| c.enabled && admits.map_or(true, |admit| admit(c))).cloned().collect()
        };
        let mut claimed = vec![];
        let found: Vec<Due> = watching.iter().flat_map(|c| due(c, now, errors)).collect();
        for due in found {
            match self.claim_fire_retry(&due.workflow, &due.id()) {
                Ok(won) => claimed.push((due, won)),
                Err(e) => errors.push(e),
            }
        }
        if claimed.is_empty() {
            return;
        }
        let starting: Vec<Subject> = {
            let runs = self.runs.lock().unwrap();
            runs.iter().filter(|run| matches!(run.status, Status::Running) && matches!(run.session, Session::None)).map(|run| run.subject.clone()).collect()
        };
        let mut store = self.store.lock().unwrap();
        let before = store.clone();
        for (due, won) in claimed {
            let Some(c) = store.connectors.iter_mut().find(|c| c.id == due.workflow && c.enabled) else { continue };
            // Saved with another schedule since it was read: that save set its own `since`.
            if !c.effective_triggers().iter().any(|(id, _, watch)| id == &due.trigger && watch == &due.watch) {
                continue;
            }
            match due.start(now) {
                Ok(start) => {
                    let mut earlier = c.pending_starts.iter().map(|p| &p.subject).chain(&starting);
                    let waits = earlier.any(|subject| series(subject) == series(&start.subject) && still_due(subject, now));
                    if won && !waits {
                        c.enqueue_pending(start);
                    }
                    c.set_since_for(&due.trigger.0, now.to_rfc3339());
                }
                Err(e) => errors.push(e),
            }
        }
        if let Err(e) = self.save(&store) {
            errors.push(e);
            *store = before;
        }
    }

    /// The schedules a save of `incoming` would start running, as a person reads them: each one the
    /// stored workflow, when it is on, does not already run.
    pub fn schedules_started(&self, incoming: &Connector) -> Vec<String> {
        if !incoming.enabled {
            return vec![];
        }
        let store = self.store.lock().unwrap();
        let mut saved = incoming.clone();
        if saved.graph.is_none() {
            settle_graph(&store, &mut saved, None);
        }
        let mut running: Vec<Watch> = store
            .connectors
            .iter()
            .filter(|c| c.enabled && !incoming.id.is_empty() && c.id == incoming.id)
            .flat_map(|c| c.effective_triggers().into_iter().map(|(_, _, watch)| watch))
            .collect();
        saved
            .effective_triggers()
            .into_iter()
            .filter(|(_, _, watch)| match running.iter().position(|runs| runs == watch) {
                Some(at) => {
                    running.remove(at);
                    false
                }
                None => true,
            })
            .filter_map(|(_, _, watch)| match watch {
                Watch::Schedule { schedule: Schedule::Cron { expr }, tz } => Some(format!("cron {expr} ({tz})")),
                _ => None,
            })
            .collect()
    }
}

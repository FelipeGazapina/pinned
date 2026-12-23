//! Tiered permission and question escalation: automatic fast-path -> Captain -> Global
//! Orchestrator -> human NeedsInput.

use crate::pinned_lines;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const CAPTAIN_WAIT: Duration = Duration::from_secs(90);
pub const ORCHESTRATOR_WAIT: Duration = Duration::from_secs(90);
/// How long the machine holds a worker's tool permission for its Captain and the Global
/// Orchestrator, the Captain's first `CAPTAIN_WAIT` included. Then its hook answers nothing, and
/// the decision is the user's, in Claude Code's own dialog. `hooks` lines its waits up past this.
pub const HOLD: Duration = Duration::from_secs(15 * 60);
/// How long a held permission keeps its id once its hook ended, so `waiting` still lists it and a
/// late decision learns what became of it instead of meeting an unknown id.
pub const KEPT: Duration = Duration::from_secs(24 * 60 * 60);
/// The most ended held permissions, and the most escalations of other machines, kept at once: the
/// oldest go first.
const KEPT_MAX: usize = 256;
/// How long a Captain or Global Orchestrator here may still decide an escalation of another
/// machine. Its origin answers a late decision with what became of it.
const REMOTE_TTL: Duration = KEPT;
/// What a held permission shows once the user answered Claude Code's own dialog for it, or pinned
/// can no longer tell that dialog is open, and what a decision then answers: none reaches it.
pub const ON_USER_SCREEN: &str = "decidido na tela do usuário";
const DETAIL_CHARS: usize = 400;

/// First-run startup dialog kinds that may be escalated when a folder or MCP server is untrusted.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StartupKind {
    Trust,
    McpApproval,
    DocsServer,
}

impl StartupKind {
    pub fn label(self) -> &'static str {
        match self {
            StartupKind::Trust => "folder trust",
            StartupKind::McpApproval => "project MCP server approval",
            StartupKind::DocsServer => "docs server approval",
        }
    }
}

/// What a worker or Captain asks permission or an answer for.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Subject {
    ToolPermission {
        tool: String,
        #[serde(default)]
        input: Value,
        #[serde(default)]
        detail: String,
    },
    GuardedCommand {
        command: String,
        label: String,
        /// What it deletes, as the guard read the line.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        paths: Vec<String>,
        /// The lowest tier that may allow it. `None` from an app before this field: the Captain
        /// passes it on, and only a Global Orchestrator with Full access may allow it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        decider: Option<Decider>,
    },
    StartupScreen {
        screen: StartupKind,
        folder: String,
        #[serde(default)]
        detail: String,
    },
    Question {
        questions: Value,
        #[serde(default)]
        summary: String,
    },
}

/// Which tier owns or decided an escalation.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Decider {
    Auto,
    Captain,
    Orchestrator,
}

impl Decider {
    pub fn label(self) -> &'static str {
        match self {
            Decider::Auto => "auto",
            Decider::Captain => "Captain",
            Decider::Orchestrator => "Global Orchestrator",
        }
    }
}

/// Decision sent by a Captain or Global Orchestrator via `decide_permission`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Allow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    Deny {
        reason: String,
    },
    Answer {
        text: String,
    },
    Escalate {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

/// Final outcome returned to the blocked hook or startup watcher.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    Allow {
        by: Decider,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    Deny {
        by: Decider,
        reason: String,
    },
    Answer {
        by: Decider,
        text: String,
    },
    AskHuman {
        reason: String,
    },
}

/// What `actor` may do for a `Subject` given its current `full_access` and `read_only` state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Authority {
    MayGrant,
    MayReviewOrEscalate,
    MustSkip,
}

/// Cross-machine escalation request forwarded through the hub relay.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct RelayEscalation {
    pub id: String,
    #[serde(default)]
    pub origin_machine: String,
    #[serde(default)]
    pub origin_machine_name: String,
    pub origin_tab: String,
    pub project: String,
    pub requester_title: String,
    pub requester_is_captain: bool,
    pub target_tier: Decider,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_machine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_tab: Option<String>,
    pub subject: Subject,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captain_note: Option<String>,
}

/// Approving an MCP server, a docs server included, is the user's decision: no tier grants it, whatever its access.
pub fn users_only(subject: &Subject) -> bool {
    matches!(subject, Subject::StartupScreen { screen: StartupKind::McpApproval | StartupKind::DocsServer, .. })
}

/// Authority policy for each tier and subject.
pub fn authority(actor: Decider, full_access: bool, read_only: bool, subject: &Subject) -> Authority {
    if users_only(subject) {
        return Authority::MustSkip;
    }
    match actor {
        Decider::Auto => Authority::MustSkip,
        Decider::Captain => {
            if read_only {
                return Authority::MustSkip;
            }
            match subject {
                Subject::ToolPermission { .. } | Subject::Question { .. } => Authority::MayGrant,
                Subject::StartupScreen { .. } => {
                    if full_access { Authority::MayGrant } else { Authority::MayReviewOrEscalate }
                }
                Subject::GuardedCommand { decider: Some(Decider::Captain), .. } => Authority::MayGrant,
                Subject::GuardedCommand { .. } => Authority::MayReviewOrEscalate,
            }
        }
        Decider::Orchestrator => match subject {
            Subject::ToolPermission { .. } | Subject::Question { .. } | Subject::GuardedCommand { decider: Some(Decider::Captain | Decider::Orchestrator), .. } => Authority::MayGrant,
            Subject::StartupScreen { .. } | Subject::GuardedCommand { decider: None | Some(Decider::Auto), .. } => {
                if full_access { Authority::MayGrant } else { Authority::MustSkip }
            }
        },
    }
}

/// Checks whether `actor` may submit `decision` for `subject`.
pub fn validate_decision(actor: Decider, full_access: bool, read_only: bool, subject: &Subject, decision: &Decision) -> Result<(), String> {
    let is_question = matches!(subject, Subject::Question { .. });
    match decision {
        Decision::Allow { .. } => {
            if is_question {
                return Err("use decision=\"answer\" with answer text, or decision=\"escalate\" for worker questions".into());
            }
            match authority(actor, full_access, read_only, subject) {
                Authority::MayGrant => Ok(()),
                Authority::MayReviewOrEscalate => Err(format!(
                    "{} cannot approve this request; call decide_permission with decision=\"escalate\" to pass it to the Global Orchestrator, or decision=\"deny\" with a reason",
                    actor.label()
                )),
                Authority::MustSkip => Err(format!("{} does not have authority to approve this request", actor.label())),
            }
        }
        Decision::Answer { text } => {
            if !is_question {
                return Err("decision=\"answer\" is only for worker questions; use allow, deny, or escalate".into());
            }
            if text.trim().is_empty() {
                return Err("answer text is required when decision=\"answer\"".into());
            }
            Ok(())
        }
        Decision::Deny { reason } => {
            if reason.trim().is_empty() {
                return Err("reason is required when decision=\"deny\"".into());
            }
            Ok(())
        }
        Decision::Escalate { .. } => Ok(()),
    }
}

/// Extracts a concise single-string summary of `AskUserQuestion` input JSON.
pub fn summarize_questions(input: &Value) -> String {
    let Some(items) = input["questions"].as_array() else {
        return truncate(&input.to_string(), DETAIL_CHARS);
    };
    let mut parts = Vec::with_capacity(items.len());
    for (idx, q) in items.iter().enumerate() {
        let text = q["question"].as_str().unwrap_or_default().trim();
        let options: Vec<&str> = q["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| o["label"].as_str())
            .collect();
        if options.is_empty() {
            parts.push(format!("Q{}: {text}", idx + 1));
        } else {
            parts.push(format!("Q{}: {text} [options: {}]", idx + 1, options.join(" | ")));
        }
    }
    truncate(&parts.join("\n"), DETAIL_CHARS)
}

/// Concise summary of a tool call for notices.
pub fn summarize_tool(tool: &str, input: &Value) -> String {
    let raw = match tool {
        "Bash" => input["command"].as_str().map(str::to_owned),
        "Edit" | "Write" | "MultiEdit" | "Read" | "NotebookEdit" => {
            input["file_path"].as_str().or_else(|| input["notebook_path"].as_str()).map(str::to_owned)
        }
        "WebFetch" => input["url"].as_str().map(str::to_owned),
        _ => None,
    };
    truncate(&raw.unwrap_or_else(|| input.to_string()), DETAIL_CHARS)
}

fn truncate(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_owned(),
    }
}

/// Formats the notice delivered to the Captain or Global Orchestrator.
pub fn format_notice(
    id: &str,
    tier: Decider,
    full_access: bool,
    from_label: &str,
    project: &str,
    subject: &Subject,
    captain_note: Option<&str>,
) -> String {
    let auth = authority(tier, full_access, false, subject);
    let requester = pinned_lines::field(from_label);
    let project_q = pinned_lines::field(project);
    let detail = match subject {
        Subject::ToolPermission { tool, detail, input } => {
            let shown = if detail.is_empty() { summarize_tool(tool, input) } else { truncate(detail, DETAIL_CHARS) };
            format!("Tool permission request for {}:\n{}", pinned_lines::field(tool), pinned_lines::guard(&shown))
        }
        Subject::GuardedCommand { command, label, paths, .. } => {
            let on = if paths.is_empty() { String::new() } else { format!(" on {}", pinned_lines::field(&paths.join(", "))) };
            format!("Guarded command ({}){on}:\n{}", pinned_lines::field(label), pinned_lines::guard(&truncate(command, DETAIL_CHARS)))
        }
        Subject::StartupScreen { screen, folder, detail } => {
            let extra = if detail.is_empty() { String::new() } else { format!(" ({})", pinned_lines::field(detail)) };
            format!("Startup prompt for {} in {}{}", screen.label(), pinned_lines::field(folder), extra)
        }
        Subject::Question { questions, summary } => {
            let shown = if summary.is_empty() { summarize_questions(questions) } else { truncate(summary, DETAIL_CHARS) };
            format!("Open question:\n{}", pinned_lines::guard(&shown))
        }
    };
    let note_line = captain_note
        .filter(|n| !n.trim().is_empty())
        .map(|n| format!("\nCaptain note: {}", pinned_lines::field(n)))
        .unwrap_or_default();
    let choices = match (subject, auth) {
        (Subject::Question { .. }, _) => format!(
            "Reply now using mcp__pinned__decide_permission with id={id:?}, decision=\"answer\" and answer=\"...\" (or decision=\"deny\" with reason, or decision=\"escalate\" with optional reason)."
        ),
        (_, Authority::MayGrant) => format!(
            "Reply now using mcp__pinned__decide_permission with id={id:?} and decision=\"allow\", \"deny\" (with reason), or \"escalate\" (with optional reason)."
        ),
        (_, Authority::MayReviewOrEscalate) => format!(
            "You cannot approve this directly. Call mcp__pinned__decide_permission with id={id:?} and either decision=\"escalate\" (optional reason) to pass it to the Global Orchestrator, or decision=\"deny\" (with reason)."
        ),
        (_, Authority::MustSkip) => format!(
            "You lack authority to approve this. Call mcp__pinned__decide_permission with id={id:?} and decision=\"escalate\"."
        ),
    };
    format!("[pinned] Escalation {id} from {requester} in {project_q}.\n{detail}{note_line}\n{choices}")
}

/// Claude Code / Antigravity `PermissionRequest` stdout JSON for `outcome`, or `None` to show the human prompt.
pub fn render_permission_request(outcome: &Outcome) -> Option<String> {
    let decision = match outcome {
        Outcome::Allow { .. } => json!({ "behavior": "allow" }),
        Outcome::Deny { by, reason } => json!({ "behavior": "deny", "message": format!("Denied by {}: {reason}", by.label()) }),
        Outcome::AskHuman { .. } | Outcome::Answer { .. } => return None,
    };
    Some(json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": decision } }).to_string())
}

/// Claude Code / Antigravity `PreToolUse` stdout JSON for `AskUserQuestion`, or `None` to ask the human.
pub fn render_question(outcome: &Outcome) -> Option<String> {
    let reason = match outcome {
        Outcome::Answer { by, text } => format!(
            "The {} answered your question so you do not need to ask the user:\n\n{text}\n\nContinue your task using this answer.",
            by.label()
        ),
        Outcome::Deny { by, reason } => format!("Denied by {}: {reason}", by.label()),
        Outcome::AskHuman { .. } | Outcome::Allow { .. } => return None,
    };
    Some(json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": reason } }).to_string())
}

/// Claude Code / Antigravity `PreToolUse` stdout JSON for `GuardedCommand`, or `None` to fall back to `worker-guard`.
pub fn render_guarded_command(outcome: &Outcome) -> Option<String> {
    let (decision, reason) = match outcome {
        Outcome::Allow { by, .. } => ("allow", format!("Approved by {}.", by.label())),
        Outcome::Deny { by, reason } => ("deny", format!("Denied by {}: {reason}", by.label())),
        Outcome::AskHuman { .. } | Outcome::Answer { .. } => return None,
    };
    Some(json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": decision, "permissionDecisionReason": reason } }).to_string())
}

/// Result of waiting at one tier of the escalation ladder.
#[derive(Clone, Debug, PartialEq)]
pub enum TierWait {
    Resolved(Outcome),
    Escalate { note: Option<String> },
}

/// Cross-machine remote escalation held on a target machine until its Captain or Orchestrator decides.
#[derive(Clone, Debug)]
pub struct RemoteEntry {
    pub id: String,
    pub origin_machine: String,
    pub origin_tab: String,
    pub target_tier: Decider,
    pub target_tab: Option<String>,
    pub subject: Subject,
    pub created_at: Instant,
}

/// What `apply_decision` produced.
#[derive(Clone, Debug, PartialEq)]
pub enum ApplyResult {
    Local(String),
    RelayBack {
        origin_machine: String,
        id: String,
        decision: Decision,
        summary: String,
    },
    /// The first decision on a held permission whose hook ended, to be typed into the dialog of
    /// Claude Code that `tab` shows for `subject`. Every later decision is dropped.
    Dialog {
        tab: String,
        subject: Subject,
        decision: Decision,
        summary: String,
    },
}

#[derive(Clone, Debug)]
enum Stage {
    Waiting { tier: Decider, target_tab: Option<String> },
    Escalated { captain_note: Option<String> },
    Resolved(Outcome),
    /// The user answered Claude Code's own dialog before anyone decided.
    AnsweredOnScreen,
    /// Its session closed, ended or started again before anyone decided.
    Closed,
}

/// What became of a held permission, which a late decision is answered with.
#[derive(Clone, Debug, PartialEq)]
enum Settled {
    /// The first decision, as `decision_summary` put it.
    Decided(String),
    /// Its hook ended with no decision, so Claude Code's own dialog has it, still open as far as
    /// pinned knows: a late decision is typed into that dialog.
    InDialog,
    /// The user answered that dialog, or pinned could not tell that it is still open.
    AnsweredOnScreen,
    SessionEnded,
}

impl Settled {
    fn of(stage: &Stage) -> Option<Settled> {
        match stage {
            Stage::Resolved(Outcome::AskHuman { .. }) => Some(Settled::InDialog),
            Stage::Resolved(outcome) => Some(Settled::Decided(outcome_summary(outcome))),
            Stage::AnsweredOnScreen => Some(Settled::AnsweredOnScreen),
            Stage::Closed => Some(Settled::SessionEnded),
            Stage::Waiting { .. } | Stage::Escalated { .. } => None,
        }
    }

    /// The answer to a decision that came after this, which nothing applies.
    fn answer(&self, id: &str) -> String {
        match self {
            Settled::Decided(summary) => format!("escalation {id} was already decided: {summary} This decision was dropped."),
            Settled::InDialog | Settled::AnsweredOnScreen => format!("escalation {id}: {ON_USER_SCREEN}. This decision was not applied."),
            Settled::SessionEnded => format!("escalation {id}: its session ended before a decision, so this decision was not applied."),
        }
    }
}

/// A held permission whose hook ended, kept for `KEPT`.
struct Ended {
    requester_tab: String,
    subject: Subject,
    captain: Asked,
    settled: Settled,
    at: Instant,
}

/// A held permission, live or ended, as `waiting` lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    pub id: String,
    pub tab: String,
    pub subject: Subject,
    /// Who may decide it now, or `ON_USER_SCREEN`.
    pub state: String,
}

/// The Captain an escalation was put to, which may decide it until it ends, also once the Global
/// Orchestrator is asked too, unless it passed it on.
#[derive(Clone, Debug, PartialEq)]
enum Asked {
    Nobody,
    Here(String),
    /// The Captain of a worker on another machine or in a box, which decides through the hub.
    Remote,
}

struct LocalEntry {
    requester_tab: String,
    subject: Subject,
    stage: Stage,
    captain: Asked,
    /// When the hold of a worker's tool permission ends. None for any other escalation.
    held_until: Option<Instant>,
}

struct State {
    local: HashMap<String, LocalEntry>,
    ended: HashMap<String, Ended>,
    /// Escalations of other machines that a tier here may decide, one per tier: a Captain and the
    /// Global Orchestrator on this machine may both be asked about the same id.
    remote: HashMap<(String, Decider), RemoteEntry>,
}

/// Thread-safe store coordinating synchronous blocking hooks with async agent MCP decisions.
pub struct EscalationStore {
    captain_wait_ms: AtomicU64,
    orchestrator_wait_ms: AtomicU64,
    hold_ms: AtomicU64,
    state: Arc<Mutex<State>>,
    cvar: Arc<Condvar>,
}

/// RAII cleanup that drops a finished or unwound `LocalEntry` from `EscalationStore`, and keeps a
/// held one as `Ended`.
pub struct LocalGuard {
    id: String,
    state: Arc<Mutex<State>>,
}

impl Drop for LocalGuard {
    fn drop(&mut self) {
        let Ok(mut state) = self.state.lock() else { return };
        let Some(entry) = state.local.remove(&self.id) else { return };
        if entry.held_until.is_none() {
            return;
        }
        let settled = Settled::of(&entry.stage).unwrap_or(Settled::InDialog);
        state.ended.insert(self.id.clone(), Ended { requester_tab: entry.requester_tab, subject: entry.subject, captain: entry.captain, settled, at: Instant::now() });
        sweep_ended(&mut state.ended);
    }
}

/// Releases a live escalation once the hook that waits on it hung up, as `EscalationStore::releaser` made it.
pub struct Releaser {
    id: String,
    state: Arc<Mutex<State>>,
    cvar: Arc<Condvar>,
}

impl Releaser {
    /// Ends the wait with no decision, when no one decided it yet: its hook is gone, so no decision
    /// could reach Claude Code through it.
    pub fn release(self) {
        let mut state = self.state.lock().unwrap();
        if let Some(entry) = state.local.get_mut(&self.id).filter(|entry| Settled::of(&entry.stage).is_none()) {
            entry.stage = Stage::Resolved(Outcome::AskHuman { reason: "its hook stopped waiting".into() });
            self.cvar.notify_all();
        }
    }
}

impl Default for EscalationStore {
    fn default() -> Self {
        Self::new()
    }
}

impl EscalationStore {
    pub fn new() -> Self {
        Self::with_waits(CAPTAIN_WAIT, ORCHESTRATOR_WAIT)
    }

    pub fn with_waits(captain_wait: Duration, orchestrator_wait: Duration) -> Self {
        EscalationStore {
            captain_wait_ms: AtomicU64::new(captain_wait.as_millis() as u64),
            orchestrator_wait_ms: AtomicU64::new(orchestrator_wait.as_millis() as u64),
            hold_ms: AtomicU64::new(HOLD.as_millis() as u64),
            state: Arc::new(Mutex::new(State { local: HashMap::new(), ended: HashMap::new(), remote: HashMap::new() })),
            cvar: Arc::new(Condvar::new()),
        }
    }

    pub fn set_waits(&self, captain_wait: Duration, orchestrator_wait: Duration) {
        self.captain_wait_ms.store(captain_wait.as_millis() as u64, Ordering::Relaxed);
        self.orchestrator_wait_ms.store(orchestrator_wait.as_millis() as u64, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub fn set_hold(&self, hold: Duration) {
        self.hold_ms.store(hold.as_millis() as u64, Ordering::Relaxed);
    }

    pub fn open_local(&self, requester_tab: &str, subject: Subject, tier: Decider, target_tab: Option<String>) -> (String, LocalGuard) {
        let short = &uuid::Uuid::new_v4().simple().to_string()[..12];
        let id = format!("esc-{short}");
        let mut state = self.state.lock().unwrap();
        state.local.insert(
            id.clone(),
            LocalEntry { requester_tab: requester_tab.to_owned(), subject, stage: Stage::Waiting { tier, target_tab }, captain: Asked::Nobody, held_until: None },
        );
        (id.clone(), LocalGuard { id, state: self.state.clone() })
    }

    /// Holds `id`, a worker's tool permission, for `HOLD` from now: every wait on it ends by then,
    /// and once it ends it stays known for `KEPT`.
    pub fn hold(&self, id: &str) {
        let until = Instant::now() + Duration::from_millis(self.hold_ms.load(Ordering::Relaxed));
        if let Some(entry) = self.state.lock().unwrap().local.get_mut(id) {
            entry.held_until = Some(until);
        }
    }

    /// What releases `id` once the hook that waits on it hangs up.
    pub fn releaser(&self, id: &str) -> Releaser {
        Releaser { id: id.to_owned(), state: self.state.clone(), cvar: self.cvar.clone() }
    }

    /// Ends the hold of each permission `tab` waits on, whose dialog the user just answered in
    /// Claude Code: no decision through its hook or typed into that dialog would reach it.
    pub fn answered_on_screen(&self, tab: &str) {
        let mut state = self.state.lock().unwrap();
        let mut woke = false;
        for entry in state.local.values_mut().filter(|entry| entry.requester_tab == tab && entry.held_until.is_some() && Settled::of(&entry.stage).is_none()) {
            entry.stage = Stage::AnsweredOnScreen;
            woke = true;
        }
        for ended in state.ended.values_mut().filter(|ended| ended.requester_tab == tab && ended.settled == Settled::InDialog) {
            ended.settled = Settled::AnsweredOnScreen;
        }
        if woke {
            self.cvar.notify_all();
        }
    }

    /// Records that the late decision `apply_decision` handed over as `ApplyResult::Dialog` could
    /// not be typed into the dialog, since pinned can't tell it is still open, and answers so.
    pub fn dialog_gone(&self, id: &str) -> String {
        if let Some(ended) = self.state.lock().unwrap().ended.get_mut(id) {
            ended.settled = Settled::AnsweredOnScreen;
        }
        Settled::AnsweredOnScreen.answer(id)
    }

    /// Every held permission, live or ended within `KEPT`, oldest ended last.
    pub fn held(&self) -> Vec<Held> {
        let mut state = self.state.lock().unwrap();
        sweep_ended(&mut state.ended);
        let live = state.local.iter().filter(|(_, entry)| entry.held_until.is_some()).filter_map(|(id, entry)| {
            let state = match &entry.stage {
                Stage::Waiting { tier, .. } => format!("waiting on {}", tier.label()),
                Stage::Escalated { .. } => "waiting on Global Orchestrator".to_owned(),
                stage => held_state(&Settled::of(stage)?),
            };
            Some(Held { id: id.clone(), tab: entry.requester_tab.clone(), subject: entry.subject.clone(), state })
        });
        let mut ended: Vec<(&String, &Ended)> = state.ended.iter().filter(|(_, ended)| matches!(ended.settled, Settled::InDialog | Settled::AnsweredOnScreen)).collect();
        ended.sort_by_key(|(_, ended)| std::cmp::Reverse(ended.at));
        let ended = ended.into_iter().map(|(id, ended)| Held { id: id.clone(), tab: ended.requester_tab.clone(), subject: ended.subject.clone(), state: held_state(&ended.settled) });
        live.chain(ended).collect()
    }

    /// Moves an unresolved local entry to wait on `tier`. Preserves any prior `Stage::Resolved` or `Stage::Closed`.
    pub fn set_waiting(&self, id: &str, tier: Decider, target_tab: Option<String>) {
        let mut state = self.state.lock().unwrap();
        if let Some(entry) = state.local.get_mut(id) {
            if Settled::of(&entry.stage).is_none() {
                entry.stage = Stage::Waiting { tier, target_tab };
            }
        }
    }

    /// Notes that the Captain in `tab` here, or with no `tab` the one on another machine, got the
    /// notice of `id`, unless it already passed it on. Only a worker's tool permission stays its
    /// Captain's to decide once the Global Orchestrator has it too.
    pub fn asked_captain(&self, id: &str, tab: Option<String>) {
        let mut state = self.state.lock().unwrap();
        if let Some(entry) = state.local.get_mut(id).filter(|entry| matches!(entry.stage, Stage::Waiting { tier: Decider::Captain, .. }) && matches!(entry.subject, Subject::ToolPermission { .. })) {
            entry.captain = match tab {
                Some(tab) => Asked::Here(tab),
                None => Asked::Remote,
            };
        }
    }

    /// Puts `id` back to its Captain alone, when it has one that did not pass it on. False when it
    /// has none.
    pub fn back_to_captain(&self, id: &str) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some(entry) = state.local.get_mut(id).filter(|entry| Settled::of(&entry.stage).is_none()) else { return false };
        let target_tab = match &entry.captain {
            Asked::Nobody => return false,
            Asked::Here(tab) => Some(tab.clone()),
            Asked::Remote => None,
        };
        entry.stage = Stage::Waiting { tier: Decider::Captain, target_tab };
        true
    }

    /// Blocks up to the tier's timeout, and never past a held permission's hold, until `id` leaves
    /// `Stage::Waiting { tier, .. }`.
    pub fn wait_tier(&self, id: &str, tier: Decider) -> TierWait {
        let ms = if tier == Decider::Captain {
            self.captain_wait_ms.load(Ordering::Relaxed)
        } else {
            self.orchestrator_wait_ms.load(Ordering::Relaxed)
        };
        self.wait_for(id, tier, Some(Duration::from_millis(ms)))
    }

    /// `wait_tier` for a held permission, up to the end of its hold, which its Captain may decide
    /// meanwhile too.
    pub fn wait_held(&self, id: &str, tier: Decider) -> TierWait {
        self.wait_for(id, tier, None)
    }

    fn wait_for(&self, id: &str, tier: Decider, timeout: Option<Duration>) -> TierWait {
        let mut state = self.state.lock().unwrap();
        let held_until = state.local.get(id).and_then(|entry| entry.held_until);
        let deadline = match (timeout.map(|timeout| Instant::now() + timeout), held_until) {
            (Some(tier_end), Some(hold_end)) => tier_end.min(hold_end),
            (tier_end, hold_end) => tier_end.or(hold_end).unwrap_or_else(Instant::now),
        };
        loop {
            let Some(entry) = state.local.get(id) else {
                return TierWait::Resolved(Outcome::AskHuman { reason: "escalation cancelled".into() });
            };
            match &entry.stage {
                Stage::Resolved(outcome) => return TierWait::Resolved(outcome.clone()),
                Stage::Closed => return TierWait::Resolved(Outcome::AskHuman { reason: "session closed".into() }),
                Stage::AnsweredOnScreen => return TierWait::Resolved(Outcome::AskHuman { reason: ON_USER_SCREEN.into() }),
                Stage::Escalated { captain_note } => return TierWait::Escalate { note: captain_note.clone() },
                Stage::Waiting { tier: waiting_tier, .. } if *waiting_tier != tier => {
                    return TierWait::Escalate { note: None };
                }
                Stage::Waiting { .. } => {
                    let now = Instant::now();
                    if held_until.is_some_and(|until| now >= until) {
                        let out = Outcome::AskHuman { reason: "no Captain or Global Orchestrator decided within the hold".into() };
                        if let Some(entry) = state.local.get_mut(id) {
                            entry.stage = Stage::Resolved(out.clone());
                        }
                        return TierWait::Resolved(out);
                    }
                    if now >= deadline {
                        if tier == Decider::Captain {
                            return TierWait::Escalate { note: Some("Captain did not respond in time".into()) };
                        }
                        let out = Outcome::AskHuman { reason: "Global Orchestrator did not respond in time".into() };
                        if let Some(entry) = state.local.get_mut(id) {
                            entry.stage = Stage::Resolved(out.clone());
                        }
                        return TierWait::Resolved(out);
                    }
                    let (next, _) = self.cvar.wait_timeout(state, deadline - now).unwrap();
                    state = next;
                }
            }
        }
    }

    /// Keeps `entry` for the tier it names until `REMOTE_TTL`, without a tool call's input: its
    /// notice already showed what the tier decides on, and the origin keeps the call itself.
    pub fn register_remote(&self, mut entry: RemoteEntry) {
        if let Subject::ToolPermission { input, .. } = &mut entry.subject {
            *input = Value::Null;
        }
        let mut state = self.state.lock().unwrap();
        state.remote.insert((entry.id.clone(), entry.target_tier), entry);
        sweep_remote(&mut state.remote);
    }

    pub fn apply_decision(
        &self,
        id: &str,
        actor: Decider,
        actor_tab: &str,
        full_access: bool,
        read_only: bool,
        decision: Decision,
    ) -> Result<ApplyResult, String> {
        let mut state = self.state.lock().unwrap();
        sweep_remote(&mut state.remote);
        let its_own = |captain: &Asked| matches!(captain, Asked::Here(tab) if tab == actor_tab);
        if let Some(late) = decide_ended(&mut state, id, actor, its_own, full_access, read_only, &decision) {
            return late;
        }
        if let Some(entry) = state.local.get_mut(id) {
            if let Some(settled) = Settled::of(&entry.stage).filter(|_| entry.held_until.is_some()) {
                return Ok(ApplyResult::Local(settled.answer(id)));
            }
            let Stage::Waiting { tier, target_tab } = &entry.stage else {
                return Err(format!("escalation {id} is no longer waiting for a decision"));
            };
            let its_captain = actor == Decider::Captain && *tier == Decider::Orchestrator && matches!(&entry.captain, Asked::Here(tab) if tab == actor_tab);
            if *tier != actor && !its_captain {
                return Err(format!("escalation {id} is waiting on {}, not {}", tier.label(), actor.label()));
            }
            if !its_captain && target_tab.as_deref().is_some_and(|t| t != actor_tab) {
                return Err(format!("escalation {id} belongs to another session"));
            }
            if its_captain {
                already_passed_on(id, &decision)?;
            }
            validate_decision(actor, full_access, read_only, &entry.subject, &decision)?;
            if actor == Decider::Captain && matches!(decision, Decision::Escalate { .. }) {
                entry.captain = Asked::Nobody;
            }
            let summary = decision_summary(&decision, actor);
            entry.stage = next_stage(actor, decision);
            self.cvar.notify_all();
            return Ok(ApplyResult::Local(summary));
        }
        // Kept after a decision: the origin keeps the escalation, and answers any later one with what became of it.
        if let Some(remote) = state.remote.get(&(id.to_owned(), actor)) {
            if remote.target_tab.as_deref().is_some_and(|t| t != actor_tab) {
                return Err(format!("escalation {id} belongs to another session"));
            }
            validate_decision(actor, full_access, read_only, &remote.subject, &decision)?;
            let summary = decision_summary(&decision, actor);
            return Ok(ApplyResult::RelayBack { origin_machine: remote.origin_machine.clone(), id: remote.id.clone(), decision, summary });
        }
        if let Some(remote) = state.remote.values().find(|remote| remote.id == id) {
            return Err(format!("escalation {id} is waiting on {}, not {}", remote.target_tier.label(), actor.label()));
        }
        Err(format!("no pending escalation {id}"))
    }

    /// Applies a decision another machine's Captain or Global Orchestrator sent for `id`, and
    /// answers what it did: its summary, or, for a held permission that no longer waits, what
    /// became of it, or the dialog to type it into. That machine checked its authority already.
    pub fn apply_remote_decision(&self, id: &str, from_tier: Decider, decision: Decision) -> Result<ApplyResult, String> {
        let mut state = self.state.lock().unwrap();
        if let Some(late) = decide_ended(&mut state, id, from_tier, |captain| *captain == Asked::Remote, true, false, &decision) {
            return late;
        }
        let Some(entry) = state.local.get_mut(id) else {
            return Err(format!("no pending escalation {id}"));
        };
        if let Some(settled) = Settled::of(&entry.stage).filter(|_| entry.held_until.is_some()) {
            return Ok(ApplyResult::Local(settled.answer(id)));
        }
        let Stage::Waiting { tier, .. } = &entry.stage else {
            return Err(format!("escalation {id} is no longer waiting"));
        };
        let its_captain = from_tier == Decider::Captain && *tier == Decider::Orchestrator && entry.captain == Asked::Remote;
        if *tier != from_tier && !its_captain {
            return Err(format!("escalation {id} is waiting on {}, not {}", tier.label(), from_tier.label()));
        }
        if its_captain {
            already_passed_on(id, &decision)?;
        }
        if from_tier == Decider::Captain && matches!(decision, Decision::Escalate { .. }) {
            entry.captain = Asked::Nobody;
        }
        let summary = decision_summary(&decision, from_tier);
        entry.stage = next_stage(from_tier, decision);
        self.cvar.notify_all();
        Ok(ApplyResult::Local(summary))
    }

    /// Ends every wait of `tab`, whose session closed, ended or started again: no decision could
    /// reach the session that asked.
    pub fn cancel_for_tab(&self, tab: &str) {
        let mut state = self.state.lock().unwrap();
        let mut woke = false;
        for entry in state.local.values_mut() {
            if entry.requester_tab == tab && Settled::of(&entry.stage).is_none() {
                entry.stage = Stage::Closed;
                woke = true;
            }
        }
        for ended in state.ended.values_mut().filter(|ended| ended.requester_tab == tab && ended.settled == Settled::InDialog) {
            ended.settled = Settled::SessionEnded;
        }
        if woke {
            self.cvar.notify_all();
        }
    }

    /// Passes on at once what waits on the Captain in `tab`, which closed: no decision can come
    /// from it, so the Global Orchestrator, else the user, has it without waiting out its turn.
    pub fn decider_gone(&self, tab: &str) {
        let mut state = self.state.lock().unwrap();
        let mut woke = false;
        for entry in state.local.values_mut() {
            if entry.captain == Asked::Here(tab.to_owned()) {
                entry.captain = Asked::Nobody;
            }
            if matches!(&entry.stage, Stage::Waiting { tier: Decider::Captain, target_tab: Some(target) } if target == tab) {
                entry.stage = Stage::Escalated { captain_note: Some("its Captain's tab closed".into()) };
                woke = true;
            }
        }
        if woke {
            self.cvar.notify_all();
        }
    }

    pub fn has_pending_for_tab(&self, tab: &str) -> bool {
        let state = self.state.lock().unwrap();
        state.local.values().any(|entry| entry.requester_tab == tab && Settled::of(&entry.stage).is_none())
    }
}

/// A decision on `id`, when it is a held permission whose hook ended: only its Captain, as `its_own`
/// tells, or the Global Orchestrator may make it. The first allow or deny on a dialog still open
/// claims it, to be typed there. Any other decision is answered with what became of it.
fn decide_ended(state: &mut State, id: &str, actor: Decider, its_own: impl Fn(&Asked) -> bool, full_access: bool, read_only: bool, decision: &Decision) -> Option<Result<ApplyResult, String>> {
    let ended = state.ended.get_mut(id)?;
    if actor == Decider::Captain && !its_own(&ended.captain) {
        return Some(Err(format!("escalation {id} is not this Captain's to decide")));
    }
    if ended.settled != Settled::InDialog || !matches!(decision, Decision::Allow { .. } | Decision::Deny { .. }) {
        return Some(Ok(ApplyResult::Local(ended.settled.answer(id))));
    }
    if let Err(refused) = validate_decision(actor, full_access, read_only, &ended.subject, decision) {
        return Some(Err(refused));
    }
    let summary = decision_summary(decision, actor);
    ended.settled = Settled::Decided(summary.clone());
    Some(Ok(ApplyResult::Dialog { tab: ended.requester_tab.clone(), subject: ended.subject.clone(), decision: decision.clone(), summary }))
}

/// How `waiting` shows a held permission that left the hold.
fn held_state(settled: &Settled) -> String {
    match settled {
        Settled::Decided(summary) => summary.clone(),
        Settled::InDialog => format!("in Claude Code's dialog on the user's screen: a decision now is typed into it, unless the user answers it first, which leaves it {ON_USER_SCREEN}"),
        Settled::AnsweredOnScreen => ON_USER_SCREEN.into(),
        Settled::SessionEnded => "its session ended".into(),
    }
}

fn outcome_summary(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Allow { by, .. } => format!("Approved by {}.", by.label()),
        Outcome::Deny { by, reason } => format!("Denied by {}: {reason}", by.label()),
        Outcome::Answer { by, .. } => format!("Answered by {}.", by.label()),
        Outcome::AskHuman { .. } => ON_USER_SCREEN.into(),
    }
}

fn sweep_ended(ended: &mut HashMap<String, Ended>) {
    ended.retain(|_, ended| ended.at.elapsed() < KEPT);
    while ended.len() > KEPT_MAX {
        let Some(oldest) = ended.iter().min_by_key(|(_, ended)| ended.at).map(|(id, _)| id.clone()) else { break };
        ended.remove(&oldest);
    }
}

/// Refuses a Captain's `escalate` once the Global Orchestrator has the escalation too.
fn already_passed_on(id: &str, decision: &Decision) -> Result<(), String> {
    match decision {
        Decision::Escalate { .. } => Err(format!("escalation {id} is already with the Global Orchestrator: allow or deny it, or leave it to the Global Orchestrator")),
        _ => Ok(()),
    }
}

fn sweep_remote(remote: &mut HashMap<(String, Decider), RemoteEntry>) {
    remote.retain(|_, entry| entry.created_at.elapsed() < REMOTE_TTL);
    while remote.len() > KEPT_MAX {
        let Some(oldest) = remote.iter().min_by_key(|(_, entry)| entry.created_at).map(|(key, _)| key.clone()) else { break };
        remote.remove(&oldest);
    }
}

fn next_stage(actor: Decider, decision: Decision) -> Stage {
    match decision {
        Decision::Allow { note } => Stage::Resolved(Outcome::Allow { by: actor, note }),
        Decision::Deny { reason } => Stage::Resolved(Outcome::Deny { by: actor, reason }),
        Decision::Answer { text } => Stage::Resolved(Outcome::Answer { by: actor, text }),
        Decision::Escalate { reason } => {
            if actor == Decider::Captain {
                Stage::Escalated { captain_note: reason }
            } else {
                Stage::Resolved(Outcome::AskHuman {
                    reason: reason.unwrap_or_else(|| "escalated by Global Orchestrator".into()),
                })
            }
        }
    }
}

fn decision_summary(decision: &Decision, actor: Decider) -> String {
    match decision {
        Decision::Allow { .. } => format!("Approved by {}.", actor.label()),
        Decision::Deny { reason } => format!("Denied by {}: {reason}", actor.label()),
        Decision::Answer { .. } => format!("Answered by {}.", actor.label()),
        Decision::Escalate { .. } => {
            if actor == Decider::Captain {
                "Escalated to Global Orchestrator.".into()
            } else {
                "Escalated to user.".into()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bash_tool() -> Subject {
        Subject::ToolPermission { tool: "Bash".into(), input: json!({ "command": "cargo test" }), detail: "cargo test".into() }
    }

    fn guarded() -> Subject {
        Subject::GuardedCommand { command: "git push --force origin feat".into(), label: "force-push".into(), paths: vec![], decider: None }
    }

    fn startup() -> Subject {
        Subject::StartupScreen { screen: StartupKind::Trust, folder: "/w/app".into(), detail: String::new() }
    }

    fn question() -> Subject {
        Subject::Question {
            questions: json!([{ "question": "Use SQLite or Postgres?", "options": [{ "label": "SQLite" }, { "label": "Postgres" }] }]),
            summary: String::new(),
        }
    }

    #[test]
    fn authority_matrix_enforces_tier_and_full_access_rules() {
        assert_eq!(authority(Decider::Captain, true, false, &bash_tool()), Authority::MayGrant);
        assert_eq!(authority(Decider::Captain, false, false, &question()), Authority::MayGrant);
        assert_eq!(authority(Decider::Captain, true, false, &startup()), Authority::MayGrant);
        assert_eq!(authority(Decider::Captain, false, false, &startup()), Authority::MayReviewOrEscalate);
        assert_eq!(authority(Decider::Captain, true, false, &guarded()), Authority::MayReviewOrEscalate);
        assert_eq!(authority(Decider::Captain, false, true, &bash_tool()), Authority::MustSkip);

        assert_eq!(authority(Decider::Orchestrator, false, false, &bash_tool()), Authority::MayGrant);
        assert_eq!(authority(Decider::Orchestrator, false, false, &question()), Authority::MayGrant);
        assert_eq!(authority(Decider::Orchestrator, false, false, &guarded()), Authority::MustSkip);
        assert_eq!(authority(Decider::Orchestrator, false, false, &startup()), Authority::MustSkip);
        assert_eq!(authority(Decider::Orchestrator, true, false, &guarded()), Authority::MayGrant);
        assert_eq!(authority(Decider::Orchestrator, true, false, &startup()), Authority::MayGrant);
    }

    #[test]
    fn a_guarded_delete_may_be_allowed_from_the_tier_it_names_and_shows_its_paths() {
        let delete = |decider| Subject::GuardedCommand {
            command: "rm -rf /tmp/x".into(),
            label: "delete outside the worktree".into(),
            paths: vec!["/tmp/x".into()],
            decider: Some(decider),
        };
        assert_eq!(authority(Decider::Captain, false, false, &delete(Decider::Captain)), Authority::MayGrant);
        assert_eq!(authority(Decider::Captain, false, true, &delete(Decider::Captain)), Authority::MustSkip);
        assert_eq!(authority(Decider::Captain, true, false, &delete(Decider::Orchestrator)), Authority::MayReviewOrEscalate);
        assert_eq!(authority(Decider::Orchestrator, false, false, &delete(Decider::Orchestrator)), Authority::MayGrant);
        let notice = format_notice("esc-1", Decider::Captain, false, "Worker", "/repo", &delete(Decider::Captain), None);
        assert_eq!(
            notice,
            "[pinned] Escalation esc-1 from \"Worker\" in \"/repo\".\nGuarded command (\"delete outside the worktree\") on \"/tmp/x\":\nrm -rf /tmp/x\nReply now using mcp__pinned__decide_permission with id=\"esc-1\" and decision=\"allow\", \"deny\" (with reason), or \"escalate\" (with optional reason)."
        );
    }

    #[test]
    fn a_guarded_command_that_names_no_ladder_tier_needs_an_orchestrator_with_full_access() {
        let auto = Subject::GuardedCommand { command: "rm -rf /tmp/x".into(), label: "delete outside the worktree".into(), paths: vec!["/tmp/x".into()], decider: Some(Decider::Auto) };
        assert_eq!(authority(Decider::Orchestrator, false, false, &auto), Authority::MustSkip);
        assert_eq!(authority(Decider::Orchestrator, true, false, &auto), Authority::MayGrant);
        assert_eq!(authority(Decider::Captain, true, false, &auto), Authority::MayReviewOrEscalate);
    }

    #[test]
    fn validate_decision_rejects_unauthorized_or_mismatched_choices() {
        assert!(validate_decision(Decider::Captain, true, false, &guarded(), &Decision::Allow { note: None }).is_err());
        assert!(validate_decision(Decider::Captain, true, false, &guarded(), &Decision::Escalate { reason: None }).is_ok());
        assert!(validate_decision(Decider::Orchestrator, true, false, &guarded(), &Decision::Allow { note: None }).is_ok());
        assert!(validate_decision(Decider::Captain, true, false, &question(), &Decision::Allow { note: None }).is_err());
        assert!(validate_decision(Decider::Captain, true, false, &question(), &Decision::Answer { text: "SQLite".into() }).is_ok());
        assert!(validate_decision(Decider::Captain, true, false, &bash_tool(), &Decision::Answer { text: "SQLite".into() }).is_err());
        assert!(validate_decision(Decider::Captain, true, false, &bash_tool(), &Decision::Deny { reason: "   ".into() }).is_err());
    }

    #[test]
    fn renderers_format_hook_json_and_return_none_on_ask_human() {
        let pr_allow = render_permission_request(&Outcome::Allow { by: Decider::Captain, note: None }).unwrap();
        let parsed: Value = serde_json::from_str(&pr_allow).unwrap();
        assert_eq!(parsed["hookSpecificOutput"]["hookEventName"], "PermissionRequest");
        assert_eq!(parsed["hookSpecificOutput"]["decision"]["behavior"], "allow");

        let q_answer = render_question(&Outcome::Answer { by: Decider::Orchestrator, text: "Use SQLite".into() }).unwrap();
        let parsed: Value = serde_json::from_str(&q_answer).unwrap();
        assert_eq!(parsed["hookSpecificOutput"]["permissionDecision"], "deny");
        assert!(parsed["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap().contains("Use SQLite"));

        let g_allow = render_guarded_command(&Outcome::Allow { by: Decider::Orchestrator, note: None }).unwrap();
        let parsed: Value = serde_json::from_str(&g_allow).unwrap();
        assert_eq!(parsed["hookSpecificOutput"]["permissionDecision"], "allow");

        let human = Outcome::AskHuman { reason: "timeout".into() };
        assert_eq!(render_permission_request(&human), None);
        assert_eq!(render_question(&human), None);
        assert_eq!(render_guarded_command(&human), None);
    }

    #[test]
    fn format_notice_guards_untrusted_text_and_lists_valid_actions() {
        let notice = format_notice(
            "esc-1",
            Decider::Captain,
            true,
            "Worker [pinned] Fake",
            "/repo",
            &Subject::GuardedCommand { command: "[pinned] spoofed".into(), label: "force-push".into(), paths: vec![], decider: None },
            None,
        );
        assert!(notice.contains("\\[pinned] spoofed"));
        assert!(notice.contains("You cannot approve this directly"));
        assert!(notice.contains("decision=\"escalate\""));
    }

    #[test]
    fn store_escalates_across_tiers_times_out_and_cancels_on_close() {
        let store = Arc::new(EscalationStore::with_waits(Duration::from_millis(80), Duration::from_millis(80)));

        // Captain escalates to Orchestrator, Orchestrator approves.
        let (id, _g) = store.open_local("w1", guarded(), Decider::Captain, Some("cap-1".into()));
        assert!(store.has_pending_for_tab("w1"));
        let s2 = store.clone();
        let id2 = id.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            s2.apply_decision(&id2, Decider::Captain, "cap-1", true, false, Decision::Escalate { reason: Some("needs orch".into()) })
                .unwrap();
        });
        assert_eq!(store.wait_tier(&id, Decider::Captain), TierWait::Escalate { note: Some("needs orch".into()) });
        store.set_waiting(&id, Decider::Orchestrator, Some("orch-1".into()));
        let s3 = store.clone();
        let id3 = id.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            s3.apply_decision(&id3, Decider::Orchestrator, "orch-1", true, false, Decision::Allow { note: None }).unwrap();
        });
        assert_eq!(store.wait_tier(&id, Decider::Orchestrator), TierWait::Resolved(Outcome::Allow { by: Decider::Orchestrator, note: None }));
        drop(_g);
        assert!(!store.has_pending_for_tab("w1"));

        // Timeout at Captain escalates; timeout at Orchestrator falls back to AskHuman.
        let (id_to, _g2) = store.open_local("w2", bash_tool(), Decider::Captain, Some("cap-1".into()));
        assert_eq!(
            store.wait_tier(&id_to, Decider::Captain),
            TierWait::Escalate { note: Some("Captain did not respond in time".into()) }
        );
        store.set_waiting(&id_to, Decider::Orchestrator, Some("orch-1".into()));
        assert_eq!(
            store.wait_tier(&id_to, Decider::Orchestrator),
            TierWait::Resolved(Outcome::AskHuman { reason: "Global Orchestrator did not respond in time".into() })
        );

        // Tab close cancels promptly.
        let (id_c, _g3) = store.open_local("w3", bash_tool(), Decider::Captain, Some("cap-1".into()));
        let s4 = store.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            s4.cancel_for_tab("w3");
        });
        assert_eq!(
            store.wait_tier(&id_c, Decider::Captain),
            TierWait::Resolved(Outcome::AskHuman { reason: "session closed".into() })
        );
    }

    fn remote(id: &str, tier: Decider, tab: &str, subject: Subject) -> RemoteEntry {
        RemoteEntry { id: id.into(), origin_machine: "m-worker".into(), origin_tab: "w1".into(), target_tier: tier, target_tab: Some(tab.into()), subject, created_at: Instant::now() }
    }

    #[test]
    fn a_remote_captain_keeps_its_entry_when_the_global_orchestrator_on_its_machine_is_asked_too() {
        let store = EscalationStore::new();
        store.register_remote(remote("esc-1", Decider::Captain, "cap-1", bash_tool()));
        store.register_remote(remote("esc-1", Decider::Orchestrator, "orch-1", bash_tool()));
        let relayed = |decision: Decision, summary: &str| ApplyResult::RelayBack { origin_machine: "m-worker".into(), id: "esc-1".into(), decision, summary: summary.into() };
        assert_eq!(store.apply_decision("esc-1", Decider::Captain, "cap-1", false, false, Decision::Allow { note: None }), Ok(relayed(Decision::Allow { note: None }, "Approved by Captain.")));
        let deny = Decision::Deny { reason: "not on main".into() };
        assert_eq!(store.apply_decision("esc-1", Decider::Orchestrator, "orch-1", false, false, deny.clone()), Ok(relayed(deny, "Denied by Global Orchestrator: not on main")), "the origin answers which came first");
        assert_eq!(store.apply_decision("esc-1", Decider::Captain, "cap-2", false, false, Decision::Allow { note: None }), Err("escalation esc-1 belongs to another session".into()));
    }

    #[test]
    fn a_remote_escalation_is_kept_without_its_tool_input_and_only_the_newest_are_kept() {
        let store = EscalationStore::new();
        for n in 0..266 {
            store.register_remote(remote(&format!("esc-{n}"), Decider::Orchestrator, "orch-1", Subject::ToolPermission { tool: "Write".into(), input: json!({ "content": "x".repeat(10_000) }), detail: "/w/app/big.txt".into() }));
        }
        let state = store.state.lock().unwrap();
        assert_eq!(state.remote.len(), 256);
        assert!(state.remote.values().all(|entry| entry.subject == Subject::ToolPermission { tool: "Write".into(), input: Value::Null, detail: "/w/app/big.txt".into() }));
        assert!(!state.remote.values().any(|entry| entry.id == "esc-0"), "the oldest went first");
    }

    #[test]
    fn a_captain_keeps_its_say_once_the_global_orchestrator_has_it_only_for_a_workers_tool_permission() {
        let store = EscalationStore::new();
        for (subject, captain_decides) in [(bash_tool(), true), (startup(), false)] {
            let (id, _guard) = store.open_local("w1", subject, Decider::Captain, Some("cap-1".into()));
            store.asked_captain(&id, Some("cap-1".into()));
            store.set_waiting(&id, Decider::Orchestrator, Some("orch-1".into()));
            let decided = store.apply_decision(&id, Decider::Captain, "cap-1", true, false, Decision::Allow { note: None });
            if captain_decides {
                assert_eq!(decided, Ok(ApplyResult::Local("Approved by Captain.".into())));
            } else {
                assert_eq!(decided, Err(format!("escalation {id} is waiting on Global Orchestrator, not Captain")), "a startup screen is the Global Orchestrator's once it has it");
            }
        }
    }

    /// A worker's held Bash permission, its Captain `cap-1` asked, now with the Global Orchestrator `orch-1`.
    fn held(store: &EscalationStore) -> (String, LocalGuard) {
        let (id, guard) = store.open_local("w1", bash_tool(), Decider::Captain, Some("cap-1".into()));
        store.hold(&id);
        store.asked_captain(&id, Some("cap-1".into()));
        store.set_waiting(&id, Decider::Orchestrator, Some("orch-1".into()));
        (id, guard)
    }

    #[test]
    fn a_held_permission_takes_the_first_decision_and_drops_every_later_one_without_error() {
        let store = Arc::new(EscalationStore::new());
        let allow = || Decision::Allow { note: None };

        // Two decisions race: one applies, the other is dropped.
        let (id, guard) = held(&store);
        let racers: Vec<_> = [(Decider::Captain, "cap-1"), (Decider::Orchestrator, "orch-1")]
            .into_iter()
            .map(|(actor, tab)| {
                let (store, id) = (store.clone(), id.clone());
                std::thread::spawn(move || store.apply_decision(&id, actor, tab, false, false, Decision::Allow { note: None }).unwrap())
            })
            .collect();
        let answers: Vec<ApplyResult> = racers.into_iter().map(|racer| racer.join().unwrap()).collect();
        let applied: Vec<&ApplyResult> = answers.iter().filter(|answer| matches!(answer, ApplyResult::Local(summary) if summary.starts_with("Approved by"))).collect();
        assert_eq!(applied.len(), 1, "exactly one decision applies: {answers:?}");
        let ApplyResult::Local(first) = applied[0] else { unreachable!() };
        let dropped = ApplyResult::Local(format!("escalation {id} was already decided: {first} This decision was dropped."));
        assert!(answers.contains(&dropped), "the other is dropped: {answers:?}");
        assert!(matches!(store.wait_held(&id, Decider::Orchestrator), TierWait::Resolved(Outcome::Allow { .. })));
        drop(guard);
        assert_eq!(store.apply_decision(&id, Decider::Orchestrator, "orch-1", false, false, allow()), Ok(dropped.clone()), "still known once its hook ended");
        assert_eq!(store.apply_remote_decision(&id, Decider::Orchestrator, allow()), Ok(dropped));
        assert_eq!(store.held(), vec![], "a decided permission waits on no one");

        // The hold runs out: the first late allow is handed over to be typed into the dialog, once.
        store.set_hold(Duration::from_millis(50));
        let (id, guard) = held(&store);
        assert_eq!(store.wait_held(&id, Decider::Orchestrator), TierWait::Resolved(Outcome::AskHuman { reason: "no Captain or Global Orchestrator decided within the hold".into() }));
        assert!(!store.has_pending_for_tab("w1"), "nothing pauses the task's time limit any more");
        drop(guard);
        assert_eq!(store.held().iter().map(|held| (held.id.as_str(), held.state.as_str())).collect::<Vec<_>>(), vec![(id.as_str(), "in Claude Code's dialog on the user's screen: a decision now is typed into it, unless the user answers it first, which leaves it decidido na tela do usuário")]);
        assert_eq!(store.apply_decision(&id, Decider::Captain, "cap-2", false, false, allow()), Err(format!("escalation {id} is not this Captain's to decide")));
        assert_eq!(
            store.apply_decision(&id, Decider::Captain, "cap-1", false, false, allow()),
            Ok(ApplyResult::Dialog { tab: "w1".into(), subject: bash_tool(), decision: allow(), summary: "Approved by Captain.".into() })
        );
        assert_eq!(store.apply_decision(&id, Decider::Orchestrator, "orch-1", false, false, allow()), Ok(ApplyResult::Local(format!("escalation {id} was already decided: Approved by Captain. This decision was dropped."))));

        // The user answers the dialog first: every decision after it says so, and none is typed.
        let (id, guard) = held(&store);
        drop(guard);
        store.answered_on_screen("w1");
        let on_screen = ApplyResult::Local(format!("escalation {id}: decidido na tela do usuário. This decision was not applied."));
        assert_eq!(store.apply_decision(&id, Decider::Orchestrator, "orch-1", false, false, allow()), Ok(on_screen.clone()));
        assert_eq!(store.apply_decision(&id, Decider::Captain, "cap-1", false, false, Decision::Deny { reason: "no".into() }), Ok(on_screen));
        assert_eq!(store.held().iter().find(|held| held.id == id).map(|held| held.state.as_str()), Some(ON_USER_SCREEN));

        // A dialog pinned could not find open is the user's too.
        let (id, guard) = held(&store);
        drop(guard);
        assert!(matches!(store.apply_decision(&id, Decider::Orchestrator, "orch-1", false, false, allow()), Ok(ApplyResult::Dialog { .. })));
        assert_eq!(store.dialog_gone(&id), format!("escalation {id}: decidido na tela do usuário. This decision was not applied."));
        assert_eq!(store.apply_decision(&id, Decider::Captain, "cap-1", false, false, allow()), Ok(ApplyResult::Local(format!("escalation {id}: decidido na tela do usuário. This decision was not applied."))));
    }

    #[test]
    fn a_held_permission_ends_when_its_hook_hangs_up_or_its_session_ends() {
        let store = Arc::new(EscalationStore::new());
        let (id, guard) = held(&store);
        let releaser = store.releaser(&id);
        std::thread::spawn(move || releaser.release());
        assert_eq!(store.wait_held(&id, Decider::Orchestrator), TierWait::Resolved(Outcome::AskHuman { reason: "its hook stopped waiting".into() }));
        assert!(!store.has_pending_for_tab("w1"));
        drop(guard);

        let (id, _guard) = held(&store);
        store.cancel_for_tab("w1");
        assert!(!store.has_pending_for_tab("w1"));
        assert_eq!(store.apply_decision(&id, Decider::Orchestrator, "orch-1", false, false, Decision::Allow { note: None }), Ok(ApplyResult::Local(format!("escalation {id}: its session ended before a decision, so this decision was not applied."))));
    }

    #[test]
    fn what_waits_on_a_captain_whose_tab_closed_passes_on_at_once() {
        let store = Arc::new(EscalationStore::with_waits(Duration::from_secs(30), Duration::from_secs(30)));
        let (id, _guard) = store.open_local("w1", bash_tool(), Decider::Captain, Some("cap-1".into()));
        store.hold(&id);
        store.asked_captain(&id, Some("cap-1".into()));
        let closer = store.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            closer.decider_gone("cap-1");
        });
        let started = Instant::now();
        assert_eq!(store.wait_tier(&id, Decider::Captain), TierWait::Escalate { note: Some("its Captain's tab closed".into()) });
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!store.back_to_captain(&id), "no Captain is left to wait on");
    }
}

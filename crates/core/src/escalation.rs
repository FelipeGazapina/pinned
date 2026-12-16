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
const REMOTE_TTL: Duration = Duration::from_secs(10 * 60);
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
        /// The lowest tier that may allow it. `Owner`: no tier may, the Captain and a Global
        /// Orchestrator with Full access may deny it or pass it on to the owner. `None`, as from an
        /// app before this field: the Captain passes it on, and only a Global Orchestrator with
        /// Full access may allow it.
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

/// Which tier owns or decided an escalation. `Owner` is the user, whom only the end of the ladder
/// reaches: never a tier that decides.
// A doc comment on a variant turns the schema into a `oneOf`, which `wire-contract` reads as
// dropping the other variants.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Decider {
    Auto,
    Captain,
    Orchestrator,
    Owner,
}

impl Decider {
    pub fn label(self) -> &'static str {
        match self {
            Decider::Auto => "auto",
            Decider::Captain => "Captain",
            Decider::Orchestrator => "Global Orchestrator",
            Decider::Owner => "owner",
        }
    }

    /// Who an `escalate` from this tier passes the request to.
    fn next_label(self) -> &'static str {
        match self {
            Decider::Captain => "the Global Orchestrator",
            _ => "the owner",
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
        Decider::Auto | Decider::Owner => Authority::MustSkip,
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
            Subject::GuardedCommand { decider: Some(Decider::Owner), .. } => {
                if full_access { Authority::MayReviewOrEscalate } else { Authority::MustSkip }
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
                    "{} cannot approve this request; call decide_permission with decision=\"escalate\" to pass it to {}, or decision=\"deny\" with a reason",
                    actor.label(),
                    actor.next_label()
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
            "You cannot approve this directly{}. Call mcp__pinned__decide_permission with id={id:?} and either decision=\"escalate\" (optional reason) to pass it to {}, or decision=\"deny\" (with reason).",
            if matches!(subject, Subject::GuardedCommand { decider: Some(Decider::Owner), .. }) { ": only the owner may allow it" } else { "" },
            tier.next_label()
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

/// An escalation that waits on a decision.
#[derive(Clone, Debug, PartialEq)]
pub struct Pending {
    pub id: String,
    /// The session that asks: a tab of this machine, or of `machine` when it came through the hub.
    pub tab: String,
    pub machine: Option<String>,
    /// The tier whose `decide_permission` it waits on.
    pub tier: Decider,
    pub subject: Subject,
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
}

#[derive(Clone, Debug)]
enum Stage {
    Waiting { tier: Decider, target_tab: Option<String> },
    Escalated { captain_note: Option<String> },
    Resolved(Outcome),
}

struct LocalEntry {
    requester_tab: String,
    subject: Subject,
    stage: Stage,
}

struct State {
    local: HashMap<String, LocalEntry>,
    remote: HashMap<String, RemoteEntry>,
}

/// Thread-safe store coordinating synchronous blocking hooks with async agent MCP decisions.
pub struct EscalationStore {
    captain_wait_ms: AtomicU64,
    orchestrator_wait_ms: AtomicU64,
    state: Arc<Mutex<State>>,
    cvar: Arc<Condvar>,
}

/// RAII cleanup that drops a finished or unwound `LocalEntry` from `EscalationStore`.
pub struct LocalGuard {
    id: String,
    state: Arc<Mutex<State>>,
}

impl Drop for LocalGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.local.remove(&self.id);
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
            state: Arc::new(Mutex::new(State { local: HashMap::new(), remote: HashMap::new() })),
            cvar: Arc::new(Condvar::new()),
        }
    }

    pub fn set_waits(&self, captain_wait: Duration, orchestrator_wait: Duration) {
        self.captain_wait_ms.store(captain_wait.as_millis() as u64, Ordering::Relaxed);
        self.orchestrator_wait_ms.store(orchestrator_wait.as_millis() as u64, Ordering::Relaxed);
    }

    pub fn open_local(&self, requester_tab: &str, subject: Subject, tier: Decider, target_tab: Option<String>) -> (String, LocalGuard) {
        let short = &uuid::Uuid::new_v4().simple().to_string()[..12];
        let id = format!("esc-{short}");
        let mut state = self.state.lock().unwrap();
        state.local.insert(
            id.clone(),
            LocalEntry { requester_tab: requester_tab.to_owned(), subject, stage: Stage::Waiting { tier, target_tab } },
        );
        (id.clone(), LocalGuard { id, state: self.state.clone() })
    }

    /// Moves an unresolved local entry to wait on `tier`. Preserves any prior `Stage::Resolved` (e.g. tab closed).
    pub fn set_waiting(&self, id: &str, tier: Decider, target_tab: Option<String>) {
        let mut state = self.state.lock().unwrap();
        if let Some(entry) = state.local.get_mut(id) {
            if !matches!(entry.stage, Stage::Resolved(_)) {
                entry.stage = Stage::Waiting { tier, target_tab };
            }
        }
    }

    /// Blocks up to the tier's timeout until `id` leaves `Stage::Waiting { tier, .. }`.
    pub fn wait_tier(&self, id: &str, tier: Decider) -> TierWait {
        let ms = if tier == Decider::Captain {
            self.captain_wait_ms.load(Ordering::Relaxed)
        } else {
            self.orchestrator_wait_ms.load(Ordering::Relaxed)
        };
        let timeout = Duration::from_millis(ms);
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock().unwrap();
        loop {
            let Some(entry) = state.local.get(id) else {
                return TierWait::Resolved(Outcome::AskHuman { reason: "escalation cancelled".into() });
            };
            match &entry.stage {
                Stage::Resolved(outcome) => return TierWait::Resolved(outcome.clone()),
                Stage::Escalated { captain_note } => return TierWait::Escalate { note: captain_note.clone() },
                Stage::Waiting { tier: waiting_tier, .. } if *waiting_tier != tier => {
                    return TierWait::Escalate { note: None };
                }
                Stage::Waiting { .. } => {
                    let now = Instant::now();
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

    pub fn register_remote(&self, entry: RemoteEntry) {
        let mut state = self.state.lock().unwrap();
        sweep_remote(&mut state.remote);
        state.remote.insert(entry.id.clone(), entry);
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
        if let Some(entry) = state.local.get_mut(id) {
            let Stage::Waiting { tier, target_tab } = &entry.stage else {
                return Err(format!("escalation {id} is no longer waiting for a decision"));
            };
            if *tier != actor {
                return Err(format!("escalation {id} is waiting on {}, not {}", tier.label(), actor.label()));
            }
            if target_tab.as_deref().is_some_and(|t| t != actor_tab) {
                return Err(format!("escalation {id} belongs to another session"));
            }
            validate_decision(actor, full_access, read_only, &entry.subject, &decision)?;
            let summary = decision_summary(&decision, actor);
            entry.stage = next_stage(actor, decision);
            self.cvar.notify_all();
            return Ok(ApplyResult::Local(summary));
        }
        if let Some(remote) = state.remote.get(id) {
            if remote.target_tier != actor {
                return Err(format!("escalation {id} is waiting on {}, not {}", remote.target_tier.label(), actor.label()));
            }
            if remote.target_tab.as_deref().is_some_and(|t| t != actor_tab) {
                return Err(format!("escalation {id} belongs to another session"));
            }
            validate_decision(actor, full_access, read_only, &remote.subject, &decision)?;
            let remote = state.remote.remove(id).unwrap();
            let summary = decision_summary(&decision, actor);
            return Ok(ApplyResult::RelayBack {
                origin_machine: remote.origin_machine,
                id: remote.id,
                decision,
                summary,
            });
        }
        Err(format!("no pending escalation {id}"))
    }

    pub fn apply_remote_decision(&self, id: &str, from_tier: Decider, decision: Decision) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        let Some(entry) = state.local.get_mut(id) else {
            return Err(format!("no pending escalation {id}"));
        };
        let Stage::Waiting { tier, .. } = &entry.stage else {
            return Err(format!("escalation {id} is no longer waiting"));
        };
        if *tier != from_tier {
            return Err(format!("escalation {id} is waiting on {}, not {}", tier.label(), from_tier.label()));
        }
        entry.stage = next_stage(from_tier, decision);
        self.cvar.notify_all();
        Ok(())
    }

    pub fn cancel_for_tab(&self, tab: &str) {
        let mut state = self.state.lock().unwrap();
        let mut woke = false;
        for entry in state.local.values_mut() {
            if entry.requester_tab == tab && !matches!(entry.stage, Stage::Resolved(_)) {
                entry.stage = Stage::Resolved(Outcome::AskHuman { reason: "session closed".into() });
                woke = true;
            }
        }
        if woke {
            self.cvar.notify_all();
        }
    }

    pub fn has_pending_for_tab(&self, tab: &str) -> bool {
        let state = self.state.lock().unwrap();
        state.local.values().any(|entry| entry.requester_tab == tab && !matches!(entry.stage, Stage::Resolved(_)))
    }

    /// Every escalation here that no tier has decided yet. One the Captain passed on waits on the
    /// Global Orchestrator.
    pub fn pending(&self) -> Vec<Pending> {
        let mut state = self.state.lock().unwrap();
        sweep_remote(&mut state.remote);
        let local = state.local.iter().filter_map(|(id, entry)| {
            let tier = match &entry.stage {
                Stage::Waiting { tier, .. } => *tier,
                Stage::Escalated { .. } => Decider::Orchestrator,
                Stage::Resolved(_) => return None,
            };
            Some(Pending { id: id.clone(), tab: entry.requester_tab.clone(), machine: None, tier, subject: entry.subject.clone() })
        });
        let remote = state.remote.values().map(|entry| Pending {
            id: entry.id.clone(),
            tab: entry.origin_tab.clone(),
            machine: Some(entry.origin_machine.clone()),
            tier: entry.target_tier,
            subject: entry.subject.clone(),
        });
        let mut pending: Vec<Pending> = local.chain(remote).collect();
        pending.sort_by(|a, b| a.id.cmp(&b.id));
        pending
    }
}

fn sweep_remote(remote: &mut HashMap<String, RemoteEntry>) {
    remote.retain(|_, entry| entry.created_at.elapsed() < REMOTE_TTL);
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
    fn a_guarded_command_only_the_owner_may_allow_is_denied_or_passed_on_by_every_tier() {
        let owner = Subject::GuardedCommand { command: "git push --force origin feat".into(), label: "force-push".into(), paths: vec![], decider: Some(Decider::Owner) };
        assert_eq!(authority(Decider::Captain, true, false, &owner), Authority::MayReviewOrEscalate);
        assert_eq!(authority(Decider::Orchestrator, true, false, &owner), Authority::MayReviewOrEscalate);
        assert_eq!(authority(Decider::Orchestrator, false, false, &owner), Authority::MustSkip);
        assert_eq!(
            validate_decision(Decider::Orchestrator, true, false, &owner, &Decision::Allow { note: None }),
            Err("Global Orchestrator cannot approve this request; call decide_permission with decision=\"escalate\" to pass it to the owner, or decision=\"deny\" with a reason".into())
        );
        let notice = format_notice("esc-1", Decider::Orchestrator, true, "Worker", "/repo", &owner, None);
        assert!(notice.ends_with("You cannot approve this directly: only the owner may allow it. Call mcp__pinned__decide_permission with id=\"esc-1\" and either decision=\"escalate\" (optional reason) to pass it to the owner, or decision=\"deny\" (with reason)."), "{notice}");

        let store = EscalationStore::with_waits(Duration::from_millis(80), Duration::from_millis(80));
        for (actor, tab) in [(Decider::Captain, "cap-1"), (Decider::Orchestrator, "orch-1")] {
            let (id, _g) = store.open_local("w1", owner.clone(), actor, Some(tab.into()));
            assert!(store.apply_decision(&id, actor, tab, true, false, Decision::Allow { note: None }).is_err(), "{actor:?}");
            store.apply_decision(&id, actor, tab, true, false, Decision::Deny { reason: "no".into() }).unwrap();
            assert_eq!(store.wait_tier(&id, actor), TierWait::Resolved(Outcome::Deny { by: actor, reason: "no".into() }));
        }
        let (id, _g) = store.open_local("w1", owner, Decider::Captain, Some("cap-1".into()));
        store.apply_decision(&id, Decider::Captain, "cap-1", true, false, Decision::Escalate { reason: None }).unwrap();
        assert_eq!(store.wait_tier(&id, Decider::Captain), TierWait::Escalate { note: None });
        store.set_waiting(&id, Decider::Orchestrator, Some("orch-1".into()));
        store.apply_decision(&id, Decider::Orchestrator, "orch-1", true, false, Decision::Escalate { reason: None }).unwrap();
        assert_eq!(store.wait_tier(&id, Decider::Orchestrator), TierWait::Resolved(Outcome::AskHuman { reason: "escalated by Global Orchestrator".into() }));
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

    #[test]
    fn pending_lists_each_undecided_escalation_with_the_tier_it_waits_on() {
        let store = EscalationStore::new();
        let (local, _g) = store.open_local("w1", guarded(), Decider::Captain, Some("cap-1".into()));
        let remote = RemoteEntry { id: "esc-remote".into(), origin_machine: "mac-2".into(), origin_tab: "w9".into(), target_tier: Decider::Orchestrator, target_tab: Some("orch-1".into()), subject: bash_tool(), created_at: Instant::now() };
        store.register_remote(remote);
        let pending = |store: &EscalationStore| store.pending().into_iter().map(|p| (p.id, p.tab, p.machine, p.tier)).collect::<Vec<_>>();
        let local_on = |tier| (local.clone(), "w1".to_owned(), None, tier);
        let remote_on = ("esc-remote".to_owned(), "w9".to_owned(), Some("mac-2".to_owned()), Decider::Orchestrator);
        assert_eq!(pending(&store), [local_on(Decider::Captain), remote_on.clone()]);

        store.apply_decision(&local, Decider::Captain, "cap-1", false, false, Decision::Escalate { reason: None }).unwrap();
        assert_eq!(pending(&store), [local_on(Decider::Orchestrator), remote_on.clone()], "the Captain passed it on");
        store.set_waiting(&local, Decider::Orchestrator, Some("orch-1".into()));
        store.apply_decision(&local, Decider::Orchestrator, "orch-1", false, false, Decision::Deny { reason: "no".into() }).unwrap();
        store.apply_decision("esc-remote", Decider::Orchestrator, "orch-1", false, false, Decision::Allow { note: None }).unwrap();
        assert_eq!(pending(&store), []);
    }
}

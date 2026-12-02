//! Automatic performance observability triage: the wire types an app sends when it detects a
//! responsiveness problem, the scrubbed JEV decision input, and the GitHub issue renderer (tagged
//! `observability`) when JEV classifies the incident as a bug. Pure logic, no IO.

use crate::classify::Confidence;
use crate::connectors::{MIN_CONFIDENCE_TO_PAGE, UNSURE_BELOW};
use crate::reports::{self, Context};
use crate::vercel::Chosen;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// Minimum probability for JEV's `"bug"` choice to open a GitHub issue.
pub const MIN_BUG_CONFIDENCE: f64 = UNSURE_BELOW;

/// Labels applied to every bug filed from automatic observability triage.
pub const ISSUE_LABELS: &[&str] = &["bug", "observability", "from-app"];

/// Categories JEV evaluates for a performance incident.
pub const CHOICES: [(&str, &str); 3] = [
    (
        "bug",
        "A real application performance bug, UI freeze, sluggish workspace switch, render storm, main-thread blocking IPC, or repeated slow/duplicate RPC in pinned that engineers should investigate and fix.",
    ),
    (
        "transient",
        "An isolated one-off network spike, temporary external slowdown, or non-recurring blip with normal surrounding KPIs.",
    ),
    (
        "expected",
        "Benign or expected latency during normal heavy activity, or insufficient evidence of a user-facing performance defect.",
    ),
];

/// Instructions passed to JEV (`typesafe-ai/jev`) alongside the scrubbed incident state.
pub const INSTRUCTIONS: &str = "Classify this scrubbed performance observability incident captured automatically from the pinned app. Pick 'bug' when the metrics and activity trail show an actionable UI freeze, slow interaction, sluggish Teams/workspace switch, render storm, main-thread sync IPC block, or duplicate/slow RPC pattern. Pick 'transient' for an isolated external blip, and 'expected' when there is no real defect.";

const TITLE_CHARS: usize = 120;
const MAX_TRAIL: usize = 10;
const MAX_IN_FLIGHT: usize = 12;

/// One recent activity breadcrumb leading up to a performance incident.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TrailStep {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub ms: f64,
    #[serde(default)]
    pub workspace: String,
    #[serde(default)]
    pub page: String,
}

/// Compact session KPI context attached to an incident so JEV can tell recurring lag from a blip.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Summary {
    #[serde(default)]
    pub health: String,
    #[serde(default)]
    pub active_ms: u64,
    #[serde(default)]
    pub inp_p95_ms: f64,
    #[serde(default)]
    pub inp_max_ms: f64,
    #[serde(default)]
    pub stalls: u32,
    #[serde(default)]
    pub stall_max_ms: f64,
    #[serde(default)]
    pub team_inp_p95_ms: f64,
    #[serde(default)]
    pub personal_inp_p95_ms: f64,
    #[serde(default)]
    pub team_stalls: u32,
    #[serde(default)]
    pub sync_ipc_slow: u32,
    #[serde(default)]
    pub sync_ipc_max_ms: f64,
    #[serde(default)]
    pub dup_rpcs: u32,
    #[serde(default)]
    pub incidents_total: u32,
}

/// One performance problem detected by the app and sent to the hub for JEV classification.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Incident {
    /// `"warn"` or `"critical"`.
    pub severity: String,
    /// `"interaction"`, `"stall"`, `"navigation"`, `"render-storm"`, `"ipc-sync"`, `"ipc-async"`, `"hub-rpc"`, `"ws-frame"`.
    pub kind: String,
    /// Privacy-safe operation or control identifier, such as `"click:button[team-switch]"` or `"team:calls"`.
    pub label: String,
    /// Measured duration in milliseconds.
    pub ms: f64,
    /// `"personal"` or `"team"`.
    #[serde(default)]
    pub workspace: String,
    /// Active screen, such as `"page:team-calls"` or `"thread"`.
    #[serde(default)]
    pub page: String,
    #[serde(default)]
    pub app_version: String,
    /// `"desktop"` or `"web"`.
    #[serde(default)]
    pub shell: String,
    #[serde(default)]
    pub dom_nodes: u32,
    #[serde(default)]
    pub tabs: u32,
    #[serde(default)]
    pub in_flight: Vec<String>,
    #[serde(default)]
    pub trail: Vec<TrailStep>,
    #[serde(default)]
    pub summary: Option<Summary>,
}

/// What `HubCall::ReportObservability` returns to the app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TriageResult {
    /// `"filed"`, `"commented"`, `"ignored"`, `"deduplicated"`, `"rate_limited"`, or `"unavailable"`.
    pub status: String,
    /// Deterministic deduplication signature (`obs-xxxxxxxx`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// JEV's chosen category (`"bug"`, `"transient"`, or `"expected"`), when JEV ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classification: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probability: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<Confidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Interpretation of JEV's `Chosen` answer for an observability incident.
#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    pub classification: &'static str,
    pub probability: f64,
    pub confidence: Confidence,
    pub is_bug: bool,
}

/// Checks that an incoming incident has the required non-empty fields and finite non-negative timing.
pub fn validate(incident: &Incident) -> Result<(), String> {
    if incident.kind.trim().is_empty() || incident.label.trim().is_empty() {
        return Err("observability: kind and label are required".into());
    }
    if !incident.ms.is_finite() || incident.ms < 0.0 {
        return Err("observability: ms must be a non-negative finite number".into());
    }
    Ok(())
}

/// Deterministic short fingerprint for deduplicating recurring issues: `obs-` + 8 hex chars of
/// SHA-256 over `(kind, workspace, page, normalized_label)`.
pub fn signature(incident: &Incident) -> String {
    let norm = |s: &str| s.trim().to_ascii_lowercase();
    // Strip volatile parenthesized counts/sizes like `(245B)` or `(42 renders/s)` from labels so
    // repeated occurrences of the same bug collapse into one signature.
    let base_label = incident.label.split(" (").next().unwrap_or(&incident.label);
    let key = format!("{}|{}|{}|{}", norm(&incident.kind), norm(&incident.workspace), norm(&incident.page), norm(base_label));
    let digest = Sha256::digest(key.as_bytes());
    let hex: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("obs-{hex}")
}

/// Interprets JEV's answer against `CHOICES` and `MIN_BUG_CONFIDENCE`.
pub fn decide(chosen: &Chosen) -> Decision {
    let classification = CHOICES.get(chosen.index).map_or("expected", |(name, _)| *name);
    let probability = chosen.probabilities.get(chosen.index).copied().unwrap_or(0.0);
    let confidence = if probability >= MIN_CONFIDENCE_TO_PAGE {
        Confidence::Sure
    } else if probability < UNSURE_BELOW {
        Confidence::Unsure
    } else {
        Confidence::Likely
    };
    let is_bug = classification == "bug" && probability >= MIN_BUG_CONFIDENCE;
    Decision { classification, probability, confidence, is_bug }
}

fn scrub_line(text: &str, ctx: &Context, max_chars: usize) -> Result<String, String> {
    let clean = reports::scrub(&text.replace(['\r', '\n'], " "), ctx)?;
    Ok(clean.trim().chars().take(max_chars).collect::<String>().trim_end().to_owned())
}

/// Builds the scrubbed JSON state sent to JEV (`typesafe-ai/jev`).
pub fn classify_state(incident: &Incident, ctx: &Context) -> Result<Value, String> {
    validate(incident)?;
    let kind = scrub_line(&incident.kind, ctx, 64)?;
    let severity = scrub_line(&incident.severity, ctx, 32)?;
    let label = scrub_line(&incident.label, ctx, 180)?;
    let workspace = scrub_line(&incident.workspace, ctx, 32)?;
    let page = scrub_line(&incident.page, ctx, 80)?;
    let app_version = scrub_line(&incident.app_version, ctx, 40)?;
    let shell = scrub_line(&incident.shell, ctx, 24)?;
    let mut in_flight = Vec::with_capacity(incident.in_flight.len().min(MAX_IN_FLIGHT));
    for item in incident.in_flight.iter().take(MAX_IN_FLIGHT) {
        in_flight.push(scrub_line(item, ctx, 100)?);
    }
    let mut trail = Vec::with_capacity(incident.trail.len().min(MAX_TRAIL));
    for step in incident.trail.iter().rev().take(MAX_TRAIL).rev() {
        trail.push(json!({
            "kind": scrub_line(&step.kind, ctx, 32)?,
            "label": scrub_line(&step.label, ctx, 120)?,
            "ms": step.ms.round(),
            "workspace": scrub_line(&step.workspace, ctx, 32)?,
            "page": scrub_line(&step.page, ctx, 64)?,
        }));
    }
    Ok(json!({
        "signature": signature(incident),
        "severity": severity,
        "kind": kind,
        "label": label,
        "duration_ms": incident.ms.round(),
        "workspace": workspace,
        "page": page,
        "app_version": app_version,
        "shell": shell,
        "dom_nodes": incident.dom_nodes,
        "tabs": incident.tabs,
        "in_flight": in_flight,
        "trail": trail,
        "session_kpis": incident.summary,
    }))
}

fn format_ms(ms: f64) -> String {
    if ms >= 1000.0 {
        format!("{:.2}s", ms / 1000.0)
    } else {
        format!("{}ms", ms.round() as i64)
    }
}

/// Renders the scrubbed GitHub issue `(title, body, labels)` for a JEV-classified bug.
pub fn render_issue(incident: &Incident, decision: &Decision, ctx: &Context, hub_version: Option<&str>) -> Result<(String, String, Vec<String>), String> {
    validate(incident)?;
    let sig = signature(incident);
    let kind = scrub_line(&incident.kind, ctx, 64)?;
    let severity = scrub_line(&incident.severity, ctx, 32)?;
    let label = scrub_line(&incident.label, ctx, 180)?;
    let workspace = scrub_line(if incident.workspace.is_empty() { "unknown" } else { &incident.workspace }, ctx, 32)?;
    let page = scrub_line(if incident.page.is_empty() { "unknown" } else { &incident.page }, ctx, 80)?;

    let raw_title = format!("[Observability] {kind} lag in {workspace} ({page}): {label} ({})", format_ms(incident.ms));
    let title = scrub_line(&raw_title, ctx, TITLE_CHARS)?;

    let mut blocks = vec![
        format!(
            "### Performance incident\n\n- **Signature:** `{sig}`\n- **Severity:** `{severity}`\n- **Kind:** `{kind}`\n- **Operation:** `{label}`\n- **Duration:** {}\n- **Workspace / Screen:** `{workspace}` / `{page}`\n- **DOM / Tabs:** {} nodes · {} open tabs",
            format_ms(incident.ms),
            incident.dom_nodes,
            incident.tabs
        ),
        format!(
            "### JEV classification\n\n- **Decision:** `{}` ({:.0}% · `{:?}`)",
            decision.classification,
            decision.probability * 100.0,
            decision.confidence
        ),
    ];

    if let Some(s) = &incident.summary {
        let health = scrub_line(&s.health, ctx, 24)?;
        blocks.push(format!(
            "### Session KPIs\n\n- **Health:** `{health}` ({}s active)\n- **INP:** p95 {} · max {}\n- **Personal vs Teams INP p95:** {} vs {}\n- **Stalls:** {} total ({} in Teams, max {})\n- **Sync IPC (main thread):** {} slow (max {})\n- **Duplicate in-flight RPCs:** {} · **Total incidents:** {}",
            s.active_ms / 1000,
            format_ms(s.inp_p95_ms),
            format_ms(s.inp_max_ms),
            format_ms(s.personal_inp_p95_ms),
            format_ms(s.team_inp_p95_ms),
            s.stalls,
            s.team_stalls,
            format_ms(s.stall_max_ms),
            s.sync_ipc_slow,
            format_ms(s.sync_ipc_max_ms),
            s.dup_rpcs,
            s.incidents_total
        ));
    }

    if !incident.in_flight.is_empty() {
        let mut items = Vec::new();
        for f in incident.in_flight.iter().take(MAX_IN_FLIGHT) {
            items.push(format!("`{}`", scrub_line(f, ctx, 100)?));
        }
        blocks.push(format!("### In-flight calls at freeze\n\n{}", items.join(", ")));
    }

    if !incident.trail.is_empty() {
        let mut lines = Vec::new();
        for step in incident.trail.iter().rev().take(MAX_TRAIL).rev() {
            lines.push(format!(
                "- `{}` `{}` ({}) — `{}/{}`",
                scrub_line(&step.kind, ctx, 32)?,
                scrub_line(&step.label, ctx, 120)?,
                format_ms(step.ms),
                scrub_line(&step.workspace, ctx, 32)?,
                scrub_line(&step.page, ctx, 64)?,
            ));
        }
        blocks.push(format!("### Preceding activity trail\n\n{}", lines.join("\n")));
    }

    let mut env_parts = Vec::new();
    let app_ver = scrub_line(&incident.app_version, ctx, 40)?;
    let shell = scrub_line(&incident.shell, ctx, 24)?;
    if !app_ver.is_empty() {
        env_parts.push(format!("pinned {app_ver}"));
    }
    if !shell.is_empty() {
        env_parts.push(shell);
    }
    if let Some(hub) = hub_version.filter(|h| !h.trim().is_empty()) {
        env_parts.push(scrub_line(hub, ctx, 40)?);
    }
    if !env_parts.is_empty() {
        blocks.push(format!("### Environment\n\n{}", env_parts.join(" · ")));
    }

    blocks.push(format!("---\n\nFiled automatically by pinned observability · signature `{sig}`"));
    let labels = ISSUE_LABELS.iter().map(|l| (*l).to_owned()).collect();
    Ok((title, blocks.join("\n\n"), labels))
}

/// Renders a concise scrubbed follow-up comment when an open issue with the same signature exists.
pub fn render_comment(incident: &Incident, decision: &Decision, ctx: &Context, hub_version: Option<&str>) -> Result<String, String> {
    validate(incident)?;
    let sig = signature(incident);
    let label = scrub_line(&incident.label, ctx, 180)?;
    let workspace = scrub_line(if incident.workspace.is_empty() { "unknown" } else { &incident.workspace }, ctx, 32)?;
    let page = scrub_line(if incident.page.is_empty() { "unknown" } else { &incident.page }, ctx, 80)?;
    let env = [scrub_line(&incident.app_version, ctx, 40)?, scrub_line(&incident.shell, ctx, 24)?, hub_version.map(|h| scrub_line(h, ctx, 40)).transpose()?.unwrap_or_default()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    Ok(format!(
        "### Another observability occurrence (`{sig}`)\n\n- **Operation:** `{label}` ({})\n- **Workspace / Screen:** `{workspace}` / `{page}`\n- **JEV:** `{}` ({:.0}%)\n{}",
        format_ms(incident.ms),
        decision.classification,
        decision.probability * 100.0,
        if env.is_empty() { String::new() } else { format!("- **Environment:** {env}\n") }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_incident() -> Incident {
        Incident {
            severity: "critical".into(),
            kind: "navigation".into(),
            label: "workspace:personal->team (settled)".into(),
            ms: 2140.0,
            workspace: "team".into(),
            page: "page:team-calls".into(),
            app_version: "0.18.11".into(),
            shell: "desktop".into(),
            dom_nodes: 812,
            tabs: 6,
            in_flight: vec!["team:calls×2".into(), "team:runs×2".into()],
            trail: vec![TrailStep { kind: "rpc".into(), label: "team:calls dup".into(), ms: 1890.0, workspace: "team".into(), page: "page:team-calls".into() }],
            summary: Some(Summary {
                health: "laggy".into(),
                active_ms: 120_000,
                inp_p95_ms: 260.0,
                inp_max_ms: 410.0,
                stalls: 3,
                stall_max_ms: 380.0,
                team_inp_p95_ms: 290.0,
                personal_inp_p95_ms: 42.0,
                team_stalls: 3,
                sync_ipc_slow: 1,
                sync_ipc_max_ms: 115.0,
                dup_rpcs: 4,
                incidents_total: 5,
            }),
        }
    }

    #[test]
    fn signature_is_stable_and_collapses_volatile_parenthesized_suffixes() {
        let a = sample_incident();
        let b = Incident { label: "workspace:personal->team (paint)".into(), ms: 420.0, ..sample_incident() };
        assert_eq!(signature(&a), signature(&b));
        assert!(signature(&a).starts_with("obs-"));
        assert_eq!(signature(&a).len(), 12);
        let c = Incident { page: "page:team-bot".into(), ..sample_incident() };
        assert_ne!(signature(&a), signature(&c));
    }

    #[test]
    fn decide_requires_bug_choice_at_or_above_confidence_threshold() {
        let bug = decide(&Chosen { index: 0, probabilities: vec![0.88, 0.08, 0.04] });
        assert_eq!((bug.classification, bug.confidence, bug.is_bug), ("bug", Confidence::Sure, true));

        let weak_bug = decide(&Chosen { index: 0, probabilities: vec![0.45, 0.35, 0.20] });
        assert_eq!((weak_bug.classification, weak_bug.confidence, weak_bug.is_bug), ("bug", Confidence::Unsure, false));

        let transient = decide(&Chosen { index: 1, probabilities: vec![0.10, 0.80, 0.10] });
        assert_eq!((transient.classification, transient.confidence, transient.is_bug), ("transient", Confidence::Likely, false));
    }

    #[test]
    fn render_issue_includes_observability_label_signature_kpis_and_scrubs_private_words() {
        let ctx = Context { projects: vec!["loja-web".into()], names: vec!["ana".into()], ..Context::default() };
        let inc = Incident { label: "click:loja-web/Users/ana/secret.rs".into(), ..sample_incident() };
        let decision = decide(&Chosen { index: 0, probabilities: vec![0.91, 0.06, 0.03] });
        let (title, body, labels) = render_issue(&inc, &decision, &ctx, Some("hub 0.18.11")).unwrap();
        assert_eq!(labels, vec!["bug", "observability", "from-app"]);
        assert!(title.starts_with("[Observability] navigation lag in team"));
        assert!(!title.contains("loja-web") && !title.contains("ana"), "{title}");
        assert!(!body.contains("loja-web") && !body.contains("ana"), "{body}");
        assert!(body.contains("signature `obs-"), "{body}");
        assert!(body.contains("Personal vs Teams INP p95:** 42ms vs 290ms"), "{body}");
        assert!(body.contains("team:calls×2"), "{body}");
    }
}

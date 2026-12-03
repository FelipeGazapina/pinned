//! Pure domain logic for multi-trigger `Join` nodes: live-snapshot evaluation for all-Linear
//! fan-ins, issue-key correlation for cross-source joins, deterministic fire keys, and input
//! merging.

use crate::agent::Subject;
use crate::connectors::{fold, Assignee, By, JoinedTrigger, LinearScope, TriggerInput};
use crate::graph::{JoinMatch, NodeId, Watch};
use crate::linear;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

/// One trigger event waiting at or satisfying a `NodeKind::Join` node.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct JoinArrival {
    pub trigger_node: String,
    pub trigger_name: String,
    pub event_key: String,
    pub subject: Subject,
    pub input: TriggerInput,
    pub at: String,
}

/// A cross-source `Join` that collected all expected arrivals and won its atomic fire claim,
/// kept durably until enqueued into `Connector.pending_starts` and acknowledged.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CompletedJoin {
    pub fire_key: String,
    pub join_node: String,
    pub correlation_key: String,
    pub arrivals: Vec<JoinArrival>,
}

/// Namespaces `join_id` with `join_gen` so arrivals from an older Join topology never match a newer one.
pub fn namespaced_join_node(join_id: &str, join_gen: u64) -> String {
    format!("{join_id}@{join_gen}")
}

/// Strips a trailing `@<digits>` generation suffix from a namespaced join node id.
pub fn base_join_node(join_node: &str) -> &str {
    match join_node.rsplit_once('@') {
        Some((base, suffix)) if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => join_node,
    }
}

/// Extracts the generation from a cross-join fire key (`join:<id>@<gen>:...`), if present.
pub fn fire_key_join_gen(fire_key: &str) -> Option<u64> {
    let rest = fire_key.strip_prefix("join:")?;
    let node_part = rest.split(':').next()?;
    let (_, suffix) = node_part.rsplit_once('@')?;
    suffix.parse::<u64>().ok()
}

/// Linear issue identity extracted from a joined run whose primary subject is a Slack thread, so
/// downstream Linear steps can operate on the issue without re-filing it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct FiledIssueSeed {
    pub id: String,
    pub identifier: String,
    pub url: String,
}

/// Whether `snapshot` currently satisfies a Linear `watch` (used to evaluate sibling triggers in an
/// all-Linear `Join`). Non-Linear watches return `false`.
pub fn matches_snapshot(watch: &Watch, snapshot: &linear::IssueSnapshot, viewer: Option<&str>) -> bool {
    let named = |filter: &str, name: &str| filter.trim().is_empty() || fold(filter) == fold(name);
    let scoped = |scope: &LinearScope| {
        (named(&scope.team, &snapshot.team_key) || named(&scope.team, &snapshot.team_name))
            && (scope.project.trim().is_empty() || snapshot.project.as_deref().is_some_and(|p| named(&scope.project, p)))
    };
    let mine = |who: &linear::Person| viewer.is_some_and(|me| !who.id.is_empty() && who.id == me);
    let actor_matches = |by: &By, who: &linear::Person| match by {
        By::Anyone => true,
        By::Me => mine(who),
        By::NotMe => viewer.is_some() && !mine(who),
    };
    match watch {
        Watch::LinearStatus { from, to, scope, by } => {
            if !scoped(scope) {
                return false;
            }
            if !to.trim().is_empty() && !snapshot.state.as_deref().is_some_and(|s| named(to, s)) {
                return false;
            }
            if !from.trim().is_empty() {
                let left_from = snapshot
                    .last_status
                    .as_ref()
                    .and_then(|t| t.from.as_deref())
                    .is_some_and(|f| named(from, f));
                if !left_from {
                    return false;
                }
                if to.trim().is_empty() && snapshot.state.as_deref().is_some_and(|s| named(from, s)) {
                    return false;
                }
            }
            if *by != By::Anyone {
                let Some(last) = snapshot.last_status.as_ref() else { return false };
                if !actor_matches(by, &last.actor) {
                    return false;
                }
            }
            true
        }
        Watch::LinearAssigned { to, scope, by } => {
            let assigned = match to {
                Assignee::Anyone => snapshot.assignee.is_some(),
                Assignee::Nobody => snapshot.assignee.is_none(),
                Assignee::Me => snapshot.assignee.as_ref().is_some_and(|p| viewer == Some(p.id.as_str())),
                Assignee::User { id, .. } => snapshot.assignee.as_ref().is_some_and(|p| &p.id == id),
            };
            if !scoped(scope) || !assigned {
                return false;
            }
            if *by != By::Anyone {
                let Some(last) = snapshot.last_assignee.as_ref() else { return false };
                if !actor_matches(by, &last.actor) {
                    return false;
                }
            }
            true
        }
        Watch::LinearLabel { label } => {
            let want = fold(label);
            !want.is_empty() && snapshot.labels.iter().any(|l| fold(l) == want)
        }
        _ => false,
    }
}

/// Extracts Linear-style issue keys (`[A-Z][A-Z0-9]{1,9}-\d+`, case-insensitive on the prefix) with
/// word/non-alphanumeric boundaries on both ends, deduped in order of appearance as uppercase.
pub fn extract_issue_keys(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut seen = BTreeSet::new();
    let mut keys = Vec::new();
    let mut i = 0;
    while i < len {
        let boundary_before = i == 0 || (!bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_');
        if boundary_before && bytes[i].is_ascii_alphabetic() {
            let mut j = i + 1;
            while j < len && bytes[j].is_ascii_alphanumeric() {
                j += 1;
            }
            let prefix_len = j - i;
            if (2..=10).contains(&prefix_len) && j < len && bytes[j] == b'-' {
                let mut k = j + 1;
                while k < len && bytes[k].is_ascii_digit() {
                    k += 1;
                }
                let boundary_after = k == len || (!bytes[k].is_ascii_alphanumeric() && bytes[k] != b'_');
                if k > j + 1 && boundary_after {
                    let key = text[i..k].to_ascii_uppercase();
                    if seen.insert(key.clone()) {
                        keys.push(key);
                    }
                    i = k;
                    continue;
                }
            }
        }
        i += 1;
    }
    keys
}

/// The correlation keys `input` matches under for a cross-source `Join`.
pub fn correlation_keys(match_by: &JoinMatch, has_linear: bool, all_github_pr: bool, input: &TriggerInput) -> Vec<String> {
    if matches!(match_by, JoinMatch::AnyInWindow) {
        return vec!["*".into()];
    }
    if !has_linear {
        if all_github_pr {
            if let TriggerInput::GithubPr { repo, number, .. } = input {
                return vec![format!("{}{}#{number}", crate::github::PR_KEY_PREFIX, repo.to_ascii_lowercase())];
            }
            return vec![];
        }
        return vec!["*".into()];
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut collect = |text: &str| {
        for key in extract_issue_keys(text) {
            if seen.insert(key.clone()) {
                out.push(key);
            }
        }
    };
    match input {
        TriggerInput::Issue { identifier, .. } => {
            let key = identifier.trim().to_ascii_uppercase();
            if !key.is_empty() {
                out.push(key);
            }
        }
        TriggerInput::Slack { posts, .. } => {
            for post in posts {
                collect(&post.text);
            }
        }
        TriggerInput::Observed { title, description, url, .. } => {
            collect(title);
            if let Some(desc) = description {
                collect(desc);
            }
            collect(url);
        }
        TriggerInput::GithubIssue { title, body, url, .. } => {
            collect(title);
            if let Some(body) = body {
                collect(body);
            }
            collect(url);
        }
        TriggerInput::GithubPr { title, body, head_ref, url, .. } => {
            collect(title);
            collect(head_ref);
            if let Some(body) = body {
                collect(body);
            }
            collect(url);
        }
        TriggerInput::Scheduled { .. } | TriggerInput::Joined { .. } => {}
    }
    out
}

/// Claim key for an all-Linear `Join` firing on `issue_id`.
pub fn linear_join_fire_key(issue_id: &str, history_id: Option<&str>, fallback_key: &str, join_id: &NodeId) -> String {
    let event = history_id.filter(|id| !id.is_empty()).unwrap_or(fallback_key);
    format!("linear:{issue_id}#{event}:join:{}", join_id.0)
}

/// Deterministic claim key for a cross-source `Join` firing, independent of arrival order.
pub fn cross_join_fire_key(join_id: &NodeId, correlation_key: &str, arrivals: &[JoinArrival]) -> String {
    let mut pairs: Vec<(&str, &str)> = arrivals
        .iter()
        .map(|a| (a.trigger_node.as_str(), a.event_key.as_str()))
        .collect();
    pairs.sort_unstable();
    let mut hasher = Sha256::new();
    hasher.update(join_id.0.as_bytes());
    hasher.update(b"\0");
    hasher.update(correlation_key.as_bytes());
    for (node, key) in pairs {
        hasher.update(b"\0");
        hasher.update(node.as_bytes());
        hasher.update(b"=");
        hasher.update(key.as_bytes());
    }
    let digest = hasher.finalize();
    let hex: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
    format!("join:{}:{correlation_key}:{hex}", join_id.0)
}

/// Combines joined trigger arrivals into one run `Subject`, a `TriggerInput::Joined`, and an
/// optional Linear issue seed when a Linear trigger participated alongside a Slack thread subject.
pub fn combine_inputs(arrivals: Vec<JoinArrival>) -> (Subject, TriggerInput, Option<FiledIssueSeed>) {
    assert!(!arrivals.is_empty(), "combine_inputs requires at least one arrival");
    let primary_idx = arrivals
        .iter()
        .position(|a| matches!(a.subject, Subject::SlackThread { .. }))
        .or_else(|| arrivals.iter().position(|a| matches!(&a.input, TriggerInput::Issue { .. })))
        .unwrap_or(0);

    let subject = arrivals[primary_idx].subject.clone();
    let primary = arrivals[primary_idx].input.clone();

    let seed = if matches!(subject, Subject::SlackThread { .. }) {
        arrivals.iter().find_map(|a| match &a.input {
            TriggerInput::Issue { id, identifier, url, .. } => Some(FiledIssueSeed {
                id: id.clone(),
                identifier: identifier.clone(),
                url: url.clone(),
            }),
            _ => None,
        })
    } else {
        None
    };

    let triggers = arrivals
        .into_iter()
        .map(|a| JoinedTrigger {
            node_id: a.trigger_node,
            node_name: a.trigger_name,
            input: a.input,
        })
        .collect();

    (subject, TriggerInput::Joined { primary: Box::new(primary), triggers }, seed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connectors::{By, ObservabilitySource, TriggerPost};

    fn sample_snapshot() -> linear::IssueSnapshot {
        linear::IssueSnapshot {
            state: Some("Em Revisão".into()),
            assignee: Some(linear::Person { id: "u-ana".into(), name: "Ana Souza".into() }),
            labels: vec!["Urgente".into(), "backend".into()],
            team_key: "ENG".into(),
            team_name: "Engenharia".into(),
            project: Some("Lançamento".into()),
            last_status: Some(linear::StatusTransition {
                from: Some("Todo".into()),
                to: Some("Em Revisão".into()),
                actor: linear::Person { id: "u-bruno".into(), name: "Bruno".into() },
            }),
            last_assignee: Some(linear::AssigneeTransition {
                from: None,
                to: Some(linear::Person { id: "u-ana".into(), name: "Ana Souza".into() }),
                actor: linear::Person { id: "u-ana".into(), name: "Ana Souza".into() },
            }),
        }
    }

    #[test]
    fn matches_snapshot_handles_status_assignee_label_and_non_linear() {
        let snap = sample_snapshot();
        let scope = |team: &str, project: &str| LinearScope { team: team.into(), project: project.into() };

        // Status: accent & case folding + empty `to` wildcard + scope filtering.
        assert!(matches_snapshot(
            &Watch::LinearStatus { from: "Todo".into(), to: "em revisao".into(), scope: scope("eng", "lancamento"), by: By::Anyone },
            &snap,
            Some("u-ana"),
        ));
        assert!(matches_snapshot(
            &Watch::LinearStatus { from: String::new(), to: String::new(), scope: scope("ENGENHARIA", ""), by: By::Anyone },
            &snap,
            None,
        ));
        assert!(!matches_snapshot(
            &Watch::LinearStatus { from: String::new(), to: "Done".into(), scope: scope("", ""), by: By::Anyone },
            &snap,
            None,
        ));
        assert!(!matches_snapshot(
            &Watch::LinearStatus { from: String::new(), to: "em revisao".into(), scope: scope("OPS", ""), by: By::Anyone },
            &snap,
            None,
        ));

        // Assignee: Anyone, Nobody, Me, User.
        assert!(matches_snapshot(
            &Watch::LinearAssigned { to: Assignee::Anyone, scope: scope("", ""), by: By::Anyone },
            &snap,
            None,
        ));
        assert!(!matches_snapshot(
            &Watch::LinearAssigned { to: Assignee::Nobody, scope: scope("", ""), by: By::Anyone },
            &snap,
            None,
        ));
        assert!(matches_snapshot(
            &Watch::LinearAssigned { to: Assignee::Me, scope: scope("ENG", ""), by: By::Anyone },
            &snap,
            Some("u-ana"),
        ));
        assert!(!matches_snapshot(
            &Watch::LinearAssigned { to: Assignee::Me, scope: scope("ENG", ""), by: By::Anyone },
            &snap,
            Some("u-other"),
        ));
        assert!(matches_snapshot(
            &Watch::LinearAssigned { to: Assignee::User { id: "u-ana".into(), name: "Ana".into() }, scope: scope("", ""), by: By::Anyone },
            &snap,
            None,
        ));
        let unassigned = linear::IssueSnapshot { assignee: None, ..snap.clone() };
        assert!(matches_snapshot(
            &Watch::LinearAssigned { to: Assignee::Nobody, scope: scope("", ""), by: By::Anyone },
            &unassigned,
            None,
        ));

        // Label: folded match, empty label never matches.
        assert!(matches_snapshot(&Watch::LinearLabel { label: "URGENTE".into() }, &snap, None));
        assert!(!matches_snapshot(&Watch::LinearLabel { label: "frontend".into() }, &snap, None));
        assert!(!matches_snapshot(&Watch::LinearLabel { label: "   ".into() }, &snap, None));

        // Non-Linear watches always return false.
        assert!(!matches_snapshot(&Watch::SlackMention { channel: "#ops".into() }, &snap, None));
        assert!(!matches_snapshot(&Watch::Manual, &snap, None));
    }

    #[test]
    fn matches_snapshot_enforces_from_and_by_on_sibling_triggers() {
        let scope = LinearScope::default();
        let in_backlog = linear::IssueSnapshot {
            state: Some("Backlog".into()),
            assignee: Some(linear::Person { id: "u-ana".into(), name: "Ana".into() }),
            team_key: "ENG".into(),
            team_name: "Engineering".into(),
            last_status: Some(linear::StatusTransition {
                from: Some("Backlog".into()),
                to: Some("Backlog".into()),
                actor: linear::Person { id: "u-bruno".into(), name: "Bruno".into() },
            }),
            last_assignee: Some(linear::AssigneeTransition {
                from: None,
                to: Some(linear::Person { id: "u-ana".into(), name: "Ana".into() }),
                actor: linear::Person { id: "u-me".into(), name: "Me".into() },
            }),
            ..linear::IssueSnapshot::default()
        };
        let leaves_backlog = Watch::LinearStatus {
            from: "Backlog".into(),
            to: String::new(),
            scope: scope.clone(),
            by: By::Anyone,
        };
        assert!(!matches_snapshot(&leaves_backlog, &in_backlog, Some("u-me")));

        let no_history = linear::IssueSnapshot { state: Some("In Progress".into()), last_status: None, ..in_backlog.clone() };
        assert!(!matches_snapshot(&leaves_backlog, &no_history, Some("u-me")));

        let left_backlog = linear::IssueSnapshot {
            state: Some("In Progress".into()),
            last_status: Some(linear::StatusTransition {
                from: Some("Backlog".into()),
                to: Some("In Progress".into()),
                actor: linear::Person { id: "u-bruno".into(), name: "Bruno".into() },
            }),
            ..in_backlog.clone()
        };
        assert!(matches_snapshot(&leaves_backlog, &left_backlog, Some("u-me")));

        let status_by_me = Watch::LinearStatus { from: "Backlog".into(), to: String::new(), scope: scope.clone(), by: By::Me };
        let status_by_not_me = Watch::LinearStatus { from: "Backlog".into(), to: String::new(), scope: scope.clone(), by: By::NotMe };
        assert!(!matches_snapshot(&status_by_me, &left_backlog, Some("u-me")));
        assert!(matches_snapshot(&status_by_not_me, &left_backlog, Some("u-me")));
        assert!(matches_snapshot(&status_by_me, &left_backlog, Some("u-bruno")));
        assert!(!matches_snapshot(&status_by_not_me, &left_backlog, Some("u-bruno")));
        assert!(!matches_snapshot(&status_by_not_me, &left_backlog, None));

        let assign_by_me = Watch::LinearAssigned {
            to: Assignee::User { id: "u-ana".into(), name: "Ana".into() },
            scope: scope.clone(),
            by: By::Me,
        };
        let assign_by_not_me = Watch::LinearAssigned {
            to: Assignee::User { id: "u-ana".into(), name: "Ana".into() },
            scope,
            by: By::NotMe,
        };
        assert!(matches_snapshot(&assign_by_me, &left_backlog, Some("u-me")));
        assert!(!matches_snapshot(&assign_by_not_me, &left_backlog, Some("u-me")));
        let no_assign_history = linear::IssueSnapshot { last_assignee: None, ..left_backlog };
        assert!(!matches_snapshot(&assign_by_me, &no_assign_history, Some("u-me")));
    }

    #[test]
    fn extract_issue_keys_respects_boundaries_and_dedups() {
        assert_eq!(extract_issue_keys("See eng-42 and OPS-7 and ENG-42 again"), vec!["ENG-42", "OPS-7"]);
        assert_eq!(extract_issue_keys("https://linear.app/acme/issue/ENG-42/fix-bug"), vec!["ENG-42"]);
        assert_eq!(extract_issue_keys("[P2P-100]: relates to (AB-1)"), vec!["P2P-100", "AB-1"]);
        assert_eq!(extract_issue_keys("123ENG-42 ENG-42bar _ENG-42 ENG-42_ A-1 ABCDEFGHIJK-99 123-45"), Vec::<String>::new());
    }

    #[test]
    fn correlation_keys_follow_match_mode_and_sources() {
        let issue = TriggerInput::Issue {
            id: "i-1".into(),
            identifier: "eng-42".into(),
            title: "Bug".into(),
            description: None,
            url: "https://linear.app/x/issue/ENG-42".into(),
            change: None,
        };
        let slack = TriggerInput::Slack {
            channel: "C1".into(),
            channel_name: "ops".into(),
            thread: "1.0".into(),
            posts: vec![
                TriggerPost { ts: "1.0".into(), author: "Ana".into(), text: "Looking at eng-42".into() },
                TriggerPost { ts: "2.0".into(), author: "Bia".into(), text: "Also OPS-7 and ENG-42".into() },
            ],
            note: None,
            mentioned: vec![],
            request: None,
        };
        let observed = TriggerInput::Observed {
            source: ObservabilitySource::Posthog { project: "p1".into() },
            project: "p1".into(),
            id: "err-1".into(),
            title: "Crash in ENG-42".into(),
            description: Some("Tracked under OPS-7".into()),
            occurrences: 3,
            first_seen: "2026-01-01T00:00:00Z".into(),
            last_seen: "2026-01-01T01:00:00Z".into(),
            url: "https://us.posthog.com/project/1/error_tracking/0195a3b2-1234-7000-8000-000000000001".into(),
        };

        let gh_issue = TriggerInput::GithubIssue {
            repo: "acme/app".into(),
            number: 12,
            id: 100,
            title: "Fix ENG-42 crash".into(),
            body: Some("Relates to OPS-7".into()),
            url: "https://github.com/acme/app/issues/12".into(),
            author: "octocat".into(),
            labels: vec!["bug".into()],
        };
        let gh_pr = TriggerInput::GithubPr {
            event: crate::github::PrEvent::Approved,
            repo: "Acme/App".into(),
            number: 99,
            id: 200,
            title: "Ship fix".into(),
            body: None,
            url: "https://github.com/Acme/App/pull/99".into(),
            author: "octocat".into(),
            draft: false,
            head_ref: "feat/eng-42-fix".into(),
            head_sha: "abc1234".into(),
            base_ref: "main".into(),
            labels: vec![],
            checks: None,
            review: None,
            merged_at: None,
        };

        assert_eq!(correlation_keys(&JoinMatch::Auto, true, false, &issue), vec!["ENG-42"]);
        assert_eq!(correlation_keys(&JoinMatch::Auto, true, false, &slack), vec!["ENG-42", "OPS-7"]);
        assert_eq!(correlation_keys(&JoinMatch::Auto, true, false, &observed), vec!["ENG-42", "OPS-7"]);
        assert_eq!(correlation_keys(&JoinMatch::Auto, true, false, &gh_issue), vec!["ENG-42", "OPS-7"]);
        assert_eq!(correlation_keys(&JoinMatch::Auto, true, false, &gh_pr), vec!["ENG-42"]);
        assert_eq!(correlation_keys(&JoinMatch::Auto, false, true, &gh_pr), vec!["github-pr:acme/app#99"]);
        assert_eq!(correlation_keys(&JoinMatch::AnyInWindow, true, false, &issue), vec!["*"]);
        assert_eq!(correlation_keys(&JoinMatch::AnyInWindow, false, true, &gh_pr), vec!["*"]);
        assert_eq!(correlation_keys(&JoinMatch::Auto, false, false, &slack), vec!["*"]);
        let joined = TriggerInput::Joined { primary: Box::new(issue), triggers: vec![] };
        assert!(correlation_keys(&JoinMatch::Auto, true, false, &joined).is_empty());
    }

    #[test]
    fn fire_keys_are_deterministic_and_order_independent() {
        let join_id = NodeId("join-1".into());
        assert_eq!(linear_join_fire_key("i-1", Some("h-9"), "fb", &join_id), "linear:i-1#h-9:join:join-1");
        assert_eq!(linear_join_fire_key("i-1", Some(""), "fb", &join_id), "linear:i-1#fb:join:join-1");
        assert_eq!(linear_join_fire_key("i-1", None, "fb", &join_id), "linear:i-1#fb:join:join-1");

        let a = JoinArrival {
            trigger_node: "t1".into(),
            trigger_name: "Label".into(),
            event_key: "i-1".into(),
            subject: Subject::LinearIssue { issue: "i-1".into() },
            input: TriggerInput::Issue { id: "i-1".into(), identifier: "ENG-42".into(), title: "t".into(), description: None, url: "u".into(), change: None },
            at: "2026-01-01T00:00:00Z".into(),
        };
        let b = JoinArrival {
            trigger_node: "t2".into(),
            trigger_name: "Slack".into(),
            event_key: "C1:1.0".into(),
            subject: Subject::SlackThread { channel: "C1".into(), thread: "1.0".into() },
            input: TriggerInput::Slack { channel: "C1".into(), channel_name: "ops".into(), thread: "1.0".into(), posts: vec![], note: None, mentioned: vec![], request: None },
            at: "2026-01-01T00:05:00Z".into(),
        };
        let k1 = cross_join_fire_key(&join_id, "ENG-42", &[a.clone(), b.clone()]);
        let k2 = cross_join_fire_key(&join_id, "ENG-42", &[b, a]);
        assert_eq!(k1, k2);
        assert!(k1.starts_with("join:join-1:ENG-42:"));
    }

    #[test]
    fn combine_inputs_prefers_slack_then_real_linear_then_observed_and_seeds_issue() {
        let linear_arrival = JoinArrival {
            trigger_node: "t-lin".into(),
            trigger_name: "Linear".into(),
            event_key: "i-1".into(),
            subject: Subject::LinearIssue { issue: "i-1".into() },
            input: TriggerInput::Issue {
                id: "i-1".into(),
                identifier: "ENG-42".into(),
                title: "Fix bug".into(),
                description: None,
                url: "https://linear.app/x/issue/ENG-42".into(),
                change: None,
            },
            at: "2026-01-01T00:00:00Z".into(),
        };
        let slack_arrival = JoinArrival {
            trigger_node: "t-slk".into(),
            trigger_name: "Slack".into(),
            event_key: "C1:1.0".into(),
            subject: Subject::SlackThread { channel: "C1".into(), thread: "1.0".into() },
            input: TriggerInput::Slack {
                channel: "C1".into(),
                channel_name: "ops".into(),
                thread: "1.0".into(),
                posts: vec![TriggerPost { ts: "1.0".into(), author: "Ana".into(), text: "ENG-42 is broken".into() }],
                note: None,
                mentioned: vec!["1.0".into()],
                request: None,
            },
            at: "2026-01-01T00:01:00Z".into(),
        };
        let obs_arrival = JoinArrival {
            trigger_node: "t-obs".into(),
            trigger_name: "PostHog".into(),
            event_key: "posthog:p1:e1".into(),
            subject: Subject::LinearIssue { issue: "posthog:p1:e1".into() },
            input: TriggerInput::Observed {
                source: ObservabilitySource::Posthog { project: "p1".into() },
                project: "p1".into(),
                id: "e1".into(),
                title: "Crash".into(),
                description: None,
                occurrences: 1,
                first_seen: "2026-01-01T00:00:00Z".into(),
                last_seen: "2026-01-01T00:00:00Z".into(),
                url: "https://posthog.com/e1".into(),
            },
            at: "2026-01-01T00:00:00Z".into(),
        };

        // Linear + Slack -> Slack subject, primary = Slack, seed = Some(ENG-42).
        let (subject, input, seed) = combine_inputs(vec![linear_arrival.clone(), slack_arrival.clone()]);
        assert_eq!(subject, Subject::SlackThread { channel: "C1".into(), thread: "1.0".into() });
        assert_eq!(
            seed,
            Some(FiledIssueSeed { id: "i-1".into(), identifier: "ENG-42".into(), url: "https://linear.app/x/issue/ENG-42".into() })
        );
        match input {
            TriggerInput::Joined { primary, triggers } => {
                assert_eq!(*primary, slack_arrival.input);
                assert_eq!(triggers.len(), 2);
                assert_eq!(triggers[0].node_id, "t-lin");
                assert_eq!(triggers[1].node_id, "t-slk");
            }
            other => panic!("expected Joined, got {other:?}"),
        }

        // Observed + Linear -> real Linear subject preferred over posthog:, seed = None.
        let (subject, input, seed) = combine_inputs(vec![obs_arrival, linear_arrival.clone()]);
        assert_eq!(subject, Subject::LinearIssue { issue: "i-1".into() });
        assert_eq!(seed, None);
        assert!(matches!(input, TriggerInput::Joined { primary, .. } if *primary == linear_arrival.input));
    }
}

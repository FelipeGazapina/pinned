//! A workflow drawn as a graph, as n8n draws one: nodes, and edges from a node's output port to
//! another node. One run walks it depth first, the first edge of a port to its end before the next,
//! and the whole run talks to one Claude session.
//!
//! `migrate` builds the graph a fixed-pipeline connector already is. `project` writes the legacy
//! fields back for apps that predate graphs. `runner` walks a graph without doing any I/O.

use crate::connectors::{Assignee, By, LinearScope, ObservabilitySource};
use crate::vercel::Chosen;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub mod migrate;
pub mod project;
pub mod runner;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, JsonSchema)]
#[serde(transparent)]
pub struct NodeId(pub String);

/// A choice's stable id, or one of the fixed ports below. Reordering or renaming choices keeps edges.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, JsonSchema)]
#[serde(transparent)]
pub struct PortId(pub String);

impl PortId {
    /// The one output of every node that does not branch.
    pub const OUT: &'static str = "out";
    /// A talk or session node's port when its turn fails. Edges here run instead of `out`.
    pub const ERROR: &'static str = "error";
    /// A classify node's port for an answer the model is unsure about, when `Fallback::Extra`.
    pub const FALLBACK: &'static str = "fallback";
    /// A `Gate::Decide` node's port when no choice may take the message.
    pub const NOWHERE: &'static str = "nowhere";
    /// An approve node's port when the person rejects. Approval takes `out`.
    pub const REJECTED: &'static str = "rejected";
    /// An approve node's port when nobody answers in time.
    pub const EXPIRED: &'static str = "expired";
}

/// Invariants, checked by `Graph::validate` at save:
/// - at least one node is a trigger, and no edge enters any trigger;
/// - every `join` node has at least two distinct eligible triggers wired into it;
/// - every edge's `from` and `to` exist, and its `port` is one of `ports(from)`;
/// - node ids are unique; names are labels, not keys;
/// - `call` targets form no cycle across the connectors that hold graphs.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
pub struct Graph {
    pub nodes: Vec<Node>,
    /// Order matters: a port's edges run in this order, each branch to its end before the next.
    pub edges: Vec<Edge>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
pub struct Node {
    pub id: NodeId,
    pub name: String,
    /// Canvas pixels of the node's center. The editor owns them.
    pub position: [i32; 2],
    /// The named group box the editor draws this node in. The runner ignores it.
    #[serde(default)]
    pub group_name: Option<String>,
    #[serde(flatten)]
    pub kind: NodeKind,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
pub struct Edge {
    pub from: NodeId,
    pub port: PortId,
    pub to: NodeId,
}

/// Everything a node can be. The session can also do most of these through `pinned` callbacks;
/// when both a node and the session post the same reply or file the same issue, the second write
/// is skipped, whichever runs first. Coding and review moves named in the connector's `columns`
/// stay implicit prompt instructions, alongside any `move-column` step.
///
/// Slack follow-ups in the thread are not a node. While the run's session is open, new thread
/// messages are typed into it, as today.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum NodeKind {
    /// What starts a run. The walk begins at its outgoing edges.
    Trigger { watch: Watch },
    /// Waits for every trigger wired into it to match before starting downstream steps.
    Join(Join),
    /// One Vercel AI Gateway call that answers every question, and branches on one of them.
    Classify(Classify),
    /// Branches on an answer an earlier classify already gave. No model call.
    Switch(Switch),
    /// Tells the run's one Claude session something. The first `talk` of a run opens the session
    /// with the session owner's settings; every later one, on any branch, types into it.
    Talk { prompt: String },
    /// Opens the run's session with this step's own setup, then works like `talk`: the first
    /// `session` of a run opens it, every later one types into it. Empty text fields inherit the
    /// session owner's settings, so a bare node behaves exactly like `talk`.
    Session(SessionSetup),
    /// Pings a Slack user group, by handle or id, in the run's thread.
    Page { group: String },
    /// Moves the Linear issue to the connector's `picked` column, as opening a session does today.
    StagePicked,
    /// Posts `text` in the run's Slack thread, hub-side. A second post of the same text in the
    /// same run is skipped, whether the node or the session posts first.
    Reply {
        #[serde(default)]
        text: String,
    },
    /// Posts `text` as a new message in the Slack channel `channel`, hub-side, whatever started the
    /// run. `channel` is a name, with or without `#`, or an id. It is never a template.
    PostInChannel {
        #[serde(default)]
        channel: String,
        #[serde(default)]
        text: String,
    },
    /// Files a Linear issue for the run's Slack thread, hub-side, linking back to the thread.
    /// An issue the thread already filed is answered, never filed twice.
    FileIssue {
        #[serde(default)]
        team: String,
        #[serde(default)]
        label: String,
        #[serde(default)]
        assignee: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        description: String,
    },
    /// Works the run's Slack thread on an existing issue: the named identifier, or the issue
    /// the thread already filed when empty.
    TakeIssue {
        #[serde(default)]
        issue: String,
    },
    /// Moves the run's Linear issue to the named column.
    MoveColumn {
        #[serde(default)]
        column: String,
    },
    /// Requires a proof video on the pull request: like the connector's proof flag, it appends
    /// the proof instructions to the session's opening prompt. The session still records the video.
    Proof,
    /// Lets the run's session read the Convex deployment `connection` names: every table, or only
    /// `tables`, which also turns off queries and logs. Like `proof`, it counts anywhere in the
    /// workflow's own graph, and it adds a note to the session's opening prompt.
    ConvexData {
        #[serde(default)]
        connection: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tables: Option<Vec<String>>,
    },
    /// Configures Bunny Edge Storage access for the run's session: a Storage Zone (empty uses
    /// the default connected zone), an optional directory prefix jail, and an access mode.
    BunnyStorage {
        #[serde(default)]
        zone: String,
        #[serde(default)]
        prefix: String,
        #[serde(default)]
        mode: crate::bunny::AccessMode,
    },
    /// Stops the run until a person approves or rejects it: `text` is what they read, filled from
    /// the run like a reply. `out` runs on approval, `rejected` on a rejection, and `expired` when
    /// nobody answers within `timeout_minutes`.
    #[serde(rename_all = "camelCase")]
    Approve {
        #[serde(default)]
        text: String,
        #[serde(default = "default_approve_timeout")]
        timeout_minutes: u32,
    },
    /// Walks another connector's graph inside this run, with this run's session.
    Call { workflow: String },
    /// Ends this branch on purpose. A port with no edge also ends its branch.
    Stop,
}

/// The session setup a `session` step carries. Empty text fields inherit the session owner's
/// own session settings; `worktree` set here opens a separate worktree even when the owner would
/// share the checkout.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionSetup {
    /// What this step tells the session, appended to the owner's opening prompt on open.
    #[serde(default)]
    pub prompt: String,
    /// The folder the session opens in; empty inherits the owner's.
    #[serde(default)]
    pub folder: String,
    /// The repository a machine without the folder clones; empty inherits the owner's.
    #[serde(default)]
    pub repo: String,
    /// Passed to `claude --model`; empty keeps the owner's model.
    #[serde(default)]
    pub model: String,
    /// low, medium, high, xhigh or max; empty inherits the owner's effort.
    #[serde(default)]
    pub effort: String,
    /// manual, acceptEdits, auto, dontAsk, bypassPermissions or plan; empty inherits.
    #[serde(default)]
    pub permission: String,
    /// The account id its session runs under; empty runs the project's account.
    #[serde(default)]
    pub account: String,
    /// Whether the session gets its own git worktree.
    #[serde(default)]
    pub worktree: bool,
    /// Instructions sent before the subject; empty inherits the owner's.
    #[serde(default)]
    pub instructions: String,
    /// What the session reports when it finishes, as `vars.outcome`: the step asks it to run
    /// `pinned run set outcome <one of these>`, and a switch on `vars.outcome` takes the path.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outcomes: Vec<String>,
}

impl SessionSetup {
    /// The step's text, with the ask to report one of `outcomes` when it has any.
    pub fn prompt_with_outcomes(&self) -> String {
        let outcomes: Vec<&str> = self.outcomes.iter().map(|o| o.trim()).filter(|o| !o.is_empty()).collect();
        if outcomes.is_empty() {
            return self.prompt.clone();
        }
        let ask = format!(
            "When you finish this step, report how it went by running `pinned run set outcome <value>`, where <value> is exactly one of: {}. The workflow picks its next step from it.",
            outcomes.join(", ")
        );
        if self.prompt.trim().is_empty() { ask } else { format!("{}\n\n{ask}", self.prompt) }
    }
}

/// The trigger kinds, without the routing a fixed-pipeline `SlackMessage` carried in `Decide`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Watch {
    LinearLabel { label: String },
    SlackMention { channel: String },
    SlackMessage {
        channel: String,
        /// Also read the top-level posts of apps and integrations, never the account's own bots.
        #[serde(default)]
        apps: bool,
    },
    /// Runs only when another graph `call`s it.
    Called,
    /// No poller: runs only when someone runs it now.
    Manual,
    /// `Trigger::LinearStatus`: empty `from` or `to` is any status.
    LinearStatus {
        #[serde(default)]
        from: String,
        #[serde(default)]
        to: String,
        #[serde(default)]
        scope: LinearScope,
        #[serde(default)]
        by: By,
    },
    /// `Trigger::LinearAssigned`.
    LinearAssigned {
        to: Assignee,
        #[serde(default)]
        scope: LinearScope,
        #[serde(default)]
        by: By,
    },
    /// `Trigger::Schedule`: a cron in `tz`, an IANA zone.
    Schedule { schedule: crate::schedule::Schedule, tz: String },
    /// `Trigger::Observability`: each new error `source` reports.
    Observability { source: ObservabilitySource },
    /// `Trigger::GithubIssue`: an open GitHub issue in `repo` (`owner/name`) created with or given `label` (empty matches any new issue).
    GithubIssue {
        repo: String,
        #[serde(default)]
        label: String,
    },
    /// `Trigger::GithubPr`: a GitHub pull request event (`on`) in `repo` (`owner/name`).
    GithubPr {
        repo: String,
        on: crate::github::PrEvent,
        #[serde(default)]
        base: String,
        #[serde(default)]
        label: String,
        #[serde(default)]
        drafts: bool,
        #[serde(default)]
        forks: bool,
    },
}

impl Watch {
    pub fn is_linear(&self) -> bool {
        matches!(self, Watch::LinearLabel { .. } | Watch::LinearStatus { .. } | Watch::LinearAssigned { .. })
    }

    pub fn is_slack(&self) -> bool {
        matches!(self, Watch::SlackMention { .. } | Watch::SlackMessage { .. } | Watch::Called)
    }

    pub fn provides_issue(&self) -> bool {
        self.is_linear()
    }

    pub fn provides_thread(&self) -> bool {
        self.is_slack()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Join {
    #[serde(default)]
    pub match_by: JoinMatch,
    #[serde(default = "default_join_window")]
    pub window_minutes: u32,
}

/// What a switch's `value` may read: the run's data that templates fill.
pub const SWITCH_ROOTS: [&str; 5] = ["trigger", "triggers", "answers", "issue", "vars"];

fn check_cases(node: &Node, switch: &Switch) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for case in &switch.cases {
        if case.id.0 == PortId::OUT {
            return Err(format!("\"{}\" uses the port \"out\", which is the otherwise port", node.name));
        }
        if !seen.insert(case.id.0.clone()) {
            return Err(format!("\"{}\" repeats the port \"{}\"", node.name, case.id.0));
        }
    }
    Ok(())
}

/// A day: how long an approve step waits when it names no time.
pub fn default_approve_timeout() -> u32 {
    24 * 60
}

/// The most an approve step may wait: a week.
pub const APPROVE_TIMEOUT_MAX: u32 = 7 * 24 * 60;

impl Default for Join {
    fn default() -> Self {
        Self { match_by: JoinMatch::default(), window_minutes: default_join_window() }
    }
}

fn default_join_window() -> u32 {
    60
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq, JsonSchema)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum JoinMatch {
    /// All-Linear fan-in evaluates sibling Linear triggers against the issue's live snapshot;
    /// mixed with Linear correlates by issue identifier within `window_minutes`;
    /// mixed without Linear correlates any arrival per trigger within `window_minutes`.
    #[default]
    Auto,
    /// Correlates any arrival per trigger within `window_minutes`, even when Linear is involved.
    AnyInWindow,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Classify {
    /// A gateway model id, as `typesafe-ai/jev`.
    pub model: String,
    pub instructions: String,
    pub questions: Vec<Question>,
    /// The name of the question whose choices are the ports. None leaves one `out` port.
    #[serde(default)]
    pub branch_on: Option<String>,
    #[serde(default)]
    pub gate: Gate,
    #[serde(default)]
    pub fallback: Fallback,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
pub struct Question {
    /// The key the answer goes under in the run's context.
    pub name: String,
    pub ask: String,
    /// The answers the model must pick from; empty takes free text and cannot be branched on.
    #[serde(default)]
    pub choices: Vec<Choice>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
pub struct Choice {
    pub id: PortId,
    pub label: String,
    /// What the model reads to tell this choice from the others.
    #[serde(default)]
    pub description: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, JsonSchema)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Gate {
    /// The port is the model's choice.
    #[default]
    Direct,
    /// Today's `Decide::pick`: below `unsure_below` the fallback takes it, and below `page_at` a
    /// choice whose branch pages a group gives way to the likeliest quiet one, or to `nowhere`.
    #[serde(rename_all = "camelCase")]
    Decide { unsure_below: f64, page_at: f64 },
}

/// Reads one answer from `classify`, or the run's value at `value`, and takes the first case that
/// matches, ignoring ASCII case.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Switch {
    /// Empty, with `question`, on a switch that reads `value`. Required on the wire: older apps send it.
    pub classify: NodeId,
    pub question: String,
    /// A path into the run's data, as a template names it without braces: `vars.outcome`,
    /// `trigger.title`, `answers.kind`, `issue.identifier`. Set, the switch reads it and asks no
    /// classify; empty, it reads `classify`'s answer to `question`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
    /// In order. The first `equals` that matches the answer wins.
    pub cases: Vec<Case>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
pub struct Case {
    pub id: PortId,
    pub equals: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, JsonSchema)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Fallback {
    /// An unsure answer keeps the model's guess.
    #[default]
    None,
    /// An unsure answer takes this existing choice's port, as a `Decide` fallback category does.
    Existing { port: PortId },
    /// An unsure answer takes an extra `fallback` port.
    Extra,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub id: PortId,
    pub label: String,
}

fn out_port() -> Port {
    Port { id: PortId(PortId::OUT.into()), label: "out".into() }
}

fn classify_ports(classify: &Classify) -> Vec<Port> {
    let Some(name) = &classify.branch_on else {
        return vec![out_port()];
    };
    let mut ports = Vec::new();
    if let Some(question) = classify.questions.iter().find(|question| &question.name == name) {
        for choice in &question.choices {
            ports.push(Port { id: choice.id.clone(), label: choice.label.clone() });
        }
    }
    if matches!(classify.fallback, Fallback::Extra) {
        ports.push(Port { id: PortId(PortId::FALLBACK.into()), label: "fallback".into() });
    }
    if matches!(classify.gate, Gate::Decide { .. }) {
        ports.push(Port { id: PortId(PortId::NOWHERE.into()), label: "nowhere".into() });
    }
    ports
}

fn switch_ports(switch: &Switch) -> Vec<Port> {
    let mut ports: Vec<Port> = switch.cases.iter().map(|case| Port { id: case.id.clone(), label: case.equals.clone() }).collect();
    ports.push(Port { id: PortId(PortId::OUT.into()), label: "otherwise".into() });
    ports
}

impl NodeKind {
    /// The node's output ports, in drawing order. Derived, never stored.
    pub fn ports(&self) -> Vec<Port> {
        match self {
            NodeKind::Trigger { .. }
            | NodeKind::Join(_)
            | NodeKind::Page { .. }
            | NodeKind::StagePicked
            | NodeKind::Reply { .. }
            | NodeKind::PostInChannel { .. }
            | NodeKind::FileIssue { .. }
            | NodeKind::TakeIssue { .. }
            | NodeKind::MoveColumn { .. }
            | NodeKind::Proof
            | NodeKind::ConvexData { .. }
            | NodeKind::BunnyStorage { .. }
            | NodeKind::Call { .. } => {
                vec![out_port()]
            }
            NodeKind::Talk { .. } | NodeKind::Session { .. } => {
                vec![out_port(), Port { id: PortId(PortId::ERROR.into()), label: "error".into() }]
            }
            NodeKind::Approve { .. } => vec![
                Port { id: PortId(PortId::OUT.into()), label: "approved".into() },
                Port { id: PortId(PortId::REJECTED.into()), label: "rejected".into() },
                Port { id: PortId(PortId::EXPIRED.into()), label: "expired".into() },
            ],
            NodeKind::Stop => Vec::new(),
            NodeKind::Classify(classify) => classify_ports(classify),
            NodeKind::Switch(switch) => switch_ports(switch),
        }
    }
}

impl NodeKind {
    fn thread_step_kind(&self) -> Option<&'static str> {
        match self {
            NodeKind::Reply { .. } => Some("reply"),
            NodeKind::Page { .. } => Some("page"),
            NodeKind::FileIssue { .. } => Some("file-issue"),
            NodeKind::TakeIssue { .. } => Some("take-issue"),
            _ => None,
        }
    }

    /// Whether the step acts directly on a Slack thread, which non-Slack triggers cannot provide.
    fn needs_thread(&self) -> bool {
        self.thread_step_kind().is_some()
    }

    /// Whether the step acts on the run's Slack thread or Linear issue, which an observability or scheduled run has neither of.
    fn needs_thread_or_issue(&self) -> bool {
        self.needs_thread() || matches!(self, NodeKind::MoveColumn { .. } | NodeKind::StagePicked)
    }
}

impl Graph {
    /// Checks the invariants on `Graph`. `called` says whether a connector id holds a graph whose
    /// trigger is `Watch::Called`, for `call` targets. `allow_legacy_thread_steps` lists `(id, kind)`
    /// pairs already present in the stored graph under a Linear trigger so older workflows can still
    /// be saved or imported. Errors name the node, for the editor.
    ///
    /// A cycle that runs through another connector's graph is rejected at save, which can see every
    /// connector. This callback only answers whether one id is a legal call target.
    pub fn validate(&self, called: &dyn Fn(&str) -> bool, allow_legacy_thread_steps: &BTreeSet<(NodeId, &'static str)>) -> Result<(), String> {
        let mut ids = BTreeSet::new();
        let mut triggers = Vec::new();
        let mut convex = None;
        let mut bunny = None;
        for node in &self.nodes {
            if !ids.insert(node.id.0.clone()) {
                return Err(format!("\"{}\" reuses the id \"{}\"", node.name, node.id.0));
            }
            if matches!(node.kind, NodeKind::Trigger { .. }) {
                triggers.push(node);
            }
            if let NodeKind::ConvexData { tables, .. } = &node.kind {
                if convex.replace(node).is_some() {
                    return Err(format!("\"{}\" is a second Read Convex data step", node.name));
                }
                if tables.as_ref().is_some_and(Vec::is_empty) {
                    return Err(format!("\"{}\" limits Convex to no tables: pick some, or all tables", node.name));
                }
            }
            if let NodeKind::Approve { timeout_minutes, .. } = &node.kind {
                if !(1..=APPROVE_TIMEOUT_MAX).contains(timeout_minutes) {
                    return Err(format!("\"{}\" must wait between 1 minute and a week ({APPROVE_TIMEOUT_MAX} minutes)", node.name));
                }
            }
            if let NodeKind::BunnyStorage { prefix, .. } = &node.kind {
                if bunny.replace(node).is_some() {
                    return Err(format!("\"{}\" is a second Bunny Storage step", node.name));
                }
                if !prefix.trim().is_empty() {
                    crate::bunny::normalize_prefix(prefix)
                        .map_err(|e| format!("\"{}\" has an invalid Bunny Storage prefix: {e}", node.name))?;
                }
            }
        }
        if triggers.is_empty() {
            return Err("a workflow needs a trigger".into());
        }
        if triggers.len() > 1 {
            for node in &triggers {
                if matches!(node.kind, NodeKind::Trigger { watch: Watch::Called | Watch::Manual }) {
                    return Err(format!("\"{}\" cannot be combined with other triggers", node.name));
                }
            }
        }
        for edge in &self.edges {
            if let Some(target) = self.node(&edge.to) {
                if matches!(target.kind, NodeKind::Trigger { .. }) {
                    return Err(format!("an edge enters the trigger \"{}\"", target.name));
                }
            }
            let Some(from) = self.node(&edge.from) else {
                return Err(format!("an edge leaves \"{}\", which is not a node", edge.from.0));
            };
            if self.node(&edge.to).is_none() {
                return Err(format!("\"{}\" connects to \"{}\", which is not a node", from.name, edge.to.0));
            }
            if !from.kind.ports().iter().any(|port| port.id == edge.port) {
                return Err(format!("\"{}\" has no port \"{}\"", from.name, edge.port.0));
            }
        }
        for node in &self.nodes {
            if let NodeKind::Join(join) = &node.kind {
                self.check_join(node, join)?;
            }
            if let NodeKind::Call { workflow } = &node.kind {
                if !called(workflow) {
                    return Err(format!("\"{name}\" calls \"{workflow}\", which is not a called workflow", name = node.name));
                }
            }
            if let NodeKind::Switch(switch) = &node.kind {
                self.check_switch(node, switch)?;
            }
            if let NodeKind::Session(setup) = &node.kind {
                crate::connectors::parse_permission(&setup.permission).map_err(|e| format!("\"{}\": {e}", node.name))?;
                if setup.model.trim().starts_with('-') {
                    return Err(format!("\"{}\": its model may not start with -, which claude could read as an option", node.name));
                }
            }
        }
        self.check_capabilities(allow_legacy_thread_steps)?;
        Ok(())
    }

    fn check_join(&self, node: &Node, join: &Join) -> Result<(), String> {
        if !(1..=10_080).contains(&join.window_minutes) {
            return Err(format!("\"{}\" window must be between 1 and 10080 minutes", node.name));
        }
        let mut seen = BTreeSet::new();
        for edge in self.edges.iter().filter(|e| e.to == node.id) {
            let from = self.node(&edge.from).expect("edge endpoints already checked");
            let NodeKind::Trigger { watch } = &from.kind else {
                return Err(format!("\"{}\" can only join triggers, not \"{}\"", node.name, from.name));
            };
            if matches!(watch, Watch::Called | Watch::Manual | Watch::Schedule { .. }) {
                return Err(format!("\"{}\" cannot join trigger \"{}\"", node.name, from.name));
            }
            if !seen.insert(&edge.from) {
                return Err(format!("\"{}\" has a duplicate edge from \"{}\"", node.name, from.name));
            }
        }
        if seen.len() < 2 {
            return Err(format!("\"{}\" needs at least two triggers wired into it", node.name));
        }
        Ok(())
    }

    /// Thread-only steps (`page`, `reply`, `file-issue`, `take-issue`) already reachable without a
    /// Slack thread in a stored graph, keyed by `(id, kind)`, so older workflows (such as Linear +
    /// Page) can still be saved, turned off, or imported without letting another step reuse the id.
    pub fn legacy_thread_steps(&self) -> BTreeSet<(NodeId, &'static str)> {
        let mut legacy = BTreeSet::new();
        for (root, has_thread, has_issue, _) in self.capability_roots() {
            let mut visited: BTreeSet<(NodeId, bool, bool)> = BTreeSet::new();
            let mut stack: Vec<(NodeId, bool, bool)> = self
                .edges
                .iter()
                .filter(|e| &e.from == root)
                .map(|e| (e.to.clone(), has_thread, has_issue))
                .collect();
            while let Some((id, thread, issue)) = stack.pop() {
                if !visited.insert((id.clone(), thread, issue)) {
                    continue;
                }
                let Some(node) = self.node(&id) else { continue };
                if matches!(node.kind, NodeKind::Join(_) | NodeKind::Trigger { .. }) {
                    continue;
                }
                if !thread && issue {
                    if let Some(kind) = node.kind.thread_step_kind() {
                        legacy.insert((node.id.clone(), kind));
                    }
                }
                let next_issue = issue || matches!(node.kind, NodeKind::FileIssue { .. } | NodeKind::TakeIssue { .. });
                for edge in self.edges.iter().filter(|e| e.from == id) {
                    stack.push((edge.to.clone(), thread, next_issue));
                }
            }
        }
        legacy
    }

    fn subjectless_source(watch: &Watch) -> &'static str {
        match watch {
            Watch::GithubIssue { .. } => "a GitHub issue trigger",
            Watch::GithubPr { .. } => "a GitHub pull request trigger",
            Watch::Observability { .. } => "an observability trigger",
            Watch::Schedule { .. } => "a schedule trigger",
            _ => "a GitHub or observability trigger",
        }
    }

    fn capability_roots(&self) -> Vec<(&NodeId, bool, bool, &'static str)> {
        let mut roots: Vec<(&NodeId, bool, bool, &'static str)> = Vec::new();
        for node in &self.nodes {
            match &node.kind {
                NodeKind::Trigger { watch } => {
                    // Manual stays exempt: a Run now passes these steps by.
                    if matches!(watch, Watch::Manual) {
                        continue;
                    }
                    roots.push((&node.id, watch.provides_thread(), watch.provides_issue(), Self::subjectless_source(watch)));
                }
                NodeKind::Join(_) => {
                    let inputs = self.join_inputs(&node.id);
                    let has_thread = inputs.iter().any(|n| matches!(&n.kind, NodeKind::Trigger { watch } if watch.provides_thread()));
                    let has_issue = inputs.iter().any(|n| matches!(&n.kind, NodeKind::Trigger { watch } if watch.provides_issue()));
                    let mut sources = BTreeSet::new();
                    for n in &inputs {
                        if let NodeKind::Trigger { watch } = &n.kind {
                            sources.insert(Self::subjectless_source(watch));
                        }
                    }
                    let source = if sources.len() == 1 {
                        sources.into_iter().next().unwrap()
                    } else {
                        "a GitHub or observability trigger"
                    };
                    roots.push((&node.id, has_thread, has_issue, source));
                }
                _ => {}
            }
        }
        roots
    }

    fn check_capabilities(&self, allow_legacy_thread_steps: &BTreeSet<(NodeId, &'static str)>) -> Result<(), String> {
        for (root, has_thread, has_issue, source) in self.capability_roots() {
            let mut visited: BTreeSet<(NodeId, bool, bool)> = BTreeSet::new();
            let mut stack: Vec<(NodeId, bool, bool)> = self
                .edges
                .iter()
                .filter(|e| &e.from == root)
                .map(|e| (e.to.clone(), has_thread, has_issue))
                .collect();
            while let Some((id, thread, issue)) = stack.pop() {
                if !visited.insert((id.clone(), thread, issue)) {
                    continue;
                }
                let Some(node) = self.node(&id) else { continue };
                // A Join is evaluated as its own root with the union of its inputs.
                if matches!(node.kind, NodeKind::Join(_) | NodeKind::Trigger { .. }) {
                    continue;
                }
                if !thread {
                    if let Some(kind) = node.kind.thread_step_kind() {
                        if !issue {
                            return Err(format!("\"{}\" needs a Slack thread or a Linear issue, which {source} does not give it", node.name));
                        }
                        if !allow_legacy_thread_steps.contains(&(node.id.clone(), kind)) {
                            return Err(format!("\"{}\" needs a Slack thread on every path into it", node.name));
                        }
                    }
                }
                if !thread && !issue && node.kind.needs_thread_or_issue() {
                    return Err(format!("\"{}\" needs a Slack thread or a Linear issue, which {source} does not give it", node.name));
                }
                let next_issue = issue || matches!(node.kind, NodeKind::FileIssue { .. } | NodeKind::TakeIssue { .. });
                for edge in self.edges.iter().filter(|e| e.from == id) {
                    stack.push((edge.to.clone(), thread, next_issue));
                }
            }
        }
        Ok(())
    }

    fn check_switch(&self, node: &Node, switch: &Switch) -> Result<(), String> {
        if !switch.value.trim().is_empty() {
            let root = switch.value.trim().split('.').next().unwrap_or_default();
            if !SWITCH_ROOTS.contains(&root) || !switch.value.contains('.') {
                return Err(format!(
                    "\"{}\" reads \"{}\": name a value under {}",
                    node.name,
                    switch.value,
                    SWITCH_ROOTS.map(|r| format!("{r}.")).join(", ")
                ));
            }
            return check_cases(node, switch);
        }
        let Some(target) = self.node(&switch.classify) else {
            return Err(format!("\"{}\" switches on \"{}\", which is not a node", node.name, switch.classify.0));
        };
        let NodeKind::Classify(classify) = &target.kind else {
            return Err(format!("\"{}\" switches on \"{}\", which is not a classify", node.name, target.name));
        };
        if !classify.questions.iter().any(|question| question.name == switch.question) {
            return Err(format!("\"{}\" switches on \"{}\", which \"{}\" does not ask", node.name, switch.question, target.name));
        }
        check_cases(node, switch)
    }

    pub fn triggers(&self) -> Vec<&Node> {
        self.nodes.iter().filter(|node| matches!(node.kind, NodeKind::Trigger { .. })).collect()
    }

    pub fn trigger(&self) -> &Node {
        self.nodes.iter().find(|node| matches!(node.kind, NodeKind::Trigger { .. })).expect("a graph has at least one trigger")
    }

    pub fn is_multi_trigger(&self) -> bool {
        self.triggers().len() > 1 || self.nodes.iter().any(|n| matches!(n.kind, NodeKind::Join(_)))
    }

    pub fn join_inputs(&self, join_id: &NodeId) -> Vec<&Node> {
        let mut seen = BTreeSet::new();
        self.edges
            .iter()
            .filter(|e| &e.to == join_id && seen.insert(&e.from))
            .filter_map(|e| self.node(&e.from))
            .filter(|n| matches!(n.kind, NodeKind::Trigger { .. }))
            .collect()
    }

    pub fn is_all_linear_join(&self, join_id: &NodeId) -> bool {
        let inputs = self.join_inputs(join_id);
        inputs.len() >= 2
            && inputs.iter().all(|n| matches!(&n.kind, NodeKind::Trigger { watch } if watch.is_linear()))
    }

    pub fn node(&self, id: &NodeId) -> Option<&Node> {
        self.nodes.iter().find(|n| &n.id == id)
    }

    /// The targets of `port` on `from`, in edge order.
    pub fn next(&self, from: &NodeId, port: &PortId) -> Vec<&NodeId> {
        self.edges.iter().filter(|e| &e.from == from && &e.port == port).map(|e| &e.to).collect()
    }
}

/// What a classify node got back, before the gate picks a port.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Answers {
    /// (question name, answer), in question order.
    pub answers: Vec<(String, String)>,
    /// The decision model's pick on `branch_on`, with probabilities, when the model gave them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<ChosenOn>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ChosenOn {
    pub index: usize,
    pub probabilities: Vec<f64>,
}

impl From<&Chosen> for ChosenOn {
    fn from(chosen: &Chosen) -> Self {
        ChosenOn { index: chosen.index, probabilities: chosen.probabilities.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, name: &str, kind: NodeKind) -> Node {
        Node { id: NodeId(id.into()), name: name.into(), position: [0, 0], group_name: None, kind }
    }

    fn edge(from: &str, port: &str, to: &str) -> Edge {
        Edge { from: NodeId(from.into()), port: PortId(port.into()), to: NodeId(to.into()) }
    }

    fn classify(branch_on: Option<&str>, choices: &[(&str, &str)], gate: Gate, fallback: Fallback) -> NodeKind {
        NodeKind::Classify(Classify {
            model: "m".into(),
            instructions: String::new(),
            questions: vec![Question {
                name: "kind".into(),
                ask: String::new(),
                choices: choices.iter().map(|(id, label)| Choice { id: PortId((*id).into()), label: (*label).into(), description: String::new() }).collect(),
            }],
            branch_on: branch_on.map(str::to_owned),
            gate,
            fallback,
        })
    }

    #[test]
    fn a_switch_on_a_run_value_needs_no_classify_and_a_known_root() {
        let switch = |value: &str| Node {
            id: NodeId("route".into()),
            name: "Route".into(),
            position: [0, 0],
            group_name: None,
            kind: NodeKind::Switch(Switch { classify: NodeId::default(), question: String::new(), value: value.into(), cases: vec![Case { id: PortId("done".into()), equals: "done".into() }] }),
        };
        let graph = |value: &str| Graph {
            nodes: vec![Node { id: NodeId("t".into()), name: "T".into(), position: [0, 0], group_name: None, kind: NodeKind::Trigger { watch: Watch::Manual } }, switch(value)],
            edges: vec![Edge { from: NodeId("t".into()), port: PortId("out".into()), to: NodeId("route".into()) }],
        };
        let none = BTreeSet::new();
        for value in ["vars.outcome", "trigger.title", "answers.kind", "issue.identifier", "triggers.linear.title"] {
            assert_eq!(graph(value).validate(&|_| true, &none), Ok(()), "{value}");
        }
        for value in ["outcome", "secrets.key", "vars"] {
            assert!(graph(value).validate(&|_| true, &none).is_err_and(|e| e.contains("name a value under trigger., triggers., answers., issue., vars.")), "{value}");
        }
        let old: Switch = serde_json::from_value(serde_json::json!({ "classify": "c", "question": "q", "cases": [] })).unwrap();
        assert_eq!((old.value.as_str(), serde_json::to_value(&old).unwrap().get("value")), ("", None), "a classify switch is stored as before");
    }

    #[test]
    fn ports_follow_the_node() {
        let error = || Port { id: PortId("error".into()), label: "error".into() };
        let out = || Port { id: PortId("out".into()), label: "out".into() };
        assert_eq!(NodeKind::Talk { prompt: String::new() }.ports(), vec![out(), error()], "a talk continues out, or error when its turn fails");
        assert_eq!(NodeKind::Session(SessionSetup::default()).ports(), vec![out(), error()]);
        assert_eq!(NodeKind::StagePicked.ports(), vec![out()]);
        assert_eq!(NodeKind::Join(Join::default()).ports(), vec![out()]);
        assert_eq!(NodeKind::Stop.ports(), vec![]);
        let approve = NodeKind::Approve { text: String::new(), timeout_minutes: 60 };
        assert_eq!(approve.ports().into_iter().map(|p| (p.id.0, p.label)).collect::<Vec<_>>(), [("out".into(), "approved".into()), ("rejected".into(), "rejected".into()), ("expired".into(), "expired".into())]);
        let stored: NodeKind = serde_json::from_value(serde_json::json!({ "type": "approve" })).unwrap();
        assert_eq!(stored, NodeKind::Approve { text: String::new(), timeout_minutes: 24 * 60 }, "an approve step with no time waits a day");
        assert_eq!(NodeKind::ConvexData { connection: String::new(), tables: None }.ports(), vec![out()], "reading Convex has one way on");
        assert_eq!(NodeKind::BunnyStorage { zone: String::new(), prefix: String::new(), mode: crate::bunny::AccessMode::ReadWrite }.ports(), vec![out()]);
        assert_eq!(
            classify(None, &[("bug", "Bug")], Gate::Decide { unsure_below: 0.6, page_at: 0.85 }, Fallback::Extra).ports(),
            vec![Port { id: PortId("out".into()), label: "out".into() }],
            "a classify with no branch question has one out port"
        );
        assert_eq!(
            classify(Some("kind"), &[("bug", "Bug"), ("ask", "Ask")], Gate::Direct, Fallback::None).ports(),
            vec![Port { id: PortId("bug".into()), label: "Bug".into() }, Port { id: PortId("ask".into()), label: "Ask".into() }]
        );
        assert_eq!(
            classify(Some("kind"), &[("bug", "Bug")], Gate::Decide { unsure_below: 0.6, page_at: 0.85 }, Fallback::Extra).ports(),
            vec![
                Port { id: PortId("bug".into()), label: "Bug".into() },
                Port { id: PortId("fallback".into()), label: "fallback".into() },
                Port { id: PortId("nowhere".into()), label: "nowhere".into() },
            ]
        );
        assert_eq!(
            NodeKind::Switch(Switch {
                classify: NodeId("ask".into()),
                question: "agent".into(),
                value: String::new(),
                cases: vec![Case { id: PortId("no".into()), equals: "no".into() }],
            })
            .ports(),
            vec![Port { id: PortId("no".into()), label: "no".into() }, Port { id: PortId("out".into()), label: "otherwise".into() }]
        );
    }

    #[test]
    fn a_session_step_whose_permission_is_not_a_known_name_is_refused() {
        let trigger = node("trigger", "Start", NodeKind::Trigger { watch: Watch::Called });
        let graph = |permission: &str| {
            let step = node("s", "Fix", NodeKind::Session(SessionSetup { permission: permission.into(), ..SessionSetup::default() }));
            Graph { nodes: vec![trigger.clone(), step], edges: vec![edge("trigger", "out", "s")] }
        };
        for kept in ["", "manual", "acceptEdits", "auto", "dontAsk", "bypassPermissions", "plan"] {
            assert_eq!(graph(kept).validate(&|_| true, &BTreeSet::new()), Ok(()), "{kept:?}");
        }
        for refused in [" bypassPermissions ", "Plan", "nonsense"] {
            let error = graph(refused).validate(&|_| true, &BTreeSet::new()).unwrap_err();
            assert!(error.starts_with("\"Fix\"") && error.contains("permission"), "{refused:?}: {error}");
        }
    }

    #[test]
    fn validate_names_the_node() {
        let none = BTreeSet::new();
        let talk = node("talk", "Talk", NodeKind::Talk { prompt: String::new() });
        let trigger = node("trigger", "Start", NodeKind::Trigger { watch: Watch::Called });
        let ok = Graph { nodes: vec![trigger.clone(), talk.clone()], edges: vec![edge("trigger", "out", "talk")] };
        assert_eq!(ok.validate(&|_| false, &none), Ok(()));

        assert_eq!(Graph { nodes: vec![], edges: vec![] }.validate(&|_| true, &none), Err("a workflow needs a trigger".into()));
        let second = node("again", "Extra", NodeKind::Trigger { watch: Watch::Called });
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), second], edges: vec![] }.validate(&|_| true, &none),
            Err("\"Start\" cannot be combined with other triggers".into())
        );
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), talk.clone()], edges: vec![edge("talk", "out", "trigger")] }.validate(&|_| true, &none),
            Err("an edge enters the trigger \"Start\"".into())
        );
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), talk.clone()], edges: vec![edge("missing", "out", "talk")] }.validate(&|_| true, &none),
            Err("an edge leaves \"missing\", which is not a node".into())
        );
        assert_eq!(
            Graph { nodes: vec![trigger.clone()], edges: vec![edge("trigger", "out", "missing")] }.validate(&|_| true, &none),
            Err("\"Start\" connects to \"missing\", which is not a node".into())
        );
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), talk.clone()], edges: vec![edge("talk", "nope", "talk")] }.validate(&|_| true, &none),
            Err("\"Talk\" has no port \"nope\"".into())
        );
        let reused = node("trigger", "Talk", NodeKind::Talk { prompt: String::new() });
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), reused], edges: vec![] }.validate(&|_| true, &none),
            Err("\"Talk\" reuses the id \"trigger\"".into())
        );
        let convex = |id: &str, tables: Option<Vec<String>>| node(id, "Read Convex data", NodeKind::ConvexData { connection: "quick-lemur-789".into(), tables });
        let reads = Graph { nodes: vec![trigger.clone(), convex("c", None), talk.clone()], edges: vec![edge("trigger", "out", "c"), edge("c", "out", "talk")] };
        assert_eq!(reads.validate(&|_| false, &none), Ok(()));
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), convex("c", Some(vec!["invoices".into()])), convex("d", None)], edges: vec![] }.validate(&|_| true, &none),
            Err("\"Read Convex data\" is a second Read Convex data step".into())
        );
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), convex("c", Some(vec![]))], edges: vec![] }.validate(&|_| true, &none),
            Err("\"Read Convex data\" limits Convex to no tables: pick some, or all tables".into())
        );
        let bunny_node = |id: &str, prefix: &str| {
            node(id, "Bunny Storage", NodeKind::BunnyStorage { zone: "media".into(), prefix: prefix.into(), mode: crate::bunny::AccessMode::ReadWrite })
        };
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), bunny_node("b", "reels/"), talk.clone()], edges: vec![edge("trigger", "out", "b"), edge("b", "out", "talk")] }.validate(&|_| false, &none),
            Ok(())
        );
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), bunny_node("b1", "reels/"), bunny_node("b2", "")], edges: vec![] }.validate(&|_| true, &none),
            Err("\"Bunny Storage\" is a second Bunny Storage step".into())
        );
        assert!(
            Graph { nodes: vec![trigger.clone(), bunny_node("b", "../escape")], edges: vec![] }.validate(&|_| true, &none).is_err()
        );
        let call = node("route", "Route", NodeKind::Call { workflow: "gone".into() });
        assert_eq!(
            Graph { nodes: vec![trigger, call], edges: vec![edge("trigger", "out", "route")] }.validate(&|id| id == "kept", &none),
            Err("\"Route\" calls \"gone\", which is not a called workflow".into())
        );
    }

    #[test]
    fn a_trigger_with_no_thread_and_no_issue_refuses_steps_that_need_one() {
        let none = BTreeSet::new();
        let observability = Watch::Observability { source: ObservabilitySource::Posthog { project: String::new() } };
        let schedule = Watch::Schedule { schedule: crate::schedule::Schedule::Cron { expr: "0 9 * * *".into() }, tz: "UTC".into() };
        for (watch, source) in [(observability, "an observability trigger"), (schedule, "a schedule trigger")] {
            let trigger = node("trigger", "Start", NodeKind::Trigger { watch });
            let talk = node("talk", "Talk", NodeKind::Talk { prompt: String::new() });
            let ok = Graph { nodes: vec![trigger.clone(), talk], edges: vec![edge("trigger", "out", "talk")] };
            assert_eq!(ok.validate(&|_| false, &none), Ok(()));
            let steps = [
                ("Reply", NodeKind::Reply { text: String::new() }),
                ("Page", NodeKind::Page { group: "@oncall".into() }),
                ("File", NodeKind::FileIssue { team: String::new(), label: String::new(), assignee: String::new(), title: String::new(), description: String::new() }),
                ("Take", NodeKind::TakeIssue { issue: String::new() }),
                ("Move", NodeKind::MoveColumn { column: "Done".into() }),
                ("Picked", NodeKind::StagePicked),
            ];
            for (name, kind) in steps {
                let graph = Graph { nodes: vec![trigger.clone(), node("step", name, kind.clone())], edges: vec![edge("trigger", "out", "step")] };
                assert_eq!(
                    graph.validate(&|_| false, &none),
                    Err(format!("\"{name}\" needs a Slack thread or a Linear issue, which {source} does not give it"))
                );
                let manual = node("trigger", "Start", NodeKind::Trigger { watch: Watch::Manual });
                let elsewhere = Graph { nodes: vec![manual, node("step", name, kind)], edges: vec![edge("trigger", "out", "step")] };
                assert_eq!(elsewhere.validate(&|_| false, &none), Ok(()), "{name} is fine under another trigger");
            }
        }
    }

    #[test]
    fn a_post_in_a_channel_needs_no_thread_and_no_issue_from_any_trigger() {
        let step = node("post", "Post", NodeKind::PostInChannel { channel: "engg-chat".into(), text: "hi".into() });
        let by = By::Anyone;
        let scope = LinearScope::default;
        let watches = [
            Watch::LinearLabel { label: "bug".into() },
            Watch::SlackMention { channel: "support".into() },
            Watch::SlackMessage { channel: "support".into(), apps: false },
            Watch::Called,
            Watch::Manual,
            Watch::LinearStatus { from: String::new(), to: "Done".into(), scope: scope(), by: by.clone() },
            Watch::LinearAssigned { to: crate::connectors::Assignee::Anyone, scope: scope(), by },
            Watch::Schedule { schedule: crate::schedule::Schedule::Cron { expr: "0 9 * * *".into() }, tz: "UTC".into() },
            Watch::Observability { source: ObservabilitySource::Posthog { project: String::new() } },
            Watch::GithubIssue { repo: "acme/app".into(), label: String::new() },
            Watch::GithubPr { repo: "acme/app".into(), on: crate::github::PrEvent::ChecksFailed, base: String::new(), label: String::new(), drafts: false, forks: false },
        ];
        for watch in watches {
            let trigger = node("trigger", "Start", NodeKind::Trigger { watch: watch.clone() });
            let graph = Graph { nodes: vec![trigger, step.clone()], edges: vec![edge("trigger", "out", "post")] };
            assert_eq!(graph.validate(&|_| false, &BTreeSet::new()), Ok(()), "{watch:?}");
        }
    }

    #[test]
    fn a_post_in_a_channel_reads_and_writes_its_two_fields() {
        let json = serde_json::json!({ "type": "post-in-channel", "channel": "#engg-chat", "text": "{{vars.slack_message}}" });
        let kind = NodeKind::PostInChannel { channel: "#engg-chat".into(), text: "{{vars.slack_message}}".into() };
        assert_eq!(serde_json::from_value::<NodeKind>(json.clone()).unwrap(), kind);
        assert_eq!(serde_json::to_value(&kind).unwrap(), json);
        let blank: NodeKind = serde_json::from_value(serde_json::json!({ "type": "post-in-channel" })).unwrap();
        assert_eq!(blank, NodeKind::PostInChannel { channel: String::new(), text: String::new() });
        assert_eq!(blank.ports(), vec![Port { id: PortId("out".into()), label: "out".into() }]);
    }

    #[test]
    fn a_github_issue_trigger_refuses_linear_and_slack_steps_and_accepts_classify_switch_session() {
        let trigger = node("trigger", "Start", NodeKind::Trigger { watch: Watch::GithubIssue { repo: "acme/app".into(), label: "bug".into() } });
        let ask = node("ask", "Ask", classify(None, &[("yes", "Yes"), ("no", "No")], Gate::Direct, Fallback::None));
        let switch = node("sw", "Switch", switch_kind("ask", "kind", &[("no", "no")]));
        let stop = node("stop", "Stop", NodeKind::Stop);
        let session = node("session", "Session", NodeKind::Session(SessionSetup::default()));
        let ok = Graph {
            nodes: vec![trigger.clone(), ask, switch, stop, session],
            edges: vec![edge("trigger", "out", "ask"), edge("ask", "out", "sw"), edge("sw", "no", "stop"), edge("sw", "out", "session")],
        };
        let none = BTreeSet::new();
        assert_eq!(ok.validate(&|_| false, &none), Ok(()));

        let steps = [
            ("Reply", NodeKind::Reply { text: String::new() }),
            ("Page", NodeKind::Page { group: "@oncall".into() }),
            ("File", NodeKind::FileIssue { team: String::new(), label: String::new(), assignee: String::new(), title: String::new(), description: String::new() }),
            ("Take", NodeKind::TakeIssue { issue: String::new() }),
            ("Move", NodeKind::MoveColumn { column: "Done".into() }),
            ("Picked", NodeKind::StagePicked),
        ];
        for (name, kind) in steps {
            let graph = Graph { nodes: vec![trigger.clone(), node("step", name, kind)], edges: vec![edge("trigger", "out", "step")] };
            assert_eq!(
                graph.validate(&|_| false, &none),
                Err(format!("\"{name}\" needs a Slack thread or a Linear issue, which a GitHub issue trigger does not give it"))
            );
        }
    }

    #[test]
    fn a_github_pr_trigger_refuses_linear_and_slack_steps_and_accepts_classify_switch_session() {
        let none = BTreeSet::new();
        let trigger = node(
            "trigger",
            "Start",
            NodeKind::Trigger {
                watch: Watch::GithubPr { repo: "acme/app".into(), on: crate::github::PrEvent::ChecksFailed, base: "main".into(), label: String::new(), drafts: false, forks: false },
            },
        );
        let ask = node("ask", "Ask", classify(None, &[("yes", "Yes"), ("no", "No")], Gate::Direct, Fallback::None));
        let switch = node("sw", "Switch", switch_kind("ask", "kind", &[("no", "no")]));
        let stop = node("stop", "Stop", NodeKind::Stop);
        let session = node("session", "Session", NodeKind::Session(SessionSetup::default()));
        let ok = Graph {
            nodes: vec![trigger.clone(), ask, switch, stop, session],
            edges: vec![edge("trigger", "out", "ask"), edge("ask", "out", "sw"), edge("sw", "no", "stop"), edge("sw", "out", "session")],
        };
        assert_eq!(ok.validate(&|_| false, &none), Ok(()));

        let steps = [
            ("Reply", NodeKind::Reply { text: String::new() }),
            ("Page", NodeKind::Page { group: "@oncall".into() }),
            ("File", NodeKind::FileIssue { team: String::new(), label: String::new(), assignee: String::new(), title: String::new(), description: String::new() }),
            ("Take", NodeKind::TakeIssue { issue: String::new() }),
            ("Move", NodeKind::MoveColumn { column: "Done".into() }),
            ("Picked", NodeKind::StagePicked),
        ];
        for (name, kind) in steps {
            let graph = Graph { nodes: vec![trigger.clone(), node("step", name, kind)], edges: vec![edge("trigger", "out", "step")] };
            assert_eq!(
                graph.validate(&|_| false, &none),
                Err(format!("\"{name}\" needs a Slack thread or a Linear issue, which a GitHub pull request trigger does not give it"))
            );
        }
    }

    fn switch_kind(classify_id: &str, question: &str, cases: &[(&str, &str)]) -> NodeKind {
        NodeKind::Switch(Switch {
            classify: NodeId(classify_id.into()),
            question: question.into(),
            value: String::new(),
            cases: cases.iter().map(|(id, equals)| Case { id: PortId((*id).into()), equals: (*equals).into() }).collect(),
        })
    }

    #[test]
    fn a_switch_must_name_a_question_on_a_classify() {
        let none = BTreeSet::new();
        let trigger = node("trigger", "Start", NodeKind::Trigger { watch: Watch::Called });
        let ask = node("ask", "Ask", classify(None, &[("bug", "Bug")], Gate::Direct, Fallback::None));
        let stop = node("stop", "Stop", NodeKind::Stop);
        let switch = node("s", "Stops", switch_kind("ask", "kind", &[("bug", "bug")]));
        let ok = Graph {
            nodes: vec![trigger.clone(), ask.clone(), switch.clone(), stop.clone()],
            edges: vec![edge("trigger", "out", "ask"), edge("ask", "out", "s"), edge("s", "bug", "stop")],
        };
        assert_eq!(ok.validate(&|_| false, &none), Ok(()));

        let missing = node("s", "Stops", switch_kind("gone", "kind", &[("bug", "bug")]));
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), ask.clone(), missing], edges: vec![edge("trigger", "out", "ask")] }.validate(&|_| false, &none),
            Err("\"Stops\" switches on \"gone\", which is not a node".into())
        );
        let talk = node("talk", "Talk", NodeKind::Talk { prompt: String::new() });
        let on_talk = node("s", "Stops", switch_kind("talk", "kind", &[("bug", "bug")]));
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), talk, on_talk], edges: vec![edge("trigger", "out", "talk")] }.validate(&|_| false, &none),
            Err("\"Stops\" switches on \"Talk\", which is not a classify".into())
        );
        let wrong = node("s", "Stops", switch_kind("ask", "agent", &[("bug", "bug")]));
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), ask.clone(), wrong], edges: vec![edge("trigger", "out", "ask")] }.validate(&|_| false, &none),
            Err("\"Stops\" switches on \"agent\", which \"Ask\" does not ask".into())
        );
        let repeated = node("s", "Stops", switch_kind("ask", "kind", &[("bug", "bug"), ("bug", "other")]));
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), ask.clone(), repeated], edges: vec![edge("trigger", "out", "ask")] }.validate(&|_| false, &none),
            Err("\"Stops\" repeats the port \"bug\"".into())
        );
        let otherwise = node("s", "Stops", switch_kind("ask", "kind", &[("out", "bug")]));
        assert_eq!(
            Graph { nodes: vec![trigger, ask, otherwise], edges: vec![] }.validate(&|_| false, &none),
            Err("\"Stops\" uses the port \"out\", which is the otherwise port".into())
        );
    }

    #[test]
    fn join_defaults_and_watch_capabilities() {
        let parsed: NodeKind = serde_json::from_str(r#"{"type":"join"}"#).unwrap();
        assert_eq!(parsed, NodeKind::Join(Join { match_by: JoinMatch::Auto, window_minutes: 60 }));
        assert_eq!(Join::default(), Join { match_by: JoinMatch::Auto, window_minutes: 60 });

        let label = Watch::LinearLabel { label: "bug".into() };
        assert!(label.is_linear() && label.provides_issue() && !label.is_slack() && !label.provides_thread());
        let status = Watch::LinearStatus { from: String::new(), to: "Todo".into(), scope: LinearScope::default(), by: By::Anyone };
        assert!(status.is_linear() && status.provides_issue());
        let assigned = Watch::LinearAssigned { to: Assignee::Me, scope: LinearScope::default(), by: By::Anyone };
        assert!(assigned.is_linear() && assigned.provides_issue());
        let mention = Watch::SlackMention { channel: "#ops".into() };
        assert!(mention.is_slack() && mention.provides_thread() && !mention.is_linear() && !mention.provides_issue());
        let msg = Watch::SlackMessage { channel: "#ops".into(), apps: false };
        assert!(msg.is_slack() && msg.provides_thread());
        assert!(Watch::Called.is_slack() && Watch::Called.provides_thread());
        assert!(!Watch::Manual.is_linear() && !Watch::Manual.is_slack());
        let obs = Watch::Observability { source: ObservabilitySource::Posthog { project: String::new() } };
        assert!(!obs.is_linear() && !obs.is_slack() && !obs.provides_issue() && !obs.provides_thread());
    }

    #[test]
    fn multi_trigger_or_and_join_validation_and_helpers() {
        let none = BTreeSet::new();
        let t_label = node("t1", "Bug label", NodeKind::Trigger { watch: Watch::LinearLabel { label: "bug".into() } });
        let t_status = node(
            "t2",
            "Ready",
            NodeKind::Trigger { watch: Watch::LinearStatus { from: String::new(), to: "Ready".into(), scope: LinearScope::default(), by: By::Anyone } },
        );
        let t_slack = node("t3", "Slack", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#ops".into() } });
        let t_obs = node("t4", "PostHog", NodeKind::Trigger { watch: Watch::Observability { source: ObservabilitySource::Posthog { project: String::new() } } });
        let talk = node("talk", "Talk", NodeKind::Talk { prompt: String::new() });
        let mv = node("mv", "Move", NodeKind::MoveColumn { column: "Done".into() });
        let join = node("j1", "Wait all", NodeKind::Join(Join::default()));

        let or_graph = Graph {
            nodes: vec![t_label.clone(), t_slack.clone(), talk.clone()],
            edges: vec![edge("t1", "out", "talk"), edge("t3", "out", "talk")],
        };
        assert_eq!(or_graph.validate(&|_| false, &none), Ok(()));
        assert_eq!(or_graph.triggers().len(), 2);
        assert!(or_graph.is_multi_trigger());
        assert_eq!(or_graph.trigger().id, NodeId("t1".into()));

        // Edge entering second trigger is rejected.
        let bad_edge = Graph {
            nodes: vec![t_label.clone(), t_slack.clone(), talk.clone()],
            edges: vec![edge("t1", "out", "talk"), edge("talk", "out", "t3")],
        };
        assert_eq!(bad_edge.validate(&|_| false, &none), Err("an edge enters the trigger \"Slack\"".into()));

        // Manual alongside another trigger is rejected.
        let manual = node("tm", "Manual", NodeKind::Trigger { watch: Watch::Manual });
        assert!(
            Graph { nodes: vec![t_label.clone(), manual], edges: vec![] }
                .validate(&|_| false, &none)
                .unwrap_err()
                .contains("\"Manual\"")
        );

        // Valid all-Linear join.
        let linear_join = Graph {
            nodes: vec![t_label.clone(), t_status.clone(), join.clone(), mv.clone()],
            edges: vec![edge("t1", "out", "j1"), edge("t2", "out", "j1"), edge("j1", "out", "mv")],
        };
        assert_eq!(linear_join.validate(&|_| false, &none), Ok(()));
        assert!(linear_join.is_multi_trigger());
        assert_eq!(linear_join.join_inputs(&NodeId("j1".into())).len(), 2);
        assert!(linear_join.is_all_linear_join(&NodeId("j1".into())));

        // Mixed join (Observability + Linear -> MoveColumn) is valid and not all-linear.
        let mixed_join = Graph {
            nodes: vec![t_obs.clone(), t_label.clone(), join.clone(), mv.clone()],
            edges: vec![edge("t4", "out", "j1"), edge("t1", "out", "j1"), edge("j1", "out", "mv")],
        };
        assert_eq!(mixed_join.validate(&|_| false, &none), Ok(()));
        assert!(!mixed_join.is_all_linear_join(&NodeId("j1".into())));

        // Join of two Observability triggers reaching MoveColumn is rejected.
        let t_obs2 = node("t5", "PostHog 2", NodeKind::Trigger { watch: Watch::Observability { source: ObservabilitySource::Posthog { project: "2".into() } } });
        let obs_join = Graph {
            nodes: vec![t_obs.clone(), t_obs2, join.clone(), mv.clone()],
            edges: vec![edge("t4", "out", "j1"), edge("t5", "out", "j1"), edge("j1", "out", "mv")],
        };
        assert_eq!(
            obs_join.validate(&|_| false, &none),
            Err("\"Move\" needs a Slack thread or a Linear issue, which an observability trigger does not give it".into())
        );

        // OR branch from Observability reaching MoveColumn is rejected, while Linear -> MoveColumn + Observability -> Talk is valid.
        let mixed_or_ok = Graph {
            nodes: vec![t_obs.clone(), t_label.clone(), talk.clone(), mv.clone()],
            edges: vec![edge("t4", "out", "talk"), edge("t1", "out", "mv")],
        };
        assert_eq!(mixed_or_ok.validate(&|_| false, &none), Ok(()));
        let mixed_or_bad = Graph {
            nodes: vec![t_obs.clone(), t_label.clone(), talk.clone(), mv.clone()],
            edges: vec![edge("t4", "out", "mv"), edge("t1", "out", "talk")],
        };
        assert!(mixed_or_bad.validate(&|_| false, &none).unwrap_err().contains("\"Move\""));

        // Join window bounds.
        for bad_window in [0, 10_081] {
            let bad_join = node("j1", "Wait", NodeKind::Join(Join { match_by: JoinMatch::Auto, window_minutes: bad_window }));
            let g = Graph {
                nodes: vec![t_label.clone(), t_status.clone(), bad_join],
                edges: vec![edge("t1", "out", "j1"), edge("t2", "out", "j1")],
            };
            assert!(g.validate(&|_| false, &none).unwrap_err().contains("\"Wait\""));
        }

        // Join with fewer than 2 inputs, duplicate input, non-trigger input, or Schedule input.
        assert!(
            Graph { nodes: vec![t_label.clone(), join.clone()], edges: vec![edge("t1", "out", "j1")] }
                .validate(&|_| false, &none)
                .unwrap_err()
                .contains("\"Wait all\"")
        );
        assert!(
            Graph { nodes: vec![t_label.clone(), join.clone()], edges: vec![edge("t1", "out", "j1"), edge("t1", "out", "j1")] }
                .validate(&|_| false, &none)
                .unwrap_err()
                .contains("duplicate")
        );
        assert!(
            Graph {
                nodes: vec![t_label.clone(), t_status.clone(), talk.clone(), join.clone()],
                edges: vec![edge("t1", "out", "talk"), edge("talk", "out", "j1"), edge("t2", "out", "j1")],
            }
            .validate(&|_| false, &none)
            .unwrap_err()
            .contains("can only join triggers")
        );
        let t_sched = node(
            "ts",
            "Cron",
            NodeKind::Trigger {
                watch: Watch::Schedule { schedule: crate::schedule::Schedule::Cron { expr: "0 9 * * *".into() }, tz: "UTC".into() },
            },
        );
        assert!(
            Graph { nodes: vec![t_label.clone(), t_sched, join.clone()], edges: vec![edge("t1", "out", "j1"), edge("ts", "out", "j1")] }
                .validate(&|_| false, &none)
                .unwrap_err()
                .contains("cannot join trigger")
        );

        // Slack OR Linear reaching thread-only steps (Reply, Page, FileIssue, TakeIssue) is rejected,
        // while Join(Slack, Linear) -> Reply is accepted.
        let reply = node("rep", "Reply", NodeKind::Reply { text: "ok".into() });
        let file = node("fi", "File", NodeKind::FileIssue { team: "ENG".into(), label: String::new(), assignee: String::new(), title: String::new(), description: String::new() });
        let take = node("tk", "Take", NodeKind::TakeIssue { issue: String::new() });
        let page = node("pg", "Page", NodeKind::Page { group: "@oncall".into() });
        for (step, label) in [(reply.clone(), "\"Reply\""), (file, "\"File\""), (take, "\"Take\""), (page.clone(), "\"Page\"")] {
            let sid = step.id.0.clone();
            let or_graph = Graph {
                nodes: vec![t_slack.clone(), t_label.clone(), step],
                edges: vec![edge("t3", "out", &sid), edge("t1", "out", &sid)],
            };
            let err = or_graph.validate(&|_| false, &none).unwrap_err();
            assert!(err.contains(label) && err.contains("Slack thread"), "expected Slack thread refusal for {label}, got {err}");
        }
        let join_slack_linear = Graph {
            nodes: vec![t_slack, t_label.clone(), join, reply.clone()],
            edges: vec![edge("t3", "out", "j1"), edge("t1", "out", "j1"), edge("j1", "out", "rep")],
        };
        assert_eq!(join_slack_linear.validate(&|_| false, &none), Ok(()));

        // S5: legacy allowance checks both node id and kind, so replacing a legacy Page with a Reply
        // under the same id is still rejected.
        let legacy_linear_page = Graph {
            nodes: vec![t_label.clone(), page],
            edges: vec![edge("t1", "out", "pg")],
        };
        let legacy_set = legacy_linear_page.legacy_thread_steps();
        assert_eq!(legacy_linear_page.validate(&|_| false, &legacy_set), Ok(()));
        let swapped_kind = Graph {
            nodes: vec![t_label, node("pg", "Reply", NodeKind::Reply { text: "hi".into() })],
            edges: vec![edge("t1", "out", "pg")],
        };
        let err = swapped_kind.validate(&|_| false, &legacy_set).unwrap_err();
        assert!(err.contains("\"Reply\"") && err.contains("Slack thread"), "expected kind mismatch refusal, got {err}");
    }
}

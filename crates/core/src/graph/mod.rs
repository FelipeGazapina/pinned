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

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, JsonSchema)]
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
}

/// Invariants, checked by `Graph::validate` at save:
/// - exactly one node is a trigger, and no edge enters it;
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

/// Reads one answer from `classify` and takes the first case that matches, ignoring ASCII case.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Switch {
    pub classify: NodeId,
    pub question: String,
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
            | NodeKind::Page { .. }
            | NodeKind::StagePicked
            | NodeKind::Reply { .. }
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
            NodeKind::Stop => Vec::new(),
            NodeKind::Classify(classify) => classify_ports(classify),
            NodeKind::Switch(switch) => switch_ports(switch),
        }
    }
}

impl NodeKind {
    /// Whether the step acts on the run's Slack thread or Linear issue, which an observability run has neither of.
    fn needs_thread_or_issue(&self) -> bool {
        matches!(
            self,
            NodeKind::Reply { .. } | NodeKind::Page { .. } | NodeKind::FileIssue { .. } | NodeKind::TakeIssue { .. } | NodeKind::MoveColumn { .. } | NodeKind::StagePicked
        )
    }
}

impl Graph {
    /// Checks the invariants on `Graph`. `called` says whether a connector id holds a graph whose
    /// trigger is `Watch::Called`, for `call` targets. Errors name the node, for the editor.
    ///
    /// A cycle that runs through another connector's graph is rejected at save, which can see every
    /// connector. This callback only answers whether one id is a legal call target.
    pub fn validate(&self, called: &dyn Fn(&str) -> bool) -> Result<(), String> {
        let mut ids = BTreeSet::new();
        let mut trigger = None;
        let mut convex = None;
        let mut bunny = None;
        for node in &self.nodes {
            if !ids.insert(node.id.0.clone()) {
                return Err(format!("\"{}\" reuses the id \"{}\"", node.name, node.id.0));
            }
            if matches!(node.kind, NodeKind::Trigger { .. }) && trigger.replace(node).is_some() {
                return Err(format!("\"{}\" is a second trigger", node.name));
            }
            if let NodeKind::ConvexData { tables, .. } = &node.kind {
                if convex.replace(node).is_some() {
                    return Err(format!("\"{}\" is a second Read Convex data step", node.name));
                }
                if tables.as_ref().is_some_and(Vec::is_empty) {
                    return Err(format!("\"{}\" limits Convex to no tables: pick some, or all tables", node.name));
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
        let Some(trigger) = trigger else {
            return Err("a workflow needs a trigger".into());
        };
        if matches!(trigger.kind, NodeKind::Trigger { watch: Watch::Observability { .. } }) {
            if let Some(node) = self.nodes.iter().find(|node| node.kind.needs_thread_or_issue()) {
                return Err(format!("\"{}\" needs a Slack thread or a Linear issue, which an observability trigger does not give it", node.name));
            }
        }
        if matches!(trigger.kind, NodeKind::Trigger { watch: Watch::GithubIssue { .. } }) {
            if let Some(node) = self.nodes.iter().find(|node| node.kind.needs_thread_or_issue()) {
                return Err(format!("\"{}\" needs a Slack thread or a Linear issue, which a GitHub issue trigger does not give it", node.name));
            }
        }
        if matches!(trigger.kind, NodeKind::Trigger { watch: Watch::GithubPr { .. } }) {
            if let Some(node) = self.nodes.iter().find(|node| node.kind.needs_thread_or_issue()) {
                return Err(format!("\"{}\" needs a Slack thread or a Linear issue, which a GitHub pull request trigger does not give it", node.name));
            }
        }
        for edge in &self.edges {
            if edge.to == trigger.id {
                return Err(format!("an edge enters the trigger \"{}\"", trigger.name));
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
        Ok(())
    }

    fn check_switch(&self, node: &Node, switch: &Switch) -> Result<(), String> {
        let Some(target) = self.node(&switch.classify) else {
            return Err(format!("\"{}\" switches on \"{}\", which is not a node", node.name, switch.classify.0));
        };
        let NodeKind::Classify(classify) = &target.kind else {
            return Err(format!("\"{}\" switches on \"{}\", which is not a classify", node.name, target.name));
        };
        if !classify.questions.iter().any(|question| question.name == switch.question) {
            return Err(format!("\"{}\" switches on \"{}\", which \"{}\" does not ask", node.name, switch.question, target.name));
        }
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

    pub fn trigger(&self) -> &Node {
        self.nodes.iter().find(|node| matches!(node.kind, NodeKind::Trigger { .. })).expect("a graph has one trigger")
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
    fn ports_follow_the_node() {
        let error = || Port { id: PortId("error".into()), label: "error".into() };
        let out = || Port { id: PortId("out".into()), label: "out".into() };
        assert_eq!(NodeKind::Talk { prompt: String::new() }.ports(), vec![out(), error()], "a talk continues out, or error when its turn fails");
        assert_eq!(NodeKind::Session(SessionSetup::default()).ports(), vec![out(), error()]);
        assert_eq!(NodeKind::StagePicked.ports(), vec![out()]);
        assert_eq!(NodeKind::Stop.ports(), vec![]);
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
            assert_eq!(graph(kept).validate(&|_| true), Ok(()), "{kept:?}");
        }
        for refused in [" bypassPermissions ", "Plan", "nonsense"] {
            let error = graph(refused).validate(&|_| true).unwrap_err();
            assert!(error.starts_with("\"Fix\"") && error.contains("permission"), "{refused:?}: {error}");
        }
    }

    #[test]
    fn validate_names_the_node() {
        let talk = node("talk", "Talk", NodeKind::Talk { prompt: String::new() });
        let trigger = node("trigger", "Start", NodeKind::Trigger { watch: Watch::Called });
        let ok = Graph { nodes: vec![trigger.clone(), talk.clone()], edges: vec![edge("trigger", "out", "talk")] };
        assert_eq!(ok.validate(&|_| false), Ok(()));

        assert_eq!(Graph { nodes: vec![], edges: vec![] }.validate(&|_| true), Err("a workflow needs a trigger".into()));
        let second = node("again", "Extra", NodeKind::Trigger { watch: Watch::Called });
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), second], edges: vec![] }.validate(&|_| true),
            Err("\"Extra\" is a second trigger".into())
        );
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), talk.clone()], edges: vec![edge("talk", "out", "trigger")] }.validate(&|_| true),
            Err("an edge enters the trigger \"Start\"".into())
        );
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), talk.clone()], edges: vec![edge("missing", "out", "talk")] }.validate(&|_| true),
            Err("an edge leaves \"missing\", which is not a node".into())
        );
        assert_eq!(
            Graph { nodes: vec![trigger.clone()], edges: vec![edge("trigger", "out", "missing")] }.validate(&|_| true),
            Err("\"Start\" connects to \"missing\", which is not a node".into())
        );
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), talk.clone()], edges: vec![edge("talk", "nope", "talk")] }.validate(&|_| true),
            Err("\"Talk\" has no port \"nope\"".into())
        );
        let reused = node("trigger", "Talk", NodeKind::Talk { prompt: String::new() });
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), reused], edges: vec![] }.validate(&|_| true),
            Err("\"Talk\" reuses the id \"trigger\"".into())
        );
        let convex = |id: &str, tables: Option<Vec<String>>| node(id, "Read Convex data", NodeKind::ConvexData { connection: "quick-lemur-789".into(), tables });
        let reads = Graph { nodes: vec![trigger.clone(), convex("c", None), talk.clone()], edges: vec![edge("trigger", "out", "c"), edge("c", "out", "talk")] };
        assert_eq!(reads.validate(&|_| false), Ok(()));
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), convex("c", Some(vec!["invoices".into()])), convex("d", None)], edges: vec![] }.validate(&|_| true),
            Err("\"Read Convex data\" is a second Read Convex data step".into())
        );
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), convex("c", Some(vec![]))], edges: vec![] }.validate(&|_| true),
            Err("\"Read Convex data\" limits Convex to no tables: pick some, or all tables".into())
        );
        let bunny_node = |id: &str, prefix: &str| {
            node(id, "Bunny Storage", NodeKind::BunnyStorage { zone: "media".into(), prefix: prefix.into(), mode: crate::bunny::AccessMode::ReadWrite })
        };
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), bunny_node("b", "reels/"), talk.clone()], edges: vec![edge("trigger", "out", "b"), edge("b", "out", "talk")] }.validate(&|_| false),
            Ok(())
        );
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), bunny_node("b1", "reels/"), bunny_node("b2", "")], edges: vec![] }.validate(&|_| true),
            Err("\"Bunny Storage\" is a second Bunny Storage step".into())
        );
        assert!(
            Graph { nodes: vec![trigger.clone(), bunny_node("b", "../escape")], edges: vec![] }.validate(&|_| true).is_err()
        );
        let call = node("route", "Route", NodeKind::Call { workflow: "gone".into() });
        assert_eq!(
            Graph { nodes: vec![trigger, call], edges: vec![edge("trigger", "out", "route")] }.validate(&|id| id == "kept"),
            Err("\"Route\" calls \"gone\", which is not a called workflow".into())
        );
    }

    #[test]
    fn an_observability_trigger_refuses_steps_that_need_a_thread_or_an_issue() {
        let trigger = node("trigger", "Start", NodeKind::Trigger { watch: Watch::Observability { source: ObservabilitySource::Posthog { project: String::new() } } });
        let talk = node("talk", "Talk", NodeKind::Talk { prompt: String::new() });
        let ok = Graph { nodes: vec![trigger.clone(), talk], edges: vec![edge("trigger", "out", "talk")] };
        assert_eq!(ok.validate(&|_| false), Ok(()));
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
                graph.validate(&|_| false),
                Err(format!("\"{name}\" needs a Slack thread or a Linear issue, which an observability trigger does not give it"))
            );
            let manual = node("trigger", "Start", NodeKind::Trigger { watch: Watch::Manual });
            let elsewhere = Graph { nodes: vec![manual, node("step", name, kind)], edges: vec![edge("trigger", "out", "step")] };
            assert_eq!(elsewhere.validate(&|_| false), Ok(()), "{name} is fine under another trigger");
        }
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
        assert_eq!(ok.validate(&|_| false), Ok(()));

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
                graph.validate(&|_| false),
                Err(format!("\"{name}\" needs a Slack thread or a Linear issue, which a GitHub issue trigger does not give it"))
            );
        }
    }

    #[test]
    fn a_github_pr_trigger_refuses_linear_and_slack_steps_and_accepts_classify_switch_session() {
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
        assert_eq!(ok.validate(&|_| false), Ok(()));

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
                graph.validate(&|_| false),
                Err(format!("\"{name}\" needs a Slack thread or a Linear issue, which a GitHub pull request trigger does not give it"))
            );
        }
    }

    fn switch_kind(classify_id: &str, question: &str, cases: &[(&str, &str)]) -> NodeKind {
        NodeKind::Switch(Switch {
            classify: NodeId(classify_id.into()),
            question: question.into(),
            cases: cases.iter().map(|(id, equals)| Case { id: PortId((*id).into()), equals: (*equals).into() }).collect(),
        })
    }

    #[test]
    fn a_switch_must_name_a_question_on_a_classify() {
        let trigger = node("trigger", "Start", NodeKind::Trigger { watch: Watch::Called });
        let ask = node("ask", "Ask", classify(None, &[("bug", "Bug")], Gate::Direct, Fallback::None));
        let stop = node("stop", "Stop", NodeKind::Stop);
        let switch = node("s", "Stops", switch_kind("ask", "kind", &[("bug", "bug")]));
        let ok = Graph {
            nodes: vec![trigger.clone(), ask.clone(), switch.clone(), stop.clone()],
            edges: vec![edge("trigger", "out", "ask"), edge("ask", "out", "s"), edge("s", "bug", "stop")],
        };
        assert_eq!(ok.validate(&|_| false), Ok(()));

        let missing = node("s", "Stops", switch_kind("gone", "kind", &[("bug", "bug")]));
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), ask.clone(), missing], edges: vec![edge("trigger", "out", "ask")] }.validate(&|_| false),
            Err("\"Stops\" switches on \"gone\", which is not a node".into())
        );
        let talk = node("talk", "Talk", NodeKind::Talk { prompt: String::new() });
        let on_talk = node("s", "Stops", switch_kind("talk", "kind", &[("bug", "bug")]));
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), talk, on_talk], edges: vec![edge("trigger", "out", "talk")] }.validate(&|_| false),
            Err("\"Stops\" switches on \"Talk\", which is not a classify".into())
        );
        let wrong = node("s", "Stops", switch_kind("ask", "agent", &[("bug", "bug")]));
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), ask.clone(), wrong], edges: vec![edge("trigger", "out", "ask")] }.validate(&|_| false),
            Err("\"Stops\" switches on \"agent\", which \"Ask\" does not ask".into())
        );
        let repeated = node("s", "Stops", switch_kind("ask", "kind", &[("bug", "bug"), ("bug", "other")]));
        assert_eq!(
            Graph { nodes: vec![trigger.clone(), ask.clone(), repeated], edges: vec![edge("trigger", "out", "ask")] }.validate(&|_| false),
            Err("\"Stops\" repeats the port \"bug\"".into())
        );
        let otherwise = node("s", "Stops", switch_kind("ask", "kind", &[("out", "bug")]));
        assert_eq!(
            Graph { nodes: vec![trigger, ask, otherwise], edges: vec![] }.validate(&|_| false),
            Err("\"Stops\" uses the port \"out\", which is the otherwise port".into())
        );
    }
}

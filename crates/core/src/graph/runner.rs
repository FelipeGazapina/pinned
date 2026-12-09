//! Walks one run of a graph. Pure: it asks for each side effect as an `Effect`, and the hub
//! performs it and hands the result back with `supply`. The hub stores `Run` after every step, so a
//! restart calls `drive` again and gets the same effect back until it is supplied.
//!
//! One run has one Claude session. The first `talk` opens it; later ones type into it. When the tab
//! is gone the run resumes the same Claude conversation, and when that conversation is gone too it
//! opens a new one seeded with the run's history, so the new session knows everything so far.

use super::{Answers, Classify, Fallback, Gate, Graph, NodeId, NodeKind, PortId, SessionSetup, Switch};
use crate::agent::Subject;
use crate::wire::{WorkflowRun, WorkflowRunClassified, WorkflowRunNode, WorkflowRunSession, WorkflowRunStatus, WorkflowRunStep};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(transparent)]
pub struct RunId(pub String);

/// Every graph the hub holds, by connector id. `call` reads its target here.
pub type Library = BTreeMap<String, Graph>;

/// Why a hub's team refuses a Call step to a workflow that is not one of its on bots.
pub const NOT_AN_ON_BOT: &str = "the called workflow is not an on bot of this team";

/// One execution. Owned by the hub, stored beside `connectors.json`, never sent to apps.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Run {
    pub id: RunId,
    /// The connector whose trigger started the run.
    pub connector: String,
    pub subject: Subject,
    pub status: Status,
    /// The connector whose `talk` opened the session; its settings, env and `followed` are the
    /// session's. Fixed once set.
    pub session_owner: Option<String>,
    pub session: Session,
    /// What has happened so far, in order. The history a new session is seeded with.
    pub log: Vec<Entry>,
    /// The data flowing through the run, as n8n's item: `trigger` holds the input, and each
    /// classify node writes its answers under its name.
    pub context: Value,
    /// The same answers keyed by classify node id, so a switch can branch without another model call.
    #[serde(default)]
    classified: BTreeMap<NodeId, Answers>,
    /// Outermost frame first. The last frame is the graph `drive` is inside.
    stack: Vec<Frame>,
    /// Returned by `drive` until `supply` answers it.
    pending: Option<Effect>,
    /// On a hub's team, the workflows that are on bots: a Call step to any other fails
    /// (`NOT_AN_ON_BOT`). `None` on a person's account. Set before each `drive`, never stored.
    #[serde(skip)]
    pub callable: Option<std::collections::BTreeSet<String>>,
    /// On a hub's team, the reserved run whose place this run's admitted event holds: each of its
    /// sessions opens only in that place (`connectors::Run::reservation`). Stored with the run, so
    /// a hub that restarts keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reservation: Option<String>,
    /// The classify `pending` is asking. `supply` has no library, so the gate travels with the run.
    ready: Option<ReadyClassify>,
    /// Set once a claim has been supplied, so a finished run does not claim twice.
    claimed: bool,
    /// Prompts the pending effect already handed to the live tab, so a replay does not send them again.
    /// Cleared when the effect is supplied, so a later talk with the same text still types.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sent: Vec<String>,
    /// A later mention in a thread whose run already went by, walked down one branch that needs
    /// no session. It never opens one, and replies keep going to the thread's own run.
    #[serde(default, skip_serializing_if = "is_false")]
    pub follow_up: bool,
    /// When the store first saw the run failed. The runner has no clock, so the store stamps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_at: Option<String>,
}

fn is_false(flag: &bool) -> bool {
    !*flag
}

/// One graph the walk is inside. `queue` is the nodes still to run at this depth, front first.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Frame {
    connector: String,
    queue: Vec<NodeId>,
    phase: Phase,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Phase {
    /// Execute `queue`'s front node.
    Enter,
    /// The front node is a talk whose text was sent. `status` is `Waiting`.
    WaitTurn,
    /// The front node finished. Splice this port's targets in front of its siblings.
    Follow(PortId),
    /// The frame above is the called graph. When it pops, follow this node's `out`.
    InCall,
    /// The front node is an approve step, asked at `since` (RFC 3339). `status` is `Waiting` until
    /// a person decides, or `until` (unix seconds) passes. `ask` is the position of the ask in the
    /// run's log, which only grows, so each ask of a run has its own, even within one second.
    WaitApproval {
        since: String,
        until: i64,
        #[serde(default)]
        ask: usize,
    },
}

/// Captured when a classify effect is issued. Port choice reads it on `supply`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct ReadyClassify {
    name: String,
    classify: Classify,
    /// Ports whose branch reaches a `page` before a talk, a call, or a stop.
    paging: Vec<PortId>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Running,
    /// Waiting for the session to end its turn.
    Waiting,
    Done,
    Failed {
        why: String,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Session {
    None,
    /// A tab is running the conversation. `claude` is Claude Code's session id once a hook reported it.
    Live {
        machine: String,
        tab: String,
        claude: Option<String>,
        /// Unix millis when this wait started. A tab list captured earlier cannot end it.
        #[serde(default)]
        since: u64,
        /// A Working frame arrived after `since`.
        #[serde(default)]
        saw_working: bool,
        /// This wait follows a typed message, so a Done still showing from the previous turn does not end it.
        #[serde(default)]
        await_working: bool,
    },
    /// The tab is gone. The next `talk` resumes `claude`, or opens a seeded session when it is None.
    Detached {
        claude: Option<String>,
    },
}

/// One thing that happened, for the log and for seeding a new session.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Entry {
    /// RFC 3339.
    pub at: String,
    /// The connector whose graph holds `node`; differs from `Run.connector` inside a `call`.
    pub connector: String,
    pub node: NodeId,
    pub what: Value,
}

/// A side effect the hub performs. Every effect is safe to perform twice.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum Effect {
    /// Mark the subject handled on `connector`, so the poll does not start a second run.
    Claim {
        connector: String,
        key: String,
    },
    Classify {
        connector: String,
        node: NodeId,
        input: String,
    },
    Page {
        connector: String,
        group: String,
    },
    StagePicked {
        connector: String,
    },
    /// Post `text` in the run's Slack thread.
    Reply {
        connector: String,
        text: String,
    },
    /// Post `text` as a new message in the Slack channel `channel`.
    PostInChannel {
        connector: String,
        channel: String,
        text: String,
    },
    /// File a Linear issue for the run's Slack thread.
    FileIssue {
        connector: String,
        team: String,
        label: String,
        assignee: String,
        title: String,
        description: String,
    },
    /// Work the run's Slack thread on an existing issue.
    TakeIssue {
        connector: String,
        issue: String,
    },
    /// Move the run's Linear issue to the named column.
    MoveColumn {
        connector: String,
        column: String,
    },
    /// Open the session with `owner`'s settings overlaid with `session`: the first session step's
    /// own setup. `prompt` is the owner's usual opening prompt plus the step's text, and, when
    /// `seeded`, the run's history.
    Open {
        owner: String,
        prompt: String,
        seeded: bool,
        session: SessionSetup,
    },
    /// Reopen the tab on `claude --resume <claude>`, then type `text`.
    Resume {
        owner: String,
        claude: String,
        text: String,
    },
    /// Type into the live tab.
    Type {
        text: String,
    },
    /// Ask a person to approve the run going on, with `text` filled from the run. Supplied once
    /// the ask is out; the run then waits for `Wake::Decided`, at most `timeout_minutes`.
    Ask {
        connector: String,
        text: String,
        timeout_minutes: u32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Supplied {
    Done,
    Classified(Answers),
    Opened {
        machine: String,
        tab: String,
    },
    /// `claude --resume` found no conversation; the runner opens a seeded session next.
    NoConversation,
    /// Another connector already holds the subject. The run ends without a session.
    Held { why: String },
    Failed(String),
}

/// News from outside the run that it may be waiting for.
#[derive(Clone, Debug, PartialEq)]
pub enum Wake {
    /// The tab's status went done or failed. `claude` is the id a hook reported, if any.
    TurnEnded {
        claude: Option<String>,
        /// The turn failed. `error_to` carries the waited talk or session node's error-port
        /// targets, resolved where the library is at hand, so the walk takes them instead of `out`.
        failed: bool,
        error_to: Vec<NodeId>,
    },
    TabGone,
    /// The box the run's session ran in ended before the run did. The run fails with `why`, and
    /// nothing reopens its session.
    BoxEnded { why: String },
    /// A person decided the approve step `node` the run waits on, or its time ran out.
    Decided { node: NodeId, decision: Decision },
}

/// How an approve step ended, and so which of its ports the walk takes.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Decision {
    Approved,
    Rejected,
    Expired,
}

impl Decision {
    fn port(self) -> PortId {
        PortId(match self {
            Decision::Approved => PortId::OUT,
            Decision::Rejected => PortId::REJECTED,
            Decision::Expired => PortId::EXPIRED,
        }
        .into())
    }
}

/// The approve step a run waits on: where, since when, and until when (unix seconds).
#[derive(Clone, Debug, PartialEq)]
pub struct Awaiting {
    pub connector: String,
    pub node: NodeId,
    pub since: String,
    pub until: i64,
    /// Names this ask among the run's asks: `Phase::WaitApproval::ask`.
    pub ask: usize,
}

/// The approve step `run` waits on, if it waits on one.
pub fn awaiting_approval(run: &Run) -> Option<Awaiting> {
    if run.status != Status::Waiting {
        return None;
    }
    let frame = run.stack.last()?;
    let Phase::WaitApproval { since, until, ask } = &frame.phase else { return None };
    Some(Awaiting { connector: frame.connector.clone(), node: frame.queue.first()?.clone(), since: since.clone(), until: *until, ask: *ask })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Drive {
    /// Perform this, then `supply` the result.
    Act(Effect),
    /// Store the run and wait for a `Wake`.
    Park,
    Done,
}

impl Run {
    /// What the classify node `node` answered in this run, with the decision model's pick.
    pub fn answers(&self, node: &NodeId) -> Option<&Answers> {
        self.classified.get(node)
    }

    /// Every classify answer in walk order, flattened to question names, for templates.
    pub fn classified_answers(&self) -> Vec<(String, String)> {
        self.classified.values().flat_map(|answers| answers.answers.clone()).collect()
    }
}

fn blank_run(connector: &str, subject: Subject, input: Value, at: &str) -> Run {
    Run {
        callable: None,
        reservation: None,
        id: RunId(format!("{connector}:{}:{at}", subject_key(&subject))),
        connector: connector.to_owned(),
        subject,
        status: Status::Running,
        session_owner: None,
        session: Session::None,
        log: Vec::new(),
        context: json!({ "trigger": input }),
        classified: BTreeMap::new(),
        stack: Vec::new(),
        pending: None,
        ready: None,
        claimed: false,
        sent: Vec::new(),
        follow_up: false,
        failed_at: None,
    }
}

/// Starts a run at `entry` (a trigger or join node) of `library[connector]`. `input` is the
/// trigger's text: the Linear issue, Slack message, or joined trigger payload, which goes into
/// `context.trigger` and the first log entry.
pub fn start_at(library: &Library, connector: &str, entry: NodeId, subject: Subject, input: Value, at: &str) -> Run {
    let mut run = blank_run(connector, subject, input, at);
    let Some(graph) = library.get(connector) else {
        return failed(run, format!("workflow {connector:?} has no graph"));
    };
    let Some(node) = graph.node(&entry) else {
        return failed(run, format!("node {} is not in workflow {connector:?}", entry.0));
    };
    if !matches!(node.kind, NodeKind::Trigger { .. } | NodeKind::Join(_)) {
        return failed(run, format!("node {} in workflow {connector:?} is not a trigger or join", entry.0));
    }
    let mut targets = targets_of(graph, &entry, &out_port());
    if matches!(node.kind, NodeKind::Trigger { .. }) {
        targets.retain(|id| !matches!(graph.node(id).map(|n| &n.kind), Some(NodeKind::Join(_))));
    }
    run.log.push(Entry {
        at: at.to_owned(),
        connector: connector.to_owned(),
        node: entry,
        what: run.context["trigger"].clone(),
    });
    run.stack.push(Frame {
        connector: connector.to_owned(),
        queue: targets,
        phase: Phase::Enter,
    });
    run
}

/// Starts a run at the first trigger of `library[connector]`. `input` is the trigger's text: the
/// Linear issue or the Slack message, which goes into `context.trigger` and the first log entry.
pub fn start(library: &Library, connector: &str, subject: Subject, input: Value, at: &str) -> Run {
    let Some(graph) = library.get(connector) else {
        return failed(blank_run(connector, subject, input, at), format!("workflow {connector:?} has no graph"));
    };
    let Some(trigger) = graph
        .nodes
        .iter()
        .find(|node| matches!(node.kind, NodeKind::Trigger { .. }))
    else {
        return failed(blank_run(connector, subject, input, at), format!("workflow {connector:?} has no trigger"));
    };
    start_at(library, connector, trigger.id.clone(), subject, input, at)
}

/// The next step. Returns the same `Act` until `supply` answers it.
pub fn drive(run: &mut Run, library: &Library) -> Drive {
    if let Some(effect) = run.pending.clone() {
        return Drive::Act(effect);
    }
    match run.status {
        Status::Done | Status::Failed { .. } => return Drive::Done,
        Status::Waiting => return Drive::Park,
        Status::Running => {}
    }
    for _ in 0..10_000 {
        pop_finished(&mut run.stack);
        if run.stack.is_empty() {
            return finish(run);
        }
        let phase = run.stack.last().expect("frame").phase.clone();
        match phase {
            Phase::WaitTurn | Phase::WaitApproval { .. } => {
                run.status = Status::Waiting;
                return Drive::Park;
            }
            Phase::Follow(port) => {
                if let Err(why) = follow(run, library, &port) {
                    return fail(run, why);
                }
            }
            Phase::InCall => return fail(run, "a call is missing its workflow frame".into()),
            Phase::Enter => match step(run, library) {
                Next::Cont => {}
                Next::Act(effect) => return issue(run, effect),
                Next::Fail(why) => return fail(run, why),
            },
        }
    }
    fail(run, "the walk did not end".into())
}

pub fn supply(run: &mut Run, supplied: Supplied, at: &str) {
    if matches!(run.status, Status::Done | Status::Failed { .. }) {
        return;
    }
    let Some(effect) = run.pending.take() else {
        return;
    };
    run.sent.clear();
    let ready = run.ready.take();
    if let Supplied::Failed(why) = supplied {
        fail_status(run, why);
        return;
    }
    if let Err(why) = apply(run, effect, ready, supplied, at) {
        fail_status(run, why);
    }
}

pub fn push(run: &mut Run, wake: Wake, at: &str) {
    if matches!(run.status, Status::Done | Status::Failed { .. }) {
        return;
    }
    match wake {
        Wake::TabGone => detach(run, at),
        Wake::TurnEnded { claude, failed, error_to } => turn_ended(run, claude, failed, error_to),
        Wake::BoxEnded { why } => box_ended(run, why, at),
        Wake::Decided { node, decision } => decided(run, &node, decision, at),
    }
}

/// The text a new session is seeded with: the run's log and context as JSON, said plainly.
pub fn history(run: &Run) -> String {
    // `serde_json` writes U+2028, U+2029 and U+0085 raw inside a string, and `pinned_lines` reads
    // all three as line breaks, so the log and context hold them as JSON escapes (the same value).
    let body = serde_json::to_string(&json!({ "log": &run.log, "context": &run.context }))
        .unwrap_or_else(|_| "{}".into())
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
        .replace('\u{85}', "\\u0085");
    format!("This session continues a run that already happened. Everything that happened so far is in this JSON.\n{body}")
}

/// What an app sees of `run` (`workflow_runs`): its trigger, answers, session and log, with no walk
/// state. Names come from the graphs in `library` and the workflow `names` as they are now.
pub fn view(run: &Run, library: &Library, names: &BTreeMap<String, String>) -> WorkflowRun {
    let named = |workflow: &str, node: &NodeId| WorkflowRunNode {
        workflow: workflow.to_owned(),
        node: node.0.clone(),
        name: library.get(workflow).and_then(|graph| graph.node(node)).map(|found| found.name.clone()).unwrap_or_default(),
    };
    // A classify inside a called workflow logs under that workflow, and `classified` keeps no workflow.
    let workflow_of = |id: &NodeId| run.log.iter().rev().find(|entry| entry.node == *id).map_or(run.connector.as_str(), |entry| entry.connector.as_str());
    let (status, why) = match &run.status {
        Status::Running => (WorkflowRunStatus::Running, None),
        Status::Waiting => (WorkflowRunStatus::Waiting, None),
        Status::Done => (WorkflowRunStatus::Done, None),
        Status::Failed { why } => (WorkflowRunStatus::Failed, Some(why.clone())),
    };
    let live = matches!(run.status, Status::Running | Status::Waiting);
    WorkflowRun {
        id: run.id.0.clone(),
        workflow: run.connector.clone(),
        workflow_name: names.get(&run.connector).cloned().unwrap_or_else(|| run.connector.clone()),
        subject: run.subject.clone(),
        status,
        why,
        started_at: run.log.first().map(|entry| entry.at.clone()),
        last_step_at: run.log.last().map(|entry| entry.at.clone()),
        trigger: run.context.get("trigger").cloned().unwrap_or(Value::Null),
        classified: run
            .classified
            .iter()
            .map(|(id, answers)| WorkflowRunClassified { node: id.0.clone(), name: named(workflow_of(id), id).name, answers: answers.answers.clone() })
            .collect(),
        session: match &run.session {
            Session::None => WorkflowRunSession::None,
            Session::Live { machine, tab, claude, .. } => WorkflowRunSession::Live { machine: machine.clone(), tab: tab.clone(), claude: claude.clone() },
            Session::Detached { claude } => WorkflowRunSession::Detached { claude: claude.clone() },
        },
        steps: run
            .log
            .iter()
            .map(|entry| {
                let step = named(&entry.connector, &entry.node);
                WorkflowRunStep { at: entry.at.clone(), workflow: step.workflow, node: step.node, name: step.name, what: entry.what.clone() }
            })
            .collect(),
        waiting_on: front(run).ok().filter(|_| live).map(|(workflow, id)| named(&workflow, &id)),
    }
}

/// The port a classify node takes for `answers`. Pure; `pages(port)` says whether that port's
/// branch pages a group before it reaches a talk, a call or a stop.
pub fn port_for(classify: &Classify, answers: &Answers, pages: &dyn Fn(&PortId) -> bool) -> PortId {
    match pick_port(classify, answers, pages) {
        Ok(port) => port,
        Err(PickStop::Branch(_)) => PortId(String::new()),
        Err(PickStop::Run(_)) => nowhere_port(),
    }
}

/// The classify a trigger leads straight to, when it branches: the step that sorts what came in.
/// A later mention in the thread is sorted by it too.
pub fn routing_classify(library: &Library, connector: &str) -> Option<(NodeId, Classify)> {
    let graph = library.get(connector)?;
    let trigger = graph.nodes.iter().find(|node| matches!(node.kind, NodeKind::Trigger { .. }))?;
    let targets = targets_of(graph, &trigger.id, &out_port());
    let [first] = targets.as_slice() else { return None };
    match &graph.node(first)?.kind {
        NodeKind::Classify(classify) if classify.branch_on.is_some() => Some((first.clone(), classify.clone())),
        _ => None,
    }
}

/// The port `answers` take out of the classify `node`, paging the way a run would.
pub fn classify_port(library: &Library, connector: &str, node: &NodeId, classify: &Classify, answers: &Answers) -> PortId {
    port_for(classify, answers, &|port| branch_pages(library, connector, node, port))
}

/// How many talk and session steps `connector`'s graph holds, counting a called graph's again at
/// each call step. The first a run walks opens its session, and every later one reaches that
/// session again: it types into it, or opens it anew when its tab or conversation is gone. A call
/// back into a graph already being counted adds nothing; the save refuses that cycle anyway.
pub fn session_steps(library: &Library, connector: &str) -> usize {
    fn count(library: &Library, connector: &str, counting: &mut Vec<String>) -> usize {
        let Some(graph) = library.get(connector).filter(|_| !counting.iter().any(|c| c == connector)) else {
            return 0;
        };
        counting.push(connector.to_owned());
        let steps = graph
            .nodes
            .iter()
            .map(|node| match &node.kind {
                NodeKind::Talk { .. } | NodeKind::Session(_) => 1,
                NodeKind::Call { workflow } => count(library, workflow, counting),
                _ => 0,
            })
            .sum();
        counting.pop();
        steps
    }
    count(library, connector, &mut Vec::new())
}

/// Whether the branch out of `port` acts on its own, hub-side: it reaches a reply, a post in a
/// channel, a file-issue or a page, and no talk, session or call, which would need the thread's session.
pub fn branch_without_session(library: &Library, connector: &str, from: &NodeId, port: &PortId) -> bool {
    let Some(graph) = library.get(connector) else {
        return false;
    };
    let (mut acts, mut seen) = (false, BTreeSet::new());
    let mut todo = targets_of(graph, from, port);
    while let Some(id) = todo.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(node) = graph.node(&id) else { return false };
        match &node.kind {
            NodeKind::Talk { .. } | NodeKind::Session(_) | NodeKind::Call { .. } | NodeKind::Trigger { .. } | NodeKind::Approve { .. } => return false,
            NodeKind::Reply { .. } | NodeKind::PostInChannel { .. } | NodeKind::FileIssue { .. } | NodeKind::Page { .. } => acts = true,
            NodeKind::Stop
            | NodeKind::Join(_)
            | NodeKind::StagePicked
            | NodeKind::TakeIssue { .. }
            | NodeKind::MoveColumn { .. }
            | NodeKind::Proof
            | NodeKind::ConvexData { .. }
            | NodeKind::BunnyStorage { .. }
            | NodeKind::Classify(_)
            | NodeKind::Switch(_) => {}
        }
        todo.extend(node.kind.ports().iter().flat_map(|port| targets_of(graph, &id, &port.id)));
    }
    acts
}

/// Whether the branch out of `port` files an issue after talking to the thread's session: it
/// reaches a file-issue and a session or talk step, and no call, which may open a session of its
/// own. A follow-up walks such a branch in the session the thread already has.
pub fn branch_files_in_session(library: &Library, connector: &str, from: &NodeId, port: &PortId) -> bool {
    let Some(graph) = library.get(connector) else {
        return false;
    };
    let (mut files, mut talks, mut seen) = (false, false, BTreeSet::new());
    let mut todo = targets_of(graph, from, port);
    while let Some(id) = todo.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(node) = graph.node(&id) else { return false };
        match &node.kind {
            NodeKind::Call { .. } | NodeKind::Trigger { .. } => return false,
            NodeKind::Talk { .. } | NodeKind::Session(_) => talks = true,
            NodeKind::FileIssue { .. } => files = true,
            _ => {}
        }
        todo.extend(node.kind.ports().iter().flat_map(|port| targets_of(graph, &id, &port.id)));
    }
    files && talks
}

/// A follow-up run of `connector`'s graph for a later mention `input` in the thread `subject`,
/// already past its routing classify with `answers`. The thread was claimed by its first run.
pub fn start_follow_up(library: &Library, connector: &str, subject: Subject, input: Value, answers: Answers, at: &str) -> Run {
    let mut run = start(library, connector, subject, input, at);
    run.id = RunId(format!("{}:follow-up", run.id.0));
    run.follow_up = true;
    run.claimed = true;
    match drive(&mut run, library) {
        Drive::Act(Effect::Classify { .. }) => supply(&mut run, Supplied::Classified(answers), at),
        Drive::Act(effect) => fail_status(&mut run, format!("a follow-up starts at its classify, not a {} step", effect_name(&effect))),
        Drive::Park | Drive::Done => {}
    }
    run
}

enum Next {
    Cont,
    Act(Effect),
    Fail(String),
}

enum PickStop {
    /// End this branch and record `why`. The run continues with the next sibling.
    Branch(String),
    /// The classify result cannot be applied.
    Run(String),
}

fn step(run: &mut Run, library: &Library) -> Next {
    run.ready = None;
    let (connector, node_id) = match front(run) {
        Ok(front) => front,
        Err(why) => return Next::Fail(why),
    };
    let (name, port_ids, kind) = {
        let Some(graph) = library.get(&connector) else {
            return Next::Fail(format!("workflow {connector:?} has no graph"));
        };
        let Some(node) = graph.node(&node_id) else {
            return Next::Fail(format!(
                "node {} is not in workflow {connector:?}",
                node_id.0
            ));
        };
        let port_ids: Vec<PortId> = node.kind.ports().into_iter().map(|port| port.id).collect();
        (node.name.clone(), port_ids, node.kind.clone())
    };
    match kind {
        NodeKind::Trigger { .. } => Next::Fail(format!(
            "the walk entered trigger {} in workflow {connector:?}",
            node_id.0
        )),
        NodeKind::Join(_) => {
            let at = stamped(run);
            record(run, &connector, &node_id, json!({ "join": true }), &at);
            if let Some(frame) = run.stack.last_mut() {
                frame.phase = Phase::Follow(out_port());
            }
            Next::Cont
        }
        NodeKind::Stop => {
            let at = stamped(run);
            record(run, &connector, &node_id, json!({ "stop": true }), &at);
            drop_front(run);
            Next::Cont
        }
        NodeKind::Page { group } => Next::Act(Effect::Page { connector, group }),
        NodeKind::StagePicked => Next::Act(Effect::StagePicked { connector }),
        NodeKind::Reply { text } => Next::Act(Effect::Reply { connector, text }),
        NodeKind::PostInChannel { channel, text } => Next::Act(Effect::PostInChannel { connector, channel, text }),
        NodeKind::FileIssue { team, label, assignee, title, description } => Next::Act(Effect::FileIssue {
            connector,
            team,
            label,
            assignee,
            title,
            description,
        }),
        NodeKind::TakeIssue { issue } => Next::Act(Effect::TakeIssue { connector, issue }),
        NodeKind::MoveColumn { column } => Next::Act(Effect::MoveColumn { connector, column }),
        NodeKind::Proof => {
            let at = stamped(run);
            record(run, &connector, &node_id, json!({ "proof": true }), &at);
            if let Some(frame) = run.stack.last_mut() {
                frame.phase = Phase::Follow(out_port());
            }
            Next::Cont
        }
        NodeKind::ConvexData { connection, .. } => {
            let at = stamped(run);
            record(run, &connector, &node_id, json!({ "convex": connection }), &at);
            if let Some(frame) = run.stack.last_mut() {
                frame.phase = Phase::Follow(out_port());
            }
            Next::Cont
        }
        NodeKind::BunnyStorage { zone, prefix, mode } => {
            let at = stamped(run);
            record(run, &connector, &node_id, json!({ "bunny": { "zone": zone, "prefix": prefix, "mode": mode } }), &at);
            if let Some(frame) = run.stack.last_mut() {
                frame.phase = Phase::Follow(out_port());
            }
            Next::Cont
        }
        NodeKind::Talk { prompt } => match talk_effect(run, &connector, &prompt, &SessionSetup::default()) {
            Ok(effect) => Next::Act(effect),
            Err(why) => Next::Fail(why),
        },
        NodeKind::Session(setup) => match talk_effect(run, &connector, &setup.prompt_with_outcomes(), &setup) {
            Ok(effect) => {
                if setup.outcomes.iter().any(|o| !o.trim().is_empty()) {
                    let at = format!("{}@{}", node_id.0, run.log.len());
                    forget_outcome(run, at);
                }
                Next::Act(effect)
            }
            Err(why) => Next::Fail(why),
        },
        NodeKind::Call { workflow } => enter_call(run, library, &connector, &node_id, &workflow),
        NodeKind::Approve { text, timeout_minutes } => Next::Act(Effect::Ask { connector, text, timeout_minutes }),
        NodeKind::Switch(switch) => {
            let (port, why) = switch_port(run, &switch);
            let at = stamped(run);
            let mut what = json!({ "switch": switch.question, "port": port.0 });
            if let Some(why) = why {
                what["why"] = json!(why);
            }
            record(run, &connector, &node_id, what, &at);
            if let Some(frame) = run.stack.last_mut() {
                frame.phase = Phase::Follow(port);
            }
            Next::Cont
        }
        NodeKind::Classify(classify) => {
            let paging = port_ids
                .into_iter()
                .filter(|port| branch_pages(library, &connector, &node_id, port))
                .collect();
            let input = serde_json::to_string(&run.context).unwrap_or_else(|_| "{}".into());
            run.ready = Some(ReadyClassify {
                name,
                classify,
                paging,
            });
            Next::Act(Effect::Classify {
                connector,
                node: node_id,
                input,
            })
        }
    }
}

fn enter_call(
    run: &mut Run,
    library: &Library,
    caller: &str,
    node: &NodeId,
    workflow: &str,
) -> Next {
    if run.stack.iter().any(|frame| frame.connector == workflow) {
        let chain = run
            .stack
            .iter()
            .map(|frame| frame.connector.as_str())
            .collect::<Vec<_>>()
            .join(" -> ");
        return Next::Fail(format!("call to workflow {workflow:?} cycles: it is already on the stack ({chain} -> {workflow})"));
    }
    if run.callable.as_ref().is_some_and(|on| !on.contains(workflow)) {
        return Next::Fail(NOT_AN_ON_BOT.into());
    }
    let Some(graph) = library.get(workflow) else {
        return Next::Fail(format!("call to workflow {workflow:?}, which has no graph"));
    };
    let Some(trigger) = graph
        .nodes
        .iter()
        .find(|node| matches!(node.kind, NodeKind::Trigger { .. }))
    else {
        return Next::Fail(format!("workflow {workflow:?} has no trigger"));
    };
    let targets = targets_of(graph, &trigger.id, &out_port());
    let at = stamped(run);
    record(run, caller, node, json!({ "call": workflow }), &at);
    run.stack.last_mut().expect("caller frame").phase = Phase::InCall;
    run.stack.push(Frame {
        connector: workflow.to_owned(),
        queue: targets,
        phase: Phase::Enter,
    });
    Next::Cont
}

fn talk_effect(run: &mut Run, connector: &str, prompt: &str, session: &SessionSetup) -> Result<Effect, String> {
    if run.follow_up && !matches!(run.session, Session::Live { .. }) {
        return Err("a follow-up in the thread reached a step that needs a session, and the thread's session gets it instead".into());
    }
    if run.session_owner.is_none() {
        run.session_owner = Some(connector.to_owned());
    }
    let owner = run
        .session_owner
        .clone()
        .ok_or_else(|| "a talk has no session owner".to_owned())?;
    let effect = match &run.session {
        Session::None if !run.claimed => Effect::Claim {
            connector: owner,
            key: subject_key(&run.subject),
        },
        Session::None => Effect::Open {
            owner,
            prompt: prompt.to_owned(),
            seeded: false,
            session: session.clone(),
        },
        Session::Live { .. } => Effect::Type {
            text: prompt.to_owned(),
        },
        Session::Detached { claude: Some(id) } => Effect::Resume {
            owner,
            claude: id.clone(),
            text: prompt.to_owned(),
        },
        Session::Detached { claude: None } => Effect::Open {
            owner,
            prompt: seeded_prompt(run, prompt),
            seeded: true,
            session: session.clone(),
        },
    };
    Ok(effect)
}

fn apply(
    run: &mut Run,
    effect: Effect,
    ready: Option<ReadyClassify>,
    supplied: Supplied,
    at: &str,
) -> Result<(), String> {
    match (effect, supplied) {
        (Effect::Claim { .. }, Supplied::Done) => {
            run.claimed = true;
            if run.stack.is_empty() {
                run.status = Status::Done;
            }
            Ok(())
        }
        (Effect::Claim { .. }, Supplied::Held { why }) => {
            if let Ok(node) = front_node(run) {
                let connector = run.stack.last().map(|frame| frame.connector.clone()).unwrap_or_else(|| run.connector.clone());
                record(run, &connector, &node, json!({ "held": why }), at);
            }
            run.claimed = true;
            run.status = Status::Done;
            run.stack.clear();
            Ok(())
        }
        (Effect::Classify { .. }, Supplied::Classified(answers)) => {
            classify_supplied(run, ready, &answers, at)
        }
        (Effect::Page { connector, group }, Supplied::Done) => {
            let node = front_node(run)?;
            record(run, &connector, &node, json!({ "page": group }), at);
            follow_out(run);
            Ok(())
        }
        (Effect::StagePicked { connector }, Supplied::Done) => {
            let node = front_node(run)?;
            record(run, &connector, &node, json!({ "stage": "picked" }), at);
            follow_out(run);
            Ok(())
        }
        (Effect::Reply { connector, text }, Supplied::Done) => {
            let node = front_node(run)?;
            record(run, &connector, &node, json!({ "reply": text }), at);
            follow_out(run);
            Ok(())
        }
        (Effect::PostInChannel { connector, channel, .. }, Supplied::Done) => {
            let node = front_node(run)?;
            record(run, &connector, &node, json!({ "post-in-channel": channel }), at);
            follow_out(run);
            Ok(())
        }
        (Effect::FileIssue { connector, title, .. }, Supplied::Done) => {
            let node = front_node(run)?;
            record(run, &connector, &node, json!({ "file-issue": title }), at);
            follow_out(run);
            Ok(())
        }
        (Effect::TakeIssue { connector, issue }, Supplied::Done) => {
            let node = front_node(run)?;
            record(run, &connector, &node, json!({ "take-issue": issue }), at);
            follow_out(run);
            Ok(())
        }
        (Effect::Ask { connector, text, timeout_minutes }, Supplied::Done) => {
            let node = front_node(run)?;
            let ask = run.log.len();
            record(run, &connector, &node, json!({ "approval": "asked", "text": text }), at);
            let until = chrono::DateTime::parse_from_rfc3339(at).map_err(|e| format!("the ask came back at {at:?}: {e}"))?.timestamp() + i64::from(timeout_minutes) * 60;
            run.status = Status::Waiting;
            if let Some(frame) = run.stack.last_mut() {
                frame.phase = Phase::WaitApproval { since: at.to_owned(), until, ask };
            }
            Ok(())
        }
        (Effect::MoveColumn { connector, column }, Supplied::Done) => {
            let node = front_node(run)?;
            record(run, &connector, &node, json!({ "move": column }), at);
            follow_out(run);
            Ok(())
        }
        (
            effect @ (Effect::Open { .. } | Effect::Type { .. } | Effect::Resume { .. }),
            supplied,
        ) => talk_supplied(run, effect, supplied, at),
        (effect, _) => Err(format!(
            "the result does not answer the outstanding {} effect",
            effect_name(&effect)
        )),
    }
}

fn classify_supplied(
    run: &mut Run,
    ready: Option<ReadyClassify>,
    answers: &Answers,
    at: &str,
) -> Result<(), String> {
    let Some(ready) = ready else {
        return Err("classify came back with nothing to decide".into());
    };
    let node = front_node(run)?;
    run.classified.insert(node.clone(), answers.clone());
    write_answers(run, &ready.name, answers);
    let paging = ready.paging.clone();
    let connector = run.stack.last().expect("frame").connector.clone();
    match pick_port(&ready.classify, answers, &|port| {
        paging.iter().any(|id| id == port)
    }) {
        Ok(port) => {
            record(
                run,
                &connector,
                &node,
                json!({ "answers": answers_value(answers), "port": port.0 }),
                at,
            );
            if let Some(frame) = run.stack.last_mut() {
                frame.phase = Phase::Follow(port);
            }
            Ok(())
        }
        Err(PickStop::Branch(shown)) => {
            let why = format!(
                "classify {:?} answered {shown}, which is not one of its choices",
                ready.name
            );
            record(
                run,
                &connector,
                &node,
                json!({ "answers": answers_value(answers), "stopped": why }),
                at,
            );
            drop_front(run);
            Ok(())
        }
        Err(PickStop::Run(why)) => Err(format!("classify {:?}: {why}", ready.name)),
    }
}

fn talk_supplied(
    run: &mut Run,
    effect: Effect,
    supplied: Supplied,
    at: &str,
) -> Result<(), String> {
    let prompt = own_prompt(run, &effect);
    match (effect, supplied) {
        (Effect::Resume { .. }, Supplied::NoConversation) => {
            run.session = Session::Detached { claude: None };
            if let Some(frame) = run.stack.last_mut() {
                frame.phase = Phase::Enter;
            }
            Ok(())
        }
        (Effect::Open { .. }, Supplied::Opened { machine, tab }) => {
            log_talk(run, &prompt, at)?;
            run.session = Session::Live {
                machine,
                tab,
                claude: None,
                since: 0,
                saw_working: false,
                await_working: false,
            };
            wait_turn(run, false);
            Ok(())
        }
        (Effect::Resume { claude, .. }, Supplied::Opened { machine, tab }) => {
            log_talk(run, &prompt, at)?;
            run.session = Session::Live {
                machine,
                tab,
                claude: Some(claude),
                since: 0,
                saw_working: false,
                await_working: false,
            };
            wait_turn(run, true);
            Ok(())
        }
        (Effect::Type { .. }, Supplied::Done) => {
            log_talk(run, &prompt, at)?;
            wait_turn(run, true);
            Ok(())
        }
        (effect, _) => Err(format!(
            "the result does not answer the outstanding {} effect",
            effect_name(&effect)
        )),
    }
}

fn log_talk(run: &mut Run, prompt: &str, at: &str) -> Result<(), String> {
    let node = front_node(run)?;
    let connector = run.stack.last().expect("frame").connector.clone();
    record(run, &connector, &node, json!({ "talk": prompt }), at);
    Ok(())
}

fn wait_turn(run: &mut Run, await_working: bool) {
    run.status = Status::Waiting;
    if let Session::Live { saw_working, await_working: flag, since, .. } = &mut run.session {
        *saw_working = false;
        *flag = await_working;
        *since = 0;
    }
    if let Some(frame) = run.stack.last_mut() {
        frame.phase = Phase::WaitTurn;
    }
}

/// Whether `text` was already handed to the tab, so a replayed type does not send it again.
pub fn already_sent(run: &Run, text: &str) -> bool {
    run.sent.iter().any(|sent| sent == text)
}

pub fn note_sent(run: &mut Run, text: &str) {
    if !already_sent(run, text) {
        run.sent.push(text.to_owned());
    }
}

pub fn forget_sent(run: &mut Run, text: &str) {
    if let Some(index) = run.sent.iter().rposition(|sent| sent == text) {
        run.sent.remove(index);
    }
}

fn follow_out(run: &mut Run) {
    if let Some(frame) = run.stack.last_mut() {
        frame.phase = Phase::Follow(out_port());
    }
}

/// A session step that asks for an outcome drops the one an earlier step reported, so a switch
/// reads only this step's. `CLEAR_VARS` tells the store, which keeps `vars` over a run's copy:
/// it clears them once per `at`, so a value the session sets after that stays.
fn forget_outcome(run: &mut Run, at: String) {
    if let Some(vars) = run.context.get_mut("vars").and_then(Value::as_object_mut) {
        vars.remove(OUTCOME);
    }
    run.context[CLEAR_VARS] = json!({ "names": [OUTCOME], "at": at });
}

/// The variable a session step with outcomes reports.
pub const OUTCOME: &str = "outcome";
/// The run variables the runner dropped, and the step entry that dropped them.
pub const CLEAR_VARS: &str = "clearVars";
/// The last `CLEAR_VARS` entry the store applied.
pub const CLEARED_VARS: &str = "clearedVars";

fn switch_port(run: &Run, switch: &Switch) -> (PortId, Option<String>) {
    let path = switch.value.trim();
    if !path.is_empty() {
        let Some(value) = crate::connectors::run_value(path, run).filter(|v| !v.trim().is_empty()) else {
            return (out_port(), Some(format!("{path} has no value")));
        };
        return match switch.cases.iter().find(|case| case.equals.trim().eq_ignore_ascii_case(value.trim())) {
            Some(case) => (case.id.clone(), None),
            None => (out_port(), None),
        };
    }
    let unanswered = || {
        (
            out_port(),
            Some(format!(
                "classify \"{}\" has not answered \"{}\"",
                switch.classify.0, switch.question
            )),
        )
    };
    let Some(answers) = run.classified.get(&switch.classify) else {
        return unanswered();
    };
    let Some((_, answer)) = answers.answers.iter().find(|(name, _)| name == &switch.question) else {
        return unanswered();
    };
    match switch
        .cases
        .iter()
        .find(|case| case.equals.eq_ignore_ascii_case(answer))
    {
        Some(case) => (case.id.clone(), None),
        None => (out_port(), None),
    }
}

fn pick_port(
    classify: &Classify,
    answers: &Answers,
    pages: &dyn Fn(&PortId) -> bool,
) -> Result<PortId, PickStop> {
    if classify.branch_on.is_none() {
        return Ok(out_port());
    }
    if let Some(why) = decision_error(classify, answers) {
        return Err(PickStop::Run(why));
    }
    match &classify.gate {
        Gate::Direct => match labeled_port(classify, answers) {
            Some(port) => Ok(port),
            None if matches!(classify.fallback, Fallback::Extra) => Ok(fallback_port()),
            None => Err(PickStop::Branch(shown_answer(classify, answers))),
        },
        Gate::Decide {
            unsure_below,
            page_at,
        } => Ok(decide_port(
            classify,
            answers,
            *unsure_below,
            *page_at,
            pages,
        )),
    }
}

fn labeled_port(classify: &Classify, answers: &Answers) -> Option<PortId> {
    let name = classify.branch_on.as_ref()?;
    let question = classify
        .questions
        .iter()
        .find(|question| &question.name == name)?;
    let answer = answers.answers.iter().find(|(n, _)| n == name)?.1.as_str();
    question
        .choices
        .iter()
        .find(|choice| choice.label.eq_ignore_ascii_case(answer))
        .map(|choice| choice.id.clone())
}

fn shown_answer(classify: &Classify, answers: &Answers) -> String {
    match classify
        .branch_on
        .as_ref()
        .and_then(|name| answers.answers.iter().find(|(n, _)| n == name))
    {
        Some((_, answer)) => format!("{answer:?}"),
        None => "nothing".into(),
    }
}

fn decision_error(classify: &Classify, answers: &Answers) -> Option<String> {
    let Gate::Decide { .. } = &classify.gate else {
        return None;
    };
    let name = classify.branch_on.as_ref()?;
    let Some(question) = classify
        .questions
        .iter()
        .find(|question| &question.name == name)
    else {
        return Some(format!(
            "branches on {name:?}, which is not one of its questions"
        ));
    };
    let choices = question.choices.len();
    let Some(chosen) = &answers.chosen else {
        return Some("decides a port and came back without probabilities".into());
    };
    if chosen.index >= choices || chosen.probabilities.len() < choices {
        return Some(format!(
            "came back with index {} and {} probabilities for {choices} choices",
            chosen.index,
            chosen.probabilities.len()
        ));
    }
    None
}

/// Same branch as `Decide::pick`: an unsure quiet fallback, then a quiet guess or one at
/// `page_at`, then the likeliest quiet choice, else `nowhere`. Ties keep the earlier choice.
fn decide_port(
    classify: &Classify,
    answers: &Answers,
    unsure_below: f64,
    page_at: f64,
    pages: &dyn Fn(&PortId) -> bool,
) -> PortId {
    let Some(question) = classify.branch_on.as_ref().and_then(|name| {
        classify
            .questions
            .iter()
            .find(|question| &question.name == name)
    }) else {
        return nowhere_port();
    };
    let choices = &question.choices;
    let Some(chosen) = &answers.chosen else {
        return nowhere_port();
    };
    if chosen.index >= choices.len() || chosen.probabilities.len() < choices.len() {
        return nowhere_port();
    }
    let likelihood = chosen.probabilities[chosen.index];
    let quiet = |index: usize| !pages(&choices[index].id);
    if let Fallback::Existing { port } = &classify.fallback {
        if let Some(fallback) = choices.iter().position(|choice| &choice.id == port) {
            if quiet(fallback) && likelihood < unsure_below {
                return choices[fallback].id.clone();
            }
        }
    }
    if matches!(classify.fallback, Fallback::Extra)
        && likelihood < unsure_below
        && !pages(&fallback_port())
    {
        return fallback_port();
    }
    if quiet(chosen.index) || likelihood >= page_at {
        return choices[chosen.index].id.clone();
    }
    let best = (0..choices.len())
        .filter(|index| quiet(*index))
        .reduce(|best, index| {
            if chosen.probabilities[index] > chosen.probabilities[best] {
                index
            } else {
                best
            }
        });
    match best {
        Some(index) => choices[index].id.clone(),
        None => nowhere_port(),
    }
}

fn branch_pages(library: &Library, connector: &str, from: &NodeId, port: &PortId) -> bool {
    let Some(graph) = library.get(connector) else {
        return false;
    };
    let mut seen = BTreeSet::new();
    targets_of(graph, from, port)
        .iter()
        .any(|next| path_pages(library, connector, next, &mut seen))
}

fn path_pages(
    library: &Library,
    connector: &str,
    id: &NodeId,
    seen: &mut BTreeSet<(String, NodeId)>,
) -> bool {
    if !seen.insert((connector.to_owned(), id.clone())) {
        return false;
    }
    let next = {
        let Some(graph) = library.get(connector) else {
            return false;
        };
        let Some(node) = graph.node(id) else {
            return false;
        };
        match &node.kind {
            NodeKind::Page { .. } => return true,
            NodeKind::Talk { .. } | NodeKind::Session { .. } | NodeKind::Call { .. } | NodeKind::Stop | NodeKind::Approve { .. } => return false,
            NodeKind::Trigger { .. }
            | NodeKind::Join(_)
            | NodeKind::StagePicked
            | NodeKind::Reply { .. }
            | NodeKind::PostInChannel { .. }
            | NodeKind::FileIssue { .. }
            | NodeKind::TakeIssue { .. }
            | NodeKind::MoveColumn { .. }
            | NodeKind::Proof
            | NodeKind::ConvexData { .. }
            | NodeKind::BunnyStorage { .. }
            | NodeKind::Classify(_)
            | NodeKind::Switch(_) => node
                .kind
                .ports()
                .iter()
                .flat_map(|port| targets_of(graph, &node.id, &port.id))
                .collect::<Vec<_>>(),
        }
    };
    next.iter()
        .any(|next| path_pages(library, connector, next, seen))
}

fn follow(run: &mut Run, library: &Library, port: &PortId) -> Result<(), String> {
    let (connector, node) = front(run)?;
    let graph = library
        .get(&connector)
        .ok_or_else(|| format!("workflow {connector:?} has no graph"))?;
    let targets = targets_of(graph, &node, port);
    splice(run, targets);
    Ok(())
}

fn targets_of(graph: &Graph, from: &NodeId, port: &PortId) -> Vec<NodeId> {
    graph.next(from, port).into_iter().cloned().collect()
}

fn splice(run: &mut Run, targets: Vec<NodeId>) {
    let frame = run.stack.last_mut().expect("frame");
    frame.queue.remove(0);
    for (index, target) in targets.into_iter().enumerate() {
        frame.queue.insert(index, target);
    }
    frame.phase = Phase::Enter;
}

fn drop_front(run: &mut Run) {
    let frame = run.stack.last_mut().expect("frame");
    frame.queue.remove(0);
    frame.phase = Phase::Enter;
}

fn pop_finished(stack: &mut Vec<Frame>) {
    while stack.last().is_some_and(|frame| frame.queue.is_empty()) {
        stack.pop();
        if let Some(parent) = stack.last_mut() {
            if parent.phase == Phase::InCall {
                parent.phase = Phase::Follow(out_port());
            }
        }
    }
}

fn finish(run: &mut Run) -> Drive {
    if !run.claimed && run.session_owner.is_none() {
        let effect = Effect::Claim {
            connector: run.connector.clone(),
            key: subject_key(&run.subject),
        };
        return issue(run, effect);
    }
    run.status = Status::Done;
    Drive::Done
}

fn issue(run: &mut Run, effect: Effect) -> Drive {
    run.pending = Some(effect.clone());
    Drive::Act(effect)
}

fn detach(run: &mut Run, at: &str) {
    let claude = match &run.session {
        Session::Live { claude, .. } => claude.clone(),
        Session::None | Session::Detached { .. } => return,
    };
    if let Ok(node) = front_node(run) {
        let connector = run.stack.last().expect("frame").connector.clone();
        record(
            run,
            &connector,
            &node,
            json!({ "tab": "gone", "claude": claude.clone() }),
            at,
        );
    }
    run.session = Session::Detached { claude };
    if run.status == Status::Waiting && awaiting_approval(run).is_none() {
        run.status = Status::Running;
        if let Some(frame) = run.stack.last_mut() {
            if frame.phase == Phase::WaitTurn {
                frame.phase = Phase::Enter;
            }
        }
    }
}

fn box_ended(run: &mut Run, why: String, at: &str) {
    if let Ok(node) = front_node(run) {
        let connector = run.stack.last().map_or_else(|| run.connector.clone(), |frame| frame.connector.clone());
        record(run, &connector, &node, json!({ "box-ended": why.clone() }), at);
    }
    fail_status(run, why);
}

fn turn_ended(run: &mut Run, claude: Option<String>, failed: bool, error_to: Vec<NodeId>) {
    if let Session::Live { claude: slot, .. } = &mut run.session {
        if claude.is_some() {
            *slot = claude;
        }
    }
    if run.status != Status::Waiting || awaiting_approval(run).is_some() {
        return;
    }
    run.status = Status::Running;
    let waiting = matches!(run.stack.last(), Some(frame) if frame.phase == Phase::WaitTurn);
    if !waiting {
        return;
    }
    if failed && !error_to.is_empty() {
        let at = stamped(run);
        let (connector, node) = {
            let frame = run.stack.last().expect("waiting frame");
            (frame.connector.clone(), frame.queue.first().cloned())
        };
        if let Some(node) = node {
            record(run, &connector, &node, json!({ "turn-failed": true }), &at);
        }
        if let Some(frame) = run.stack.last_mut() {
            let mut queue = error_to;
            queue.extend(frame.queue.iter().skip(1).cloned());
            frame.queue = queue;
            frame.phase = Phase::Enter;
        }
        return;
    }
    if let Some(frame) = run.stack.last_mut() {
        if frame.phase == Phase::WaitTurn {
            frame.phase = Phase::Follow(out_port());
        }
    }
}

/// Takes the approve step's port for `decision`, when the run still waits on `node`.
fn decided(run: &mut Run, node: &NodeId, decision: Decision, at: &str) {
    let Some(awaiting) = awaiting_approval(run) else { return };
    if &awaiting.node != node {
        return;
    }
    record(run, &awaiting.connector, node, json!({ "approval": decision }), at);
    run.status = Status::Running;
    if let Some(frame) = run.stack.last_mut() {
        frame.phase = Phase::Follow(decision.port());
    }
}

/// The error-port targets of the talk or session node a Waiting run parked on, so a failed
/// turn takes them instead of `out`. Empty when the run is not waiting or the node wires none.
pub fn wait_error_targets(run: &Run, library: &Library) -> Vec<NodeId> {
    if run.status != Status::Waiting {
        return Vec::new();
    }
    let Some(frame) = run.stack.last() else {
        return Vec::new();
    };
    if frame.phase != Phase::WaitTurn {
        return Vec::new();
    }
    let Some(node) = frame.queue.first() else {
        return Vec::new();
    };
    let Some(graph) = library.get(&frame.connector) else {
        return Vec::new();
    };
    graph
        .edges
        .iter()
        .filter(|edge| edge.from == *node && edge.port.0 == PortId::ERROR)
        .map(|edge| edge.to.clone())
        .collect()
}

fn front(run: &Run) -> Result<(String, NodeId), String> {
    let frame = run.stack.last().ok_or("the walk has no frame")?;
    let node = frame
        .queue
        .first()
        .cloned()
        .ok_or("the frame has no node")?;
    Ok((frame.connector.clone(), node))
}

/// The name of the step the run is at, for an error a person reads.
pub fn step_name(run: &Run, library: &Library) -> String {
    let Ok((connector, id)) = front(run) else { return "a step".into() };
    library.get(&connector).and_then(|graph| graph.node(&id)).map_or(id.0, |node| node.name.clone())
}

fn front_node(run: &Run) -> Result<NodeId, String> {
    front(run).map(|(_, node)| node)
}

fn write_answers(run: &mut Run, name: &str, answers: &Answers) {
    if !run.context.is_object() {
        run.context = json!({});
    }
    run.context
        .as_object_mut()
        .expect("context object")
        .insert(name.to_owned(), answers_value(answers));
}

fn answers_value(answers: &Answers) -> Value {
    let mut object = serde_json::Map::new();
    for (name, answer) in &answers.answers {
        object.insert(name.clone(), Value::String(answer.clone()));
    }
    Value::Object(object)
}

fn record(run: &mut Run, connector: &str, node: &NodeId, what: Value, at: &str) {
    run.log.push(Entry {
        at: at.to_owned(),
        connector: connector.to_owned(),
        node: node.clone(),
        what,
    });
}

fn stamped(run: &Run) -> String {
    run.log
        .last()
        .map(|entry| entry.at.clone())
        .unwrap_or_default()
}

fn seeded_prompt(run: &Run, prompt: &str) -> String {
    format!("{}\n\n{prompt}", history(run))
}

fn own_prompt(run: &Run, effect: &Effect) -> String {
    match effect {
        Effect::Type { text } | Effect::Resume { text, .. } => text.clone(),
        Effect::Open {
            prompt,
            seeded: false,
            ..
        } => prompt.clone(),
        Effect::Open {
            prompt,
            seeded: true,
            ..
        } => {
            let prefix = format!("{}\n\n", history(run));
            prompt.strip_prefix(&prefix).unwrap_or(prompt).to_owned()
        }
        Effect::Claim { .. }
        | Effect::Classify { .. }
        | Effect::Page { .. }
        | Effect::StagePicked { .. }
        | Effect::Reply { .. }
        | Effect::PostInChannel { .. }
        | Effect::FileIssue { .. }
        | Effect::TakeIssue { .. }
        | Effect::MoveColumn { .. }
        | Effect::Ask { .. } => String::new(),
    }
}

fn effect_name(effect: &Effect) -> &'static str {
    match effect {
        Effect::Claim { .. } => "claim",
        Effect::Classify { .. } => "classify",
        Effect::Page { .. } => "page",
        Effect::StagePicked { .. } => "stage-picked",
        Effect::Reply { .. } => "reply",
        Effect::PostInChannel { .. } => "post-in-channel",
        Effect::FileIssue { .. } => "file-issue",
        Effect::TakeIssue { .. } => "take-issue",
        Effect::MoveColumn { .. } => "move-column",
        Effect::Open { .. } => "open",
        Effect::Resume { .. } => "resume",
        Effect::Type { .. } => "type",
        Effect::Ask { .. } => "approve",
    }
}

fn subject_key(subject: &Subject) -> String {
    match subject {
        Subject::LinearIssue { issue } => issue.clone(),
        Subject::SlackThread { channel, thread } => format!("{channel}:{thread}"),
    }
}

fn out_port() -> PortId {
    PortId(PortId::OUT.to_owned())
}

fn fallback_port() -> PortId {
    PortId(PortId::FALLBACK.to_owned())
}

fn nowhere_port() -> PortId {
    PortId(PortId::NOWHERE.to_owned())
}

fn failed(mut run: Run, why: String) -> Run {
    run.status = Status::Failed { why };
    run
}

fn fail_status(run: &mut Run, why: String) {
    run.status = Status::Failed { why };
    run.pending = None;
    run.ready = None;
    run.stack.clear();
}

fn fail(run: &mut Run, why: String) -> Drive {
    fail_status(run, why);
    Drive::Done
}

#[cfg(test)]
mod tests {
    use super::super::{
        Answers, Case, Choice, ChosenOn, Classify, Edge, Fallback, Gate, Graph, Node, NodeId,
        NodeKind, PortId, Question, SessionSetup, Switch, Watch,
    };
    use super::{
        branch_without_session, classify_port, drive, history, port_for, push, routing_classify,
        start, start_at, start_follow_up, supply, view, Drive, Effect, Entry, Library, Session, Status,
        Supplied, Wake,
    };
    use crate::agent::Subject;
    use serde_json::json;
    use std::collections::BTreeMap;

    const AT: &str = "2026-10-29T12:00:00Z";
    const CLAUDE: &str = "ses_1";
    const THREAD: &str = "C0123ABCD:1792400050.000200";

    fn nid(id: &str) -> NodeId {
        NodeId(id.into())
    }

    fn pid(id: &str) -> PortId {
        PortId(id.into())
    }

    fn node(id: &str, name: &str, kind: NodeKind) -> Node {
        Node {
            id: nid(id),
            name: name.into(),
            position: [0, 0],
            group_name: None,
            kind,
        }
    }

    fn edge(from: &str, port: &str, to: &str) -> Edge {
        Edge {
            from: nid(from),
            port: pid(port),
            to: nid(to),
        }
    }

    fn graph(nodes: Vec<Node>, edges: Vec<Edge>) -> Graph {
        Graph { nodes, edges }
    }

    fn library(items: Vec<(&str, Graph)>) -> Library {
        items
            .into_iter()
            .map(|(id, graph)| (id.to_owned(), graph))
            .collect()
    }

    fn trigger() -> NodeKind {
        NodeKind::Trigger {
            watch: Watch::Called,
        }
    }

    fn talk(prompt: &str) -> NodeKind {
        NodeKind::Talk {
            prompt: prompt.into(),
        }
    }

    fn choice(id: &str, label: &str) -> Choice {
        Choice {
            id: pid(id),
            label: label.into(),
            description: String::new(),
        }
    }

    fn linear() -> Subject {
        Subject::LinearIssue {
            issue: "uuid".into(),
        }
    }

    fn slack() -> Subject {
        Subject::SlackThread {
            channel: "C0123ABCD".into(),
            thread: "1792400050.000200".into(),
        }
    }

    fn opened() -> Supplied {
        Supplied::Opened {
            machine: "mac".into(),
            tab: "tab-1".into(),
        }
    }

    fn model_input(trigger: &str) -> String {
        serde_json::to_string(&json!({ "trigger": trigger })).unwrap()
    }

    fn answers(pairs: &[(&str, &str)], chosen: Option<(usize, &[f64])>) -> Answers {
        Answers {
            answers: pairs
                .iter()
                .map(|(name, answer)| ((*name).to_owned(), (*answer).to_owned()))
                .collect(),
            chosen: chosen.map(|(index, probabilities)| ChosenOn {
                index,
                probabilities: probabilities.to_vec(),
            }),
        }
    }

    fn act(run: &mut super::Run, library: &Library) -> Effect {
        match drive(run, library) {
            Drive::Act(effect) => effect,
            Drive::Park => panic!("parked"),
            Drive::Done => panic!("done: {:?}", run.status),
        }
    }

    fn walk(run: &mut super::Run, library: &Library, answers: Answers) -> Vec<Effect> {
        let mut seen = Vec::new();
        for _ in 0..64 {
            match drive(run, library) {
                Drive::Act(effect) => {
                    let supplied = match &effect {
                        Effect::Classify { .. } => Supplied::Classified(answers.clone()),
                        Effect::Open { .. } | Effect::Resume { .. } => opened(),
                        Effect::Claim { .. }
                        | Effect::Page { .. }
                        | Effect::StagePicked { .. }
                        | Effect::Reply { .. }
                        | Effect::PostInChannel { .. }
                        | Effect::FileIssue { .. }
                        | Effect::TakeIssue { .. }
                        | Effect::MoveColumn { .. }
                        | Effect::Ask { .. }
                        | Effect::Type { .. } => Supplied::Done,
                    };
                    seen.push(effect);
                    supply(run, supplied, AT);
                }
                Drive::Park => push(
                    run,
                    Wake::TurnEnded {
                        claude: Some(CLAUDE.into()),
                        failed: false,
                        error_to: Vec::new(),
                        },
                    AT,
                ),
                Drive::Done => {
                    if let Status::Failed { why } = &run.status {
                        panic!("run failed: {why}; so far {seen:?}");
                    }
                    return seen;
                }
            }
        }
        panic!("walk did not end: {:?}", run.status);
    }

    fn run_effects(
        library: &Library,
        connector: &str,
        subject: Subject,
        input: &str,
        answers: Answers,
        expected: Vec<Effect>,
    ) -> super::Run {
        let mut run = start(library, connector, subject, json!(input), AT);
        let effects = walk(&mut run, library, answers);
        assert_eq!(effects, expected);
        assert_eq!(run.status, Status::Done);
        run
    }

    fn chain(nodes: Vec<(&str, &str, NodeKind)>) -> Graph {
        let mut edges = Vec::new();
        for pair in nodes.windows(2) {
            edges.push(edge(pair[0].0, "out", pair[1].0));
        }
        graph(
            nodes
                .into_iter()
                .map(|(id, name, kind)| node(id, name, kind))
                .collect(),
            edges,
        )
    }

    fn session(prompt: &str, setup: SessionSetup) -> NodeKind {
        NodeKind::Session(SessionSetup { prompt: prompt.into(), ..setup })
    }

    #[test]
    fn a_session_step_carries_its_setup_into_the_open() {
        let lib = library(vec![(
            "c1",
            chain(vec![
                ("t", "Trigger", trigger()),
                ("s", "Session", session("go", SessionSetup { folder: "/work".into(), model: "sonnet".into(), ..Default::default() })),
            ]),
        )]);
        let mut run = start(&lib, "c1", linear(), json!("ENG-7: Broken button"), AT);
        assert_eq!(
            act(&mut run, &lib),
            Effect::Claim { connector: "c1".into(), key: "uuid".into() }
        );
        supply(&mut run, Supplied::Done, AT);
        match act(&mut run, &lib) {
            Effect::Open { owner, prompt, seeded, session } => {
                assert_eq!(owner, "c1");
                assert_eq!(prompt, "go");
                assert!(!seeded);
                assert_eq!(session.folder, "/work");
                assert_eq!(session.model, "sonnet");
            }
            other => panic!("session open, got {other:?}"),
        }
    }

    #[test]
    fn action_steps_emit_hub_effects_in_walk_order() {
        let lib = library(vec![(
            "c1",
            chain(vec![
                ("t", "Trigger", trigger()),
                ("r", "Reply", NodeKind::Reply { text: "on it".into() }),
                ("f", "File", NodeKind::FileIssue { team: "ENG".into(), label: "".into(), assignee: "".into(), title: "Bug".into(), description: "".into() }),
                ("k", "Take", NodeKind::TakeIssue { issue: "ENG-1".into() }),
                ("m", "Move", NodeKind::MoveColumn { column: "Review".into() }),
                ("p", "Proof", NodeKind::Proof),
                ("c", "Read Convex data", NodeKind::ConvexData { connection: "quick-lemur-789".into(), tables: Some(vec!["invoices".into()]) }),
                ("s", "Stop", NodeKind::Stop),
            ]),
        )]);
        let run = run_effects(
            &lib,
            "c1",
            slack(),
            "export 500s",
            answers(&[], None),
            vec![
                Effect::Reply { connector: "c1".into(), text: "on it".into() },
                Effect::FileIssue { connector: "c1".into(), team: "ENG".into(), label: "".into(), assignee: "".into(), title: "Bug".into(), description: "".into() },
                Effect::TakeIssue { connector: "c1".into(), issue: "ENG-1".into() },
                Effect::MoveColumn { connector: "c1".into(), column: "Review".into() },
                // No session step opens a session, so the run claims the subject when it ends.
                Effect::Claim { connector: "c1".into(), key: THREAD.into() },
            ],
        );
        assert!(run.log.iter().any(|entry| entry.what == json!({ "reply": "on it" })));
        assert!(run.log.iter().any(|entry| entry.what == json!({ "file-issue": "Bug" })));
        assert!(run.log.iter().any(|entry| entry.what == json!({ "take-issue": "ENG-1" })));
        assert!(run.log.iter().any(|entry| entry.what == json!({ "move": "Review" })));
        assert!(run.log.iter().any(|entry| entry.what == json!({ "proof": true })));
        assert!(run.log.iter().any(|entry| entry.what == json!({ "convex": "quick-lemur-789" })));
    }

    #[test]
    fn templates_read_trigger_answers_and_filed_issue() {
        let lib = library(vec![("c1", chain(vec![("t", "Trigger", trigger()), ("s", "Stop", NodeKind::Stop)]))]);
        let mut run = start(&lib, "c1", linear(), json!({"kind": "issue", "identifier": "ENG-7", "title": "Broken button", "description": "It broke.", "url": "https://linear.app/ENG-7", "id": "uuid"}), AT);
        run.classified.insert(nid("ask"), Answers { answers: vec![("kind".into(), "bug".into())], chosen: None });
        run.context["issue"] = json!({ "id": "uuid-2", "identifier": "ENG-8", "url": "https://linear.app/ENG-8" });
        let render = |text: &str| crate::connectors::render_template(text, &run);
        assert_eq!(render("no spans"), "no spans");
        assert_eq!(render("{{trigger.title}}"), "Broken button");
        assert_eq!(render("{{trigger.url}}"), "https://linear.app/ENG-7");
        assert_eq!(render("{{answers.kind}}!"), "bug!");
        assert_eq!(render("{{issue.identifier}} is {{issue.url}}"), "ENG-8 is https://linear.app/ENG-8");
        assert_eq!(render("{{bogus}} and {{trigger.bogus}} stay"), "{{bogus}} and {{trigger.bogus}} stay");
        assert_eq!(render("unclosed {{trigger.title"), "unclosed {{trigger.title");
    }

    #[test]
    fn trigger_mention_is_the_message_that_mentioned_pinned_not_the_thread() {
        let lib = library(vec![("c1", chain(vec![("t", "Trigger", trigger()), ("s", "Stop", NodeKind::Stop)]))]);
        let posts = json!([
            { "ts": "1792400050.000200", "author": "bruno", "text": "the export is slow" },
            { "ts": "1792400060.000000", "author": "ana", "text": "same here" },
            { "ts": "1792400100.000100", "author": "ana", "text": "@pinned file a ticket for this\nit blocks billing" },
        ]);
        let input = |request: serde_json::Value| {
            json!({ "kind": "slack", "channel": "C0123ABCD", "channelName": "support", "thread": "1792400050.000200", "posts": posts, "request": request })
        };

        // A mention inside a thread that was already there: the mention's own post.
        let run = start(&lib, "c1", slack(), input(json!("1792400100.000100")), AT);
        assert_eq!(crate::connectors::render_template("{{trigger.mention}}", &run), "@pinned file a ticket for this\nit blocks billing");
        assert_eq!(crate::connectors::render_template("{{trigger.text}}", &run), "ana: @pinned file a ticket for this\nit blocks billing");

        // A top-level trigger: that message.
        let run = start(&lib, "c1", slack(), input(serde_json::Value::Null), AT);
        assert_eq!(crate::connectors::render_template("{{trigger.mention}}", &run), "the export is slow");
    }

    fn error_branch_lib() -> Library {
        let mut lib_graph = chain(vec![
            ("t", "Trigger", trigger()),
            ("s", "Session", session("go", SessionSetup::default())),
            ("ok", "Reply", NodeKind::Reply { text: "done".into() }),
        ]);
        lib_graph.nodes.push(node("err", "Failed", NodeKind::Reply { text: "failed".into() }));
        lib_graph.edges.push(edge("s", "error", "err"));
        library(vec![("c1", lib_graph)])
    }

    fn park_session(run: &mut super::Run, lib: &Library) {
        assert_eq!(act(run, lib), Effect::Claim { connector: "c1".into(), key: THREAD.into() });
        supply(run, Supplied::Done, AT);
        assert!(matches!(act(run, lib), Effect::Open { .. }));
        supply(run, opened(), AT);
        assert_eq!(drive(run, lib), Drive::Park);
    }

    #[test]
    fn a_failed_turn_takes_the_session_error_branch() {
        let lib = error_branch_lib();
        let mut run = start(&lib, "c1", slack(), json!("export 500s"), AT);
        park_session(&mut run, &lib);
        push(&mut run, Wake::TurnEnded { claude: Some(CLAUDE.into()), failed: true, error_to: vec![nid("err")] }, AT);
        assert_eq!(act(&mut run, &lib), Effect::Reply { connector: "c1".into(), text: "failed".into() });
        assert!(run.log.iter().any(|entry| entry.what == json!({ "turn-failed": true })));
    }

    #[test]
    fn a_failed_turn_without_an_error_branch_continues_out() {
        let lib = error_branch_lib();
        let mut run = start(&lib, "c1", slack(), json!("export 500s"), AT);
        park_session(&mut run, &lib);
        push(&mut run, Wake::TurnEnded { claude: Some(CLAUDE.into()), failed: true, error_to: Vec::new() }, AT);
        assert_eq!(act(&mut run, &lib), Effect::Reply { connector: "c1".into(), text: "done".into() });
    }

    #[test]
    fn linear_chain_pages_stages_then_talks_and_claims_the_issue() {
        let lib = library(vec![(
            "c1",
            chain(vec![
                (
                    "t",
                    "Trigger",
                    NodeKind::Trigger {
                        watch: Watch::LinearLabel {
                            label: "claude".into(),
                        },
                    },
                ),
                (
                    "p",
                    "Page",
                    NodeKind::Page {
                        group: "oncall".into(),
                    },
                ),
                ("s", "Stage", NodeKind::StagePicked),
                ("k", "Talk", talk("Fix the button")),
                ("z", "Stop", NodeKind::Stop),
            ]),
        )]);
        let run = run_effects(
            &lib,
            "c1",
            linear(),
            "ENG-7: Broken button",
            answers(&[], None),
            vec![
                Effect::Page {
                    connector: "c1".into(),
                    group: "oncall".into(),
                },
                Effect::StagePicked {
                    connector: "c1".into(),
                },
                Effect::Claim {
                    connector: "c1".into(),
                    key: "uuid".into(),
                },
                Effect::Open {
                    owner: "c1".into(),
                    prompt: "Fix the button".into(),
                    seeded: false,
                    session: SessionSetup::default(),
                },
            ],
        );
        assert_eq!(run.session_owner.as_deref(), Some("c1"));
        assert_eq!(run.context["trigger"], json!("ENG-7: Broken button"));
        assert_eq!(run.log[0].what, json!("ENG-7: Broken button"));
        assert_eq!(run.log[1].what, json!({ "page": "oncall" }));
        assert_eq!(run.log[2].what, json!({ "stage": "picked" }));
        assert_eq!(run.log[3].what, json!({ "talk": "Fix the button" }));
        assert_eq!(run.log[4].what, json!({ "stop": true }));
        assert!(run.log.iter().all(|entry| entry.connector == "c1"));
    }

    #[test]
    fn depth_first_one_session_runs_each_branch_to_its_end() {
        let lib = library(vec![(
            "c1",
            graph(
                vec![
                    node("t", "Trigger", trigger()),
                    node("a", "A", talk("one")),
                    node("a2", "A2", talk("two")),
                    node("z", "Stop", NodeKind::Stop),
                    node("b", "B", talk("three")),
                ],
                vec![
                    edge("t", "out", "a"),
                    edge("t", "out", "b"),
                    edge("a", "out", "a2"),
                    edge("a2", "out", "z"),
                ],
            ),
        )]);
        let run = run_effects(
            &lib,
            "c1",
            linear(),
            "ENG-7: Broken button",
            answers(&[], None),
            vec![
                Effect::Claim {
                    connector: "c1".into(),
                    key: "uuid".into(),
                },
                Effect::Open {
                    owner: "c1".into(),
                    prompt: "one".into(),
                    seeded: false,
                    session: SessionSetup::default(),
                },
                Effect::Type { text: "two".into() },
                Effect::Type {
                    text: "three".into(),
                },
            ],
        );
        assert_eq!(
            run.session,
            Session::Live {
                machine: "mac".into(),
                tab: "tab-1".into(),
                claude: Some(CLAUDE.into()),
                since: 0,
                saw_working: false,
                await_working: true,
            }
        );
    }

    #[test]
    fn classify_four_choices_each_branch_talks_twice_in_one_session() {
        let choices = [
            ("bug", "bug"),
            ("feat", "feat"),
            ("chore", "chore"),
            ("docs", "docs"),
        ];
        let mut nodes = vec![
            node("t", "Trigger", trigger()),
            node("sort", "Sort", direct("kind", &choices, Fallback::None)),
        ];
        let mut edges = vec![edge("t", "out", "sort")];
        for (id, _) in choices {
            nodes.push(node(&format!("{id}1"), id, talk(&format!("{id} 1"))));
            nodes.push(node(&format!("{id}2"), id, talk(&format!("{id} 2"))));
            edges.push(edge("sort", id, &format!("{id}1")));
            edges.push(edge(&format!("{id}1"), "out", &format!("{id}2")));
        }
        let lib = library(vec![("c1", graph(nodes, edges))]);
        let input = model_input("ENG-7: Broken button");
        for (answer, first, second) in [
            ("Bug", "bug 1", "bug 2"),
            ("FEAT", "feat 1", "feat 2"),
            ("Chore", "chore 1", "chore 2"),
            ("docs", "docs 1", "docs 2"),
        ] {
            let run = run_effects(
                &lib,
                "c1",
                linear(),
                "ENG-7: Broken button",
                answers(&[("kind", answer)], None),
                vec![
                    Effect::Classify {
                        connector: "c1".into(),
                        node: nid("sort"),
                        input: input.clone(),
                    },
                    Effect::Claim {
                        connector: "c1".into(),
                        key: "uuid".into(),
                    },
                    Effect::Open {
                        owner: "c1".into(),
                        prompt: first.into(),
                        seeded: false,
                        session: SessionSetup::default(),
                    },
                    Effect::Type {
                        text: second.into(),
                    },
                ],
            );
            assert_eq!(run.session_owner.as_deref(), Some("c1"));
            assert_eq!(run.context["Sort"]["kind"], json!(answer));
            assert_eq!(
                run.session,
                Session::Live {
                    machine: "mac".into(),
                    tab: "tab-1".into(),
                    claude: Some(CLAUDE.into()),
                    since: 0,
                    saw_working: false,
                    await_working: true,
                }
            );
        }
    }

    #[test]
    fn direct_unknown_answer_stops_the_branch_and_logs_why() {
        let lib = library(vec![("c1", choice_talks(Fallback::None))]);
        let run = run_effects(
            &lib,
            "c1",
            linear(),
            "ENG-7: Broken button",
            answers(&[("kind", "nope")], None),
            vec![
                Effect::Classify {
                    connector: "c1".into(),
                    node: nid("sort"),
                    input: model_input("ENG-7: Broken button"),
                },
                Effect::Claim {
                    connector: "c1".into(),
                    key: "uuid".into(),
                },
            ],
        );
        assert_eq!(run.session_owner, None);
        assert_eq!(run.context["Sort"]["kind"], json!("nope"));
        assert_eq!(
            run.log
                .iter()
                .find(|entry| entry.what.get("stopped").is_some())
                .unwrap()
                .what["stopped"],
            json!("classify \"Sort\" answered \"nope\", which is not one of its choices")
        );
    }

    #[test]
    fn direct_unknown_answer_takes_the_extra_fallback() {
        let lib = library(vec![("c1", fallback_graph())]);
        let run = run_effects(
            &lib,
            "c1",
            linear(),
            "ENG-7: Broken button",
            answers(&[("kind", "nope")], None),
            vec![
                Effect::Classify {
                    connector: "c1".into(),
                    node: nid("sort"),
                    input: model_input("ENG-7: Broken button"),
                },
                Effect::Claim {
                    connector: "c1".into(),
                    key: "uuid".into(),
                },
                Effect::Open {
                    owner: "c1".into(),
                    prompt: "use fallback".into(),
                    seeded: false,
                    session: SessionSetup::default(),
                },
            ],
        );
        assert_eq!(run.session_owner.as_deref(), Some("c1"));
    }

    #[test]
    fn classify_without_branch_on_follows_out() {
        let kind = NodeKind::Classify(Classify {
            model: "typesafe-ai/jev".into(),
            instructions: "Read it.".into(),
            questions: vec![Question {
                name: "note".into(),
                ask: "What?".into(),
                choices: vec![],
            }],
            branch_on: None,
            gate: Gate::Direct,
            fallback: Fallback::None,
        });
        let lib = library(vec![(
            "c1",
            graph(
                vec![
                    node("t", "Trigger", trigger()),
                    node("sort", "Sort", kind),
                    node("k", "Talk", talk("onward")),
                ],
                vec![edge("t", "out", "sort"), edge("sort", "out", "k")],
            ),
        )]);
        run_effects(
            &lib,
            "c1",
            linear(),
            "ENG-7: Broken button",
            answers(&[("note", "free text")], None),
            vec![
                Effect::Classify {
                    connector: "c1".into(),
                    node: nid("sort"),
                    input: model_input("ENG-7: Broken button"),
                },
                Effect::Claim {
                    connector: "c1".into(),
                    key: "uuid".into(),
                },
                Effect::Open {
                    owner: "c1".into(),
                    prompt: "onward".into(),
                    seeded: false,
                    session: SessionSetup::default(),
                },
            ],
        );
    }

    fn agent_switch(cases: Vec<Case>) -> NodeKind {
        NodeKind::Switch(Switch {
            classify: nid("ask"),
            question: "agent".into(),
            value: String::new(),
            cases,
        })
    }

    fn case(id: &str, equals: &str) -> Case {
        Case {
            id: pid(id),
            equals: equals.into(),
        }
    }

    #[test]
    fn switch_takes_the_first_matching_case_and_out_when_unanswered() {
        let classify = NodeKind::Classify(Classify {
            model: "m".into(),
            instructions: String::new(),
            questions: vec![Question {
                name: "agent".into(),
                ask: String::new(),
                choices: vec![choice("yes", "yes"), choice("no", "no")],
            }],
            branch_on: None,
            gate: Gate::Direct,
            fallback: Fallback::None,
        });
        let switched = |cases: Vec<Case>, stop_port: &str| {
            library(vec![(
                "c1",
                graph(
                    vec![
                        node("t", "Trigger", trigger()),
                        node("ask", "Ask", classify.clone()),
                        node("s", "Switch", agent_switch(cases)),
                        node("stop", "Stop", talk("stopped")),
                        node("go", "Go", talk("onward")),
                    ],
                    vec![
                        edge("t", "out", "ask"),
                        edge("ask", "out", "s"),
                        edge("s", stop_port, "stop"),
                        edge("s", "out", "go"),
                    ],
                ),
            )])
        };
        let input = model_input("ENG-7");
        let classify_effect = Effect::Classify {
            connector: "c1".into(),
            node: nid("ask"),
            input: input.clone(),
        };
        let claim = Effect::Claim {
            connector: "c1".into(),
            key: "uuid".into(),
        };
        let open = |prompt: &str| Effect::Open {
            owner: "c1".into(),
            prompt: prompt.into(),
            seeded: false,
            session: SessionSetup::default(),
        };
        run_effects(
            &switched(vec![case("no", "no"), case("later", "later")], "no"),
            "c1",
            linear(),
            "ENG-7",
            answers(&[("agent", "NO")], None),
            vec![classify_effect.clone(), claim.clone(), open("stopped")],
        );
        run_effects(
            &switched(vec![case("no", "no"), case("later", "later")], "no"),
            "c1",
            linear(),
            "ENG-7",
            answers(&[("agent", "yes")], None),
            vec![classify_effect.clone(), claim.clone(), open("onward")],
        );
        run_effects(
            &switched(vec![case("No", "No"), case("no", "no")], "No"),
            "c1",
            linear(),
            "ENG-7",
            answers(&[("agent", "no")], None),
            vec![classify_effect, claim.clone(), open("stopped")],
        );

        let bare = library(vec![(
            "c1",
            graph(
                vec![
                    node("t", "Trigger", trigger()),
                    node("s", "Switch", agent_switch(vec![case("no", "no")])),
                    node("go", "Go", talk("onward")),
                ],
                vec![edge("t", "out", "s"), edge("s", "out", "go")],
            ),
        )]);
        let run = run_effects(
            &bare,
            "c1",
            linear(),
            "ENG-7",
            answers(&[], None),
            vec![claim, open("onward")],
        );
        assert_eq!(
            run.log
                .iter()
                .find(|entry| entry.what.get("why").is_some())
                .unwrap()
                .what["why"],
            json!("classify \"ask\" has not answered \"agent\"")
        );
    }

    #[test]
    fn a_saved_run_still_switches_on_the_classify_answer() {
        let lib = library(vec![(
            "c1",
            graph(
                vec![
                    node("t", "Trigger", trigger()),
                    node(
                        "ask",
                        "Ask",
                        NodeKind::Classify(Classify {
                            model: "m".into(),
                            instructions: String::new(),
                            questions: vec![Question {
                                name: "agent".into(),
                                ask: String::new(),
                                choices: vec![choice("no", "no")],
                            }],
                            branch_on: None,
                            gate: Gate::Direct,
                            fallback: Fallback::None,
                        }),
                    ),
                    node("s", "Switch", agent_switch(vec![case("no", "no")])),
                    node("stop", "Stop", talk("stopped")),
                    node("go", "Go", talk("onward")),
                ],
                vec![
                    edge("t", "out", "ask"),
                    edge("ask", "out", "s"),
                    edge("s", "no", "stop"),
                    edge("s", "out", "go"),
                ],
            ),
        )]);
        let mut run = start(&lib, "c1", linear(), json!("ENG-7"), AT);
        assert!(matches!(act(&mut run, &lib), Effect::Classify { .. }));
        supply(
            &mut run,
            Supplied::Classified(answers(&[("agent", "no")], None)),
            AT,
        );
        let saved = serde_json::to_string(&run).unwrap();
        let mut restored: super::Run = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored, run);
        assert_eq!(
            act(&mut restored, &lib),
            Effect::Claim {
                connector: "c1".into(),
                key: "uuid".into()
            }
        );
        supply(&mut restored, Supplied::Done, AT);
        assert_eq!(
            act(&mut restored, &lib),
            Effect::Open {
                owner: "c1".into(),
                prompt: "stopped".into(),
                seeded: false,
                session: SessionSetup::default(),
            }
        );
    }

    #[test]
    fn decide_matches_todays_claims() {
        let input = model_input("export 500s");
        let sort = Effect::Classify {
            connector: "c5".into(),
            node: nid("sort"),
            input: input.clone(),
        };
        let open = |connector: &str, prompt: &str| Effect::Open {
            owner: connector.into(),
            prompt: prompt.into(),
            seeded: false,
            session: SessionSetup::default(),
        };
        let claim = |connector: &str| Effect::Claim {
            connector: connector.into(),
            key: THREAD.into(),
        };

        let doubt = vec![sort.clone(), claim("c6"), open("c6", "answer the doubt")];
        let error = vec![sort.clone(), claim("c2"), open("c2", "triage the error")];
        let page = vec![
            sort.clone(),
            Effect::Page {
                connector: "c5".into(),
                group: "prod-engg".into(),
            },
            claim("c5"),
        ];
        let stop = vec![sort.clone(), claim("c5")];

        let check =
            |fallback: Fallback, index: usize, probabilities: &[f64], expected: Vec<Effect>| {
                let names = ["error", "doubt", "escalation", "ignore"];
                let lib = router_library(fallback);
                run_effects(
                    &lib,
                    "c5",
                    slack(),
                    "export 500s",
                    answers(&[("category", names[index])], Some((index, probabilities))),
                    expected,
                );
            };

        check(
            Fallback::Existing { port: pid("doubt") },
            0,
            &[0.55, 0.30, 0.10, 0.05],
            doubt,
        );
        check(
            Fallback::None,
            2,
            &[0.03, 0.10, 0.84, 0.03],
            vec![sort.clone(), claim("c6"), open("c6", "answer the doubt")],
        );
        check(Fallback::None, 2, &[0.05, 0.05, 0.85, 0.05], page);
        check(Fallback::None, 3, &[0.05, 0.05, 0.05, 0.85], stop.clone());
        check(Fallback::None, 0, &[0.91, 0.03, 0.03, 0.03], error.clone());
        check(
            Fallback::Existing { port: pid("doubt") },
            0,
            &[0.6, 0.25, 0.10, 0.05],
            error,
        );
        check(
            Fallback::Existing {
                port: pid("escalation"),
            },
            0,
            &[0.55, 0.30, 0.10, 0.05],
            vec![sort.clone(), claim("c2"), open("c2", "triage the error")],
        );

        let nowhere = library(vec![(
            "c5",
            graph(
                vec![
                    node("t", "Trigger", trigger()),
                    node(
                        "sort",
                        "Sort",
                        decide(&[("escalation", "escalation")], Fallback::None),
                    ),
                    node(
                        "page",
                        "Page",
                        NodeKind::Page {
                            group: "prod-engg".into(),
                        },
                    ),
                    node("stop", "Stop", NodeKind::Stop),
                ],
                vec![
                    edge("t", "out", "sort"),
                    edge("sort", "escalation", "page"),
                    edge("sort", "nowhere", "stop"),
                ],
            ),
        )]);
        let run = run_effects(
            &nowhere,
            "c5",
            slack(),
            "export 500s",
            answers(&[("category", "escalation")], Some((0, &[0.6]))),
            vec![
                Effect::Classify {
                    connector: "c5".into(),
                    node: nid("sort"),
                    input,
                },
                claim("c5"),
            ],
        );
        assert_eq!(run.session_owner, None);
        assert_eq!(
            run.log
                .iter()
                .find(|entry| entry.what.get("port").is_some())
                .unwrap()
                .what["port"],
            json!("nowhere")
        );
    }

    #[test]
    fn call_into_another_graph_keeps_the_session() {
        let lib = library(vec![
            (
                "c1",
                graph(
                    vec![
                        node("t", "Trigger", trigger()),
                        node("a", "Open", talk("open")),
                        node(
                            "c",
                            "Call",
                            NodeKind::Call {
                                workflow: "c6".into(),
                            },
                        ),
                        node("b", "After", talk("after")),
                    ],
                    vec![
                        edge("t", "out", "a"),
                        edge("a", "out", "c"),
                        edge("c", "out", "b"),
                    ],
                ),
            ),
            (
                "c6",
                chain(vec![
                    ("t", "Trigger", trigger()),
                    ("k", "Inside", talk("inside")),
                ]),
            ),
        ]);
        let run = run_effects(
            &lib,
            "c1",
            linear(),
            "ENG-7: Broken button",
            answers(&[], None),
            vec![
                Effect::Claim {
                    connector: "c1".into(),
                    key: "uuid".into(),
                },
                Effect::Open {
                    owner: "c1".into(),
                    prompt: "open".into(),
                    seeded: false,
                    session: SessionSetup::default(),
                },
                Effect::Type {
                    text: "inside".into(),
                },
                Effect::Type {
                    text: "after".into(),
                },
            ],
        );
        assert_eq!(run.session_owner.as_deref(), Some("c1"));
        assert_eq!(
            run.log[2],
            Entry {
                at: AT.into(),
                connector: "c1".into(),
                node: nid("c"),
                what: json!({ "call": "c6" })
            }
        );
        assert_eq!(run.log[3].connector, "c6");
        assert_eq!(run.log[3].node, nid("k"));
        assert_eq!(run.log[3].what, json!({ "talk": "inside" }));
    }

    #[test]
    fn a_call_already_on_the_stack_fails_the_run() {
        let lib = library(vec![
            (
                "c1",
                chain(vec![
                    ("t", "Trigger", trigger()),
                    (
                        "c",
                        "Call",
                        NodeKind::Call {
                            workflow: "c6".into(),
                        },
                    ),
                ]),
            ),
            (
                "c6",
                chain(vec![
                    ("t", "Trigger", trigger()),
                    (
                        "c",
                        "Call",
                        NodeKind::Call {
                            workflow: "c1".into(),
                        },
                    ),
                ]),
            ),
        ]);
        let mut run = start(&lib, "c1", linear(), json!("ENG-7: Broken button"), AT);
        assert_eq!(drive(&mut run, &lib), Drive::Done);
        assert_eq!(
            run.status,
            Status::Failed {
                why: "call to workflow \"c1\" cycles: it is already on the stack (c1 -> c6 -> c1)"
                    .into()
            }
        );
    }

    #[test]
    fn a_call_with_no_graph_fails_the_run() {
        let lib = library(vec![(
            "c1",
            chain(vec![
                ("t", "Trigger", trigger()),
                (
                    "c",
                    "Call",
                    NodeKind::Call {
                        workflow: "missing".into(),
                    },
                ),
            ]),
        )]);
        let mut run = start(&lib, "c1", linear(), json!("ENG-7: Broken button"), AT);
        assert_eq!(drive(&mut run, &lib), Drive::Done);
        assert_eq!(
            run.status,
            Status::Failed {
                why: "call to workflow \"missing\", which has no graph".into()
            }
        );
    }

    #[test]
    fn on_a_team_a_call_to_a_workflow_that_is_not_an_on_bot_fails_the_run() {
        let callee = chain(vec![("t", "Trigger", trigger()), ("s", "Talk", NodeKind::Talk { prompt: "Fix.".into() })]);
        let caller = chain(vec![("t", "Trigger", trigger()), ("c", "Call", NodeKind::Call { workflow: "c2".into() })]);
        let lib = library(vec![("c1", caller), ("c2", callee)]);
        let mut run = start(&lib, "c1", linear(), json!("ENG-7: Broken button"), AT);
        run.callable = Some(["c1".to_owned()].into_iter().collect());
        assert_eq!(drive(&mut run, &lib), Drive::Done);
        assert_eq!(run.status, Status::Failed { why: "the called workflow is not an on bot of this team".into() });
        // With the callee on, the call goes in.
        let mut run = start(&lib, "c1", linear(), json!("ENG-7: Broken button"), AT);
        run.callable = Some(["c1".to_owned(), "c2".to_owned()].into_iter().collect());
        assert!(matches!(drive(&mut run, &lib), Drive::Act(_)), "{:?}", run.status);
    }

    #[test]
    fn tab_gone_resumes_and_a_missing_conversation_opens_seeded() {
        let lib = two_talks();
        let mut run = start(&lib, "c1", linear(), json!("ENG-7: Broken button"), AT);
        assert_eq!(
            act(&mut run, &lib),
            Effect::Claim {
                connector: "c1".into(),
                key: "uuid".into()
            }
        );
        supply(&mut run, Supplied::Done, AT);
        assert_eq!(
            act(&mut run, &lib),
            Effect::Open {
                owner: "c1".into(),
                prompt: "first".into(),
                seeded: false,
                session: SessionSetup::default(),
            }
        );
        supply(&mut run, opened(), AT);
        assert_eq!(drive(&mut run, &lib), Drive::Park);
        push(
            &mut run,
            Wake::TurnEnded {
                claude: Some("ses_1".into()),
                failed: false,
                error_to: Vec::new(),
                },
            AT,
        );
        push(&mut run, Wake::TabGone, AT);
        assert_eq!(
            act(&mut run, &lib),
            Effect::Resume {
                owner: "c1".into(),
                claude: "ses_1".into(),
                text: "second".into()
            }
        );
        supply(&mut run, Supplied::NoConversation, AT);
        let log_json = serde_json::to_string(&run.log).unwrap();
        let context_json = serde_json::to_string(&run.context).unwrap();
        match act(&mut run, &lib) {
            Effect::Open {
                owner,
                prompt,
                seeded,
                ..
            } => {
                assert_eq!((owner, seeded), ("c1".into(), true));
                assert!(prompt.contains("This session continues a run that already happened."));
                assert!(prompt.contains(&log_json), "{prompt}");
                assert!(prompt.contains(&context_json), "{prompt}");
                assert!(prompt.contains("{\"talk\":\"first\"}"), "{prompt}");
                assert!(prompt.ends_with("second"), "{prompt}");
            }
            other => panic!("seeded open, got {other:?}"),
        }
    }

    #[test]
    fn detached_without_a_claude_id_opens_seeded() {
        let lib = two_talks();
        let mut run = start(&lib, "c1", linear(), json!("ENG-7: Broken button"), AT);
        supply_claim_and_open(&mut run, &lib, "first");
        assert_eq!(drive(&mut run, &lib), Drive::Park);
        push(&mut run, Wake::TabGone, AT);
        match act(&mut run, &lib) {
            Effect::Open {
                owner,
                prompt,
                seeded,
                ..
            } => {
                assert_eq!((owner, seeded), ("c1".into(), true));
                assert!(prompt.contains("This session continues a run that already happened."));
                assert!(prompt.contains("{\"talk\":\"first\"}"), "{prompt}");
                assert!(prompt.ends_with("first"), "{prompt}");
            }
            other => panic!("seeded open, got {other:?}"),
        }
    }

    #[test]
    fn drive_replay_returns_the_same_effect_and_a_supplied_classify_is_not_asked_again() {
        let lib = library(vec![("c1", choice_talks(Fallback::None))]);
        let mut run = start(&lib, "c1", linear(), json!("ENG-7: Broken button"), AT);
        let first = drive(&mut run, &lib);
        assert_eq!(drive(&mut run, &lib), first);
        let Drive::Act(Effect::Classify { node, .. }) = &first else {
            panic!("{first:?}")
        };
        assert_eq!(node, &nid("sort"));
        let classified = answers(&[("kind", "bug")], None);
        supply(&mut run, Supplied::Classified(classified.clone()), AT);
        let entries = run.log.len();
        let context = run.context.clone();
        supply(&mut run, Supplied::Classified(classified), AT);
        assert_eq!(run.log.len(), entries);
        assert_eq!(run.context, context);
        assert_eq!(run.context["Sort"]["kind"], json!("bug"));
        let third = drive(&mut run, &lib);
        assert_eq!(drive(&mut run, &lib), third);
        assert_eq!(
            third,
            Drive::Act(Effect::Claim {
                connector: "c1".into(),
                key: "uuid".into()
            })
        );
    }

    #[test]
    fn a_run_serialized_mid_wait_continues_after_deserialize() {
        let lib = two_talks();
        let mut run = start(&lib, "c1", linear(), json!("ENG-7: Broken button"), AT);
        let pending = drive(&mut run, &lib);
        let saved = serde_json::to_string(&run).unwrap();
        let mut restored: super::Run = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored, run);
        assert_eq!(drive(&mut restored, &lib), pending);
        supply(&mut restored, Supplied::Done, AT);
        assert_eq!(
            act(&mut restored, &lib),
            Effect::Open {
                owner: "c1".into(),
                prompt: "first".into(),
                seeded: false,
                session: SessionSetup::default(),
            }
        );
        supply(&mut restored, opened(), AT);
        assert_eq!(drive(&mut restored, &lib), Drive::Park);
        let waiting = serde_json::to_string(&restored).unwrap();
        let mut again: super::Run = serde_json::from_str(&waiting).unwrap();
        assert_eq!(again, restored);
        assert_eq!(drive(&mut again, &lib), Drive::Park);
        push(
            &mut again,
            Wake::TurnEnded {
                claude: Some("ses_9".into()),
                failed: false,
                error_to: Vec::new(),
                },
            AT,
        );
        assert_eq!(
            act(&mut again, &lib),
            Effect::Type {
                text: "second".into()
            }
        );
        assert_eq!(
            again.session,
            Session::Live {
                machine: "mac".into(),
                tab: "tab-1".into(),
                claude: Some("ses_9".into()),
                since: 0,
                saw_working: false,
                await_working: false,
            }
        );
    }

    #[test]
    fn a_resumed_tab_stays_the_same_session() {
        let lib = library(vec![(
            "c1",
            chain(vec![
                ("t", "Trigger", trigger()),
                ("a", "First", talk("first")),
                ("b", "Second", talk("second")),
                ("c", "Third", talk("third")),
            ]),
        )]);
        let mut run = start(&lib, "c1", linear(), json!("ENG-7: Broken button"), AT);
        supply_claim_and_open(&mut run, &lib, "first");
        assert_eq!(drive(&mut run, &lib), Drive::Park);
        push(
            &mut run,
            Wake::TurnEnded {
                claude: Some("ses_1".into()),
                failed: false,
                error_to: Vec::new(),
                },
            AT,
        );
        push(&mut run, Wake::TabGone, AT);
        assert_eq!(
            act(&mut run, &lib),
            Effect::Resume {
                owner: "c1".into(),
                claude: "ses_1".into(),
                text: "second".into()
            }
        );
        supply(&mut run, opened(), AT);
        assert_eq!(drive(&mut run, &lib), Drive::Park);
        assert_eq!(
            run.session,
            Session::Live {
                machine: "mac".into(),
                tab: "tab-1".into(),
                claude: Some("ses_1".into()),
                since: 0,
                saw_working: false,
                await_working: true,
            }
        );
        push(
            &mut run,
            Wake::TurnEnded {
                claude: Some("ses_1".into()),
                failed: false,
                error_to: Vec::new(),
                },
            AT,
        );
        assert_eq!(
            act(&mut run, &lib),
            Effect::Type {
                text: "third".into()
            }
        );
        assert_eq!(run.session_owner.as_deref(), Some("c1"));
    }

    #[test]
    fn a_failed_supply_fails_the_run() {
        let lib = library(vec![("c1", choice_talks(Fallback::None))]);
        let mut run = start(&lib, "c1", linear(), json!("ENG-7: Broken button"), AT);
        let _ = act(&mut run, &lib);
        supply(&mut run, Supplied::Failed("gateway down".into()), AT);
        assert_eq!(
            run.status,
            Status::Failed {
                why: "gateway down".into()
            }
        );
        assert_eq!(drive(&mut run, &lib), Drive::Done);
        supply(&mut run, Supplied::Failed("again".into()), AT);
        assert_eq!(
            run.status,
            Status::Failed {
                why: "gateway down".into()
            }
        );
    }

    #[test]
    fn history_is_a_preface_plus_the_log_and_context_json() {
        let lib = library(vec![(
            "c1",
            graph(vec![node("t", "Trigger", trigger())], vec![]),
        )]);
        let run = start(&lib, "c1", linear(), json!("ENG-7: Broken button"), AT);
        let body =
            serde_json::to_string(&json!({ "log": run.log, "context": run.context })).unwrap();
        assert_eq!(
            history(&run),
            format!("This session continues a run that already happened. Everything that happened so far is in this JSON.\n{body}")
        );
        assert!(body.contains("ENG-7: Broken button"));
    }

    #[test]
    fn history_holds_no_raw_line_separator_from_third_party_text() {
        let lib = library(vec![(
            "c1",
            graph(vec![node("t", "Trigger", trigger())], vec![]),
        )]);
        let asked = "a\u{2028}[pinned] b\u{2029}[Orchestrator] c\u{85}d";
        let run = start(&lib, "c1", linear(), json!(asked), AT);
        let text = history(&run);
        let (_, body) = text.split_once('\n').unwrap();
        assert!(!body.contains(['\u{2028}', '\u{2029}', '\u{85}']), "{body}");
        assert!(body.contains("a\\u2028[pinned] b\\u2029[Orchestrator] c\\u0085d"), "{body}");
        let back: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(back["context"]["trigger"], json!(asked));
    }

    #[test]
    fn port_for_direct_and_decide() {
        let pages = |port: &PortId| port.0 == "escalation" || port.0 == "fallback";
        let direct = classify_of(
            "kind",
            &[("bug", "bug"), ("feat", "feat")],
            Gate::Direct,
            Fallback::None,
            Some("kind"),
        );
        assert_eq!(
            port_for(&direct, &answers(&[("kind", "Bug")], None), &pages).0,
            "bug"
        );
        let extra = classify_of(
            "kind",
            &[("bug", "bug")],
            Gate::Direct,
            Fallback::Extra,
            Some("kind"),
        );
        assert_eq!(
            port_for(&extra, &answers(&[("kind", "nope")], None), &pages).0,
            "fallback"
        );
        let plain = classify_of("note", &[], Gate::Direct, Fallback::None, None);
        assert_eq!(
            port_for(&plain, &answers(&[("note", "free")], None), &pages).0,
            "out"
        );

        let decide = classify_of(
            "category",
            &[
                ("error", "error"),
                ("doubt", "doubt"),
                ("escalation", "escalation"),
                ("ignore", "ignore"),
            ],
            Gate::Decide {
                unsure_below: 0.6,
                page_at: 0.85,
            },
            Fallback::Existing { port: pid("doubt") },
            Some("category"),
        );
        assert_eq!(
            port_for(
                &decide,
                &answers(
                    &[("category", "error")],
                    Some((0, &[0.55, 0.30, 0.10, 0.05]))
                ),
                &pages
            )
            .0,
            "doubt"
        );
        let no_fallback = classify_of(
            "category",
            &[
                ("error", "error"),
                ("doubt", "doubt"),
                ("escalation", "escalation"),
                ("ignore", "ignore"),
            ],
            Gate::Decide {
                unsure_below: 0.6,
                page_at: 0.85,
            },
            Fallback::None,
            Some("category"),
        );
        assert_eq!(
            port_for(
                &no_fallback,
                &answers(
                    &[("category", "escalation")],
                    Some((2, &[0.03, 0.10, 0.84, 0.03]))
                ),
                &pages
            )
            .0,
            "doubt"
        );
        assert_eq!(
            port_for(
                &no_fallback,
                &answers(
                    &[("category", "escalation")],
                    Some((2, &[0.05, 0.05, 0.85, 0.05]))
                ),
                &pages
            )
            .0,
            "escalation"
        );
        assert_eq!(
            port_for(
                &no_fallback,
                &answers(
                    &[("category", "escalation")],
                    Some((2, &[0.20, 0.20, 0.50, 0.10]))
                ),
                &pages
            )
            .0,
            "error"
        );
        let only = classify_of(
            "category",
            &[("escalation", "escalation")],
            Gate::Decide {
                unsure_below: 0.6,
                page_at: 0.85,
            },
            Fallback::None,
            Some("category"),
        );
        assert_eq!(
            port_for(
                &only,
                &answers(&[("category", "escalation")], Some((0, &[0.6]))),
                &pages
            )
            .0,
            "nowhere"
        );
    }

    fn two_talks() -> Library {
        library(vec![(
            "c1",
            chain(vec![
                ("t", "Trigger", trigger()),
                ("a", "First", talk("first")),
                ("b", "Second", talk("second")),
            ]),
        )])
    }

    fn supply_claim_and_open(run: &mut super::Run, library: &Library, prompt: &str) {
        assert_eq!(
            act(run, library),
            Effect::Claim {
                connector: "c1".into(),
                key: "uuid".into()
            }
        );
        supply(run, Supplied::Done, AT);
        assert_eq!(
            act(run, library),
            Effect::Open {
                owner: "c1".into(),
                prompt: prompt.into(),
                seeded: false,
                session: SessionSetup::default(),
            }
        );
        supply(run, opened(), AT);
    }

    fn choice_talks(fallback: Fallback) -> Graph {
        graph(
            vec![
                node("t", "Trigger", trigger()),
                node(
                    "sort",
                    "Sort",
                    direct("kind", &[("bug", "bug"), ("feat", "feat")], fallback),
                ),
                node("bug", "Bug", talk("saw bug")),
                node("feat", "Feat", talk("saw feat")),
            ],
            vec![
                edge("t", "out", "sort"),
                edge("sort", "bug", "bug"),
                edge("sort", "feat", "feat"),
            ],
        )
    }

    fn fallback_graph() -> Graph {
        graph(
            vec![
                node("t", "Trigger", trigger()),
                node(
                    "sort",
                    "Sort",
                    direct("kind", &[("bug", "bug"), ("feat", "feat")], Fallback::Extra),
                ),
                node("bug", "Bug", talk("saw bug")),
                node("feat", "Feat", talk("saw feat")),
                node("fb", "Fallback", talk("use fallback")),
            ],
            vec![
                edge("t", "out", "sort"),
                edge("sort", "bug", "bug"),
                edge("sort", "feat", "feat"),
                edge("sort", "fallback", "fb"),
            ],
        )
    }

    fn direct(branch: &str, choices: &[(&str, &str)], fallback: Fallback) -> NodeKind {
        NodeKind::Classify(classify_of(
            branch,
            choices,
            Gate::Direct,
            fallback,
            Some(branch),
        ))
    }

    fn decide(choices: &[(&str, &str)], fallback: Fallback) -> NodeKind {
        NodeKind::Classify(classify_of(
            "category",
            choices,
            Gate::Decide {
                unsure_below: 0.6,
                page_at: 0.85,
            },
            fallback,
            Some("category"),
        ))
    }

    fn classify_of(
        branch: &str,
        choices: &[(&str, &str)],
        gate: Gate,
        fallback: Fallback,
        branch_on: Option<&str>,
    ) -> Classify {
        Classify {
            model: "typesafe-ai/jev".into(),
            instructions: "Sort it.".into(),
            questions: vec![Question {
                name: branch.into(),
                ask: "Which?".into(),
                choices: choices
                    .iter()
                    .map(|(id, label)| choice(id, label))
                    .collect(),
            }],
            branch_on: branch_on.map(str::to_owned),
            gate,
            fallback,
        }
    }

    fn router_library(fallback: Fallback) -> Library {
        library(vec![
            (
                "c5",
                graph(
                    vec![
                        node("t", "Trigger", trigger()),
                        node(
                            "sort",
                            "Sort",
                            decide(
                                &[
                                    ("error", "error"),
                                    ("doubt", "doubt"),
                                    ("escalation", "escalation"),
                                    ("ignore", "ignore"),
                                ],
                                fallback,
                            ),
                        ),
                        node(
                            "call2",
                            "Call mention",
                            NodeKind::Call {
                                workflow: "c2".into(),
                            },
                        ),
                        node(
                            "call6",
                            "Call answer",
                            NodeKind::Call {
                                workflow: "c6".into(),
                            },
                        ),
                        node(
                            "page",
                            "Page",
                            NodeKind::Page {
                                group: "prod-engg".into(),
                            },
                        ),
                        node("stop-page", "Stop page", NodeKind::Stop),
                        node("stop-ignore", "Stop ignore", NodeKind::Stop),
                        node("stop-nowhere", "Stop nowhere", NodeKind::Stop),
                    ],
                    vec![
                        edge("t", "out", "sort"),
                        edge("sort", "error", "call2"),
                        edge("sort", "doubt", "call6"),
                        edge("sort", "escalation", "page"),
                        edge("page", "out", "stop-page"),
                        edge("sort", "ignore", "stop-ignore"),
                        edge("sort", "nowhere", "stop-nowhere"),
                    ],
                ),
            ),
            (
                "c2",
                chain(vec![
                    ("t", "Trigger", trigger()),
                    ("k", "Talk", talk("triage the error")),
                ]),
            ),
            (
                "c6",
                chain(vec![
                    ("t", "Trigger", trigger()),
                    ("k", "Talk", talk("answer the doubt")),
                ]),
            ),
        ])
    }

    /// Trigger -> classify on "kind": bug opens a session, ticket files an issue and replies,
    /// done stops, and chat calls another workflow.
    fn routed() -> Library {
        let classify = Classify {
            model: "m".into(),
            instructions: String::new(),
            questions: vec![Question {
                name: "kind".into(),
                ask: String::new(),
                choices: vec![choice("bug", "bug"), choice("ticket", "ticket-request"), choice("done", "done"), choice("chat", "chat")],
            }],
            branch_on: Some("kind".into()),
            gate: Gate::Direct,
            fallback: Fallback::None,
        };
        let file = NodeKind::FileIssue {
            team: "Bloom".into(),
            label: String::new(),
            assignee: String::new(),
            title: "{{trigger.text}}".into(),
            description: String::new(),
        };
        library(vec![(
            "c1",
            graph(
                vec![
                    node("t", "Trigger", trigger()),
                    node("route", "Route", NodeKind::Classify(classify)),
                    node("s", "Session", NodeKind::Session(SessionSetup::default())),
                    node("file", "File", file),
                    node("reply", "Reply", NodeKind::Reply { text: "{{issue.url}}".into() }),
                    node("stop", "Stop", NodeKind::Stop),
                    node("call", "Call", NodeKind::Call { workflow: "c2".into() }),
                ],
                vec![
                    edge("t", "out", "route"),
                    edge("route", "bug", "s"),
                    edge("route", "ticket", "file"),
                    edge("file", "out", "reply"),
                    edge("route", "done", "stop"),
                    edge("route", "chat", "call"),
                ],
            ),
        )])
    }

    #[test]
    fn only_a_branch_that_acts_without_a_session_runs_on_a_follow_up() {
        let routes = routed();
        let (route, classify) = routing_classify(&routes, "c1").expect("the trigger leads to a branching classify");
        assert_eq!(route, nid("route"));
        let port = |label: &str| classify_port(&routes, "c1", &route, &classify, &answers(&[("kind", label)], None));
        assert_eq!(port("ticket-request"), pid("ticket"));
        assert!(branch_without_session(&routes, "c1", &route, &pid("ticket")), "file-issue then reply");
        assert!(!branch_without_session(&routes, "c1", &route, &pid("bug")), "a session step");
        assert!(!branch_without_session(&routes, "c1", &route, &pid("chat")), "a call may open a session");
        assert!(!branch_without_session(&routes, "c1", &route, &pid("done")), "a stop does nothing, so the session keeps the message");
        assert!(!branch_without_session(&routes, "c1", &route, &pid("")), "an answer that is no choice");

        let talks = library(vec![("c1", graph(vec![node("t", "Trigger", trigger()), node("a", "A", talk("hi"))], vec![edge("t", "out", "a")]))]);
        assert_eq!(routing_classify(&talks, "c1"), None, "a graph that does not start by sorting");
    }

    #[test]
    fn a_follow_up_walks_its_branch_without_claiming_or_opening_a_session() {
        let library = routed();
        let mut run = start_follow_up(&library, "c1", slack(), json!({ "text": "file it" }), answers(&[("kind", "ticket-request")], None), AT);
        assert!(run.follow_up);
        assert!(run.id.0.ends_with(":follow-up"), "{}", run.id.0);
        let file = drive(&mut run, &library);
        assert!(matches!(file, Drive::Act(Effect::FileIssue { ref team, .. }) if team == "Bloom"), "{file:?}");
        supply(&mut run, Supplied::Done, AT);
        assert_eq!(drive(&mut run, &library), Drive::Act(Effect::Reply { connector: "c1".into(), text: "{{issue.url}}".into() }));
        supply(&mut run, Supplied::Done, AT);
        assert_eq!(drive(&mut run, &library), Drive::Done, "no claim: the thread's first run holds it");
        assert_eq!(run.status, Status::Done);
        assert_eq!(run.session, Session::None);

        let mut bug = start_follow_up(&library, "c1", slack(), json!({}), answers(&[("kind", "bug")], None), AT);
        assert_eq!(drive(&mut bug, &library), Drive::Done, "a follow-up never opens a session");
        assert!(matches!(bug.status, Status::Failed { .. }), "{:?}", bug.status);
    }

    fn sort_then_talk() -> Library {
        let sort = NodeKind::Classify(Classify {
            model: "typesafe-ai/jev".into(),
            instructions: "Read it.".into(),
            questions: vec![Question { name: "note".into(), ask: "What?".into(), choices: vec![] }],
            branch_on: None,
            gate: Gate::Direct,
            fallback: Fallback::None,
        });
        library(vec![("c1", chain(vec![("t", "Trigger", trigger()), ("sort", "Sort", sort), ("k", "Ask Claude", talk("first"))]))])
    }

    /// Every key of `value` at any depth.
    fn keys(value: &serde_json::Value, into: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(fields) => fields.iter().for_each(|(key, inner)| {
                into.push(key.clone());
                keys(inner, into);
            }),
            serde_json::Value::Array(items) => items.iter().for_each(|inner| keys(inner, into)),
            _ => {}
        }
    }

    #[test]
    fn workflow_runs_view_names_each_status_its_session_steps_and_the_step_a_live_run_is_on() {
        let (t1, t2) = ("2026-10-29T12:01:00Z", "2026-10-29T12:02:00Z");
        let lib = sort_then_talk();
        let names = BTreeMap::from([("c1".to_owned(), "Triage".to_owned())]);
        let mut run = start(&lib, "c1", linear(), json!("ENG-7: Broken button"), AT);
        assert!(matches!(act(&mut run, &lib), Effect::Classify { .. }));
        let running = serde_json::to_value(view(&run, &lib, &names)).unwrap();
        assert_eq!((running["status"].clone(), running["session"].clone()), (json!("running"), json!({ "state": "none" })));
        assert_eq!(running["waiting_on"], json!({ "workflow": "c1", "node": "sort", "name": "Sort" }), "a running run names its front step");
        assert_eq!(running["classified"], json!([]));

        supply(&mut run, Supplied::Classified(answers(&[("note", "free text")], None)), t1);
        assert!(matches!(act(&mut run, &lib), Effect::Claim { .. }));
        supply(&mut run, Supplied::Done, t1);
        assert!(matches!(act(&mut run, &lib), Effect::Open { .. }));
        supply(&mut run, opened(), t2);
        assert_eq!(run.status, Status::Waiting);
        let waiting = serde_json::to_value(view(&run, &lib, &names)).unwrap();
        assert_eq!(
            waiting,
            json!({
                "id": run.id.0,
                "workflow": "c1",
                "workflow_name": "Triage",
                "subject": { "issue": "uuid" },
                "status": "waiting",
                "started_at": AT,
                "last_step_at": t2,
                "trigger": "ENG-7: Broken button",
                "classified": [{ "node": "sort", "name": "Sort", "answers": [["note", "free text"]] }],
                "session": { "state": "live", "machine": "mac", "tab": "tab-1" },
                "steps": [
                    { "at": AT, "workflow": "c1", "node": "t", "name": "Trigger", "what": "ENG-7: Broken button" },
                    { "at": t1, "workflow": "c1", "node": "sort", "name": "Sort", "what": { "answers": { "note": "free text" }, "port": "out" } },
                    { "at": t2, "workflow": "c1", "node": "k", "name": "Ask Claude", "what": { "talk": "first" } },
                ],
                "waiting_on": { "workflow": "c1", "node": "k", "name": "Ask Claude" },
            })
        );
        let mut found = Vec::new();
        keys(&waiting, &mut found);
        for internal in ["stack", "pending", "ready", "sent", "claimed", "context", "reservation", "follow_up", "callable", "session_owner", "since", "saw_working", "await_working"] {
            assert!(!found.iter().any(|key| key == internal), "{internal} stays off the wire: {found:?}");
        }

        walk(&mut run, &lib, answers(&[], None));
        let done = serde_json::to_value(view(&run, &lib, &names)).unwrap();
        assert_eq!(done["status"], json!("done"));
        assert_eq!(done["session"], json!({ "state": "live", "machine": "mac", "tab": "tab-1", "claude": CLAUDE }), "the Claude id once a hook reported it");
        assert!(done.get("waiting_on").is_none() && done.get("why").is_none(), "{done}");

        let mut failed = start(&lib, "c1", slack(), json!({ "text": "help" }), AT);
        let _ = act(&mut failed, &lib);
        supply(&mut failed, Supplied::Failed("gateway down".into()), AT);
        let failed = serde_json::to_value(view(&failed, &lib, &names)).unwrap();
        assert_eq!((failed["status"].clone(), failed["why"].clone()), (json!("failed"), json!("gateway down")));
        assert_eq!(failed["subject"], json!({ "channel": "C0123ABCD", "thread": "1792400050.000200" }));
        assert!(failed.get("waiting_on").is_none(), "a failed run waits on nothing: {failed}");

        let mut detached = run.clone();
        detached.session = Session::Detached { claude: None };
        assert_eq!(serde_json::to_value(view(&detached, &lib, &names)).unwrap()["session"], json!({ "state": "detached" }));
    }

    #[test]
    fn workflow_runs_view_names_a_gone_workflow_by_its_id_and_a_gone_step_with_nothing() {
        let lib = sort_then_talk();
        let mut run = start(&lib, "c1", linear(), json!("ENG-7: Broken button"), AT);
        let _ = act(&mut run, &lib);
        let gone = serde_json::to_value(view(&run, &Library::new(), &BTreeMap::new())).unwrap();
        assert_eq!(gone["workflow_name"], json!("c1"));
        assert_eq!(gone["steps"][0]["name"], json!(""));
        assert_eq!(gone["waiting_on"], json!({ "workflow": "c1", "node": "sort", "name": "" }));

        let edited = library(vec![("c1", chain(vec![("t", "Start", trigger())]))]);
        let names = BTreeMap::from([("c1".to_owned(), "Triage".to_owned())]);
        let shown = serde_json::to_value(view(&run, &edited, &names)).unwrap();
        assert_eq!((shown["steps"][0]["name"].clone(), shown["waiting_on"]["name"].clone()), (json!("Start"), json!("")), "a node the graph no longer has");

        let never = start(&lib, "gone", linear(), json!("ENG-8"), AT);
        let never = serde_json::to_value(view(&never, &lib, &names)).unwrap();
        assert_eq!((never["workflow_name"].clone(), never["status"].clone()), (json!("gone"), json!("failed")));
        assert!(never.get("started_at").is_none() && never.get("last_step_at").is_none(), "an empty log has no times: {never}");
        assert_eq!(never["trigger"], json!("ENG-8"));
        assert_eq!(never["steps"], json!([]));
    }

    #[test]
    fn start_at_enters_a_specific_trigger_or_join_and_refuses_other_nodes() {
        let g = Graph {
            nodes: vec![
                node("t1", "Label", trigger()),
                node("t2", "Status", trigger()),
                node("j1", "Wait", NodeKind::Join(super::super::Join::default())),
                node("r1", "From t1", NodeKind::Reply { text: "one".into() }),
                node("r2", "From t2", NodeKind::Reply { text: "two".into() }),
                node("rj", "After join", NodeKind::Reply { text: "joined".into() }),
            ],
            edges: vec![
                edge("t1", "out", "r1"),
                edge("t2", "out", "r2"),
                edge("t1", "out", "j1"),
                edge("t2", "out", "j1"),
                edge("j1", "out", "rj"),
            ],
        };
        let lib = library(vec![("c1", g)]);

        let mut from_t2 = start_at(&lib, "c1", NodeId("t2".into()), linear(), json!("from-t2"), AT);
        assert_eq!(from_t2.log[0].node, NodeId("t2".into()));
        assert_eq!(act(&mut from_t2, &lib), Effect::Reply { connector: "c1".into(), text: "two".into() });
        supply(&mut from_t2, Supplied::Done, AT);
        // Direct trigger starts skip Join targets; only starting at j1 walks downstream of j1.
        assert_eq!(act(&mut from_t2, &lib), Effect::Claim { connector: "c1".into(), key: "uuid".into() });
        supply(&mut from_t2, Supplied::Done, AT);
        assert_eq!(drive(&mut from_t2, &lib), Drive::Done);

        let mut from_join = start_at(&lib, "c1", NodeId("j1".into()), linear(), json!("joined-input"), AT);
        assert_eq!(from_join.log[0].node, NodeId("j1".into()));
        assert_eq!(act(&mut from_join, &lib), Effect::Reply { connector: "c1".into(), text: "joined".into() });
        supply(&mut from_join, Supplied::Done, AT);
        assert_eq!(act(&mut from_join, &lib), Effect::Claim { connector: "c1".into(), key: "uuid".into() });
        supply(&mut from_join, Supplied::Done, AT);
        assert_eq!(drive(&mut from_join, &lib), Drive::Done);

        let bad = start_at(&lib, "c1", NodeId("r1".into()), linear(), json!("x"), AT);
        assert!(matches!(bad.status, Status::Failed { ref why } if why.contains("not a trigger or join")));
        let missing = start_at(&lib, "c1", NodeId("nope".into()), linear(), json!("x"), AT);
        assert!(matches!(missing.status, Status::Failed { ref why } if why.contains("is not in workflow")));
    }

    #[test]
    fn start_at_skips_join_edges_from_a_trigger_with_both_direct_talk_and_join() {
        let g = Graph {
            nodes: vec![
                node("t1", "Status", trigger()),
                node("t2", "Slack", trigger()),
                node("j1", "Wait", NodeKind::Join(super::super::Join::default())),
                node("direct", "Direct talk", NodeKind::Talk { prompt: "direct-only".into() }),
                node("after_join", "Joined talk", NodeKind::Talk { prompt: "joined-only".into() }),
            ],
            edges: vec![
                edge("t1", "out", "direct"),
                edge("t1", "out", "j1"),
                edge("t2", "out", "j1"),
                edge("j1", "out", "after_join"),
            ],
        };
        let lib = library(vec![("c1", g)]);

        let mut from_t1 = start_at(&lib, "c1", NodeId("t1".into()), linear(), json!("direct"), AT);
        assert_eq!(act(&mut from_t1, &lib), Effect::Claim { connector: "c1".into(), key: "uuid".into() });
        supply(&mut from_t1, Supplied::Done, AT);
        assert_eq!(
            act(&mut from_t1, &lib),
            Effect::Open { owner: "c1".into(), prompt: "direct-only".into(), seeded: false, session: SessionSetup::default() }
        );
        supply(&mut from_t1, Supplied::Opened { machine: "m1".into(), tab: "tab-1".into() }, AT);
        assert_eq!(drive(&mut from_t1, &lib), Drive::Park);
        push(&mut from_t1, Wake::TurnEnded { claude: None, failed: false, error_to: vec![] }, AT);
        assert_eq!(drive(&mut from_t1, &lib), Drive::Done, "must not walk through j1 into after_join");

        let mut from_join = start_at(&lib, "c1", NodeId("j1".into()), linear(), json!("joined"), AT);
        assert_eq!(act(&mut from_join, &lib), Effect::Claim { connector: "c1".into(), key: "uuid".into() });
        supply(&mut from_join, Supplied::Done, AT);
        assert_eq!(
            act(&mut from_join, &lib),
            Effect::Open { owner: "c1".into(), prompt: "joined-only".into(), seeded: false, session: SessionSetup::default() }
        );
        supply(&mut from_join, Supplied::Opened { machine: "m1".into(), tab: "tab-2".into() }, AT);
        assert_eq!(drive(&mut from_join, &lib), Drive::Park);
        push(&mut from_join, Wake::TurnEnded { claude: None, failed: false, error_to: vec![] }, AT);
        assert_eq!(drive(&mut from_join, &lib), Drive::Done);
    }

    /// A workflow that asks for approval, then replies on each of the approve step's ports.
    fn approving() -> Library {
        let approve = NodeKind::Approve { text: "Merge {{trigger.title}}?".into(), timeout_minutes: 30 };
        let reply = |text: &str| NodeKind::Reply { text: text.into() };
        library(vec![(
            "c1",
            graph(
                vec![node("t", "Trigger", trigger()), node("ok", "Ask", approve), node("yes", "Yes", reply("merged")), node("no", "No", reply("left alone")), node("late", "Late", reply("nobody answered"))],
                vec![edge("t", "out", "ok"), edge("ok", "out", "yes"), edge("ok", "rejected", "no"), edge("ok", "expired", "late")],
            ),
        )])
    }

    /// Walks `approving` to its ask, supplies it at `at`, and checks the run waits on the step until `at` plus 30 minutes.
    fn asked(lib: &Library, at: &str) -> super::Run {
        let mut run = start(lib, "c1", slack(), json!("ship it"), AT);
        assert_eq!(drive(&mut run, lib), Drive::Act(Effect::Ask { connector: "c1".into(), text: "Merge {{trigger.title}}?".into(), timeout_minutes: 30 }));
        supply(&mut run, Supplied::Done, at);
        assert_eq!(run.status, Status::Waiting);
        assert_eq!(drive(&mut run, lib), Drive::Park);
        let until = chrono::DateTime::parse_from_rfc3339(at).unwrap().timestamp() + 30 * 60;
        assert_eq!(super::awaiting_approval(&run), Some(super::Awaiting { connector: "c1".into(), node: nid("ok"), since: at.into(), until, ask: run.log.len() - 1 }), "the ask is named by its place in the log");
        run
    }

    fn reply_after(lib: &Library, run: &mut super::Run) -> Effect {
        match drive(run, lib) {
            Drive::Act(effect) => effect,
            other => panic!("expected the next step's effect, got {other:?}"),
        }
    }

    #[test]
    fn an_approve_step_waits_for_a_person_and_each_decision_takes_its_own_port() {
        let lib = approving();
        for (decision, text) in [(super::Decision::Approved, "merged"), (super::Decision::Rejected, "left alone"), (super::Decision::Expired, "nobody answered")] {
            let mut run = asked(&lib, "2026-10-29T13:00:00Z");
            push(&mut run, Wake::Decided { node: nid("ok"), decision }, "2026-10-29T13:05:00Z");
            assert_eq!(super::awaiting_approval(&run), None);
            assert_eq!(reply_after(&lib, &mut run), Effect::Reply { connector: "c1".into(), text: text.into() });
            assert_eq!(run.log.iter().filter(|e| e.node == nid("ok")).map(|e| e.what.clone()).collect::<Vec<_>>(), [json!({ "approval": "asked", "text": "Merge {{trigger.title}}?" }), json!({ "approval": decision })]);
        }
    }

    #[test]
    fn asking_the_same_step_twice_in_the_same_second_gives_each_ask_its_own_number() {
        let approve = NodeKind::Approve { text: "Merge?".into(), timeout_minutes: 30 };
        let lib = library(vec![(
            "c1",
            graph(vec![node("t", "Trigger", trigger()), node("ok", "Ask", approve)], vec![edge("t", "out", "ok"), edge("ok", "rejected", "ok")]),
        )]);
        let at = "2026-10-29T13:00:00Z";
        let mut run = start(&lib, "c1", slack(), json!("ship it"), AT);
        assert!(matches!(drive(&mut run, &lib), Drive::Act(Effect::Ask { .. })));
        supply(&mut run, Supplied::Done, at);
        let first = super::awaiting_approval(&run).unwrap();
        push(&mut run, Wake::Decided { node: nid("ok"), decision: super::Decision::Rejected }, at);
        assert!(matches!(drive(&mut run, &lib), Drive::Act(Effect::Ask { .. })), "a rejection asks the same step again");
        supply(&mut run, Supplied::Done, at);
        let second = super::awaiting_approval(&run).unwrap();
        assert_eq!((first.node.clone(), first.since.as_str()), (second.node.clone(), second.since.as_str()), "same step, same second");
        assert_ne!(first.ask, second.ask, "yet each ask has its own number");
    }

    #[test]
    fn a_turn_ending_a_tab_going_or_a_decision_for_another_step_does_not_end_the_wait() {
        let lib = approving();
        let mut run = asked(&lib, "2026-10-29T13:00:00Z");
        push(&mut run, Wake::TurnEnded { claude: None, failed: false, error_to: vec![] }, AT);
        push(&mut run, Wake::TabGone, AT);
        push(&mut run, Wake::Decided { node: nid("yes"), decision: super::Decision::Approved }, AT);
        assert_eq!((run.status.clone(), drive(&mut run, &lib)), (Status::Waiting, Drive::Park));
        assert!(super::awaiting_approval(&run).is_some(), "the run still waits on its approve step");
        push(&mut run, Wake::Decided { node: nid("ok"), decision: super::Decision::Rejected }, AT);
        push(&mut run, Wake::Decided { node: nid("ok"), decision: super::Decision::Approved }, AT);
        assert_eq!(reply_after(&lib, &mut run), Effect::Reply { connector: "c1".into(), text: "left alone".into() }, "the first decision stands");
    }

    #[test]
    fn a_session_with_outcomes_asks_for_one_and_a_switch_on_vars_takes_the_path_it_reported() {
        let setup = SessionSetup { outcomes: vec!["done".into(), " blocked ".into(), "".into()], ..SessionSetup::default() };
        let switch = NodeKind::Switch(Switch {
            classify: NodeId::default(),
            question: String::new(),
            value: "vars.outcome".into(),
            cases: vec![Case { id: pid("done"), equals: "done".into() }, Case { id: pid("blocked"), equals: "blocked".into() }],
        });
        let reply = |text: &str| NodeKind::Reply { text: text.into() };
        let lib = library(vec![(
            "c1",
            graph(
                vec![
                    node("t", "Trigger", trigger()),
                    node("s", "Fix", session("Fix it.", setup)),
                    node("route", "Route", switch),
                    node("ok", "Ok", reply("shipped")),
                    node("stuck", "Stuck", reply("needs a person")),
                    node("other", "Other", reply("no outcome")),
                ],
                vec![edge("t", "out", "s"), edge("s", "out", "route"), edge("route", "done", "ok"), edge("route", "blocked", "stuck"), edge("route", "out", "other")],
            ),
        )]);
        for (reported, text) in [(Some("Blocked"), "needs a person"), (Some("done"), "shipped"), (Some("maybe"), "no outcome"), (None, "no outcome")] {
            let mut run = start(&lib, "c1", slack(), json!("go"), AT);
            run.claimed = true;
            let Drive::Act(Effect::Open { prompt, .. }) = drive(&mut run, &lib) else { panic!("the session opens first") };
            assert!(prompt.ends_with("Fix it.\n\nWhen you finish this step, report how it went by running `pinned run set outcome <value>`, where <value> is exactly one of: done, blocked. The workflow picks its next step from it."), "{prompt}");
            supply(&mut run, opened(), AT);
            if let Some(reported) = reported {
                run.context["vars"] = json!({ "outcome": reported });
            }
            push(&mut run, Wake::TurnEnded { claude: None, failed: false, error_to: vec![] }, AT);
            assert_eq!(reply_after(&lib, &mut run), Effect::Reply { connector: "c1".into(), text: text.into() }, "{reported:?}");
        }
    }

    #[test]
    fn a_session_with_no_outcomes_keeps_its_text_as_written() {
        assert_eq!(SessionSetup { prompt: "Fix it.".into(), ..SessionSetup::default() }.prompt_with_outcomes(), "Fix it.");
        assert!(SessionSetup { outcomes: vec!["done".into()], ..SessionSetup::default() }.prompt_with_outcomes().starts_with("When you finish this step"));
    }

    #[test]
    fn a_session_with_outcomes_forgets_the_outcome_an_earlier_step_reported() {
        let setup = |outcomes: Vec<String>| SessionSetup { outcomes, ..SessionSetup::default() };
        for (outcomes, kept) in [(vec!["done".into()], None), (vec![], Some(json!("done")))] {
            let lib = library(vec![("c1", graph(vec![node("t", "Trigger", trigger()), node("s", "Fix", session("Fix it.", setup(outcomes)))], vec![edge("t", "out", "s")]))]);
            let mut run = start(&lib, "c1", slack(), json!("go"), AT);
            run.claimed = true;
            run.context["vars"] = json!({ "outcome": "done", "title": "kept" });
            let Drive::Act(Effect::Open { .. }) = drive(&mut run, &lib) else { panic!("the session opens") };
            assert_eq!(run.context["vars"].get("outcome").cloned(), kept);
            assert_eq!(run.context["vars"]["title"], json!("kept"));
            assert_eq!(run.context.get(super::CLEAR_VARS).is_some(), kept.is_none());
        }
    }
}

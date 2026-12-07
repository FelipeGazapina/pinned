//! The graph a fixed-pipeline connector already is.

use super::{Case, Choice, Classify, Edge, Fallback, Gate, Graph, Node, NodeId, NodeKind, PortId, Question, SessionSetup, Switch, Watch};
use crate::connectors::{self, Ask, Category, Connector, Decide, Question as LegacyQuestion, Trigger};
use std::collections::BTreeMap;

const COLUMN: i32 = 240;
const ROW: i32 = 150;

#[derive(Clone)]
struct Tail {
    from: NodeId,
    port: String,
}

struct Built {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    /// The next free row in each column. Spine nodes take row 0. Branches stack under them.
    rows: BTreeMap<i32, i32>,
}

impl Built {
    fn add(&mut self, id: &str, name: &str, column: i32, row: i32, kind: NodeKind) -> NodeId {
        let id = NodeId(id.into());
        self.nodes.push(Node { id: id.clone(), name: name.into(), position: [column * COLUMN, row * ROW], group_name: None, kind });
        let next = self.rows.entry(column).or_insert(0);
        *next = (*next).max(row + 1);
        id
    }

    fn stack(&mut self, column: i32) -> i32 {
        let next = self.rows.entry(column).or_insert(0);
        let row = (*next).max(1);
        *next = row + 1;
        row
    }

    fn edge(&mut self, from: &NodeId, port: &str, to: &NodeId) {
        self.edges.push(Edge { from: from.clone(), port: PortId(port.into()), to: to.clone() });
    }

    fn link(&mut self, tails: &[Tail], to: &NodeId) {
        for tail in tails {
            self.edge(&tail.from, &tail.port, to);
        }
    }

    fn finish(self) -> Graph {
        Graph { nodes: self.nodes, edges: self.edges }
    }
}

/// Builds the graph `connector`'s legacy fields describe, with positions laid out left to right.
/// It adds no branch the pipeline lacked: an `ask` is one classify for every question, then one
/// switch per question with a non-empty `stop_on`, in question order. Each stop string is a case
/// whose port goes to a `Stop`; `out` goes to the next switch, then the rest of the spine. A
/// slack-message `decide` becomes a `Gate::Decide` classify whose categories route to `call`,
/// `page` or `stop`. Deterministic, so the same connector always gives an equal graph: that is how
/// a stored graph is told apart from an edited one.
pub fn migrate(connector: &Connector) -> Graph {
    let mut built = Built { nodes: Vec::new(), edges: Vec::new(), rows: BTreeMap::new() };
    let trigger = built.add("trigger", "Trigger", 0, 0, NodeKind::Trigger { watch: watch_of(&connector.trigger) });
    let mut column = 1;
    let mut tails = vec![Tail { from: trigger, port: PortId::OUT.into() }];
    if let Some(ask) = &connector.ask {
        let laid = lay_ask(&mut built, column, &tails, ask);
        column = laid.0;
        tails = laid.1;
    }
    if let Trigger::SlackMessage { decide, .. } = &connector.trigger {
        lay_decide(&mut built, column, &tails, decide);
        return built.finish();
    }
    let no_linear_stage = matches!(connector.trigger, Trigger::Observability { .. } | Trigger::GithubIssue { .. } | Trigger::GithubPr { .. });
    if !tails.is_empty() && !no_linear_stage && !connector.columns.picked.trim().is_empty() {
        let stage = built.add("stage", "Picked", column, 0, NodeKind::StagePicked);
        built.link(&tails, &stage);
        tails = vec![Tail { from: stage, port: PortId::OUT.into() }];
        column += 1;
    }
    if !tails.is_empty() {
        let session = built.add("session", "Session", column, 0, NodeKind::Session(SessionSetup::default()));
        built.link(&tails, &session);
    }
    built.finish()
}

pub(crate) fn watch_of(trigger: &Trigger) -> Watch {
    match trigger {
        Trigger::LinearLabel { label } => Watch::LinearLabel { label: label.clone() },
        Trigger::SlackMention { channel } => Watch::SlackMention { channel: channel.clone() },
        Trigger::SlackMessage { channel, apps, .. } => Watch::SlackMessage { channel: channel.clone(), apps: *apps },
        Trigger::Called => Watch::Called,
        Trigger::Manual => Watch::Manual,
        Trigger::LinearStatus { from, to, scope, by } => Watch::LinearStatus { from: from.clone(), to: to.clone(), scope: scope.clone(), by: by.clone() },
        Trigger::LinearAssigned { to, scope, by } => Watch::LinearAssigned { to: to.clone(), scope: scope.clone(), by: by.clone() },
        Trigger::Schedule { schedule, tz } => Watch::Schedule { schedule: schedule.clone(), tz: tz.clone() },
        Trigger::Observability { source } => Watch::Observability { source: source.clone() },
        Trigger::GithubIssue { repo, label } => Watch::GithubIssue { repo: repo.clone(), label: label.clone() },
        Trigger::GithubPr { repo, on, base, label, drafts, forks } => {
            Watch::GithubPr { repo: repo.clone(), on: *on, base: base.clone(), label: label.clone(), drafts: *drafts, forks: *forks }
        }
    }
}

fn lay_ask(built: &mut Built, mut column: i32, tails: &[Tail], ask: &Ask) -> (i32, Vec<Tail>) {
    let questions: Vec<Question> = ask.questions.iter().map(graph_question).collect();
    let id = built.add("ask", "Ask", column, 0, classify(ask, questions, None));
    built.link(tails, &id);
    column += 1;
    let mut incoming = vec![Tail { from: id.clone(), port: PortId::OUT.into() }];
    for (index, question) in ask.questions.iter().enumerate() {
        if question.stop_on.is_empty() {
            continue;
        }
        let cases = case_ids(&question.stop_on);
        let switch_id = built.add(
            &format!("switch-{index}"),
            &switch_name(question),
            column,
            0,
            NodeKind::Switch(Switch {
                classify: id.clone(),
                question: question.name.clone(),
                cases: cases.iter().map(|(port, equals)| Case { id: PortId(port.clone()), equals: equals.clone() }).collect(),
            }),
        );
        built.link(&incoming, &switch_id);
        place_stops(built, index, &cases, &switch_id, column + 1);
        incoming = vec![Tail { from: switch_id, port: PortId::OUT.into() }];
        column += 1;
    }
    (column, incoming)
}

fn switch_name(question: &LegacyQuestion) -> String {
    match question.stop_on.as_slice() {
        [only] => format!("Stops when {} is {only}", question.name),
        _ => format!("Stops on {}", question.name),
    }
}

fn case_ids(stops: &[String]) -> Vec<(String, String)> {
    stops
        .iter()
        .enumerate()
        .map(|(index, equals)| {
            let id = if stops.iter().filter(|stop| *stop == equals).count() == 1 { equals.clone() } else { format!("{equals}#{index}") };
            (id, equals.clone())
        })
        .collect()
}

fn classify(ask: &Ask, questions: Vec<Question>, branch_on: Option<String>) -> NodeKind {
    NodeKind::Classify(Classify {
        model: ask.model.clone(),
        instructions: ask.instructions.clone(),
        questions,
        branch_on,
        gate: Gate::Direct,
        fallback: Fallback::None,
        reads_session: false,
    })
}

fn lay_decide(built: &mut Built, column: i32, tails: &[Tail], decide: &Decide) {
    let choices: Vec<Choice> = decide.categories.iter().enumerate().map(|(index, category)| category_choice(category, index, &decide.categories)).collect();
    let fallback = match &decide.fallback {
        Some(name) => {
            let port = choices.iter().find(|choice| &choice.label == name).map(|choice| choice.id.clone()).unwrap_or_else(|| PortId(name.clone()));
            Fallback::Existing { port }
        }
        None => Fallback::None,
    };
    let id = built.add(
        "decide",
        "Decide",
        column,
        0,
        NodeKind::Classify(Classify {
            model: decide.model.clone(),
            instructions: decide.instructions.clone(),
            questions: vec![Question { name: "category".into(), ask: String::new(), choices: choices.clone() }],
            branch_on: Some("category".into()),
            gate: Gate::Decide { unsure_below: connectors::UNSURE_BELOW, page_at: connectors::MIN_CONFIDENCE_TO_PAGE },
            fallback,
            reads_session: false,
        }),
    );
    built.link(tails, &id);
    for (index, category) in decide.categories.iter().enumerate() {
        let port = choices[index].id.0.clone();
        let key = node_key(&port);
        let mut from = id.clone();
        let mut from_port = port;
        let mut at_column = column + 1;
        if let Some(group) = &category.mention {
            let page = built.add(&format!("page-{key}"), group, at_column, index as i32, NodeKind::Page { group: group.clone() });
            built.edge(&from, &from_port, &page);
            from = page;
            from_port = PortId::OUT.into();
            at_column += 1;
        }
        let next = match &category.workflow {
            Some(workflow) => built.add(&format!("call-{key}"), &category.name, at_column, index as i32, NodeKind::Call { workflow: workflow.clone() }),
            None => built.add(&format!("stop-{key}"), &category.name, at_column, index as i32, NodeKind::Stop),
        };
        built.edge(&from, &from_port, &next);
    }
    let nowhere = built.add("nowhere", "nowhere", column + 1, decide.categories.len() as i32, NodeKind::Stop);
    built.edge(&id, PortId::NOWHERE, &nowhere);
}

fn category_choice(category: &Category, index: usize, categories: &[Category]) -> Choice {
    let id = if categories.iter().filter(|other| other.name == category.name).count() == 1 {
        category.name.clone()
    } else {
        format!("{}#{index}", category.name)
    };
    Choice { id: PortId(id), label: category.name.clone(), description: category.description.clone() }
}

fn node_key(port: &str) -> String {
    port.replace('#', "-")
}

fn graph_question(question: &LegacyQuestion) -> Question {
    Question {
        name: question.name.clone(),
        ask: question.ask.clone(),
        choices: choice_ids(question).into_iter().map(|(label, id)| Choice { id: PortId(id), label, description: String::new() }).collect(),
    }
}

fn choice_ids(question: &LegacyQuestion) -> Vec<(String, String)> {
    question
        .choices
        .iter()
        .enumerate()
        .map(|(index, label)| {
            let id = if question.choices.iter().filter(|choice| *choice == label).count() == 1 { label.clone() } else { format!("{label}#{index}") };
            (label.clone(), id)
        })
        .collect()
}

fn place_stops(built: &mut Built, question_index: usize, cases: &[(String, String)], from: &NodeId, column: i32) {
    for (index, (port, equals)) in cases.iter().enumerate() {
        let row = built.stack(column);
        let id = built.add(&format!("stop-{question_index}-{index}"), equals, column, row, NodeKind::Stop);
        built.edge(from, port, &id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connectors::{Ask, Category, Columns, Connector, Decide, Effort, Fix, PermissionMode, Question as LegacyQuestion, RunsOn, Trigger};
    use crate::graph::project::{direct_asks, project, Projected};
    use std::collections::BTreeMap;

    fn workflow(trigger: Trigger, ask: Option<Ask>, picked: &str) -> Connector {
        Connector {
            id: "c1".into(),
            name: "Workflow".into(),
            enabled: true,
            trigger,
            folder: "/repo".into(),
            model: String::new(),
            effort: Effort::High,
            permission_mode: PermissionMode::Plan,
            worktree: false,
            instructions: String::new(),
            columns: Columns { picked: picked.into(), coding: String::new(), review: String::new() },
            since: String::new(),
            trigger_since: BTreeMap::new(),
            pending_starts: vec![],
            join_gen: 0,
            handled: vec![],
            team: String::new(),
            label: String::new(),
            fix: Fix::Off,
            created: BTreeMap::new(),
            followed: BTreeMap::new(),
            paged: BTreeMap::new(),
            proof: false,
            ask,
            runs_on: RunsOn::Any,
            repo: String::new(),
            account: String::new(),
            slack_bot: String::new(),
            graph: None,
        }
    }

    fn at(column: i32, row: i32) -> [i32; 2] {
        [column * COLUMN, row * ROW]
    }

    fn node(id: &str, name: &str, at: [i32; 2], kind: NodeKind) -> Node {
        Node { id: NodeId(id.into()), name: name.into(), position: at, group_name: None, kind }
    }

    fn edge(from: &str, port: &str, to: &str) -> Edge {
        Edge { from: NodeId(from.into()), port: PortId(port.into()), to: NodeId(to.into()) }
    }

    fn choice(id: &str, label: &str, description: &str) -> Choice {
        Choice { id: PortId(id.into()), label: label.into(), description: description.into() }
    }

    fn legacy_question(name: &str, ask: &str, choices: &[&str], stop_on: &[&str]) -> LegacyQuestion {
        LegacyQuestion {
            name: name.into(),
            ask: ask.into(),
            choices: choices.iter().map(|choice| (*choice).to_owned()).collect(),
            stop_on: stop_on.iter().map(|stop| (*stop).to_owned()).collect(),
        }
    }

    fn round_trip(connector: &Connector) {
        let projected = project(&migrate(connector));
        assert_eq!(projected.trigger, connector.trigger);
        assert_eq!(projected.ask, connector.ask);
        let decide = match &connector.trigger {
            Trigger::SlackMessage { decide, .. } => Some(decide.clone()),
            _ => None,
        };
        assert_eq!(projected.decide, decide);
    }

    #[test]
    fn a_graph_trigger_stored_without_apps_reads_apps_off() {
        let old: Result<Watch, _> = serde_json::from_str(r##"{ "kind": "slack-message", "channel": "#alerts" }"##);
        assert!(matches!(old, Ok(Watch::SlackMessage { apps: false, .. })), "{old:?}");
        let on: Result<Watch, _> = serde_json::from_str(r##"{ "kind": "slack-message", "channel": "#alerts", "apps": true }"##);
        assert!(matches!(on, Ok(Watch::SlackMessage { apps: true, .. })), "{on:?}");
    }

    #[test]
    fn the_apps_option_goes_from_the_workflow_to_its_graph_and_back() {
        let decide = Decide { model: "m".into(), instructions: String::new(), categories: vec![], fallback: None };
        let connector = workflow(Trigger::SlackMessage { channel: "#alerts".into(), decide, apps: true }, None, "");
        let graph = migrate(&connector);
        assert_eq!(graph.nodes[0].kind, NodeKind::Trigger { watch: Watch::SlackMessage { channel: "#alerts".into(), apps: true } });
        assert!(matches!(super::super::project::project(&graph).trigger, Trigger::SlackMessage { apps: true, .. }));
    }

    #[test]
    fn a_linear_label_with_a_picked_column_is_trigger_stage_session() {

        let connector = workflow(Trigger::LinearLabel { label: "claude".into() }, None, "Analyzing");
        let graph = migrate(&connector);
        assert_eq!(
            graph,
            Graph {
                nodes: vec![
                    node("trigger", "Trigger", at(0, 0), NodeKind::Trigger { watch: Watch::LinearLabel { label: "claude".into() } }),
                    node("stage", "Picked", at(1, 0), NodeKind::StagePicked),
                    node("session", "Session", at(2, 0), NodeKind::Session(SessionSetup::default())),
                ],
                edges: vec![edge("trigger", "out", "stage"), edge("stage", "out", "session")],
            }
        );
        round_trip(&connector);
        let bare = workflow(Trigger::LinearLabel { label: "claude".into() }, None, "  ");
        assert!(migrate(&bare).nodes.iter().all(|node| !matches!(node.kind, NodeKind::StagePicked)));
        round_trip(&bare);
    }

    #[test]
    fn a_mention_and_a_called_workflow_are_a_trigger_then_a_session() {
        let mention = workflow(Trigger::SlackMention { channel: "#support".into() }, None, "");
        assert_eq!(
            migrate(&mention),
            Graph {
                nodes: vec![
                    node("trigger", "Trigger", at(0, 0), NodeKind::Trigger { watch: Watch::SlackMention { channel: "#support".into() } }),
                    node("session", "Session", at(1, 0), NodeKind::Session(SessionSetup::default())),
                ],
                edges: vec![edge("trigger", "out", "session")],
            }
        );
        round_trip(&mention);
        let called = workflow(Trigger::Called, None, "");
        assert!(matches!(migrate(&called).trigger().kind, NodeKind::Trigger { watch: Watch::Called }));
        assert_eq!(migrate(&called).nodes.iter().find_map(|node| match &node.kind {
            NodeKind::Talk { prompt } => Some(prompt.as_str()),
            NodeKind::Session(setup) => Some(setup.prompt.as_str()),
            _ => None,
        }), Some(""));
        round_trip(&called);
    }

    fn switched(id: &str, name: &str, column: i32, question: &str, cases: &[(&str, &str)]) -> Node {
        node(
            id,
            name,
            at(column, 0),
            NodeKind::Switch(Switch {
                classify: NodeId("ask".into()),
                question: question.into(),
                cases: cases.iter().map(|(id, equals)| Case { id: PortId((*id).into()), equals: (*equals).into() }).collect(),
            }),
        )
    }

    #[test]
    fn an_ask_is_one_classify_then_a_switch_per_stopping_question() {
        let ask = Ask {
            model: "google/gemini-3.5-flash".into(),
            instructions: "Classify.".into(),
            questions: vec![
                legacy_question("kind", "What does it ask for?", &["bug", "question"], &["question"]),
                legacy_question("agent", "Can a coding agent handle it?", &["yes", "no"], &["No", "maybe"]),
            ],
        };
        let connector = workflow(Trigger::SlackMention { channel: "#support".into() }, Some(ask), "");
        let questions = vec![
            Question { name: "kind".into(), ask: "What does it ask for?".into(), choices: vec![choice("bug", "bug", ""), choice("question", "question", "")] },
            Question { name: "agent".into(), ask: "Can a coding agent handle it?".into(), choices: vec![choice("yes", "yes", ""), choice("no", "no", "")] },
        ];
        assert_eq!(
            migrate(&connector),
            Graph {
                nodes: vec![
                    node("trigger", "Trigger", at(0, 0), NodeKind::Trigger { watch: Watch::SlackMention { channel: "#support".into() } }),
                    node(
                        "ask",
                        "Ask",
                        at(1, 0),
                        NodeKind::Classify(Classify {
                            model: "google/gemini-3.5-flash".into(),
                            instructions: "Classify.".into(),
                            questions,
                            branch_on: None,
                            gate: Gate::Direct,
                            fallback: Fallback::None,
                            reads_session: false,
                        }),
                    ),
                    switched("switch-0", "Stops when kind is question", 2, "kind", &[("question", "question")]),
                    node("stop-0-0", "question", at(3, 1), NodeKind::Stop),
                    switched("switch-1", "Stops on agent", 3, "agent", &[("No", "No"), ("maybe", "maybe")]),
                    node("stop-1-0", "No", at(4, 1), NodeKind::Stop),
                    node("stop-1-1", "maybe", at(4, 2), NodeKind::Stop),
                    node("session", "Session", at(4, 0), NodeKind::Session(SessionSetup::default())),
                ],
                edges: vec![
                    edge("trigger", "out", "ask"),
                    edge("ask", "out", "switch-0"),
                    edge("switch-0", "question", "stop-0-0"),
                    edge("switch-0", "out", "switch-1"),
                    edge("switch-1", "No", "stop-1-0"),
                    edge("switch-1", "maybe", "stop-1-1"),
                    edge("switch-1", "out", "session"),
                ],
            }
        );
        round_trip(&connector);
    }

    #[test]
    fn project_reads_stop_on_from_the_switch_cases() {
        let ask = node(
            "ask",
            "Ask",
            at(1, 0),
            NodeKind::Classify(Classify {
                model: "m".into(),
                instructions: String::new(),
                questions: vec![Question { name: "agent".into(), ask: String::new(), choices: vec![choice("no", "no", "")] }],
                branch_on: None,
                gate: Gate::Direct,
                fallback: Fallback::None,
                reads_session: false,
            }),
        );
        let graph = Graph {
            nodes: vec![
                node("trigger", "Trigger", at(0, 0), NodeKind::Trigger { watch: Watch::SlackMention { channel: "#support".into() } }),
                ask,
                switched("switch-1", "Stops on agent", 2, "agent", &[("No", "No")]),
                node("stop-1-0", "renamed", at(3, 1), NodeKind::Stop),
                node("session", "Session", at(3, 0), NodeKind::Session(SessionSetup::default())),
            ],
            edges: vec![edge("trigger", "out", "ask"), edge("ask", "out", "switch-1"), edge("switch-1", "No", "stop-1-0"), edge("switch-1", "out", "session")],
        };
        let projected = project(&graph);
        let questions = projected.ask.expect("ask").questions;
        assert_eq!(questions[0].stop_on, vec!["No".to_owned()]);
    }

    /// Runs `project`, and the spine walk under it, on their own thread so a walk that never
    /// ends fails the test in seconds instead of hanging the run. Gives the projection and the
    /// ids of the asks the walk found, in order.
    fn projected_within_a_bound(graph: &Graph) -> (Projected, Vec<String>) {
        let graph = graph.clone();
        let (done, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let asks = direct_asks(&graph, graph.trigger()).iter().map(|node| node.id.0.clone()).collect();
            let _ = done.send((project(&graph), asks));
        });
        result.recv_timeout(std::time::Duration::from_secs(5)).expect("projecting the graph ended within 5 seconds")
    }

    fn direct_classify(id: &str, name: &str, column: i32, question: &str) -> Node {
        node(
            id,
            name,
            at(column, 0),
            NodeKind::Classify(Classify {
                model: "m".into(),
                instructions: String::new(),
                questions: vec![Question { name: question.into(), ask: String::new(), choices: vec![choice("yes", "yes", "")] }],
                branch_on: None,
                gate: Gate::Direct,
                fallback: Fallback::None,
                reads_session: false,
            }),
        )
    }

    #[test]
    fn a_spine_that_loops_through_classifies_projects_each_ask_once_and_ends() {
        let graph = Graph {
            nodes: vec![
                node("trigger", "Trigger", at(0, 0), NodeKind::Trigger { watch: Watch::Called }),
                direct_classify("a", "A", 1, "first"),
                direct_classify("b", "B", 2, "second"),
            ],
            edges: vec![edge("trigger", "out", "a"), edge("a", "out", "b"), edge("b", "out", "a")],
        };
        let (projected, asks) = projected_within_a_bound(&graph);
        assert_eq!(projected.trigger, Trigger::Called);
        assert_eq!(projected.ask.expect("the first classify is the ask").questions[0].name, "first");
        assert_eq!(asks, vec!["a", "b"], "each classify on the loop is listed once, in walk order, and the walk stops where it comes back to one it has seen");
    }

    #[test]
    fn a_spine_that_loops_through_a_plain_node_or_back_to_the_trigger_ends() {
        let looped = Graph {
            nodes: vec![
                node("trigger", "Trigger", at(0, 0), NodeKind::Trigger { watch: Watch::Called }),
                node("stage", "Picked", at(1, 0), NodeKind::StagePicked),
                node("proof", "Proof", at(2, 0), NodeKind::Proof),
            ],
            edges: vec![edge("trigger", "out", "stage"), edge("stage", "out", "proof"), edge("proof", "out", "stage")],
        };
        let (projected, asks) = projected_within_a_bound(&looped);
        assert_eq!((projected.trigger, projected.ask, projected.decide, asks), (Trigger::Called, None, None, Vec::new()));

        let back_to_trigger = Graph {
            nodes: vec![node("trigger", "Trigger", at(0, 0), NodeKind::Trigger { watch: Watch::Called }), direct_classify("a", "A", 1, "first")],
            edges: vec![edge("trigger", "out", "a"), edge("a", "out", "trigger")],
        };
        let (projected, asks) = projected_within_a_bound(&back_to_trigger);
        assert_eq!(projected.ask.expect("the classify on the loop is the ask").questions[0].name, "first");
        assert_eq!(asks, vec!["a"], "the walk stops where it comes back to the trigger");
    }

    #[test]
    fn a_message_workflow_is_a_decide_whose_categories_page_call_or_stop() {
        let decide = Decide {
            model: "typesafe-ai/jev".into(),
            instructions: "Categorize this Slack message.".into(),
            categories: vec![
                Category { name: "error".into(), description: "a bug".into(), workflow: Some("c2".into()), mention: None },
                Category { name: "doubt".into(), description: "a question".into(), workflow: Some("c6".into()), mention: None },
                Category { name: "escalation".into(), description: "page someone".into(), workflow: None, mention: Some("prod-engg".into()) },
                Category { name: "ignore".into(), description: "drop it".into(), workflow: None, mention: None },
            ],
            fallback: None,
        };
        let connector = workflow(Trigger::SlackMessage { channel: "#support".into(), decide: decide.clone(), apps: false }, None, "Analyzing");
        let choices = vec![
            choice("error", "error", "a bug"),
            choice("doubt", "doubt", "a question"),
            choice("escalation", "escalation", "page someone"),
            choice("ignore", "ignore", "drop it"),
        ];
        assert_eq!(
            migrate(&connector),
            Graph {
                nodes: vec![
                    node("trigger", "Trigger", at(0, 0), NodeKind::Trigger { watch: Watch::SlackMessage { channel: "#support".into(), apps: false } }),
                    node(
                        "decide",
                        "Decide",
                        at(1, 0),
                        NodeKind::Classify(Classify {
                            model: "typesafe-ai/jev".into(),
                            instructions: "Categorize this Slack message.".into(),
                            questions: vec![Question { name: "category".into(), ask: String::new(), choices }],
                            branch_on: Some("category".into()),
                            gate: Gate::Decide { unsure_below: connectors::UNSURE_BELOW, page_at: connectors::MIN_CONFIDENCE_TO_PAGE },
                            fallback: Fallback::None,
                            reads_session: false,
                        }),
                    ),
                    node("call-error", "error", at(2, 0), NodeKind::Call { workflow: "c2".into() }),
                    node("call-doubt", "doubt", at(2, 1), NodeKind::Call { workflow: "c6".into() }),
                    node("page-escalation", "prod-engg", at(2, 2), NodeKind::Page { group: "prod-engg".into() }),
                    node("stop-escalation", "escalation", at(3, 2), NodeKind::Stop),
                    node("stop-ignore", "ignore", at(2, 3), NodeKind::Stop),
                    node("nowhere", "nowhere", at(2, 4), NodeKind::Stop),
                ],
                edges: vec![
                    edge("trigger", "out", "decide"),
                    edge("decide", "error", "call-error"),
                    edge("decide", "doubt", "call-doubt"),
                    edge("decide", "escalation", "page-escalation"),
                    edge("page-escalation", "out", "stop-escalation"),
                    edge("decide", "ignore", "stop-ignore"),
                    edge("decide", "nowhere", "nowhere"),
                ],
            }
        );
        round_trip(&connector);
        let mut with_fallback = decide;
        with_fallback.fallback = Some("doubt".into());
        with_fallback.categories[0].mention = Some("oncall".into());
        let connector = workflow(Trigger::SlackMessage { channel: "#support".into(), decide: with_fallback, apps: false }, None, "");
        round_trip(&connector);
        let graph = migrate(&connector);
        let NodeKind::Classify(classify) = &graph.node(&NodeId("decide".into())).unwrap().kind else { panic!("decide") };
        assert_eq!(classify.fallback, Fallback::Existing { port: PortId("doubt".into()) });
        assert_eq!(classify.gate, Gate::Decide { unsure_below: 0.6, page_at: 0.85 });
        let reloaded: Graph = serde_json::from_value(serde_json::to_value(&graph).unwrap()).unwrap();
        assert_eq!(reloaded, graph);
    }

    #[test]
    fn a_github_issue_trigger_round_trips_and_skips_stage_picked() {
        let connector = workflow(Trigger::GithubIssue { repo: "acme/app".into(), label: "triage".into() }, None, "Analyzing");
        let graph = migrate(&connector);
        assert_eq!(
            graph,
            Graph {
                nodes: vec![
                    node("trigger", "Trigger", at(0, 0), NodeKind::Trigger { watch: Watch::GithubIssue { repo: "acme/app".into(), label: "triage".into() } }),
                    node("session", "Session", at(1, 0), NodeKind::Session(SessionSetup::default())),
                ],
                edges: vec![edge("trigger", "out", "session")],
            }
        );
        round_trip(&connector);
        let without_label: Watch = serde_json::from_str(r#"{ "kind": "github-issue", "repo": "acme/app" }"#).unwrap();
        assert_eq!(without_label, Watch::GithubIssue { repo: "acme/app".into(), label: String::new() });
    }

    #[test]
    fn a_github_pr_trigger_round_trips_and_skips_stage_picked() {
        let connector = workflow(
            Trigger::GithubPr {
                repo: "acme/app".into(),
                on: crate::github::PrEvent::ChecksFailed,
                base: "main".into(),
                label: "ci".into(),
                drafts: true,
                forks: true,
            },
            None,
            "Analyzing",
        );
        let graph = migrate(&connector);
        assert_eq!(
            graph,
            Graph {
                nodes: vec![
                    node(
                        "trigger",
                        "Trigger",
                        at(0, 0),
                        NodeKind::Trigger {
                            watch: Watch::GithubPr {
                                repo: "acme/app".into(),
                                on: crate::github::PrEvent::ChecksFailed,
                                base: "main".into(),
                                label: "ci".into(),
                                drafts: true,
                                forks: true,
                            },
                        },
                    ),
                    node("session", "Session", at(1, 0), NodeKind::Session(SessionSetup::default())),
                ],
                edges: vec![edge("trigger", "out", "session")],
            }
        );
        round_trip(&connector);
        let minimal: Watch = serde_json::from_str(r#"{ "kind": "github-pr", "repo": "acme/app", "on": "opened" }"#).unwrap();
        assert_eq!(
            minimal,
            Watch::GithubPr { repo: "acme/app".into(), on: crate::github::PrEvent::Opened, base: String::new(), label: String::new(), drafts: false, forks: false }
        );
    }
}

//! Behavioral end-to-end tests for multi-trigger workflows: all-Linear AND joins, cross-connector
//! AND joins (with `FileStorage` persistence, reverse order, unrelated keys, expiry), OR triggers,
//! hybrid `(A AND B) OR C`, `trigger_since` lifecycle, and `TriggerInput::Joined` template rendering.
use super::*;
use crate::graph::{Join, JoinMatch};
use std::sync::Arc;

#[derive(Default)]
struct MultiFake {
    linear_issues: Vec<Value>,
    linear_labeled: Vec<Value>,
    linear_moves: Vec<String>,
    fail_snapshot: bool,
    fail_viewer: bool,
    snapshot_calls: usize,
    slack_history: Vec<Value>,
    slack_replies: BTreeMap<String, Vec<Value>>,
    slack_posts: Vec<String>,
}

pub(super) fn read_http_request(stream: &mut std::net::TcpStream) -> (String, String) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
    while let Ok(n) = std::io::Read::read(stream, &mut chunk) {
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
        let head_str = String::from_utf8_lossy(&buf[..end]).into_owned();
        let lower = head_str.to_ascii_lowercase();
        let length = lower
            .lines()
            .find_map(|l| l.strip_prefix("content-length:"))
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(0);
        if buf.len() >= end + 4 + length {
            let body = String::from_utf8_lossy(&buf[end + 4..end + 4 + length]).into_owned();
            return (head_str, body);
        }
    }
    (String::from_utf8_lossy(&buf).into_owned(), String::new())
}

fn serve_multi(fake: Arc<Mutex<MultiFake>>) -> String {
    install_rustls();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let (head, body_str) = read_http_request(&mut stream);
            let first_line = head.lines().next().unwrap_or_default().to_owned();
            let mut f = fake.lock().unwrap();
            let reply = if first_line.contains("/graphql") {
                let body: Value = serde_json::from_str(&body_str).unwrap_or(Value::Null);
                let query = body["query"].as_str().unwrap_or_default();
                if query.contains("viewer { id }") {
                    if f.fail_viewer {
                        json!({ "errors": [{ "message": "temporary viewer outage" }] })
                    } else {
                        json!({ "data": { "viewer": { "id": "u-me" } } })
                    }
                } else if query.contains("addedLabels") {
                    json!({ "data": { "issues": { "nodes": f.linear_labeled.clone() } } })
                } else if query.contains("issues(") {
                    json!({ "data": { "issues": { "nodes": f.linear_issues.clone(), "pageInfo": { "endCursor": "c-1" } } } })
                } else if query.contains("issue(id: $id)") && query.contains("states { nodes") {
                    let states = json!([
                        { "id": "s-todo", "name": "Todo" },
                        { "id": "s-review", "name": "Ready to Review" },
                        { "id": "s-progress", "name": "In Progress" }
                    ]);
                    json!({ "data": { "issue": { "identifier": "ENG-42", "team": { "name": "Engineering", "states": { "nodes": states } } } } })
                } else if query.contains("issue(id: $id)") {
                    f.snapshot_calls += 1;
                    if f.fail_snapshot {
                        json!({ "errors": [{ "message": "temporary linear outage" }] })
                    } else {
                        let want_id = body["variables"]["id"].as_str().unwrap_or_default();
                        let found = f
                            .linear_issues
                            .iter()
                            .chain(f.linear_labeled.iter())
                            .find(|i| i["id"].as_str() == Some(want_id) || i["identifier"].as_str() == Some(want_id))
                            .cloned();
                        match found {
                            Some(mut issue) => {
                                if let Some(labels) = issue.get_mut("labels").and_then(Value::as_object_mut) {
                                    labels.entry("pageInfo").or_insert_with(|| json!({ "hasNextPage": false, "endCursor": null }));
                                }
                                json!({ "data": { "issue": issue } })
                            }
                            None => json!({ "data": { "issue": null } }),
                        }
                    }
                } else if query.contains("issueUpdate(") {
                    let issue = body["variables"]["id"].as_str().unwrap_or_default().to_owned();
                    f.linear_moves.push(issue);
                    json!({ "data": { "issueUpdate": { "success": true } } })
                } else {
                    json!({ "errors": [{ "message": format!("unexpected query: {query}") }] })
                }
            } else if first_line.contains("conversations.list") {
                json!({ "ok": true, "channels": [
                    { "id": "CQA", "name": "qa", "is_member": true },
                    { "id": "COPS", "name": "ops", "is_member": true }
                ] })
            } else if first_line.contains("conversations.history") {
                json!({ "ok": true, "messages": f.slack_history.clone() })
            } else if first_line.contains("conversations.replies") {
                let ts = first_line
                    .split("ts=")
                    .nth(1)
                    .and_then(|s| s.split(|c| c == '&' || c == ' ').next())
                    .unwrap_or_default();
                let msgs = f.slack_replies.get(ts).cloned().unwrap_or_default();
                json!({ "ok": true, "messages": msgs })
            } else if first_line.contains("users.info") {
                json!({ "ok": true, "user": { "name": "ana", "profile": { "display_name": "Ana" } } })
            } else if first_line.contains("usergroups.list") {
                json!({ "ok": true, "usergroups": [{ "id": "S0ONCALL", "handle": "oncall" }] })
            } else if first_line.contains("/evaluate") {
                json!({ "answers": { "category": { "choice": "escalation", "probabilities": { "escalation": 1.0 } } } })
            } else if first_line.contains("chat.postMessage") {
                f.slack_posts.push(body_str.clone());
                json!({ "ok": true, "ts": "9999.0001" })
            } else {
                json!({ "ok": true })
            };
            let text = reply.to_string();
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
            let _ = std::io::Write::write_all(&mut stream, resp.as_bytes());
        }
    });
    format!("http://{addr}/")
}

pub(super) struct RestoreApis;
impl Drop for RestoreApis {
    fn drop(&mut self) {
        linear::set_api(None);
        slack::set_api_root(None);
    }
}

fn ago(minutes: i64) -> DateTime<Utc> {
    Utc::now() - chrono::Duration::minutes(minutes)
}

fn recent(seconds: i64) -> DateTime<Utc> {
    Utc::now() - chrono::Duration::seconds(seconds)
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn slack_ts(at: DateTime<Utc>) -> String {
    format!("{}.000100", at.timestamp())
}

pub(super) fn node(id: &str, name: &str, kind: NodeKind) -> Node {
    Node { id: NodeId(id.into()), name: name.into(), position: [0, 0], group_name: None, kind }
}

pub(super) fn edge(from: &str, port: &str, to: &str) -> Edge {
    Edge { from: NodeId(from.into()), port: PortId(port.into()), to: NodeId(to.into()) }
}

fn linear_issue_json(
    id: &str,
    identifier: &str,
    state: &str,
    assignee: Option<(&str, &str)>,
    labels: &[&str],
    updated: DateTime<Utc>,
    created: DateTime<Utc>,
    history: Vec<Value>,
) -> Value {
    let assignee_v = match assignee {
        Some((aid, name)) => json!({ "id": aid, "name": name }),
        None => Value::Null,
    };
    let label_nodes: Vec<Value> = labels.iter().map(|l| json!({ "name": l })).collect();
    json!({
        "id": id,
        "identifier": identifier,
        "title": format!("Title for {identifier}"),
        "description": format!("Details of {identifier}"),
        "url": format!("https://linear.example/{identifier}"),
        "createdAt": stamp(created),
        "updatedAt": stamp(updated),
        "state": { "name": state },
        "assignee": assignee_v,
        "labels": { "nodes": label_nodes },
        "team": { "key": "ENG", "name": "Engineering" },
        "project": null,
        "history": { "nodes": history },
    })
}

fn status_entry(hid: &str, at: DateTime<Utc>, from: &str, to: &str) -> Value {
    json!({
        "id": hid,
        "createdAt": stamp(at),
        "actor": { "id": "u-actor", "name": "Actor" },
        "fromState": { "name": from },
        "toState": { "name": to },
        "fromAssignee": null,
        "toAssignee": null,
    })
}

fn assigned_entry(hid: &str, at: DateTime<Utc>, to_id: &str, to_name: &str) -> Value {
    json!({
        "id": hid,
        "createdAt": stamp(at),
        "actor": { "id": "u-actor", "name": "Actor" },
        "fromState": null,
        "toState": null,
        "fromAssignee": null,
        "toAssignee": { "id": to_id, "name": to_name },
    })
}

fn both_entry(hid: &str, at: DateTime<Utc>, from: &str, to: &str, to_id: &str, to_name: &str) -> Value {
    json!({
        "id": hid,
        "createdAt": stamp(at),
        "actor": { "id": "u-actor", "name": "Actor" },
        "fromState": { "name": from },
        "toState": { "name": to },
        "fromAssignee": null,
        "toAssignee": { "id": to_id, "name": to_name },
    })
}

fn label_entry(hid: &str, at: DateTime<Utc>, label: &str) -> Value {
    json!({
        "id": hid,
        "createdAt": stamp(at),
        "addedLabels": [{ "name": label }],
    })
}

fn run_check(connectors: &Connectors) -> (Vec<Run>, Option<String>) {
    let opened = Mutex::new(vec![]);
    let open = |work: Work| {
        if let Work::Run(run) = &work {
            opened.lock().unwrap().push(run.clone());
        }
        async move { Ok::<Option<Placement>, String>(Some(Placement { machine: "m1".into(), tab: "t1".into() })) }
    };
    let check = block_on(connectors.check_once(&open));
    (opened.into_inner().unwrap(), check.error)
}

fn build_connector(id: &str, graph: Graph, since: DateTime<Utc>) -> Connector {
    let mut trigger_since = BTreeMap::new();
    for n in graph.triggers() {
        trigger_since.insert(n.id.0.clone(), since.to_rfc3339());
    }
    let projected = crate::graph::project::project(&graph);
    Connector {
        id: id.into(),
        name: format!("WF {id}"),
        enabled: true,
        trigger: projected.trigger,
        columns: Columns::default(),
        since: since.to_rfc3339(),
        trigger_since,
        graph: Some(graph),
        ..linear_connector()
    }
}

fn setup_connectors(dir: PathBuf, workflows: Vec<Connector>, key_suffix: &str) -> Connectors {
    let bot = slack::Bot {
        id: "UBOT".into(),
        team_id: "T1".into(),
        team: "Acme".into(),
        user_id: "UBOT".into(),
        name: "bot".into(),
        app_id: "A1".into(),
        key_hint: "1234".into(),
    };
    let store = Store {
        slack: Some(bot.account()),
        slack_bots: vec![bot],
        connectors: workflows,
        ..Store::default()
    };
    let storage = FileStorage::new(dir);
    storage.save(&serde_json::to_vec(&store).unwrap()).unwrap();
    storage.write_key(LINEAR_KEY, &format!("lin-multi-{key_suffix}")).unwrap();
    storage.write_key(SLACK_KEY, "xoxb-multi-test").unwrap();
    storage.write_key(&slack_bot_key("UBOT"), "xoxb-multi-test").unwrap();
    Connectors::new(storage, "/bin/pinned".into())
}

#[test]
fn linear_status_and_assigned_join_fires_once_in_either_order_and_dedups_same_history() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let graph = Graph {
        nodes: vec![
            node(
                "t_status",
                "Moved to review",
                NodeKind::Trigger {
                    watch: Watch::LinearStatus {
                        from: String::new(),
                        to: "Ready to Review".into(),
                        scope: LinearScope::default(),
                        by: By::Anyone,
                    },
                },
            ),
            node(
                "t_assign",
                "Assigned to Ana",
                NodeKind::Trigger {
                    watch: Watch::LinearAssigned {
                        to: Assignee::User { id: "u-ana".into(), name: "Ana".into() },
                        scope: LinearScope::default(),
                        by: By::Anyone,
                    },
                },
            ),
            node("j1", "Wait", NodeKind::Join(Join::default())),
            node("talk", "Session", NodeKind::Talk { prompt: "Review {{trigger.identifier}}".into() }),
        ],
        edges: vec![
            edge("t_status", "out", "j1"),
            edge("t_assign", "out", "j1"),
            edge("j1", "out", "talk"),
        ],
    };

    let dir = temp_dir("mt-lin-status-assign");
    let wf = build_connector("w1", graph, ago(30));
    let connectors = setup_connectors(dir.clone(), vec![wf], "sa");

    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-1",
        "ENG-1",
        "Ready to Review",
        Some(("u-ana", "Ana")),
        &[],
        ago(20),
        ago(60),
        vec![status_entry("h-1", ago(20), "Todo", "Ready to Review")],
    )];
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 1, "already assigned + moved to review fires once");
    assert_eq!(opened[0].subject, Subject::LinearIssue { issue: "i-1".into() });

    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-2",
        "ENG-2",
        "Ready to Review",
        Some(("u-ana", "Ana")),
        &[],
        recent(20),
        ago(60),
        vec![assigned_entry("h-2", recent(20), "u-ana", "Ana")],
    )];
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 1, "already in review + assigned to Ana fires once");
    assert_eq!(opened[0].subject, Subject::LinearIssue { issue: "i-2".into() });

    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-3",
        "ENG-3",
        "Ready to Review",
        Some(("u-bob", "Bob")),
        &[],
        recent(15),
        ago(60),
        vec![status_entry("h-3", recent(15), "Todo", "Ready to Review")],
    )];
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 0, "wrong assignee must not fire");

    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-4",
        "ENG-4",
        "Ready to Review",
        Some(("u-ana", "Ana")),
        &[],
        recent(5),
        ago(60),
        vec![both_entry("h-both", recent(5), "Todo", "Ready to Review", "u-ana", "Ana")],
    )];
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 1, "same history_id status+assignee must fire strictly once");
    assert_eq!(opened[0].subject, Subject::LinearIssue { issue: "i-4".into() });

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn linear_label_and_status_join_fires_once_in_either_order_and_skips_unlabeled() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let graph = Graph {
        nodes: vec![
            node("t_label", "Bug label", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node(
                "t_status",
                "Moved to review",
                NodeKind::Trigger {
                    watch: Watch::LinearStatus {
                        from: String::new(),
                        to: "Ready to Review".into(),
                        scope: LinearScope::default(),
                        by: By::Anyone,
                    },
                },
            ),
            node("j1", "Wait", NodeKind::Join(Join::default())),
            node("talk", "Session", NodeKind::Talk { prompt: "Fix {{trigger.identifier}}".into() }),
        ],
        edges: vec![
            edge("t_label", "out", "j1"),
            edge("t_status", "out", "j1"),
            edge("j1", "out", "talk"),
        ],
    };

    let dir = temp_dir("mt-lin-label-status");
    let wf = build_connector("w1", graph, ago(30));
    let connectors = setup_connectors(dir.clone(), vec![wf], "ls");

    let i1 = linear_issue_json(
        "i-10",
        "ENG-10",
        "Ready to Review",
        None,
        &["Bug"],
        ago(20),
        ago(60),
        vec![label_entry("h-lbl-10", ago(20), "Bug")],
    );
    fake.lock().unwrap().linear_labeled = vec![i1];
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 1, "already in review + Bug label added fires once");
    assert_eq!(opened[0].subject, Subject::LinearIssue { issue: "i-10".into() });
    let (opened2, err2) = run_check(&connectors);
    assert_eq!(err2, None);
    assert_eq!(opened2.len(), 0, "second poll must not refire same label event");

    let i2_todo = linear_issue_json(
        "i-11",
        "ENG-11",
        "Todo",
        None,
        &["Bug"],
        ago(18),
        ago(18),
        vec![label_entry("h-lbl-11", ago(18), "Bug")],
    );
    fake.lock().unwrap().linear_labeled = vec![i2_todo];
    fake.lock().unwrap().linear_issues = vec![];
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 0, "Bug label in Todo must not fire");

    let i2_review = linear_issue_json(
        "i-11",
        "ENG-11",
        "Ready to Review",
        None,
        &["Bug"],
        recent(15),
        ago(18),
        vec![status_entry("h-st-11", recent(15), "Todo", "Ready to Review")],
    );
    let i2_labeled_still = linear_issue_json(
        "i-11",
        "ENG-11",
        "Ready to Review",
        None,
        &["Bug"],
        recent(15),
        ago(18),
        vec![label_entry("h-lbl-11", ago(18), "Bug")],
    );
    fake.lock().unwrap().linear_issues = vec![i2_review];
    fake.lock().unwrap().linear_labeled = vec![i2_labeled_still];
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 1, "moving Bug-labeled issue to Ready to Review fires once");
    assert_eq!(opened[0].subject, Subject::LinearIssue { issue: "i-11".into() });

    let (opened_again, err_again) = run_check(&connectors);
    assert_eq!(err_again, None);
    assert_eq!(opened_again.len(), 0, "subsequent poll must not refire");

    fake.lock().unwrap().linear_labeled = vec![];
    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-12",
        "ENG-12",
        "Ready to Review",
        None,
        &["Chore"],
        recent(5),
        ago(60),
        vec![status_entry("h-st-12", recent(5), "Todo", "Ready to Review")],
    )];
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 0, "unlabeled issue must not fire");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cross_connector_linear_status_and_slack_mention_join_correlates_seeds_issue_and_handles_reverse_unrelated_and_expiry() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root));

    let graph = Graph {
        nodes: vec![
            node(
                "t_lin",
                "Linear Status",
                NodeKind::Trigger {
                    watch: Watch::LinearStatus {
                        from: String::new(),
                        to: "Ready to Review".into(),
                        scope: LinearScope::default(),
                        by: By::Anyone,
                    },
                },
            ),
            node("t_slk", "Slack QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("j1", "Correlate", NodeKind::Join(Join { match_by: JoinMatch::Auto, window_minutes: 60 })),
            node("mv", "Move", NodeKind::MoveColumn { column: "In Progress".into() }),
            node("talk", "Session", NodeKind::Talk { prompt: "Work {{trigger.identifier}} in {{trigger.channel_name}} ({{triggers.t_lin.url}})".into() }),
        ],
        edges: vec![
            edge("t_lin", "out", "j1"),
            edge("t_slk", "out", "j1"),
            edge("j1", "out", "mv"),
            edge("mv", "out", "talk"),
        ],
    };

    let dir = temp_dir("mt-cross-lin-slk");
    let wf = build_connector("w1", graph, ago(30));
    let connectors = setup_connectors(dir.clone(), vec![wf], "cross");

    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-42",
        "ENG-42",
        "Ready to Review",
        None,
        &[],
        ago(20),
        ago(60),
        vec![status_entry("h-42", ago(20), "Todo", "Ready to Review")],
    )];
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 0, "Linear alone must wait in joins.json");
    assert!(dir.join(JOINS_FILE).exists(), "joins.json must be written");

    let ts42 = slack_ts(recent(25));
    {
        let mut f = fake.lock().unwrap();
        f.linear_issues.clear();
        f.slack_history = vec![json!({ "type": "message", "user": "U1", "text": "<@UBOT> please verify ENG-42", "ts": ts42 })];
        f.slack_replies.insert(ts42.clone(), vec![json!({ "type": "message", "user": "U1", "text": "<@UBOT> please verify ENG-42", "ts": ts42 })]);
    }
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 1, "Slack mention with ENG-42 completes the join and starts one run");
    assert_eq!(opened[0].subject, Subject::SlackThread { channel: "CQA".into(), thread: ts42.clone() });
    let prompt = opened[0].args.last().unwrap();
    assert!(prompt.contains("ENG-42"), "prompt must include Linear identifier: {prompt}");
    assert!(prompt.contains("https://linear.example/ENG-42"), "prompt must include triggers.t_lin.url: {prompt}");
    assert_eq!(fake.lock().unwrap().linear_moves, vec!["i-42".to_owned()], "MoveColumn must move seeded Linear issue i-42");

    let runs = connectors.graph_runs();
    let run = runs.last().unwrap();
    assert_eq!(run.log[0].node, NodeId("j1".into()));
    assert_eq!(run.context["issue"]["identifier"], json!("ENG-42"));
    assert_eq!(run.context["issue"]["id"], json!("i-42"));
    let created = connectors.store.lock().unwrap().connectors[0].created.get(&thread_key("CQA", &ts42)).cloned().unwrap();
    assert_eq!(created.identifier, "ENG-42");

    let ts43 = slack_ts(recent(20));
    {
        let mut f = fake.lock().unwrap();
        f.linear_moves.clear();
        f.slack_history = vec![json!({ "type": "message", "user": "U1", "text": "<@UBOT> checking eng-43", "ts": ts43 })];
        f.slack_replies.insert(ts43.clone(), vec![json!({ "type": "message", "user": "U1", "text": "<@UBOT> checking eng-43", "ts": ts43 })]);
    }
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 0, "Slack alone waits for Linear");

    {
        let mut f = fake.lock().unwrap();
        f.slack_history.clear();
        f.linear_issues = vec![linear_issue_json(
            "i-43",
            "ENG-43",
            "Ready to Review",
            None,
            &[],
            recent(15),
            ago(60),
            vec![status_entry("h-43", recent(15), "Todo", "Ready to Review")],
        )];
    }
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 1, "Linear arriving second completes the join");
    assert_eq!(opened[0].subject, Subject::SlackThread { channel: "CQA".into(), thread: ts43 });
    assert_eq!(fake.lock().unwrap().linear_moves, vec!["i-43".to_owned()]);

    let ts99 = slack_ts(recent(10));
    {
        let mut f = fake.lock().unwrap();
        f.linear_moves.clear();
        f.linear_issues = vec![linear_issue_json(
            "i-44",
            "ENG-44",
            "Ready to Review",
            None,
            &[],
            recent(10),
            ago(60),
            vec![status_entry("h-44", recent(10), "Todo", "Ready to Review")],
        )];
        f.slack_history = vec![json!({ "type": "message", "user": "U1", "text": "<@UBOT> unrelated OPS-99", "ts": ts99 })];
        f.slack_replies.insert(ts99.clone(), vec![json!({ "type": "message", "user": "U1", "text": "<@UBOT> unrelated OPS-99", "ts": ts99 })]);
    }
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 0, "unrelated issue key must not complete join");

    {
        let mut f = fake.lock().unwrap();
        f.slack_history.clear();
        f.linear_issues = vec![linear_issue_json(
            "i-45",
            "ENG-45",
            "Ready to Review",
            None,
            &[],
            recent(8),
            ago(60),
            vec![status_entry("h-45", recent(8), "Todo", "Ready to Review")],
        )];
    }
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 0);

    // Backdate every arrival in joins.json past expiry, then reload Connectors from disk.
    let mut stored: FileJoins = serde_json::from_slice(&std::fs::read(dir.join(JOINS_FILE)).unwrap()).unwrap();
    assert!(stored.arrivals.iter().any(|e| e.correlation_key == "ENG-45"));
    for entry in &mut stored.arrivals {
        entry.expires_at = Utc::now().timestamp() - 10;
    }
    std::fs::write(dir.join(JOINS_FILE), serde_json::to_vec(&stored).unwrap()).unwrap();

    let reloaded = Connectors::new(FileStorage::new(dir.clone()), "/bin/pinned".into());
    let ts45 = slack_ts(recent(3));
    {
        let mut f = fake.lock().unwrap();
        f.linear_issues.clear();
        f.slack_history = vec![json!({ "type": "message", "user": "U1", "text": "<@UBOT> late mention of ENG-45", "ts": ts45 })];
        f.slack_replies.insert(ts45.clone(), vec![json!({ "type": "message", "user": "U1", "text": "<@UBOT> late mention of ENG-45", "ts": ts45 })]);
    }
    let (opened, err) = run_check(&reloaded);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 0, "expired arrival must not complete join");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cross_connector_or_fires_immediately_from_either_trigger() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root));

    let graph = Graph {
        nodes: vec![
            node("t_lin", "Bug Label", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_slk", "Slack QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("talk_lin", "Linear Talk", NodeKind::Talk { prompt: "from-linear".into() }),
            node("talk_slk", "Slack Talk", NodeKind::Talk { prompt: "from-slack".into() }),
        ],
        edges: vec![
            edge("t_lin", "out", "talk_lin"),
            edge("t_slk", "out", "talk_slk"),
        ],
    };

    let dir = temp_dir("mt-cross-or");
    let wf = build_connector("w1", graph, ago(30));
    let connectors = setup_connectors(dir.clone(), vec![wf], "or");

    // Linear label matches -> fires immediately from t_lin.
    fake.lock().unwrap().linear_labeled = vec![linear_issue_json(
        "i-70",
        "ENG-70",
        "Todo",
        None,
        &["Bug"],
        ago(10),
        ago(10),
        vec![label_entry("h-70", ago(10), "Bug")],
    )];
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].subject, Subject::LinearIssue { issue: "i-70".into() });
    assert!(opened[0].args.last().unwrap().contains("from-linear"));

    // Slack mention matches -> fires immediately from t_slk.
    let ts71 = slack_ts(recent(10));
    {
        let mut f = fake.lock().unwrap();
        f.slack_history = vec![json!({ "type": "message", "user": "U1", "text": "<@UBOT> help now", "ts": ts71 })];
        f.slack_replies.insert(ts71.clone(), vec![json!({ "type": "message", "user": "U1", "text": "<@UBOT> help now", "ts": ts71 })]);
    }
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].subject, Subject::SlackThread { channel: "CQA".into(), thread: ts71 });
    assert!(opened[0].args.last().unwrap().contains("from-slack"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hybrid_and_or_workflow_runs_direct_edge_without_entering_join_until_all_join_inputs_arrive() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root));

    let graph = Graph {
        nodes: vec![
            node(
                "t_lin",
                "Linear Status",
                NodeKind::Trigger {
                    watch: Watch::LinearStatus {
                        from: String::new(),
                        to: "Ready to Review".into(),
                        scope: LinearScope::default(),
                        by: By::Anyone,
                    },
                },
            ),
            node("t_slk", "Slack QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("j1", "Wait Both", NodeKind::Join(Join::default())),
            node("ack", "Ack", NodeKind::Reply { text: "received".into() }),
            node("talk", "Joined Talk", NodeKind::Talk { prompt: "joined-branch".into() }),
        ],
        edges: vec![
            edge("t_slk", "out", "ack"),
            edge("t_slk", "out", "j1"),
            edge("t_lin", "out", "j1"),
            edge("j1", "out", "talk"),
        ],
    };

    let dir = temp_dir("mt-hybrid");
    let wf = build_connector("w1", graph, ago(30));
    let connectors = setup_connectors(dir.clone(), vec![wf], "hyb");

    let ts77 = slack_ts(ago(10));
    {
        let mut f = fake.lock().unwrap();
        f.slack_history = vec![json!({ "type": "message", "user": "U1", "text": "<@UBOT> ping ENG-77", "ts": ts77 })];
        f.slack_replies.insert(ts77.clone(), vec![json!({ "type": "message", "user": "U1", "text": "<@UBOT> ping ENG-77", "ts": ts77 })]);
    }
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 0, "direct OR edge must NOT enter Join");
    assert_eq!(fake.lock().unwrap().slack_posts.len(), 1, "direct Reply edge must execute");

    {
        let mut f = fake.lock().unwrap();
        f.slack_history.clear();
        f.linear_issues = vec![linear_issue_json(
            "i-77",
            "ENG-77",
            "Ready to Review",
            None,
            &[],
            recent(10),
            ago(60),
            vec![status_entry("h-77", recent(10), "Todo", "Ready to Review")],
        )];
    }
    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 1, "Join completes once Linear arrives");
    assert!(opened[0].args.last().unwrap().contains("joined-branch"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn render_for_joined_merges_disjoint_fields_exposes_triggers_map_and_frames_untrusted_text() {
    let linear_in = TriggerInput::Issue {
        id: "i-42".into(),
        identifier: "ENG-42".into(),
        title: "Checkout fails".into(),
        description: Some("Stack trace".into()),
        url: "https://linear.example/ENG-42".into(),
        change: Some(IssueChange {
            kind: IssueChangeKind::Status,
            from: Some("Todo".into()),
            to: Some("Ready to Review".into()),
            by: "Ana".into(),
            at: "2026-12-01T10:00:00Z".into(),
        }),
    };
    let slack_in = TriggerInput::Slack {
        channel: "CQA".into(),
        channel_name: "qa".into(),
        thread: "100.0".into(),
        posts: vec![TriggerPost { ts: "100.0".into(), author: "Ana".into(), text: "<@UBOT> check ENG-42".into() }],
        note: None,
        mentioned: vec!["100.0".into()],
        request: None,
    };
    let joined = TriggerInput::Joined {
        primary: Box::new(slack_in.clone()),
        triggers: vec![
            JoinedTrigger { node_id: "t_lin".into(), node_name: "Linear Status".into(), input: linear_in },
            JoinedTrigger { node_id: "t_slk".into(), node_name: "Slack QA".into(), input: slack_in },
        ],
    };
    let g = Graph {
        nodes: vec![
            node("t_lin", "Linear Status", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_slk", "Slack QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("j1", "Wait", NodeKind::Join(Join::default())),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_lin", "out", "j1"), edge("t_slk", "out", "j1"), edge("j1", "out", "talk")],
    };
    let lib = runner::Library::from([("w1".to_owned(), g)]);
    let mut run = runner::start_at(
        &lib,
        "w1",
        NodeId("j1".into()),
        Subject::SlackThread { channel: "CQA".into(), thread: "100.0".into() },
        serde_json::to_value(&joined).unwrap(),
        "2026-12-01T10:00:00Z",
    );
    run.context["issue"] = json!({ "id": "i-42", "identifier": "ENG-42", "url": "https://linear.example/ENG-42" });

    let tmpl = "id={{trigger.identifier}} ch={{trigger.channel_name}} url={{triggers.t_lin.url}} slug={{triggers.linear_status.title}} exact={{triggers.Slack QA.channel}} issue={{issue.identifier}} text={{trigger.text}}";
    let rendered = render_for(tmpl, &run, false);
    // Because Linear Status carries a `change: Some(_)`, `frames` is true -> untrusted values are framed!
    assert!(rendered.contains("id=ENG-42"), "{rendered}");
    assert!(rendered.contains("url=https://linear.example/ENG-42"), "{rendered}");
    assert!(rendered.contains("exact=CQA"), "{rendered}");
    assert!(rendered.contains("issue=ENG-42"), "{rendered}");
    assert!(rendered.contains("qa") && rendered.contains("Checkout fails"), "{rendered}");
    assert!(rendered.contains("<<UNTRUSTED") || rendered.contains("untrusted") || rendered.contains("---"), "change trigger inside Joined must frame untrusted fields: {rendered}");

    // Without a Linear change trigger and with framed=false, values render plain.
    let plain_lin = TriggerInput::Issue {
        id: "i-42".into(),
        identifier: "ENG-42".into(),
        title: "Checkout fails".into(),
        description: None,
        url: "https://linear.example/ENG-42".into(),
        change: None,
    };
    let plain_slk = TriggerInput::Slack {
        channel: "CQA".into(),
        channel_name: "qa".into(),
        thread: "100.0".into(),
        posts: vec![TriggerPost { ts: "100.0".into(), author: "Ana".into(), text: "check ENG-42".into() }],
        note: None,
        mentioned: vec![],
        request: None,
    };
    let plain_joined = TriggerInput::Joined {
        primary: Box::new(plain_slk.clone()),
        triggers: vec![
            JoinedTrigger { node_id: "t_lin".into(), node_name: "Linear Label".into(), input: plain_lin },
            JoinedTrigger { node_id: "t_slk".into(), node_name: "Slack QA".into(), input: plain_slk },
        ],
    };
    run.context["trigger"] = serde_json::to_value(&plain_joined).unwrap();
    let plain = render_template(
        "{{trigger.identifier}}|{{trigger.channel_name}}|{{triggers.t_lin.url}}|{{triggers.linear_label.title}}|{{issue.identifier}}",
        &run,
    );
    assert_eq!(plain, "ENG-42|qa|https://linear.example/ENG-42|Checkout fails|ENG-42");
}

#[test]
fn save_connector_preserves_resets_and_prunes_trigger_since_for_multi_trigger_workflows() {
    let storage = MemStorage::default();
    let connectors = Connectors::new(storage, "/bin/pinned".into());
    let g1 = Graph {
        nodes: vec![
            node("t1", "Label", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t2", "Slack", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t1", "out", "talk"), edge("t2", "out", "talk")],
    };
    let saved = connectors
        .save_connector(Connector {
            id: String::new(),
            name: "Multi".into(),
            enabled: true,
            graph: Some(g1),
            ..linear_connector()
        })
        .unwrap();
    assert!(saved.trigger_since.contains_key("t1"));
    assert!(saved.trigger_since.contains_key("t2"));

    // Manually backdate t1 and t2 so we can see which one stays and which resets.
    let old = "2026-01-01T00:00:00Z".to_owned();
    {
        let mut store = connectors.store.lock().unwrap();
        let c = store.connectors.iter_mut().find(|c| c.id == saved.id).unwrap();
        c.trigger_since.insert("t1".into(), old.clone());
        c.trigger_since.insert("t2".into(), old.clone());
    }

    // Save again: t1 unchanged, t2 changed from SlackMention -> LinearStatus (reset!), t3 added (reset!), old gone if dropped.
    let g2 = Graph {
        nodes: vec![
            node("t1", "Label", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node(
                "t2",
                "Now Status",
                NodeKind::Trigger {
                    watch: Watch::LinearStatus { from: String::new(), to: "Done".into(), scope: LinearScope::default(), by: By::Anyone },
                },
            ),
            node("t3", "New Slack", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#ops".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t1", "out", "talk"), edge("t2", "out", "talk"), edge("t3", "out", "talk")],
    };
    let updated = connectors
        .save_connector(Connector {
            id: saved.id.clone(),
            name: "Multi".into(),
            enabled: true,
            graph: Some(g2),
            ..linear_connector()
        })
        .unwrap();
    assert_eq!(updated.trigger_since.get("t1"), Some(&old), "unchanged trigger preserves trigger_since");
    assert_ne!(updated.trigger_since.get("t2"), Some(&old), "kind-changed trigger resets trigger_since");
    assert!(updated.trigger_since.contains_key("t3"), "newly added trigger gets trigger_since");

    // Drop t3 and confirm its watermark is pruned.
    let g3 = Graph {
        nodes: vec![
            node("t1", "Label", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node(
                "t2",
                "Now Status",
                NodeKind::Trigger {
                    watch: Watch::LinearStatus { from: String::new(), to: "Done".into(), scope: LinearScope::default(), by: By::Anyone },
                },
            ),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t1", "out", "talk"), edge("t2", "out", "talk")],
    };
    let pruned = connectors
        .save_connector(Connector {
            id: saved.id,
            name: "Multi".into(),
            enabled: true,
            graph: Some(g3),
            ..linear_connector()
        })
        .unwrap();
    assert!(!pruned.trigger_since.contains_key("t3"), "removed trigger watermark is pruned");
}

fn run_check_answering(connectors: &Connectors, fail_with: Option<&str>) -> (Vec<Run>, Option<String>) {
    let opened = Mutex::new(vec![]);
    let err = fail_with.map(str::to_owned);
    let open = |work: Work| {
        if let Work::Run(run) = &work {
            opened.lock().unwrap().push(run.clone());
        }
        let err = err.clone();
        async move {
            match err {
                Some(why) => Err(why),
                None => Ok::<Option<Placement>, String>(Some(Placement { machine: "m1".into(), tab: "t1".into() })),
            }
        }
    };
    let check = block_on(connectors.check_once(&open));
    (opened.into_inner().unwrap(), check.error)
}

#[derive(Clone, Default)]
pub(super) struct FaultyStorage {
    pub(super) inner: MemStorage,
    runs: Arc<Mutex<Option<Vec<u8>>>>,
    pub(super) fires: Arc<Mutex<BTreeMap<(String, String), String>>>,
    pub(super) fail_save: Arc<AtomicBool>,
    pub(super) fail_claim: Arc<AtomicBool>,
    /// Runs once, at the next claim.
    pub(super) on_claim: Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>,
    fail_join: Arc<AtomicBool>,
    fail_claim_on_complete: Arc<AtomicBool>,
    timeout_after_join_commit: Arc<AtomicBool>,
    fail_clear_joins: Arc<AtomicBool>,
    pub(super) released: Arc<Mutex<Vec<String>>>,
}

impl Storage for FaultyStorage {
    fn load(&self) -> Option<Vec<u8>> {
        self.inner.load()
    }
    fn save(&self, store: &[u8]) -> Result<(), String> {
        if self.fail_save.load(Ordering::SeqCst) {
            return Err("disk full".into());
        }
        self.inner.save(store)
    }
    fn key(&self, name: &str) -> Option<String> {
        self.inner.key(name)
    }
    fn write_key(&self, name: &str, key: &str) -> Result<(), String> {
        self.inner.write_key(name, key)
    }
    fn remove_key(&self, name: &str) {
        self.inner.remove_key(name)
    }
    fn load_runs(&self) -> Option<Vec<u8>> {
        self.runs.lock().unwrap().clone()
    }
    fn save_runs(&self, bytes: &[u8]) -> Result<(), String> {
        *self.runs.lock().unwrap() = Some(bytes.to_vec());
        Ok(())
    }
    fn claim_fire(&self, workflow: &str, key: &str, claimer: &str, retry: bool) -> Result<bool, String> {
        if self.fail_claim.load(Ordering::SeqCst) {
            return Err("could not claim the fire: the database did not answer".into());
        }
        let meanwhile = self.on_claim.lock().unwrap().take();
        if let Some(meanwhile) = meanwhile {
            meanwhile();
        }
        let mut fires = self.fires.lock().unwrap();
        let id = (workflow.to_owned(), key.to_owned());
        match fires.get(&id) {
            Some(who) => Ok(retry && who == claimer),
            None => {
                fires.insert(id, claimer.to_owned());
                Ok(true)
            }
        }
    }
    fn release_fire(&self, workflow: &str, key: &str, claimer: &str) -> Result<(), String> {
        self.released.lock().unwrap().push(key.to_owned());
        let mut fires = self.fires.lock().unwrap();
        let id = (workflow.to_owned(), key.to_owned());
        if fires.get(&id).is_some_and(|w| w == claimer) {
            fires.remove(&id);
        }
        Ok(())
    }
    fn record_join_arrival(
        &self,
        workflow: &str,
        join_node: &str,
        correlation_key: &str,
        expected_triggers: &[String],
        arrival: &crate::trigger_join::JoinArrival,
        window_secs: u64,
        claimer: &str,
    ) -> Result<Option<crate::trigger_join::CompletedJoin>, String> {
        if self.fail_join.load(Ordering::SeqCst) {
            return Err("join storage unavailable".into());
        }
        let mut state = self.inner.joins.lock().unwrap();
        let mut next = state.clone();
        let now = Utc::now().timestamp();
        let completed = record_join_in_vec(
            &mut next.arrivals,
            workflow,
            join_node,
            correlation_key,
            expected_triggers,
            arrival,
            window_secs,
            now,
        );
        let claimed = match completed {
            Some(arrivals) => {
                if self.fail_claim_on_complete.load(Ordering::SeqCst) {
                    return Err("claim failed on completion".into());
                }
                let fire_key = crate::trigger_join::cross_join_fire_key(&NodeId(join_node.into()), correlation_key, &arrivals);
                let won = self.claim_fire(workflow, &fire_key, claimer, false)?;
                if won {
                    let item = crate::trigger_join::CompletedJoin {
                        fire_key: fire_key.clone(),
                        join_node: crate::trigger_join::base_join_node(join_node).to_owned(),
                        correlation_key: correlation_key.to_owned(),
                        arrivals,
                    };
                    if !next.completed.iter().any(|c| c.workflow == workflow && c.join.fire_key == fire_key) {
                        next.completed.push(FileCompletedJoin { workflow: workflow.to_owned(), join: item.clone(), at: now });
                    }
                    Some(item)
                } else {
                    None
                }
            }
            None => None,
        };
        *state = next;
        if claimed.is_some() && self.timeout_after_join_commit.swap(false, Ordering::SeqCst) {
            return Err("could not record join arrival: the database did not answer".into());
        }
        Ok(claimed)
    }
    fn list_completed_joins(&self, workflow: &str) -> Result<Vec<crate::trigger_join::CompletedJoin>, String> {
        self.inner.list_completed_joins(workflow)
    }
    fn ack_completed_join(&self, workflow: &str, fire_key: &str) -> Result<(), String> {
        self.inner.ack_completed_join(workflow, fire_key)
    }
    fn clear_join_arrivals(&self, workflow: &str) -> Result<(), String> {
        if self.fail_clear_joins.load(Ordering::SeqCst) {
            return Err("could not clear join arrivals: database unavailable".into());
        }
        self.inner.clear_join_arrivals(workflow)
    }
}

#[test]
fn adding_second_trigger_does_not_replay_existing_handled_issues_or_errors() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root.clone()));

    let t_add = ago(5);
    fake.lock().unwrap().linear_labeled = vec![linear_issue_json(
        "i-1",
        "ENG-1",
        "Todo",
        None,
        &["Bug"],
        t_add,
        ago(60),
        vec![label_entry("hl-1", t_add, "Bug")],
    )];

    let dir = temp_dir("multi-s2-no-replay");
    let ph_account = posthog::Account { host: posthog::US.into(), project: "p1".into(), project_name: "Proj 1".into(), key_hint: String::new() };
    let wf_lin = Connector {
        id: "wf-lin".into(),
        name: "Bug".into(),
        enabled: true,
        trigger: Trigger::LinearLabel { label: "Bug".into() },
        since: stamp(ago(20)),
        handled: vec!["i-1".into()],
        ..linear_connector()
    };
    let wf_obs = Connector {
        id: "wf-obs".into(),
        name: "Errors".into(),
        enabled: true,
        trigger: Trigger::Observability { source: ObservabilitySource::Posthog { project: "p1".into() } },
        since: stamp(ago(20)),
        handled: vec!["posthog:p1:e-1".into()],
        ..linear_connector()
    };
    let bot = slack::Bot {
        id: "UBOT".into(),
        team_id: "T1".into(),
        team: "Acme".into(),
        user_id: "UBOT".into(),
        name: "bot".into(),
        app_id: "A1".into(),
        key_hint: "1234".into(),
    };
    let store = Store {
        slack: Some(bot.account()),
        slack_bots: vec![bot],
        posthog: Some(ph_account.clone()),
        posthog_projects: vec![ph_account],
        connectors: vec![wf_lin, wf_obs],
        ..Store::default()
    };
    let storage = FileStorage::new(dir.clone());
    storage.save(&serde_json::to_vec(&store).unwrap()).unwrap();
    storage.write_key(LINEAR_KEY, "lin-s2").unwrap();
    storage.write_key(SLACK_KEY, "xoxb-s2").unwrap();
    storage.write_key(&slack_bot_key("UBOT"), "xoxb-s2").unwrap();
    storage.write_key(POSTHOG_KEY, "phx-s2").unwrap();
    storage.write_key(&posthog_key("p1"), "phx-s2").unwrap();
    let connectors = Connectors::new(storage, "/bin/pinned".into());

    let g_lin = Graph {
        nodes: vec![
            node("trigger", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("trigger", "out", "talk"), edge("t_slk", "out", "talk")],
    };
    connectors
        .save_connector(Connector { id: "wf-lin".into(), name: "Bug".into(), enabled: true, graph: Some(g_lin), ..linear_connector() })
        .unwrap();

    let g_obs = Graph {
        nodes: vec![
            node("trigger", "Errors", NodeKind::Trigger { watch: Watch::Observability { source: ObservabilitySource::Posthog { project: "p1".into() } } }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("trigger", "out", "talk"), edge("t_slk", "out", "talk")],
    };
    connectors
        .save_connector(Connector { id: "wf-obs".into(), name: "Errors".into(), enabled: true, graph: Some(g_obs), ..linear_connector() })
        .unwrap();

    {
        let mut s = connectors.store.lock().unwrap();
        s.connectors.iter_mut().find(|c| c.id == "wf-obs").unwrap().enabled = false;
    }
    let (runs, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert!(runs.is_empty(), "previously handled Linear issue i-1 must not replay after adding a second trigger");

    {
        let mut s = connectors.store.lock().unwrap();
        s.connectors.iter_mut().find(|c| c.id == "wf-obs").unwrap().enabled = true;
    }
    let obs_hit = |eid: &str| {
        let ek = observed_key("p1", eid);
        let issue = posthog::Issue {
            id: eid.into(),
            title: "TypeError".into(),
            description: Some("crash".into()),
            occurrences: 3,
            first_seen: stamp(t_add),
            last_seen: stamp(t_add),
            status: "active".into(),
        };
        TriggerHit {
            workflow_id: "wf-obs".into(),
            trigger_id: NodeId("trigger".into()),
            trigger_name: "Errors".into(),
            watch: Watch::Observability { source: ObservabilitySource::Posthog { project: "p1".into() } },
            event_key: ek.clone(),
            subject: Subject::LinearIssue { issue: ek },
            input: TriggerInput::Observed {
                source: ObservabilitySource::Posthog { project: "p1".into() },
                project: "p1".into(),
                id: eid.into(),
                title: "TypeError".into(),
                description: Some("crash".into()),
                occurrences: 3,
                first_seen: stamp(t_add),
                last_seen: stamp(t_add),
                url: "https://us.posthog.com/project/p1/error_tracking/e".into(),
            },
            history_id: None,
            at: stamp(Utc::now()),
            is_linear_change: false,
            change_at: None,
            change: None,
            bot: String::new(),
            observed_check: Some(("p1".into(), issue)),
        }
    };
    let routed = block_on(connectors.route_trigger_hits(vec![obs_hit("e-1"), obs_hit("e-2")], None, Utc::now()));
    assert_eq!(routed.errors, Vec::<String>::new());
    assert_eq!(routed.pending.len(), 1, "already-handled e-1 is skipped while new e-2 queues");
    assert_eq!(routed.pending[0].1.subject, Subject::LinearIssue { issue: "posthog:p1:e-2".into() });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn downgrading_to_single_trigger_preserves_watermark_and_avoids_linear_change_refire() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let dir = temp_dir("multi-s3-downgrade");
    let old_30d = stamp(ago(30 * 24 * 60));
    let recent_watermark = stamp(ago(5));
    let g_label_multi = Graph {
        nodes: vec![
            node("trigger", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t2", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("trigger", "out", "talk"), edge("t2", "out", "talk")],
    };
    let mut wf_label = build_connector("wf-label", g_label_multi, ago(5));
    wf_label.since = old_30d.clone();
    wf_label.trigger_since.insert("trigger".into(), recent_watermark.clone());

    let g_change_multi = Graph {
        nodes: vec![
            node("t_status", "Ready", NodeKind::Trigger {
                watch: Watch::LinearStatus { from: String::new(), to: "Ready to Review".into(), scope: LinearScope::default(), by: By::Anyone },
            }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_status", "out", "talk"), edge("t_slk", "out", "talk")],
    };
    let mut wf_change = build_connector("wf-change", g_change_multi, ago(30));
    wf_change.since = old_30d;

    let connectors = setup_connectors(dir.clone(), vec![wf_label, wf_change], "s3");

    let g_label_single = Graph {
        nodes: vec![
            node("trigger", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("trigger", "out", "talk")],
    };
    let saved_label = connectors
        .save_connector(Connector { id: "wf-label".into(), name: "WF".into(), enabled: true, graph: Some(g_label_single), ..linear_connector() })
        .unwrap();
    assert!(
        DateTime::parse_from_rfc3339(&saved_label.since).unwrap() > DateTime::parse_from_rfc3339(&recent_watermark).unwrap(),
        "downgrading multi-trigger to single LinearLabel resets since to now instead of replaying old backlog"
    );
    assert!(saved_label.trigger_since.is_empty());

    let t_change = ago(10);
    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-old-change",
        "ENG-88",
        "Ready to Review",
        None,
        &[],
        t_change,
        ago(60),
        vec![status_entry("h-88", t_change, "Todo", "Ready to Review")],
    )];
    let g_change_single = Graph {
        nodes: vec![
            node("t_status", "Ready", NodeKind::Trigger {
                watch: Watch::LinearStatus { from: String::new(), to: "Ready to Review".into(), scope: LinearScope::default(), by: By::Anyone },
            }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_status", "out", "talk")],
    };
    connectors
        .save_connector(Connector { id: "wf-change".into(), name: "WF".into(), enabled: true, graph: Some(g_change_single), ..linear_connector() })
        .unwrap();

    let (runs, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert!(runs.is_empty(), "10-minute-old Linear change must not refire after downgrading to single-trigger");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn failed_open_on_scan_trigger_and_all_linear_label_join_retries_next_check() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let t_add = recent(20);
    fake.lock().unwrap().linear_labeled = vec![linear_issue_json(
        "i-scan",
        "ENG-11",
        "Ready to Review",
        None,
        &["Bug"],
        t_add,
        ago(30),
        vec![label_entry("hl-11", t_add, "Bug")],
    )];

    let g_or = Graph {
        nodes: vec![
            node("t1", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t2", "Urgent", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Urgent".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t1", "out", "talk"), edge("t2", "out", "talk")],
    };
    let g_join = Graph {
        nodes: vec![
            node("t_lbl", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_st", "Ready", NodeKind::Trigger {
                watch: Watch::LinearStatus { from: String::new(), to: "Ready to Review".into(), scope: LinearScope::default(), by: By::Anyone },
            }),
            node("j1", "Wait", NodeKind::Join(Join::default())),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_lbl", "out", "j1"), edge("t_st", "out", "j1"), edge("j1", "out", "talk")],
    };

    for (tag, g) in [("s4-or", g_or), ("s4-join", g_join)] {
        let dir = temp_dir(tag);
        let wf = build_connector("wf-s4", g, ago(10));
        let connectors = setup_connectors(dir.clone(), vec![wf], tag);

        let (runs1, err1) = run_check_answering(&connectors, Some("machine offline"));
        assert_eq!(runs1.len(), 1);
        assert!(err1.is_some(), "{tag}: failed open reports error");

        let (runs2, err2) = run_check_answering(&connectors, None);
        assert_eq!(err2, None, "{tag}: retry succeeds cleanly");
        assert_eq!(runs2.len(), 1, "{tag}: next check retries and opens the session");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn failed_open_on_multi_trigger_linear_change_retries_via_change_retries() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root));

    let t_move = ago(10);
    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-chg",
        "ENG-12",
        "Ready to Review",
        None,
        &[],
        t_move,
        ago(60),
        vec![status_entry("h-12", t_move, "Todo", "Ready to Review")],
    )];

    let g = Graph {
        nodes: vec![
            node("t_st", "Ready", NodeKind::Trigger {
                watch: Watch::LinearStatus { from: String::new(), to: "Ready to Review".into(), scope: LinearScope::default(), by: By::Anyone },
            }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_st", "out", "talk"), edge("t_slk", "out", "talk")],
    };
    let dir = temp_dir("multi-s4-change-retry");
    let wf = build_connector("wf-s4-chg", g, ago(20));
    let connectors = setup_connectors(dir.clone(), vec![wf], "s4-chg");

    let (runs1, err1) = run_check_answering(&connectors, Some("machine offline"));
    assert_eq!(runs1.len(), 1);
    assert!(err1.is_some());
    assert!(
        connectors.runs.lock().unwrap().iter().any(|r| matches!(r.status, Status::Running)),
        "failed open keeps the multi-trigger run durable in runs.json for in-place retry"
    );

    let (runs2, err2) = run_check_answering(&connectors, None);
    assert_eq!(err2, None);
    assert_eq!(runs2.len(), 1, "check 2 retries the durable run in place even though trigger_since passed t_move");
    assert!(
        connectors.store.lock().unwrap().change_retries.get("wf-s4-chg").map_or(true, BTreeMap::is_empty),
        "no change_retries entry needed for multi-trigger in-place retry"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn storage_error_during_cross_join_arrival_or_claim_preserves_join_for_retry() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root));

    let g = Graph {
        nodes: vec![
            node("t_lin", "Moved", NodeKind::Trigger {
                watch: Watch::LinearStatus { from: String::new(), to: "Ready to Review".into(), scope: LinearScope::default(), by: By::Anyone },
            }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("j1", "Wait", NodeKind::Join(Join { match_by: JoinMatch::Auto, window_minutes: 60 })),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_lin", "out", "j1"), edge("t_slk", "out", "j1"), edge("j1", "out", "talk")],
    };
    let bot = slack::Bot {
        id: "UBOT".into(),
        team_id: "T1".into(),
        team: "Acme".into(),
        user_id: "UBOT".into(),
        name: "bot".into(),
        app_id: "A1".into(),
        key_hint: "1234".into(),
    };
    let wf = build_connector("wf-m1", g, ago(20));
    let store = Store { slack: Some(bot.account()), slack_bots: vec![bot], connectors: vec![wf], ..Store::default() };
    let storage = FaultyStorage::default();
    storage.save(&serde_json::to_vec(&store).unwrap()).unwrap();
    storage.write_key(LINEAR_KEY, "lin-m1").unwrap();
    storage.write_key(SLACK_KEY, "xoxb-m1").unwrap();
    storage.write_key(&slack_bot_key("UBOT"), "xoxb-m1").unwrap();
    let connectors = Connectors::new(storage.clone(), "/bin/pinned".into());

    let t_move = recent(20);
    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-m1",
        "ENG-55",
        "Ready to Review",
        None,
        &[],
        t_move,
        ago(60),
        vec![status_entry("h-m1", t_move, "Todo", "Ready to Review")],
    )];
    storage.fail_join.store(true, Ordering::SeqCst);
    let (runs, err) = run_check(&connectors);
    assert!(runs.is_empty());
    assert!(err.is_some());
    assert!(
        storage.released.lock().unwrap().iter().any(|k| k.starts_with("arrival:j1@0:t_lin:")),
        "failed record_join_arrival must release arrival: claim"
    );

    storage.fail_join.store(false, Ordering::SeqCst);
    let (runs, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert!(runs.is_empty());

    let ts = slack_ts(recent(10));
    let msg = json!({ "ts": ts, "thread_ts": ts, "user": "UANA", "text": "<@UBOT> check ENG-55" });
    fake.lock().unwrap().slack_history = vec![msg.clone()];
    fake.lock().unwrap().slack_replies.insert(ts, vec![msg]);
    storage.fail_claim_on_complete.store(true, Ordering::SeqCst);
    let (runs, err) = run_check(&connectors);
    assert!(runs.is_empty());
    assert!(err.is_some());

    storage.fail_claim_on_complete.store(false, Ordering::SeqCst);
    let (runs, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(runs.len(), 1, "join completes cleanly once transient storage error clears");
}

#[test]
fn two_edits_in_one_check_do_not_refire_after_restart_or_second_hub() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let t1 = recent(20);
    let t2 = recent(10);
    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-m2",
        "ENG-22",
        "Ready to Review",
        Some(("u-ana", "Ana")),
        &[],
        t2,
        ago(60),
        vec![
            assigned_entry("h-1", t1, "u-ana", "Ana"),
            status_entry("h-2", t2, "Todo", "Ready to Review"),
        ],
    )];

    let g = Graph {
        nodes: vec![
            node("t_st", "Ready", NodeKind::Trigger {
                watch: Watch::LinearStatus { from: String::new(), to: "Ready to Review".into(), scope: LinearScope::default(), by: By::Anyone },
            }),
            node("t_as", "Ana", NodeKind::Trigger {
                watch: Watch::LinearAssigned { to: Assignee::User { id: "u-ana".into(), name: "Ana".into() }, scope: LinearScope::default(), by: By::Anyone },
            }),
            node("j1", "Wait", NodeKind::Join(Join::default())),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_st", "out", "j1"), edge("t_as", "out", "j1"), edge("j1", "out", "talk")],
    };
    let dir = temp_dir("multi-m2-two-edits");
    let wf = build_connector("wf-m2", g, ago(10));
    let instance1 = setup_connectors(dir.clone(), vec![wf], "m2");

    let (runs1, err1) = run_check(&instance1);
    assert_eq!(err1, None);
    assert_eq!(runs1.len(), 1, "instance 1 fires once for assign + move in one check");

    let instance2 = Connectors::new(FileStorage::new(dir.clone()), "/bin/pinned".into());
    let (runs2, err2) = run_check(&instance2);
    assert_eq!(err2, None);
    assert_eq!(runs2.len(), 0, "second hub / restart must not refire on h-2");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn second_mention_in_same_slack_thread_completes_join() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root));

    let g = Graph {
        nodes: vec![
            node("t_lin", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("j1", "Wait", NodeKind::Join(Join { match_by: JoinMatch::Auto, window_minutes: 60 })),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_lin", "out", "j1"), edge("t_slk", "out", "j1"), edge("j1", "out", "talk")],
    };
    let dir = temp_dir("multi-m3-second-mention");
    let wf = build_connector("wf-m3", g, ago(10));
    let connectors = setup_connectors(dir.clone(), vec![wf], "m3");

    let t_add = recent(25);
    let ts_root = slack_ts(recent(20));
    let m1 = json!({ "ts": ts_root, "thread_ts": ts_root, "user": "UANA", "text": "<@UBOT> hi" });
    {
        let mut f = fake.lock().unwrap();
        f.linear_labeled = vec![linear_issue_json("i-42", "ENG-42", "Todo", None, &["Bug"], t_add, ago(60), vec![label_entry("hl-42", t_add, "Bug")])];
        f.slack_history = vec![m1.clone()];
        f.slack_replies.insert(ts_root.clone(), vec![m1.clone()]);
    }
    let (runs1, err1) = run_check(&connectors);
    assert_eq!(err1, None);
    assert!(runs1.is_empty(), "first mention has no issue key so join stays pending");

    let ts_reply = slack_ts(recent(5));
    let m2 = json!({ "ts": ts_reply, "thread_ts": ts_root, "user": "UANA", "text": "<@UBOT> check ENG-42" });
    let root_with_reply = json!({ "ts": ts_root, "thread_ts": ts_root, "latest_reply": ts_reply, "user": "UANA", "text": "<@UBOT> hi" });
    {
        let mut f = fake.lock().unwrap();
        f.slack_history = vec![root_with_reply];
        f.slack_replies.insert(ts_root.clone(), vec![m1, m2]);
    }
    let (runs2, err2) = run_check(&connectors);
    assert_eq!(err2, None);
    assert_eq!(runs2.len(), 1, "second mention in same thread must complete the join");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn all_linear_join_enforces_from_and_by_on_sibling_triggers_via_issue_snapshot() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let g = Graph {
        nodes: vec![
            node("t_leave", "Leaves Backlog", NodeKind::Trigger {
                watch: Watch::LinearStatus { from: "Backlog".into(), to: String::new(), scope: LinearScope::default(), by: By::NotMe },
            }),
            node("t_assign", "Assigned to Ana", NodeKind::Trigger {
                watch: Watch::LinearAssigned { to: Assignee::User { id: "u-ana".into(), name: "Ana".into() }, scope: LinearScope::default(), by: By::Anyone },
            }),
            node("j1", "Wait", NodeKind::Join(Join::default())),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_leave", "out", "j1"), edge("t_assign", "out", "j1"), edge("j1", "out", "talk")],
    };
    let dir = temp_dir("multi-m4-from-by");
    let wf = build_connector("wf-m4", g, ago(20));
    let connectors = setup_connectors(dir.clone(), vec![wf], "m4");

    let t1 = recent(30);
    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-m4",
        "ENG-44",
        "Backlog",
        Some(("u-ana", "Ana")),
        &[],
        t1,
        ago(60),
        vec![assigned_entry("h-a1", t1, "u-ana", "Ana")],
    )];
    let (runs1, err1) = run_check(&connectors);
    assert_eq!(err1, None);
    assert!(runs1.is_empty(), "must not fire while issue is still in Backlog");
    assert!(fake.lock().unwrap().snapshot_calls >= 1, "must fetch issue_snapshot on demand");

    let t2 = recent(20);
    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-m4",
        "ENG-44",
        "In Progress",
        Some(("u-ana", "Ana")),
        &[],
        t2,
        ago(60),
        vec![
            assigned_entry("h-a1", t1, "u-ana", "Ana"),
            json!({
                "id": "h-me",
                "createdAt": stamp(t2),
                "actor": { "id": "u-me", "name": "Me" },
                "fromState": { "name": "Backlog" },
                "toState": { "name": "In Progress" },
                "fromAssignee": null,
                "toAssignee": null,
            }),
        ],
    )];
    let (runs2, err2) = run_check(&connectors);
    assert_eq!(err2, None);
    assert!(runs2.is_empty(), "status move by viewer must not match By::NotMe");

    let t3 = recent(10);
    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-m4",
        "ENG-44",
        "In Progress",
        Some(("u-ana", "Ana")),
        &[],
        t3,
        ago(60),
        vec![
            assigned_entry("h-a1", t1, "u-ana", "Ana"),
            status_entry("h-other", t3, "Backlog", "In Progress"),
        ],
    )];
    let (runs3, err3) = run_check(&connectors);
    assert_eq!(err3, None);
    assert_eq!(runs3.len(), 1, "fires once issue leaves Backlog by NotMe while assigned to Ana");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn failed_store_save_rolls_back_seen_and_releases_claims() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let t_add = recent(20);
    fake.lock().unwrap().linear_labeled = vec![linear_issue_json(
        "i-m5",
        "ENG-51",
        "Ready to Review",
        None,
        &["Bug"],
        t_add,
        ago(60),
        vec![label_entry("hl-51", t_add, "Bug")],
    )];

    let g = Graph {
        nodes: vec![
            node("t_lbl", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_st", "Ready", NodeKind::Trigger {
                watch: Watch::LinearStatus { from: String::new(), to: "Ready to Review".into(), scope: LinearScope::default(), by: By::Anyone },
            }),
            node("j1", "Wait", NodeKind::Join(Join::default())),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_lbl", "out", "j1"), edge("t_st", "out", "j1"), edge("j1", "out", "talk")],
    };
    let wf = build_connector("wf-m5", g, ago(10));
    let store = Store { connectors: vec![wf], ..Store::default() };
    let storage = FaultyStorage::default();
    storage.save(&serde_json::to_vec(&store).unwrap()).unwrap();
    storage.write_key(LINEAR_KEY, "lin-m5").unwrap();
    let connectors = Connectors::new(storage.clone(), "/bin/pinned".into());

    storage.fail_save.store(true, Ordering::SeqCst);
    let (runs1, err1) = run_check(&connectors);
    assert!(runs1.is_empty(), "failed save must not start runs");
    assert!(err1.is_some());
    assert!(
        connectors.store.lock().unwrap().connectors[0].handled.is_empty(),
        "failed save must roll back in-memory seen entries"
    );
    assert!(storage.fires.lock().unwrap().is_empty(), "failed save must release won claim_fire keys");

    storage.fail_save.store(false, Ordering::SeqCst);
    let (runs2, err2) = run_check(&connectors);
    assert_eq!(err2, None);
    assert_eq!(runs2.len(), 1, "check 2 succeeds and fires once after save recovers");
}

#[test]
fn unparseable_store_refuses_save_and_preserves_original_bytes() {
    let dir = temp_dir("multi-m6-broken-store");
    let raw = br#"{ "connectors": [{ "id": "c1", "graph": { "nodes": [{ "kind": { "futureUnknown": true } }] } }] }"#;
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("connectors.json"), raw).unwrap();

    let connectors = Connectors::new(FileStorage::new(dir.clone()), "/bin/pinned".into());
    assert!(connectors.last_check().and_then(|c| c.error).is_some(), "broken store error is surfaced");
    let res = connectors.save_connector(Connector { id: String::new(), name: "New".into(), enabled: true, ..linear_connector() });
    assert!(res.is_err(), "save_connector must refuse while store is broken");
    assert_eq!(std::fs::read(dir.join("connectors.json")).unwrap(), raw, "original bytes on disk must remain untouched");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn changing_joined_trigger_or_deleting_workflow_clears_stale_join_arrivals() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root));

    let g_qa = Graph {
        nodes: vec![
            node("t_lin", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("j1", "Wait", NodeKind::Join(Join { match_by: JoinMatch::Auto, window_minutes: 60 })),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_lin", "out", "j1"), edge("t_slk", "out", "j1"), edge("j1", "out", "talk")],
    };
    let dir = temp_dir("multi-m7-clear-joins");
    let wf = build_connector("wf-m7", g_qa, ago(10));
    let connectors = setup_connectors(dir.clone(), vec![wf], "m7");

    let ts = slack_ts(recent(15));
    let msg = json!({ "ts": ts, "thread_ts": ts, "user": "UANA", "text": "<@UBOT> check ENG-70" });
    fake.lock().unwrap().slack_history = vec![msg.clone()];
    fake.lock().unwrap().slack_replies.insert(ts, vec![msg]);
    let (runs1, err1) = run_check(&connectors);
    assert_eq!(err1, None);
    assert!(runs1.is_empty());

    let g_ops = Graph {
        nodes: vec![
            node("t_lin", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_slk", "Ops", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#ops".into() } }),
            node("j1", "Wait", NodeKind::Join(Join { match_by: JoinMatch::Auto, window_minutes: 60 })),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_lin", "out", "j1"), edge("t_slk", "out", "j1"), edge("j1", "out", "talk")],
    };
    connectors
        .save_connector(Connector { id: "wf-m7".into(), name: "WF".into(), enabled: true, graph: Some(g_ops), ..linear_connector() })
        .unwrap();

    let t_add = recent(5);
    {
        let mut f = fake.lock().unwrap();
        f.slack_history.clear();
        f.linear_labeled = vec![linear_issue_json("i-70", "ENG-70", "Todo", None, &["Bug"], t_add, ago(60), vec![label_entry("hl-70", t_add, "Bug")])];
    }
    let (runs2, err2) = run_check(&connectors);
    assert_eq!(err2, None);
    assert!(runs2.is_empty(), "Linear arrival must not complete with cleared stale #qa arrival");

    let before_del: FileJoins = serde_json::from_slice(&std::fs::read(dir.join(JOINS_FILE)).unwrap()).unwrap();
    assert_eq!(before_del.arrivals.len(), 1, "Linear ENG-70 arrival is currently pending in joins.json");
    connectors.delete_connector("wf-m7").unwrap();
    let after_del: FileJoins = serde_json::from_slice(&std::fs::read(dir.join(JOINS_FILE)).unwrap()).unwrap();
    assert!(after_del.arrivals.is_empty(), "delete_connector must clear joins.json arrivals for the deleted workflow");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn seen_handled_is_bounded_and_stripped_from_presented() {
    let mut handled = vec!["raw-issue-1".to_owned(), "raw-issue-2".to_owned()];
    for i in 0..(MAX_SEEN_HANDLED + 50) {
        assert!(push_seen(&mut handled, format!("seen:t1:ev-{i}"), Some("seen:t1:")));
    }
    assert_eq!(handled.iter().filter(|k| k.starts_with("seen:")).count(), MAX_SEEN_HANDLED);
    assert!(handled.contains(&"raw-issue-1".to_owned()), "non-seen entries are preserved");
    assert!(handled.contains(&"raw-issue-2".to_owned()));
    assert!(!handled.contains(&"seen:t1:ev-0".to_owned()), "oldest seen entries are evicted");
    assert!(handled.contains(&format!("seen:t1:ev-{}", MAX_SEEN_HANDLED + 49)));

    let c = Connector { handled, ..linear_connector() };
    let view = presented(c);
    assert_eq!(view.handled, vec!["raw-issue-1", "raw-issue-2"], "presented strips seen: entries");
}

#[test]
fn keep_posthog_first_project_resets_multi_trigger_observability_since() {
    let storage = MemStorage::default();
    let old = "2026-01-01T00:00:00Z".to_owned();
    let g = Graph {
        nodes: vec![
            node("t_obs", "PostHog", NodeKind::Trigger { watch: Watch::Observability { source: ObservabilitySource::Posthog { project: String::new() } } }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_obs", "out", "talk"), edge("t_slk", "out", "talk")],
    };
    let mut wf = build_connector("wf-ph", g, ago(10));
    wf.enabled = false;
    wf.trigger_since.insert("t_obs".into(), old.clone());
    wf.trigger_since.insert("t_slk".into(), old.clone());
    storage.save(&serde_json::to_vec(&Store { connectors: vec![wf], ..Store::default() }).unwrap()).unwrap();
    let connectors = Connectors::new(storage, "/bin/pinned".into());

    let account = posthog::Account { host: "https://us.posthog.com".into(), project: "123".into(), project_name: "Main".into(), key_hint: String::new() };
    connectors.keep_posthog(account, "phx-first").unwrap();
    let store = connectors.store.lock().unwrap();
    let c = store.connectors.iter().find(|c| c.id == "wf-ph").unwrap();
    assert_ne!(c.since_for("t_obs"), old, "empty-project observability trigger watermark resets on first PostHog connect");
    assert_eq!(c.since_for("t_slk"), old, "non-observability trigger watermark stays untouched");
}

#[test]
fn run_now_succeeds_for_multi_trigger_starting_with_slack_message() {
    let storage = MemStorage::default();
    let g = Graph {
        nodes: vec![
            node("t1", "Msgs", NodeKind::Trigger { watch: Watch::SlackMessage { channel: "#qa".into(), apps: false } }),
            node("t2", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("j1", "Wait", NodeKind::Join(Join::default())),
            node("talk", "Talk", NodeKind::Talk { prompt: "Inspect".into() }),
        ],
        edges: vec![edge("t1", "out", "j1"), edge("t2", "out", "j1"), edge("j1", "out", "talk")],
    };
    let wf = build_connector("wf-run-now", g, ago(10));
    storage.save(&serde_json::to_vec(&Store { connectors: vec![wf], ..Store::default() }).unwrap()).unwrap();
    let connectors = Connectors::new(storage, "/bin/pinned".into());

    let run = connectors.run_now("wf-run-now", "Ana").expect("multi-trigger workflow starting with SlackMessage supports run_now");
    assert_eq!(run.connector, "wf-run-now");
}

#[test]
fn multiple_issue_keys_in_one_slack_thread_complete_sequentially_without_dropping() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root));

    let g = Graph {
        nodes: vec![
            node("t_lin", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("j1", "Wait", NodeKind::Join(Join { match_by: JoinMatch::Auto, window_minutes: 60 })),
            node("talk", "Talk", NodeKind::Talk { prompt: "Work on {{issue.identifier}}".into() }),
        ],
        edges: vec![edge("t_lin", "out", "j1"), edge("t_slk", "out", "j1"), edge("j1", "out", "talk")],
    };
    let dir = temp_dir("multi-two-keys-one-thread");
    let wf = build_connector("wf-2k", g, ago(10));
    let connectors = setup_connectors(dir.clone(), vec![wf], "2k");

    let t_add = recent(20);
    fake.lock().unwrap().linear_labeled = vec![
        linear_issue_json("i-1", "ENG-1", "Todo", None, &["Bug"], t_add, ago(60), vec![label_entry("hl-1", t_add, "Bug")]),
        linear_issue_json("i-2", "ENG-2", "Todo", None, &["Bug"], t_add, ago(60), vec![label_entry("hl-2", t_add, "Bug")]),
    ];
    let (runs0, err0) = run_check(&connectors);
    assert_eq!(err0, None);
    assert!(runs0.is_empty());

    let ts = slack_ts(recent(10));
    let msg = json!({ "ts": ts, "thread_ts": ts, "user": "UANA", "text": "<@UBOT> check ENG-1 and ENG-2" });
    {
        let mut f = fake.lock().unwrap();
        f.slack_history = vec![msg.clone()];
        f.slack_replies.insert(ts, vec![msg]);
    }
    let (runs1, err1) = run_check(&connectors);
    assert_eq!(err1, None);
    assert_eq!(runs1.len(), 1, "check 1 starts ENG-1 without dropping ENG-2");
    assert!(runs1[0].args.last().unwrap().contains("ENG-1"));

    for run in connectors.runs.lock().unwrap().iter_mut() {
        run.status = Status::Done;
    }

    let (runs2, err2) = run_check(&connectors);
    assert_eq!(err2, None);
    assert_eq!(runs2.len(), 1, "check 2 completes ENG-2 without dropping it");
    assert!(runs2[0].args.last().unwrap().contains("ENG-2"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn finding_1a_slack_or_offline_10m_and_restart_opens_once_when_back() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root));

    let g = Graph {
        nodes: vec![
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("t_lin", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: "Handle it".into() }),
        ],
        edges: vec![edge("t_slk", "out", "talk"), edge("t_lin", "out", "talk")],
    };
    let dir = temp_dir("r2-finding-1a");
    let wf = build_connector("wf-1a", g, ago(15));
    let connectors = setup_connectors(dir.clone(), vec![wf], "1a");

    let ts = slack_ts(ago(10));
    let msg = json!({ "ts": ts, "thread_ts": ts, "user": "UANA", "text": "<@UBOT> help with deploy" });
    {
        let mut f = fake.lock().unwrap();
        f.slack_history = vec![msg.clone()];
        f.slack_replies.insert(ts.clone(), vec![msg]);
    }
    let (runs1, err1) = run_check_answering(&connectors, Some("machine offline"));
    assert_eq!(runs1.len(), 1);
    assert!(err1.is_some());

    // Simulate 10 minutes passing (watermark past the mention) and a full Connectors restart.
    {
        let mut store = connectors.store.lock().unwrap();
        store.connectors[0].trigger_since.insert("t_slk".into(), Utc::now().to_rfc3339());
        connectors.save(&store).unwrap();
    }
    fake.lock().unwrap().slack_history.clear();
    drop(connectors);

    let restarted = Connectors::new(FileStorage::new(dir.clone()), "/bin/pinned".into());
    let (runs2, err2) = run_check_answering(&restarted, None);
    assert_eq!(err2, None);
    assert_eq!(runs2.len(), 1, "durable multi-trigger run opens once after restart when machine returns");

    let (runs3, err3) = run_check_answering(&restarted, None);
    assert_eq!(err3, None);
    assert!(runs3.is_empty(), "does not reopen on later check");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn finding_1b_join_two_issues_survives_10m_live_run_and_restart() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root));

    let g = Graph {
        nodes: vec![
            node("t_lin", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("j1", "Wait", NodeKind::Join(Join { match_by: JoinMatch::Auto, window_minutes: 60 })),
            node("talk", "Talk", NodeKind::Talk { prompt: "Work on {{issue.identifier}}".into() }),
        ],
        edges: vec![edge("t_lin", "out", "j1"), edge("t_slk", "out", "j1"), edge("j1", "out", "talk")],
    };
    let dir = temp_dir("r2-finding-1b");
    let wf = build_connector("wf-1b", g, ago(15));
    let connectors = setup_connectors(dir.clone(), vec![wf], "1b");

    let t_add = ago(10);
    fake.lock().unwrap().linear_labeled = vec![
        linear_issue_json("i-1", "ENG-1", "Todo", None, &["Bug"], t_add, ago(60), vec![label_entry("hl-1", t_add, "Bug")]),
        linear_issue_json("i-2", "ENG-2", "Todo", None, &["Bug"], t_add, ago(60), vec![label_entry("hl-2", t_add, "Bug")]),
    ];
    assert_eq!(run_check(&connectors).1, None);

    let ts = slack_ts(recent(10));
    let msg = json!({ "ts": ts, "thread_ts": ts, "user": "UANA", "text": "<@UBOT> check ENG-1 and ENG-2" });
    {
        let mut f = fake.lock().unwrap();
        f.slack_history = vec![msg.clone()];
        f.slack_replies.insert(ts.clone(), vec![msg]);
    }
    let (runs1, err1) = run_check(&connectors);
    assert_eq!(err1, None);
    assert_eq!(runs1.len(), 1);
    assert!(runs1[0].args.last().unwrap().contains("ENG-1"));
    assert_eq!(connectors.store.lock().unwrap().connectors[0].pending_starts.len(), 1, "ENG-2 is durably queued in pending_starts");

    // Simulate 10 minutes passing and a full restart while Run 1 is still live.
    {
        let mut store = connectors.store.lock().unwrap();
        store.connectors[0].trigger_since.insert("t_slk".into(), (Utc::now() + chrono::Duration::minutes(10)).to_rfc3339());
        connectors.save(&store).unwrap();
    }
    fake.lock().unwrap().slack_history.clear();
    fake.lock().unwrap().linear_labeled.clear();
    drop(connectors);

    let restarted = Connectors::new(FileStorage::new(dir.clone()), "/bin/pinned".into());
    // While Run 1 is still live, ENG-2 stays queued.
    let (mid_runs, mid_err) = run_check(&restarted);
    assert_eq!(mid_err, None);
    assert!(mid_runs.is_empty());
    assert_eq!(restarted.store.lock().unwrap().connectors[0].pending_starts.len(), 1);

    // Run 1 finishes -> ENG-2 starts immediately on the next check.
    for r in restarted.runs.lock().unwrap().iter_mut() {
        r.status = Status::Done;
    }
    restarted.save_runs().unwrap();

    let (runs2, err2) = run_check(&restarted);
    assert_eq!(err2, None);
    assert_eq!(runs2.len(), 1, "ENG-2 starts from pending_starts once Run 1 ends after restart");
    assert!(runs2[0].args.last().unwrap().contains("ENG-2"));
    assert!(restarted.store.lock().unwrap().connectors[0].pending_starts.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn finding_2a_all_linear_join_waits_in_pending_starts_while_subject_run_is_open() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let g = Graph {
        nodes: vec![
            node("t_lbl", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_st", "Ready", NodeKind::Trigger {
                watch: Watch::LinearStatus { from: String::new(), to: "Ready to Review".into(), scope: LinearScope::default(), by: By::Anyone },
            }),
            node("j1", "Wait", NodeKind::Join(Join::default())),
            node("talk", "Talk", NodeKind::Talk { prompt: "Fix it".into() }),
        ],
        edges: vec![edge("t_lbl", "out", "j1"), edge("t_st", "out", "j1"), edge("j1", "out", "talk")],
    };
    let dir = temp_dir("r2-finding-2a");
    let wf = build_connector("wf-2a", g, ago(10));
    let connectors = setup_connectors(dir.clone(), vec![wf], "2a");

    // Seed an already-open live run on subject i-2a.
    let existing_input = TriggerInput::Issue {
        id: "i-2a".into(),
        identifier: "ENG-20".into(),
        title: "Old run".into(),
        description: None,
        url: "https://linear.example/ENG-20".into(),
        change: None,
    };
    assert!(connectors.begin("wf-2a".into(), Subject::LinearIssue { issue: "i-2a".into() }, existing_input, &Utc::now().to_rfc3339()).is_ok());
    {
        let mut runs = connectors.runs.lock().unwrap();
        runs[0].status = Status::Waiting;
    }
    connectors.save_runs().unwrap();

    let t_add = recent(20);
    fake.lock().unwrap().linear_labeled = vec![linear_issue_json(
        "i-2a",
        "ENG-20",
        "Ready to Review",
        None,
        &["Bug"],
        t_add,
        ago(60),
        vec![label_entry("hl-2a", t_add, "Bug")],
    )];
    let (runs1, err1) = run_check(&connectors);
    assert_eq!(err1, None);
    assert!(runs1.is_empty(), "join must not double-start while live run is open");
    assert_eq!(connectors.store.lock().unwrap().connectors[0].pending_starts.len(), 1, "completed all-Linear join waits in pending_starts");

    // End the live run -> pending start fires once.
    for r in connectors.runs.lock().unwrap().iter_mut() {
        r.status = Status::Done;
    }
    connectors.save_runs().unwrap();

    let (runs2, err2) = run_check(&connectors);
    assert_eq!(err2, None);
    assert_eq!(runs2.len(), 1, "queued all-Linear join starts once live run finishes");
    assert!(connectors.store.lock().unwrap().connectors[0].pending_starts.is_empty());

    let (runs3, err3) = run_check(&connectors);
    assert_eq!(err3, None);
    assert!(runs3.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn finding_2b_linear_label_completing_second_issue_on_busy_slack_thread_waits_and_starts_once() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root));

    let g = Graph {
        nodes: vec![
            node("t_lin", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("j1", "Wait", NodeKind::Join(Join { match_by: JoinMatch::Auto, window_minutes: 60 })),
            node("talk", "Talk", NodeKind::Talk { prompt: "Handle {{issue.identifier}}".into() }),
        ],
        edges: vec![edge("t_lin", "out", "j1"), edge("t_slk", "out", "j1"), edge("j1", "out", "talk")],
    };
    let dir = temp_dir("r2-finding-2b");
    let wf = build_connector("wf-2b", g, ago(10));
    let connectors = setup_connectors(dir.clone(), vec![wf], "2b");

    // Slack mention names BOTH ENG-1 and ENG-2, while only ENG-1 is labeled so far.
    let t_add = recent(20);
    let ts = slack_ts(recent(15));
    let msg = json!({ "ts": ts, "thread_ts": ts, "user": "UANA", "text": "<@UBOT> check ENG-1 and ENG-2" });
    {
        let mut f = fake.lock().unwrap();
        f.linear_labeled = vec![linear_issue_json("i-1", "ENG-1", "Todo", None, &["Bug"], t_add, ago(60), vec![label_entry("hl-1", t_add, "Bug")])];
        f.slack_history = vec![msg.clone()];
        f.slack_replies.insert(ts.clone(), vec![msg]);
    }
    let (runs1, err1) = run_check(&connectors);
    assert_eq!(err1, None);
    assert_eq!(runs1.len(), 1);
    assert!(runs1[0].args.last().unwrap().contains("ENG-1"));

    // While ENG-1 is STILL running on that Slack thread, ENG-2 gets labeled in Linear.
    let t_add2 = recent(5);
    fake.lock().unwrap().linear_labeled.push(linear_issue_json(
        "i-2",
        "ENG-2",
        "Todo",
        None,
        &["Bug"],
        t_add2,
        ago(60),
        vec![label_entry("hl-2", t_add2, "Bug")],
    ));
    let (runs2, err2) = run_check(&connectors);
    assert_eq!(err2, None);
    assert!(runs2.is_empty(), "ENG-2 waits while ENG-1 still runs on the Slack thread");
    assert_eq!(connectors.store.lock().unwrap().connectors[0].pending_starts.len(), 1);

    // Finish ENG-1 -> ENG-2 starts once.
    for r in connectors.runs.lock().unwrap().iter_mut() {
        r.status = Status::Done;
    }
    connectors.save_runs().unwrap();
    let (runs3, err3) = run_check(&connectors);
    assert_eq!(err3, None);
    assert_eq!(runs3.len(), 1);
    assert!(runs3[0].args.last().unwrap().contains("ENG-2"));
    assert!(connectors.store.lock().unwrap().connectors[0].pending_starts.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn finding_3_downgrading_join_to_linear_label_or_observability_resets_since_to_now_and_skips_30d_backlog() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let dir = temp_dir("r2-finding-3");
    let old_30d = (Utc::now() - chrono::Duration::days(30)).to_rfc3339();
    let recent_slk = ago(5).to_rfc3339();

    let g_label_join = Graph {
        nodes: vec![
            node("t_lbl", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("j1", "Wait", NodeKind::Join(Join::default())),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_lbl", "out", "j1"), edge("t_slk", "out", "j1"), edge("j1", "out", "talk")],
    };
    let mut wf_lbl = build_connector("wf-3-lbl", g_label_join, ago(10));
    wf_lbl.since = old_30d.clone();
    wf_lbl.trigger_since.insert("t_lbl".into(), old_30d.clone());
    wf_lbl.trigger_since.insert("t_slk".into(), recent_slk.clone());

    let g_obs_join = Graph {
        nodes: vec![
            node("t_obs", "PostHog", NodeKind::Trigger { watch: Watch::Observability { source: ObservabilitySource::Posthog { project: "p1".into() } } }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("j1", "Wait", NodeKind::Join(Join::default())),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_obs", "out", "j1"), edge("t_slk", "out", "j1"), edge("j1", "out", "talk")],
    };
    let mut wf_obs = build_connector("wf-3-obs", g_obs_join, ago(10));
    wf_obs.since = old_30d.clone();
    wf_obs.trigger_since.insert("t_obs".into(), old_30d.clone());
    wf_obs.trigger_since.insert("t_slk".into(), recent_slk.clone());

    let g_slk_join = Graph {
        nodes: vec![
            node("t_lbl", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("j1", "Wait", NodeKind::Join(Join::default())),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_lbl", "out", "j1"), edge("t_slk", "out", "j1"), edge("j1", "out", "talk")],
    };
    let mut wf_slk = build_connector("wf-3-slk", g_slk_join, ago(10));
    wf_slk.since = old_30d.clone();
    wf_slk.trigger_since.insert("t_slk".into(), recent_slk.clone());

    let connectors = setup_connectors(dir.clone(), vec![wf_lbl, wf_obs, wf_slk], "3");
    {
        let mut store = connectors.store.lock().unwrap();
        let ph = crate::posthog::Account { host: "https://us.posthog.com".into(), project: "p1".into(), project_name: "Web".into(), key_hint: "…1234".into() };
        store.posthog = Some(ph.clone());
        store.posthog_projects = vec![ph];
        connectors.save(&store).unwrap();
    }
    connectors.storage.write_key(POSTHOG_KEY, "phx-test-key").unwrap();
    connectors.storage.write_key(&posthog_key("p1"), "phx-test-key").unwrap();

    let before_save = Utc::now() - chrono::Duration::seconds(2);
    let saved_lbl = connectors
        .save_connector(Connector {
            id: "wf-3-lbl".into(),
            name: "Lbl".into(),
            enabled: true,
            graph: Some(Graph {
                nodes: vec![
                    node("t_lbl", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
                    node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
                ],
                edges: vec![edge("t_lbl", "out", "talk")],
            }),
            ..linear_connector()
        })
        .unwrap();
    assert!(DateTime::parse_from_rfc3339(&saved_lbl.since).unwrap().with_timezone(&Utc) >= before_save);

    let saved_obs = connectors
        .save_connector(Connector {
            id: "wf-3-obs".into(),
            name: "Obs".into(),
            enabled: true,
            graph: Some(Graph {
                nodes: vec![
                    node("t_obs", "PostHog", NodeKind::Trigger { watch: Watch::Observability { source: ObservabilitySource::Posthog { project: "p1".into() } } }),
                    node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
                ],
                edges: vec![edge("t_obs", "out", "talk")],
            }),
            ..linear_connector()
        })
        .unwrap();
    assert!(DateTime::parse_from_rfc3339(&saved_obs.since).unwrap().with_timezone(&Utc) >= before_save);

    let saved_slk = connectors
        .save_connector(Connector {
            id: "wf-3-slk".into(),
            name: "Slk".into(),
            enabled: true,
            graph: Some(Graph {
                nodes: vec![
                    node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
                    node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
                ],
                edges: vec![edge("t_slk", "out", "talk")],
            }),
            ..linear_connector()
        })
        .unwrap();
    assert_eq!(saved_slk.since, recent_slk, "Slack downgrade carries forward its trigger_since");

    // A 15-day-old labeled issue must NOT replay after downgrading to LinearLabel alone.
    let old_issue_at = Utc::now() - chrono::Duration::days(15);
    fake.lock().unwrap().linear_labeled = vec![linear_issue_json(
        "i-old",
        "ENG-900",
        "Todo",
        None,
        &["Bug"],
        old_issue_at,
        old_issue_at,
        vec![label_entry("hl-old", old_issue_at, "Bug")],
    )];
    // Disable obs & slk so only wf-3-lbl scans Linear.
    {
        let mut store = connectors.store.lock().unwrap();
        for c in &mut store.connectors {
            if c.id != "wf-3-lbl" {
                c.enabled = false;
            }
        }
        connectors.save(&store).unwrap();
    }
    let (runs, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert!(runs.is_empty(), "15-day-old issue must not replay after downgrading Join to LinearLabel");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn finding_4_single_trigger_linear_change_two_session_steps_does_not_return_fire_after_step_1() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let g = Graph {
        nodes: vec![
            node("t1", "Ready", NodeKind::Trigger {
                watch: Watch::LinearStatus { from: String::new(), to: "Ready to Review".into(), scope: LinearScope::default(), by: By::Anyone },
            }),
            node("s1", "Step 1", NodeKind::Session(SessionSetup { prompt: "First step".into(), ..SessionSetup::default() })),
            node("s2", "Step 2", NodeKind::Session(SessionSetup { prompt: "Second step".into(), ..SessionSetup::default() })),
        ],
        edges: vec![edge("t1", "out", "s1"), edge("s1", "out", "s2")],
    };
    let mut wf = build_connector("wf-4", g, ago(20));
    wf.trigger = Trigger::LinearStatus { from: String::new(), to: "Ready to Review".into(), scope: LinearScope::default(), by: By::Anyone };

    let storage = FaultyStorage::default();
    storage.save(&serde_json::to_vec(&Store { connectors: vec![wf], ..Store::default() }).unwrap()).unwrap();
    storage.write_key(LINEAR_KEY, "lin-f4").unwrap();
    let connectors = Connectors::new(storage.clone(), "/bin/pinned".into());

    let t_move = ago(5);
    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-4",
        "ENG-4",
        "Ready to Review",
        None,
        &[],
        t_move,
        ago(60),
        vec![status_entry("h-4", t_move, "Todo", "Ready to Review")],
    )];

    // Step 1 opens cleanly.
    let (runs1, err1) = run_check_answering(&connectors, None);
    assert_eq!(err1, None);
    assert_eq!(runs1.len(), 1);
    assert!(runs1[0].args.last().unwrap().contains("First step"));

    // Step 1 finishes without a Claude conversation id -> session detaches with claude: None,
    // advancing to Step 2 which needs a fresh seeded perform_open.
    {
        let mut runs = connectors.runs.lock().unwrap();
        let at = Utc::now().to_rfc3339();
        runner::push(&mut runs[0], Wake::TurnEnded { claude: None, failed: false, error_to: vec![] }, &at);
        runner::push(&mut runs[0], Wake::TabGone, &at);
    }
    connectors.save_runs().unwrap();

    // Step 2 fails to open.
    let (runs2, err2) = run_check_answering(&connectors, Some("machine offline"));
    assert_eq!(runs2.len(), 1);
    assert!(runs2[0].args.last().unwrap().contains("Second step"));
    assert!(err2.is_some());
    assert!(storage.released.lock().unwrap().is_empty(), "must NOT release the fire after Step 1 already ran");
    assert!(connectors.store.lock().unwrap().change_retries.is_empty(), "must NOT queue a change_retries re-run of Step 1");

    // Next check must NOT re-run Step 1.
    let (runs3, err3) = run_check_answering(&connectors, None);
    assert_eq!(err3, None);
    assert!(runs3.is_empty(), "Step 1 must not re-run after Step 2 open failure");
}

#[test]
fn finding_5_failed_store_save_does_not_page_slack() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    slack::set_api_root(Some(root.clone()));
    std::env::set_var(crate::vercel::API_ROOT_ENV, root.trim_end_matches('/'));
    struct ClearVercel;
    impl Drop for ClearVercel {
        fn drop(&mut self) {
            std::env::remove_var(crate::vercel::API_ROOT_ENV);
        }
    }
    let _clear_vercel = ClearVercel;

    let bot = slack::Bot {
        id: "UBOT".into(),
        team_id: "T1".into(),
        team: "Acme".into(),
        user_id: "UBOT".into(),
        name: "bot".into(),
        app_id: "A1".into(),
        key_hint: "1234".into(),
    };
    let decide = Decide {
        model: "typesafe-ai/jev".into(),
        instructions: "route".into(),
        categories: vec![Category {
            name: "escalation".into(),
            description: "urgent".into(),
            workflow: None,
            mention: Some("@oncall".into()),
        }],
        fallback: None,
    };
    let mut router = slack_connector();
    router.id = "wf-router".into();
    router.since = ago(10).to_rfc3339();
    router.trigger = Trigger::SlackMessage { channel: "#qa".into(), decide, apps: false };

    let storage = FaultyStorage::default();
    let store = Store { slack: Some(bot.account()), slack_bots: vec![bot], connectors: vec![router], ..Store::default() };
    storage.save(&serde_json::to_vec(&store).unwrap()).unwrap();
    storage.write_key(SLACK_KEY, "xoxb-f5").unwrap();
    storage.write_key(&slack_bot_key("UBOT"), "xoxb-f5").unwrap();
    storage.write_key(VERCEL_KEY, "vck-f5").unwrap();
    let connectors = Connectors::new(storage.clone(), "/bin/pinned".into());

    let ts = slack_ts(recent(15));
    fake.lock().unwrap().slack_history = vec![json!({ "ts": ts, "user": "UANA", "text": "prod is down" })];
    storage.fail_save.store(true, Ordering::SeqCst);

    let (_, err) = run_check(&connectors);
    assert!(err.is_some(), "failed store save reports error");
    assert!(fake.lock().unwrap().slack_posts.is_empty(), "failed store save must NOT post Slack page");
}

#[test]
fn finding_6_join_move_column_moves_eng_1_then_eng_2_on_same_slack_thread() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root));

    let g = Graph {
        nodes: vec![
            node("t_lin", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("j1", "Wait", NodeKind::Join(Join { match_by: JoinMatch::Auto, window_minutes: 60 })),
            node("mv", "Move", NodeKind::MoveColumn { column: "In Progress".into() }),
            node("talk", "Talk", NodeKind::Talk { prompt: "Work on {{issue.identifier}}".into() }),
        ],
        edges: vec![
            edge("t_lin", "out", "j1"),
            edge("t_slk", "out", "j1"),
            edge("j1", "out", "mv"),
            edge("mv", "out", "talk"),
        ],
    };
    let dir = temp_dir("r2-finding-6");
    let wf = build_connector("wf-6", g, ago(10));
    let connectors = setup_connectors(dir.clone(), vec![wf], "6");

    let t_add = recent(20);
    fake.lock().unwrap().linear_labeled = vec![
        linear_issue_json("i-1", "ENG-1", "Todo", None, &["Bug"], t_add, ago(60), vec![label_entry("hl-1", t_add, "Bug")]),
        linear_issue_json("i-2", "ENG-2", "Todo", None, &["Bug"], t_add, ago(60), vec![label_entry("hl-2", t_add, "Bug")]),
    ];
    assert_eq!(run_check(&connectors).1, None);

    let ts = slack_ts(recent(10));
    let msg = json!({ "ts": ts, "thread_ts": ts, "user": "UANA", "text": "<@UBOT> check ENG-1 and ENG-2" });
    {
        let mut f = fake.lock().unwrap();
        f.slack_history = vec![msg.clone()];
        f.slack_replies.insert(ts, vec![msg]);
    }
    let (runs1, err1) = run_check(&connectors);
    assert_eq!(err1, None);
    assert_eq!(runs1.len(), 1);
    assert_eq!(fake.lock().unwrap().linear_moves, vec!["i-1"]);

    for r in connectors.runs.lock().unwrap().iter_mut() {
        r.status = Status::Done;
    }
    connectors.save_runs().unwrap();

    let (runs2, err2) = run_check(&connectors);
    assert_eq!(err2, None);
    assert_eq!(runs2.len(), 1);
    assert_eq!(fake.lock().unwrap().linear_moves, vec!["i-1", "i-2"], "Run 2 must move ENG-2 (i-2), not ENG-1 twice");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn finding_7_claim_error_on_direct_linear_or_and_all_linear_join_holds_watermark_and_retries() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let g_or = Graph {
        nodes: vec![
            node("t_st", "Ready", NodeKind::Trigger {
                watch: Watch::LinearStatus { from: String::new(), to: "Ready to Review".into(), scope: LinearScope::default(), by: By::Anyone },
            }),
            node("t_lbl", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_st", "out", "talk"), edge("t_lbl", "out", "talk")],
    };
    let g_join = Graph {
        nodes: vec![
            node("t_st", "Ready", NodeKind::Trigger {
                watch: Watch::LinearStatus { from: String::new(), to: "Ready to Review".into(), scope: LinearScope::default(), by: By::Anyone },
            }),
            node("t_lbl", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("j1", "Wait", NodeKind::Join(Join::default())),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_st", "out", "j1"), edge("t_lbl", "out", "j1"), edge("j1", "out", "talk")],
    };

    for (tag, g) in [("f7-or", g_or), ("f7-join", g_join)] {
        let initial_since = ago(20);
        let wf = build_connector("wf-7", g, initial_since);
        let storage = FaultyStorage::default();
        storage.save(&serde_json::to_vec(&Store { connectors: vec![wf], ..Store::default() }).unwrap()).unwrap();
        storage.write_key(LINEAR_KEY, &format!("lin-{tag}")).unwrap();
        let connectors = Connectors::new(storage.clone(), "/bin/pinned".into());

        let t_move = ago(10);
        fake.lock().unwrap().linear_issues = vec![linear_issue_json(
            "i-7",
            "ENG-7",
            "Ready to Review",
            None,
            &["Bug"],
            t_move,
            ago(60),
            vec![status_entry("h-7", t_move, "Todo", "Ready to Review")],
        )];
        storage.fail_claim.store(true, Ordering::SeqCst);
        let (runs1, err1) = run_check(&connectors);
        assert!(runs1.is_empty());
        assert!(err1.is_some(), "{tag}: claim error is surfaced");
        assert_eq!(
            connectors.store.lock().unwrap().connectors[0].since_for("t_st"),
            initial_since.to_rfc3339(),
            "{tag}: watermark must NOT advance past a failed claim"
        );

        storage.fail_claim.store(false, Ordering::SeqCst);
        let (runs2, err2) = run_check(&connectors);
        assert_eq!(err2, None, "{tag}: retry succeeds cleanly");
        assert_eq!(runs2.len(), 1, "{tag}: next check retries and fires once");
    }
}

#[test]
fn finding_8_completed_joins_survives_save_failure_and_timeout_after_commit() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root));

    let g = Graph {
        nodes: vec![
            node("t_lin", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("j1", "Wait", NodeKind::Join(Join { match_by: JoinMatch::Auto, window_minutes: 60 })),
            node("talk", "Talk", NodeKind::Talk { prompt: "Handle {{issue.identifier}}".into() }),
        ],
        edges: vec![edge("t_lin", "out", "j1"), edge("t_slk", "out", "j1"), edge("j1", "out", "talk")],
    };
    let bot = slack::Bot {
        id: "UBOT".into(),
        team_id: "T1".into(),
        team: "Acme".into(),
        user_id: "UBOT".into(),
        name: "bot".into(),
        app_id: "A1".into(),
        key_hint: "1234".into(),
    };
    let wf = build_connector("wf-8", g, ago(10));
    let storage = FaultyStorage::default();
    storage
        .save(&serde_json::to_vec(&Store { slack: Some(bot.account()), slack_bots: vec![bot], connectors: vec![wf], ..Store::default() }).unwrap())
        .unwrap();
    storage.write_key(LINEAR_KEY, "lin-f8").unwrap();
    storage.write_key(SLACK_KEY, "xoxb-f8").unwrap();
    storage.write_key(&slack_bot_key("UBOT"), "xoxb-f8").unwrap();
    let connectors = Connectors::new(storage.clone(), "/bin/pinned".into());

    // First arrival (Linear ENG-8).
    let t_add = recent(20);
    fake.lock().unwrap().linear_labeled = vec![linear_issue_json("i-8", "ENG-8", "Todo", None, &["Bug"], t_add, ago(60), vec![label_entry("hl-8", t_add, "Bug")])];
    assert_eq!(run_check(&connectors).1, None);

    // Second arrival (Slack ENG-8) commits in DB (`completed_joins`) then times out before returning.
    let ts = slack_ts(recent(10));
    let msg = json!({ "ts": ts, "thread_ts": ts, "user": "UANA", "text": "<@UBOT> check ENG-8" });
    {
        let mut f = fake.lock().unwrap();
        f.slack_history = vec![msg.clone()];
        f.slack_replies.insert(ts.clone(), vec![msg]);
    }
    storage.timeout_after_join_commit.store(true, Ordering::SeqCst);
    let (runs1, err1) = run_check(&connectors);
    assert!(runs1.is_empty());
    assert!(err1.is_some());
    assert_eq!(storage.list_completed_joins("wf-8").unwrap().len(), 1, "completed_joins still holds the committed join");

    // Next check fails store.save -> completed_joins must STILL remain unacked!
    storage.fail_save.store(true, Ordering::SeqCst);
    let (runs2, err2) = run_check(&connectors);
    assert!(runs2.is_empty());
    assert!(err2.is_some());
    assert_eq!(storage.list_completed_joins("wf-8").unwrap().len(), 1, "failed save must not ack completed_joins");

    // Restart Connectors with storage healthy -> picks up completed_joins, starts run once, and acks!
    storage.fail_save.store(false, Ordering::SeqCst);
    fake.lock().unwrap().slack_history.clear();
    fake.lock().unwrap().linear_labeled.clear();
    drop(connectors);

    let restarted = Connectors::new(storage.clone(), "/bin/pinned".into());
    let (runs3, err3) = run_check(&restarted);
    assert_eq!(err3, None);
    assert_eq!(runs3.len(), 1, "recovered completed join runs once after restart");
    assert!(runs3[0].args.last().unwrap().contains("ENG-8"));
    assert!(storage.list_completed_joins("wf-8").unwrap().is_empty(), "completed_joins is acked once saved");

    // Subsequent check does not double-fire.
    let (runs4, err4) = run_check(&restarted);
    assert_eq!(err4, None);
    assert!(runs4.is_empty());
}

#[test]
fn finding_9_team_bot_granted_multi_trigger_run_retries_open_in_place() {
    struct QueueOnceAdmission {
        queued: Mutex<Vec<(i64, Event)>>,
        granted_ready: AtomicBool,
    }
    impl Admission for QueueOnceAdmission {
        fn admit(&self, event: Event) -> Pending<Result<Admitted, String>> {
            let mut q = self.queued.lock().unwrap();
            let id = (q.len() + 1) as i64;
            q.push((id, event));
            Box::pin(async { Ok(Admitted::Waiting) })
        }
        fn release(&self, _connector: String, _subject: Subject) -> Pending<()> {
            Box::pin(async {})
        }
        fn granted(&self) -> Pending<Result<Vec<i64>, String>> {
            let ready = self.granted_ready.load(Ordering::SeqCst);
            let ids = if ready { self.queued.lock().unwrap().iter().map(|(id, _)| *id).collect() } else { vec![] };
            Box::pin(async move { Ok(ids) })
        }
        fn claim(&self, id: i64) -> Pending<Result<Option<(Event, Option<String>)>, String>> {
            let mut q = self.queued.lock().unwrap();
            let item = q.iter().position(|(i, _)| *i == id).map(|pos| (q.remove(pos).1, Some(format!("res-{id}"))));
            Box::pin(async move { Ok(item) })
        }
    }

    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let g = Graph {
        nodes: vec![
            node("t1", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t2", "Urgent", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Urgent".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: "Handle".into() }),
        ],
        edges: vec![edge("t1", "out", "talk"), edge("t2", "out", "talk")],
    };
    let dir = temp_dir("r2-finding-9");
    let wf = build_connector("wf-9", g, ago(10));
    let connectors = setup_connectors(dir.clone(), vec![wf], "9");
    let admission = Arc::new(QueueOnceAdmission { queued: Mutex::new(vec![]), granted_ready: AtomicBool::new(false) });
    connectors.set_admission(admission.clone());

    let t_add = recent(20);
    fake.lock().unwrap().linear_labeled = vec![linear_issue_json("i-9", "ENG-9", "Todo", None, &["Bug"], t_add, ago(60), vec![label_entry("hl-9", t_add, "Bug")])];

    // Check 1: admitted as Waiting -> removed from pending_starts and held by team queue.
    let (runs1, err1) = run_check(&connectors);
    assert_eq!(err1, None);
    assert!(runs1.is_empty());
    assert!(connectors.store.lock().unwrap().connectors[0].pending_starts.is_empty());
    assert_eq!(admission.queued.lock().unwrap().len(), 1);

    // Check 2: team queue grants the slot, but session open fails (machine offline).
    admission.granted_ready.store(true, Ordering::SeqCst);
    fake.lock().unwrap().linear_labeled.clear();
    let (runs2, err2) = run_check_answering(&connectors, Some("machine offline"));
    assert_eq!(runs2.len(), 1);
    assert!(err2.is_some());
    assert!(
        connectors.runs.lock().unwrap().iter().any(|r| matches!(r.status, Status::Running) && r.context.get("_multi_trigger") == Some(&json!(true))),
        "granted team-bot multi-trigger run keeps _multi_trigger and stays Running for in-place retry"
    );

    // Check 3: machine returns -> opens once without losing the event.
    let (runs3, err3) = run_check_answering(&connectors, None);
    assert_eq!(err3, None);
    assert_eq!(runs3.len(), 1);
    assert_eq!(runs3[0].reservation.as_deref(), Some("res-1"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn finding_10_busy_slack_trigger_does_not_evict_sibling_linear_label_seen_keys() {
    let mut handled = Vec::new();
    assert!(push_seen(&mut handled, "seen:t_lbl:i-old#hl-1".into(), None));
    assert!(push_seen(&mut handled, "seen:t_obs:posthog:p1:e-old".into(), None));
    for i in 0..600 {
        assert!(push_seen(&mut handled, format!("seen:t_slk:C1:{i}.0#{i}.0"), Some("seen:t_slk:")));
    }
    assert!(handled.contains(&"seen:t_lbl:i-old#hl-1".to_owned()), "non-advancing LinearLabel seen key is never evicted");
    assert!(handled.contains(&"seen:t_obs:posthog:p1:e-old".to_owned()), "non-advancing Observability seen key is never evicted");
    assert_eq!(
        handled.iter().filter(|k| k.starts_with("seen:t_slk:")).count(),
        MAX_SEEN_HANDLED,
        "busy Slack trigger is capped per trigger at MAX_SEEN_HANDLED"
    );
}

#[test]
fn finding_12_unreadable_store_blocks_writes_and_copy_parts_and_take_copy_repairs() {
    let dir = temp_dir("r2-finding-12");
    std::fs::create_dir_all(&dir).unwrap();
    let storage = FileStorage::new(dir.clone());
    storage.write_key(LINEAR_KEY, "lin_existing_secret").unwrap();
    std::fs::write(dir.join("connectors.json"), b"{not valid json").unwrap();

    let connectors = Connectors::new(FileStorage::new(dir.clone()), "/bin/pinned".into());
    assert!(connectors.copy_parts().is_err(), "copy_parts refuses to export an empty store when connectors.json is unreadable");
    assert!(block_on(connectors.connect_linear("lin_new_secret")).is_err());
    assert_eq!(FileStorage::new(dir.clone()).key(LINEAR_KEY).as_deref(), Some("lin_existing_secret"), "connect_linear must not overwrite key");
    assert!(connectors.disconnect_linear().is_err());
    assert_eq!(FileStorage::new(dir.clone()).key(LINEAR_KEY).as_deref(), Some("lin_existing_secret"), "disconnect_linear must not remove key");
    assert!(connectors.import(json!({ "connectors": [] }), Keys { linear: Some("lin_imp".into()), ..Keys::default() }).is_err());
    assert_eq!(FileStorage::new(dir.clone()).key(LINEAR_KEY).as_deref(), Some("lin_existing_secret"), "import must not touch keys when store is broken");
    assert!(connectors.save_connector(linear_connector()).is_err());

    // A valid mirror copy repairs the broken store and clears store_broken.
    let valid_dir = temp_dir("r2-finding-12-valid");
    let valid = Connectors::new(FileStorage::new(valid_dir.clone()), "/bin/pinned".into());
    valid.save_connector(linear_connector()).unwrap();
    let (items, progress, fixed) = valid.copy_parts().unwrap();
    connectors.take_copy(&crate::account_copy::Copy { items, progress, fixed, runner: None }).unwrap();

    assert!(connectors.copy_parts().is_ok(), "take_copy clears store_broken");
    assert!(connectors.save_connector(linear_connector()).is_ok(), "subsequent saves work after take_copy repair");
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(valid_dir);
}

#[test]
fn cr_11_all_linear_join_any_in_window_matches_across_different_issues() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let g = Graph {
        nodes: vec![
            node("t1", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t2", "Urgent", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Urgent".into() } }),
            node("j1", "Wait any", NodeKind::Join(Join { match_by: JoinMatch::AnyInWindow, window_minutes: 60 })),
            node("talk", "Talk", NodeKind::Talk { prompt: "Combined".into() }),
        ],
        edges: vec![edge("t1", "out", "j1"), edge("t2", "out", "j1"), edge("j1", "out", "talk")],
    };
    let dir = temp_dir("r2-cr-11");
    let wf = build_connector("wf-cr11", g, ago(10));
    let connectors = setup_connectors(dir.clone(), vec![wf], "cr11");

    let t1 = recent(20);
    fake.lock().unwrap().linear_labeled = vec![
        linear_issue_json("i-1", "ENG-1", "Todo", None, &["Bug"], t1, ago(60), vec![label_entry("hl-1", t1, "Bug")]),
        linear_issue_json("i-2", "ENG-2", "Todo", None, &["Urgent"], t1, ago(60), vec![label_entry("hl-2", t1, "Urgent")]),
    ];
    let (runs, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(runs.len(), 1, "AnyInWindow all-Linear Join matches ENG-1 + ENG-2 across different issues");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn small_4_viewer_id_error_in_all_linear_join_holds_watermark_and_retries() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let g = Graph {
        nodes: vec![
            node("t_lbl", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_asg", "Assigned Me", NodeKind::Trigger {
                watch: Watch::LinearAssigned { to: Assignee::Me, scope: LinearScope::default(), by: By::Anyone },
            }),
            node("j1", "Wait", NodeKind::Join(Join::default())),
            node("talk", "Talk", NodeKind::Talk { prompt: "Handle".into() }),
        ],
        edges: vec![edge("t_lbl", "out", "j1"), edge("t_asg", "out", "j1"), edge("j1", "out", "talk")],
    };
    let dir = temp_dir("r2-small-4");
    let wf = build_connector("wf-s4v", g, ago(10));
    let connectors = setup_connectors(dir.clone(), vec![wf], "s4v-unique-key");

    let t_add = recent(20);
    {
        let mut f = fake.lock().unwrap();
        f.fail_viewer = true;
        f.linear_labeled = vec![linear_issue_json(
            "i-v1",
            "ENG-44",
            "Todo",
            Some(("u-me", "Me")),
            &["Bug"],
            t_add,
            ago(60),
            vec![label_entry("hl-v1", t_add, "Bug")],
        )];
    }
    let (runs1, err1) = run_check(&connectors);
    assert!(runs1.is_empty());
    assert!(err1.is_some(), "viewer_id outage reports an error");
    assert!(
        !connectors.store.lock().unwrap().connectors[0].handled.iter().any(|k| k.contains("hl-v1")),
        "seen: key must NOT be marked when viewer_id fails"
    );

    fake.lock().unwrap().fail_viewer = false;
    let (runs2, err2) = run_check(&connectors);
    assert_eq!(err2, None);
    assert_eq!(runs2.len(), 1, "next check retries once viewer_id recovers and fires once");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cr_9_join_gen_prevents_stale_arrivals_even_when_clear_join_arrivals_fails() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root));

    let g_qa = Graph {
        nodes: vec![
            node("t_lin", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("j1", "Wait", NodeKind::Join(Join { match_by: JoinMatch::Auto, window_minutes: 60 })),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_lin", "out", "j1"), edge("t_slk", "out", "j1"), edge("j1", "out", "talk")],
    };
    let bot = slack::Bot {
        id: "UBOT".into(),
        team_id: "T1".into(),
        team: "Acme".into(),
        user_id: "UBOT".into(),
        name: "bot".into(),
        app_id: "A1".into(),
        key_hint: "1234".into(),
    };
    let wf = build_connector("wf-cr9", g_qa, ago(10));
    let storage = FaultyStorage::default();
    storage
        .save(&serde_json::to_vec(&Store { slack: Some(bot.account()), slack_bots: vec![bot], connectors: vec![wf], ..Store::default() }).unwrap())
        .unwrap();
    storage.write_key(LINEAR_KEY, "lin-cr9").unwrap();
    storage.write_key(SLACK_KEY, "xoxb-cr9").unwrap();
    storage.write_key(&slack_bot_key("UBOT"), "xoxb-cr9").unwrap();
    let connectors = Connectors::new(storage.clone(), "/bin/pinned".into());

    // Record Slack arrival under gen 0.
    let ts = slack_ts(recent(15));
    let msg = json!({ "ts": ts, "thread_ts": ts, "user": "UANA", "text": "<@UBOT> check ENG-90" });
    {
        let mut f = fake.lock().unwrap();
        f.slack_history = vec![msg.clone()];
        f.slack_replies.insert(ts, vec![msg]);
    }
    assert_eq!(run_check(&connectors).1, None);
    assert_eq!(storage.inner.joins.lock().unwrap().arrivals.len(), 1);

    // Edit Join from #qa -> #ops while clear_join_arrivals fails!
    storage.fail_clear_joins.store(true, Ordering::SeqCst);
    let g_ops = Graph {
        nodes: vec![
            node("t_lin", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_slk", "Ops", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#ops".into() } }),
            node("j1", "Wait", NodeKind::Join(Join { match_by: JoinMatch::Auto, window_minutes: 60 })),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_lin", "out", "j1"), edge("t_slk", "out", "j1"), edge("j1", "out", "talk")],
    };
    let saved = connectors
        .save_connector(Connector { id: "wf-cr9".into(), name: "WF".into(), enabled: true, graph: Some(g_ops), ..linear_connector() })
        .unwrap();
    assert_eq!(saved.join_gen, 1, "editing a Join increments join_gen");
    assert_eq!(storage.inner.joins.lock().unwrap().arrivals.len(), 1, "old gen-0 arrival is still left in storage");

    // Linear arrival under gen 1 must NOT match stale gen-0 Slack arrival.
    let t_add = recent(5);
    {
        let mut f = fake.lock().unwrap();
        f.slack_history.clear();
        f.linear_labeled = vec![linear_issue_json("i-90", "ENG-90", "Todo", None, &["Bug"], t_add, ago(60), vec![label_entry("hl-90", t_add, "Bug")])];
    }
    let (runs, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert!(runs.is_empty(), "join_gen prevents stale gen-0 arrival from matching gen-1");
}

#[test]
fn cr_10_copy_handback_does_not_carry_qa_trigger_since_onto_edited_ops_watch() {
    let dir_hub = temp_dir("r2-cr10-hub");
    let dir_standby = temp_dir("r2-cr10-standby");

    let g_qa = Graph {
        nodes: vec![
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("t_lin", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_slk", "out", "talk"), edge("t_lin", "out", "talk")],
    };
    let mut wf_qa = build_connector("wf-10", g_qa, ago(60));
    wf_qa.trigger_since.insert("t_slk".into(), "2026-11-19T10:00:00Z".into());

    let hub = Connectors::new(FileStorage::new(dir_hub.clone()), "/bin/pinned".into());
    hub.storage.save(&serde_json::to_vec(&Store { connectors: vec![wf_qa], ..Store::default() }).unwrap()).unwrap();
    let hub = Connectors::new(FileStorage::new(dir_hub.clone()), "/bin/pinned".into());

    // Standby takes a mirror copy of #qa and advances #qa's trigger_since to 12:00 while offline.
    let (items, progress, fixed) = hub.copy_parts().unwrap();
    let standby = Connectors::new(FileStorage::new(dir_standby.clone()), "/bin/pinned".into());
    standby.take_copy(&crate::account_copy::Copy { items, progress, fixed, runner: None }).unwrap();
    {
        let mut s = standby.store.lock().unwrap();
        s.connectors[0].trigger_since.insert("t_slk".into(), "2026-11-19T12:00:00Z".into());
        standby.save(&s).unwrap();
    }

    // Meanwhile on the Hub, the user edits t_slk from #qa -> #ops (with earlier watermark 11:00).
    let g_ops = Graph {
        nodes: vec![
            node("t_slk", "Ops", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#ops".into() } }),
            node("t_lin", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_slk", "out", "talk"), edge("t_lin", "out", "talk")],
    };
    hub.save_connector(Connector { id: "wf-10".into(), name: "WF".into(), enabled: true, graph: Some(g_ops), ..linear_connector() }).unwrap();
    {
        let mut s = hub.store.lock().unwrap();
        s.connectors[0].trigger_since.insert("t_slk".into(), "2026-11-19T11:00:00Z".into());
        hub.save(&s).unwrap();
    }

    // Standby hands back its progress (which carries #qa's 12:00 watermark).
    let (_, standby_progress, _) = standby.copy_parts().unwrap();
    let changes = crate::account_copy::Changes { progress: standby_progress, ..crate::account_copy::Changes::default() };
    let from = crate::account_copy::Author { id: "m-1".into(), name: "Mac".into() };
    hub.take_back(&changes, &mut BTreeMap::new(), &from).unwrap();

    assert_eq!(
        hub.store.lock().unwrap().connectors[0].trigger_since.get("t_slk").map(String::as_str),
        Some("2026-11-19T11:00:00Z"),
        "handback must NOT carry #qa's 12:00 trigger_since onto the edited #ops watch"
    );
    let _ = std::fs::remove_dir_all(dir_hub);
    let _ = std::fs::remove_dir_all(dir_standby);
}

#[test]
fn cr_3_mid_scan_watch_change_rejects_stale_hit() {
    let dir = temp_dir("r2-cr3");
    let g_ops = Graph {
        nodes: vec![
            node("t_slk", "Ops", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#ops".into() } }),
            node("t_lin", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_slk", "out", "talk"), edge("t_lin", "out", "talk")],
    };
    let wf = build_connector("wf-cr3", g_ops, ago(10));
    let connectors = setup_connectors(dir.clone(), vec![wf], "cr3");

    // Stale hit scanned from #qa before the watch changed to #ops.
    let stale_hit = TriggerHit {
        workflow_id: "wf-cr3".into(),
        trigger_id: NodeId("t_slk".into()),
        trigger_name: "QA".into(),
        watch: Watch::SlackMention { channel: "#qa".into() },
        event_key: "CQA:1.0#1.0".into(),
        subject: Subject::SlackThread { channel: "CQA".into(), thread: "1.0".into() },
        input: TriggerInput::Slack {
            channel: "CQA".into(),
            channel_name: "qa".into(),
            thread: "1.0".into(),
            posts: vec![TriggerPost { ts: "1.0".into(), author: "Ana".into(), text: "hi".into() }],
            note: None,
            mentioned: vec!["1.0".into()],
            request: None,
        },
        history_id: None,
        at: stamp(Utc::now()),
        is_linear_change: false,
        change_at: None,
        change: None,
        bot: "UBOT".into(),
        observed_check: None,
    };
    let routed = block_on(connectors.route_trigger_hits(vec![stale_hit], None, Utc::now()));
    assert!(routed.errors.is_empty());
    assert!(routed.pending.is_empty(), "hit from old #qa watch must be rejected after watch changed to #ops");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn r3_two_mentions_in_one_thread_in_one_check_open_one_session() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root));

    let graph = Graph {
        nodes: vec![
            node("t_slk", "QA", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#qa".into() } }),
            node("t_lin", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: "Handle {{trigger.text}}".into() }),
        ],
        edges: vec![edge("t_slk", "out", "talk"), edge("t_lin", "out", "talk")],
    };
    let dir = temp_dir("r3-two-mentions");
    let wf = build_connector("w1", graph, ago(20));
    let connectors = setup_connectors(dir.clone(), vec![wf], "r3m");

    let ts_root = slack_ts(ago(5));
    let ts_reply = slack_ts(ago(4));
    let root_msg = json!({ "ts": ts_root, "thread_ts": ts_root, "user": "U1", "text": "<@UBOT> fix X", "reply_count": 1, "latest_reply": ts_reply });
    let reply_msg = json!({ "ts": ts_reply, "thread_ts": ts_root, "user": "U1", "text": "<@UBOT> also Y" });
    {
        let mut f = fake.lock().unwrap();
        f.slack_history = vec![root_msg.clone()];
        f.slack_replies.insert(ts_root.clone(), vec![root_msg, reply_msg]);
    }

    let (opened1, err1) = run_check(&connectors);
    assert_eq!(err1, None);
    assert_eq!(opened1.len(), 1, "two mentions in one thread in one check open exactly one session");
    assert!(
        connectors.store.lock().unwrap().connectors[0].pending_starts.is_empty(),
        "second mention in same thread must not remain queued in pending_starts"
    );

    for run in connectors.runs.lock().unwrap().iter_mut() {
        run.status = Status::Done;
    }
    let (opened2, err2) = run_check(&connectors);
    assert_eq!(err2, None);
    assert_eq!(opened2.len(), 0, "finishing the first run must not open a second session for the same check's second mention");

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn r3_two_labels_and_status_plus_label_on_one_issue_in_one_check_open_one_session() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let g_labels = Graph {
        nodes: vec![
            node("t_bug", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_urg", "Urgent", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Urgent".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: "Handle {{trigger.identifier}}".into() }),
        ],
        edges: vec![edge("t_bug", "out", "talk"), edge("t_urg", "out", "talk")],
    };
    let dir1 = temp_dir("r3-two-labels");
    let connectors1 = setup_connectors(dir1.clone(), vec![build_connector("w1", g_labels, ago(20))], "r3l");
    let t_at = ago(5);
    fake.lock().unwrap().linear_labeled = vec![linear_issue_json(
        "i-lbl",
        "ENG-101",
        "Todo",
        None,
        &["Bug", "Urgent"],
        t_at,
        ago(60),
        vec![label_entry("hl-1", t_at, "Bug"), label_entry("hl-2", t_at, "Urgent")],
    )];
    let (opened1, err1) = run_check(&connectors1);
    assert_eq!(err1, None);
    assert_eq!(opened1.len(), 1, "two labels added in one check open one session");
    for run in connectors1.runs.lock().unwrap().iter_mut() {
        run.status = Status::Done;
    }
    let (opened1b, err1b) = run_check(&connectors1);
    assert_eq!(err1b, None);
    assert_eq!(opened1b.len(), 0, "no second session opens after first finishes for same-check dual labels");

    let g_status_label = Graph {
        nodes: vec![
            node(
                "t_st",
                "Review",
                NodeKind::Trigger {
                    watch: Watch::LinearStatus {
                        from: String::new(),
                        to: "Ready to Review".into(),
                        scope: LinearScope::default(),
                        by: By::Anyone,
                    },
                },
            ),
            node("t_lbl", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: "Handle {{trigger.identifier}}".into() }),
        ],
        edges: vec![edge("t_st", "out", "talk"), edge("t_lbl", "out", "talk")],
    };
    let dir2 = temp_dir("r3-status-plus-label");
    let connectors2 = setup_connectors(dir2.clone(), vec![build_connector("w2", g_status_label, ago(20))], "r3sl");
    let issue_sl = linear_issue_json(
        "i-sl",
        "ENG-102",
        "Ready to Review",
        None,
        &["Bug"],
        t_at,
        ago(60),
        vec![status_entry("hs-sl", t_at, "Todo", "Ready to Review"), label_entry("hl-sl", t_at, "Bug")],
    );
    {
        let mut f = fake.lock().unwrap();
        f.linear_issues = vec![issue_sl.clone()];
        f.linear_labeled = vec![issue_sl];
    }
    let (opened2, err2) = run_check(&connectors2);
    assert_eq!(err2, None);
    assert_eq!(opened2.len(), 1, "status change plus label in one check into same step open one session");
    for run in connectors2.runs.lock().unwrap().iter_mut() {
        run.status = Status::Done;
    }
    let (opened2b, err2b) = run_check(&connectors2);
    assert_eq!(err2b, None);
    assert_eq!(opened2b.len(), 0, "no second session opens after first finishes for same-check status plus label");

    let _ = std::fs::remove_dir_all(dir1);
    let _ = std::fs::remove_dir_all(dir2);
}

#[test]
fn r3_status_then_label_and_label_then_status_on_separate_branches_both_run_once() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let make_graph = || Graph {
        nodes: vec![
            node(
                "t_st",
                "Review",
                NodeKind::Trigger {
                    watch: Watch::LinearStatus {
                        from: String::new(),
                        to: "Ready to Review".into(),
                        scope: LinearScope::default(),
                        by: By::Anyone,
                    },
                },
            ),
            node("t_lbl", "Escalate", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Escalate".into() } }),
            node("b_review", "Review branch", NodeKind::Talk { prompt: "branch-review {{trigger.identifier}}".into() }),
            node("b_esc", "Escalate branch", NodeKind::Talk { prompt: "branch-escalate {{trigger.identifier}}".into() }),
        ],
        edges: vec![edge("t_st", "out", "b_review"), edge("t_lbl", "out", "b_esc")],
    };

    let dir_a = temp_dir("r3-status-then-label");
    let connectors_a = setup_connectors(dir_a.clone(), vec![build_connector("wa", make_graph(), ago(30))], "r3a");
    let t1 = ago(10);
    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-ord-a",
        "ENG-201",
        "Ready to Review",
        None,
        &[],
        t1,
        ago(60),
        vec![status_entry("hs-a", t1, "Todo", "Ready to Review")],
    )];
    let (runs_a1, err_a1) = run_check(&connectors_a);
    assert_eq!(err_a1, None);
    assert_eq!(runs_a1.len(), 1);
    assert!(runs_a1[0].args.last().unwrap().contains("branch-review"));
    for run in connectors_a.runs.lock().unwrap().iter_mut() {
        run.status = Status::Done;
    }
    connectors_a.store.lock().unwrap().connectors[0].claim("i-ord-a".into());
    let t2 = recent(15);
    {
        let mut f = fake.lock().unwrap();
        f.linear_issues.clear();
        f.linear_labeled = vec![linear_issue_json(
            "i-ord-a",
            "ENG-201",
            "Ready to Review",
            None,
            &["Escalate"],
            t2,
            ago(60),
            vec![label_entry("hl-a", t2, "Escalate")],
        )];
    }
    let (runs_a2, err_a2) = run_check(&connectors_a);
    assert_eq!(err_a2, None);
    assert_eq!(runs_a2.len(), 1, "label added after status run finished must run the escalate branch");
    assert!(runs_a2[0].args.last().unwrap().contains("branch-escalate"));

    let dir_b = temp_dir("r3-label-then-status");
    let connectors_b = setup_connectors(dir_b.clone(), vec![build_connector("wb", make_graph(), ago(30))], "r3b");
    {
        let mut f = fake.lock().unwrap();
        f.linear_issues.clear();
        f.linear_labeled = vec![linear_issue_json(
            "i-ord-b",
            "ENG-202",
            "Todo",
            None,
            &["Escalate"],
            t1,
            ago(60),
            vec![label_entry("hl-b", t1, "Escalate")],
        )];
    }
    let (runs_b1, err_b1) = run_check(&connectors_b);
    assert_eq!(err_b1, None);
    assert_eq!(runs_b1.len(), 1);
    assert!(runs_b1[0].args.last().unwrap().contains("branch-escalate"));
    for run in connectors_b.runs.lock().unwrap().iter_mut() {
        run.status = Status::Done;
    }
    {
        let mut f = fake.lock().unwrap();
        f.linear_labeled.clear();
        f.linear_issues = vec![linear_issue_json(
            "i-ord-b",
            "ENG-202",
            "Ready to Review",
            None,
            &["Escalate"],
            t2,
            ago(60),
            vec![status_entry("hs-b", t2, "Todo", "Ready to Review")],
        )];
    }
    let (runs_b2, err_b2) = run_check(&connectors_b);
    assert_eq!(err_b2, None);
    assert_eq!(runs_b2.len(), 1, "status change after label run finished must run the review branch");
    assert!(runs_b2[0].args.last().unwrap().contains("branch-review"));

    let _ = std::fs::remove_dir_all(dir_a);
    let _ = std::fs::remove_dir_all(dir_b);
}

#[test]
fn r3_trigger_feeding_direct_step_and_join_completes_join_when_label_arrives_after_direct_run() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let graph = Graph {
        nodes: vec![
            node(
                "t_st",
                "Review",
                NodeKind::Trigger {
                    watch: Watch::LinearStatus {
                        from: String::new(),
                        to: "Ready to Review".into(),
                        scope: LinearScope::default(),
                        by: By::Anyone,
                    },
                },
            ),
            node("t_lbl", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("j1", "Wait", NodeKind::Join(Join::default())),
            node("direct_talk", "Direct", NodeKind::Talk { prompt: "direct-step {{trigger.identifier}}".into() }),
            node("join_talk", "Joined", NodeKind::Talk { prompt: "joined-step {{trigger.identifier}}".into() }),
        ],
        edges: vec![
            edge("t_st", "out", "direct_talk"),
            edge("t_st", "out", "j1"),
            edge("t_lbl", "out", "j1"),
            edge("j1", "out", "join_talk"),
        ],
    };
    let dir = temp_dir("r3-direct-then-join-label");
    let connectors = setup_connectors(dir.clone(), vec![build_connector("w1", graph, ago(30))], "r3dj");

    let t1 = ago(10);
    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-dj",
        "ENG-210",
        "Ready to Review",
        None,
        &[],
        t1,
        ago(60),
        vec![status_entry("hs-dj", t1, "Todo", "Ready to Review")],
    )];
    let (runs1, err1) = run_check(&connectors);
    assert_eq!(err1, None);
    assert_eq!(runs1.len(), 1);
    assert!(runs1[0].args.last().unwrap().contains("direct-step"));
    for run in connectors.runs.lock().unwrap().iter_mut() {
        run.status = Status::Done;
    }
    connectors.store.lock().unwrap().connectors[0].claim("i-dj".into());

    let t2 = recent(15);
    {
        let mut f = fake.lock().unwrap();
        f.linear_issues.clear();
        f.linear_labeled = vec![linear_issue_json(
            "i-dj",
            "ENG-210",
            "Ready to Review",
            None,
            &["Bug"],
            t2,
            ago(60),
            vec![status_entry("hs-dj", t1, "Todo", "Ready to Review"), label_entry("hl-dj", t2, "Bug")],
        )];
    }
    let (runs2, err2) = run_check(&connectors);
    assert_eq!(err2, None);
    assert_eq!(runs2.len(), 1, "Join must complete when label arrives after direct run already handled the issue");
    assert!(runs2[0].args.last().unwrap().contains("joined-step"));

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn r3_120_hits_in_one_check_queue_and_start_all_120() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let graph = Graph {
        nodes: vec![
            node("t_bug", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_urg", "Urgent", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Urgent".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: "Handle {{trigger.identifier}}".into() }),
        ],
        edges: vec![edge("t_bug", "out", "talk"), edge("t_urg", "out", "talk")],
    };
    let dir = temp_dir("r3-120-hits");
    let connectors = setup_connectors(dir.clone(), vec![build_connector("w120", graph, ago(30))], "r3120");
    let t_at = ago(5);
    fake.lock().unwrap().linear_labeled = (1..=120)
        .map(|n| {
            linear_issue_json(
                &format!("i-{n}"),
                &format!("ENG-{n}"),
                "Todo",
                None,
                &["Bug"],
                t_at,
                ago(60),
                vec![label_entry(&format!("hl-{n}"), t_at, "Bug")],
            )
        })
        .collect();

    let (opened, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(opened.len(), 120, "all 120 matched issues in one check must queue and start with zero eviction");
    assert!(connectors.store.lock().unwrap().connectors[0].pending_starts.is_empty());

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn r3_stored_linear_workflow_with_page_step_can_be_turned_off() {
    let dir = temp_dir("r3-legacy-linear-page");
    let legacy_graph = Graph {
        nodes: vec![
            node("t1", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("p1", "Page team", NodeKind::Page { group: "oncall".into() }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t1", "out", "p1"), edge("p1", "out", "talk")],
    };
    let stored = Connector {
        id: "wf-legacy-page".into(),
        name: "Legacy Linear Page".into(),
        enabled: true,
        trigger: Trigger::LinearLabel { label: "Bug".into() },
        graph: Some(legacy_graph.clone()),
        ..linear_connector()
    };
    let connectors = setup_connectors(dir.clone(), vec![stored.clone()], "r3lp");

    let mut turning_off = stored;
    turning_off.enabled = false;
    let saved = connectors.save_connector(turning_off).expect("stored Linear workflow with Page step can be turned off");
    assert!(!saved.enabled);

    let brand_new = Connector {
        id: String::new(),
        name: "New Linear Page".into(),
        enabled: true,
        trigger: Trigger::LinearLabel { label: "Bug".into() },
        graph: Some(legacy_graph),
        ..linear_connector()
    };
    let refused = connectors.save_connector(brand_new);
    assert!(refused.is_err(), "brand new Linear workflow with Page step is still refused");

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn r4_accepted_linear_change_waits_for_live_run_and_starts_once_when_it_ends() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let graph = Graph {
        nodes: vec![
            node("t_st", "Ready to Review", NodeKind::Trigger {
                watch: Watch::LinearStatus { from: String::new(), to: "Ready to Review".into(), scope: LinearScope::default(), by: By::Anyone },
            }),
            node("t_lbl", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: "Review {{trigger.identifier}}".into() }),
        ],
        edges: vec![edge("t_st", "out", "talk"), edge("t_lbl", "out", "talk")],
    };
    let dir = temp_dir("r4-m1-change-waits-for-live");
    let connectors = setup_connectors(dir.clone(), vec![build_connector("w-m1", graph, ago(40))], "r4m1");

    // Minute 0: issue enters Ready to Review and opens Run 1.
    let t1 = ago(25);
    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-m1",
        "ENG-301",
        "Ready to Review",
        None,
        &[],
        t1,
        ago(60),
        vec![status_entry("hc-1", t1, "Todo", "Ready to Review")],
    )];
    let (runs1, err1) = run_check(&connectors);
    assert_eq!(err1, None);
    assert_eq!(runs1.len(), 1, "first change starts Run 1");
    assert_eq!(connectors.runs.lock().unwrap().len(), 1);
    // Backdate Run 1's start to simulate it already running when minute 20 arrives.
    {
        let mut runs = connectors.runs.lock().unwrap();
        runs[0].status = Status::Running;
        runs[0].log[0].at = stamp(ago(20));
    }

    // Minute 20 (past 10m cooldown, while Run 1 is still live): issue re-enters Ready to Review.
    let t2 = recent(5);
    fake.lock().unwrap().linear_issues = vec![linear_issue_json(
        "i-m1",
        "ENG-301",
        "Ready to Review",
        None,
        &[],
        t2,
        ago(60),
        vec![status_entry("hc-1", t1, "Todo", "Ready to Review"), status_entry("hc-2", t2, "Todo", "Ready to Review")],
    )];
    let (runs2, err2) = run_check(&connectors);
    assert_eq!(err2, None);
    assert!(runs2.is_empty(), "second change waits while Run 1 is still live");
    assert_eq!(
        connectors.store.lock().unwrap().connectors[0].pending_starts.len(),
        1,
        "accepted Linear change with fire must remain queued, not be deleted while Run 1 is live"
    );

    // Minute 25: Run 1 ends.
    {
        let mut runs = connectors.runs.lock().unwrap();
        runs[0].status = Status::Done;
    }

    // Next check drains the waiting change and starts Run 2 exactly once.
    let (runs3, err3) = run_check(&connectors);
    assert_eq!(err3, None);
    assert_eq!(runs3.len(), 1, "waiting change starts once Run 1 ends");
    assert!(connectors.store.lock().unwrap().connectors[0].pending_starts.is_empty());

    let (runs4, err4) = run_check(&connectors);
    assert_eq!(err4, None);
    assert!(runs4.is_empty(), "second change must not start a third session");
    assert_eq!(connectors.runs.lock().unwrap().len(), 2);

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn r4_workflow_does_not_open_second_session_on_issue_it_filed_itself() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));
    slack::set_api_root(Some(root));

    let graph = Graph {
        nodes: vec![
            node("t_slk", "Slack", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#ops".into() } }),
            node("t_lbl", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: "Handle {{trigger.identifier}}".into() }),
        ],
        edges: vec![edge("t_slk", "out", "talk"), edge("t_lbl", "out", "talk")],
    };
    let dir = temp_dir("r4-m2-own-filed-issue");
    let mut wf = build_connector("w-m2", graph, ago(30));
    wf.created.insert(
        "COPS:1700000000.000100".into(),
        Filed { id: "i-eng5".into(), identifier: "ENG-5".into(), url: "https://linear.app/issue/ENG-5".into() },
    );
    let connectors = setup_connectors(dir.clone(), vec![wf], "r4m2");

    let t_at = ago(5);
    fake.lock().unwrap().linear_labeled = vec![
        linear_issue_json("i-eng5", "ENG-5", "Todo", None, &["Bug"], t_at, ago(60), vec![label_entry("hl-5", t_at, "Bug")]),
        linear_issue_json("i-eng6", "ENG-6", "Todo", None, &["Bug"], t_at, ago(60), vec![label_entry("hl-6", t_at, "Bug")]),
    ];

    let (runs, err) = run_check(&connectors);
    assert_eq!(err, None);
    assert_eq!(runs.len(), 1, "must skip ENG-5 filed by this workflow's Slack thread and only open ENG-6");
    assert_eq!(runs[0].subject, Subject::LinearIssue { issue: "i-eng6".into() });

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn r4_labelled_issue_does_not_replay_when_history_id_falls_off_window() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let fake = Arc::new(Mutex::new(MultiFake::default()));
    let root = serve_multi(fake.clone());
    linear::set_api(Some(format!("{root}graphql")));

    let graph = Graph {
        nodes: vec![
            node("t_lbl", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_st", "Ready", NodeKind::Trigger {
                watch: Watch::LinearStatus { from: String::new(), to: "Ready to Review".into(), scope: LinearScope::default(), by: By::Anyone },
            }),
            node("talk", "Talk", NodeKind::Talk { prompt: "Handle {{trigger.identifier}}".into() }),
        ],
        edges: vec![edge("t_lbl", "out", "talk"), edge("t_st", "out", "talk")],
    };
    let dir = temp_dir("r4-s1-label-history-evicted");
    let connectors = setup_connectors(dir.clone(), vec![build_connector("w-s1", graph, ago(30))], "r4s1");

    // Poll 1: label history entry hl-1 is present.
    let t1 = ago(10);
    fake.lock().unwrap().linear_labeled = vec![linear_issue_json(
        "i-s1",
        "ENG-401",
        "Todo",
        None,
        &["Bug"],
        t1,
        ago(60),
        vec![label_entry("hl-1", t1, "Bug")],
    )];
    let (runs1, err1) = run_check(&connectors);
    assert_eq!(err1, None);
    assert_eq!(runs1.len(), 1);
    for r in connectors.runs.lock().unwrap().iter_mut() {
        r.status = Status::Done;
    }

    // Poll 2: hl-1 fell outside Linear's 50-entry history window, so history has no matching label entry.
    fake.lock().unwrap().linear_labeled = vec![linear_issue_json(
        "i-s1",
        "ENG-401",
        "Todo",
        None,
        &["Bug"],
        t1,
        ago(60),
        vec![],
    )];
    let (runs2, err2) = run_check(&connectors);
    assert_eq!(err2, None);
    assert!(runs2.is_empty(), "bare issue id must match seen:t_lbl:i-s1#hl-1 and not replay");

    // Poll 3: label removed and re-added with a new history id hl-2 still fires.
    let t2 = recent(5);
    fake.lock().unwrap().linear_labeled = vec![linear_issue_json(
        "i-s1",
        "ENG-401",
        "Todo",
        None,
        &["Bug"],
        t2,
        ago(60),
        vec![label_entry("hl-2", t2, "Bug")],
    )];
    let (runs3, err3) = run_check(&connectors);
    assert_eq!(err3, None);
    assert_eq!(runs3.len(), 1, "re-added label with a fresh history id still starts");

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn r4_renaming_label_on_multi_trigger_workflow_resets_watermark() {
    let dir = temp_dir("r4-s2-rename-label-watermark");
    let old_watermark = "2025-01-01T00:00:00+00:00";
    let graph = Graph {
        nodes: vec![
            node("t_lbl", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_slk", "Slack", NodeKind::Trigger { watch: Watch::SlackMention { channel: "#ops".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_lbl", "out", "talk"), edge("t_slk", "out", "talk")],
    };
    let mut wf = build_connector("w-s2", graph.clone(), ago(30));
    wf.trigger_since.insert("t_lbl".into(), old_watermark.into());
    wf.trigger_since.insert("t_slk".into(), old_watermark.into());
    let connectors = setup_connectors(dir.clone(), vec![wf.clone()], "r4s2");

    let mut renamed = wf;
    if let Some(NodeKind::Trigger { watch: Watch::LinearLabel { label } }) = renamed.graph.as_mut().and_then(|g| g.nodes.first_mut()).map(|n| &mut n.kind) {
        *label = "Urgent".into();
    }
    let saved = connectors.save_connector(renamed).expect("renaming label saves cleanly");
    assert_ne!(
        saved.trigger_since.get("t_lbl").map(String::as_str),
        Some(old_watermark),
        "renaming label text must reset that trigger's watermark"
    );
    assert_eq!(
        saved.trigger_since.get("t_slk").map(String::as_str),
        Some(old_watermark),
        "unchanged sibling trigger keeps its watermark"
    );

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn r4_import_accepts_stored_linear_workflow_with_legacy_page_step() {
    let dir = temp_dir("r4-s4-import-legacy-linear-page");
    let connectors = Connectors::new(FileStorage::new(dir.clone()), "/bin/pinned".into());
    let legacy_graph = Graph {
        nodes: vec![
            node("t1", "Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("p1", "Page team", NodeKind::Page { group: "oncall".into() }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t1", "out", "p1"), edge("p1", "out", "talk")],
    };
    let legacy_wf = Connector {
        id: "wf-import-legacy-page".into(),
        name: "Legacy Linear Page".into(),
        enabled: true,
        trigger: Trigger::LinearLabel { label: "Bug".into() },
        graph: Some(legacy_graph),
        ..linear_connector()
    };
    let exported = Store { connectors: vec![legacy_wf], ..Store::default() };
    let imported = connectors
        .import(serde_json::to_value(&exported).unwrap(), Keys::default())
        .expect("import must accept legacy Linear + Page workflow from main");
    assert!(imported);
    assert_eq!(connectors.store.lock().unwrap().connectors.len(), 1);

    // An observability workflow with a Page step is still refused on import.
    let dir2 = temp_dir("r4-s4-import-obs-page-refused");
    let connectors2 = Connectors::new(FileStorage::new(dir2.clone()), "/bin/pinned".into());
    let obs_page = Connector {
        id: "wf-import-obs-page".into(),
        name: "Obs Page".into(),
        enabled: true,
        trigger: Trigger::Observability { source: ObservabilitySource::Posthog { project: String::new() } },
        graph: Some(Graph {
            nodes: vec![
                node("t1", "PostHog", NodeKind::Trigger { watch: Watch::Observability { source: ObservabilitySource::Posthog { project: String::new() } } }),
                node("p1", "Page team", NodeKind::Page { group: "oncall".into() }),
            ],
            edges: vec![edge("t1", "out", "p1")],
        }),
        ..linear_connector()
    };
    let exported_bad = Store { connectors: vec![obs_page], ..Store::default() };
    assert!(
        connectors2.import(serde_json::to_value(&exported_bad).unwrap(), Keys::default()).is_err(),
        "import must still refuse observability + Page"
    );

    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(dir2);
}

fn serve_mock_github<F>(handler: F) -> String
where
    F: Fn(&str, &Value) -> Value + Send + Sync + 'static,
{
    install_rustls();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handler = Arc::new(handler);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let (head, body_str) = read_http_request(&mut stream);
            let target = head.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("");
            let body: Value = serde_json::from_str(&body_str).unwrap_or(Value::Null);
            let reply = handler(target, &body);
            let payload = serde_json::to_string(&reply).unwrap();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            let _ = std::io::Write::write_all(&mut stream, resp.as_bytes());
        }
    });
    format!("http://{addr}")
}

#[test]
fn r4_github_issue_and_pr_work_in_multi_trigger_or_and_joins() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;
    let lin_fake = Arc::new(Mutex::new(MultiFake::default()));
    let lin_root = serve_multi(lin_fake.clone());
    linear::set_api(Some(format!("{lin_root}graphql")));

    let t_ev = stamp(recent(10));
    let t_ev_clone = t_ev.clone();
    let gh_addr = serve_mock_github(move |target, body| {
        if target.contains("/comments") {
            return json!([]);
        }
        assert_eq!(target, "/graphql");
        let q = body["query"].as_str().unwrap_or_default();
        if q.contains("timelineItems(") {
            // GitHub issues query
            json!({
                "data": {
                    "repository": {
                        "issues": {
                            "pageInfo": { "hasNextPage": false, "endCursor": null },
                            "nodes": [{
                                "databaseId": 90012,
                                "number": 12,
                                "title": "Crash on save",
                                "body": "Repro steps",
                                "url": "https://github.com/acme/app/issues/12",
                                "author": { "login": "octocat" },
                                "labels": { "nodes": [{ "name": "bug" }] },
                                "createdAt": t_ev_clone,
                                "updatedAt": t_ev_clone,
                                "timelineItems": { "nodes": [] }
                            }]
                        }
                    }
                }
            })
        } else if q.contains("nodes(ids:") {
            // PR checks detail query: PR #42 and PR #43 both green
            let check = json!({
                "__typename": "CheckRun", "databaseId": 1, "name": "ci",
                "status": "COMPLETED", "conclusion": "SUCCESS", "completedAt": t_ev_clone,
                "checkSuite": { "app": { "databaseId": 15368, "slug": "github-actions" }, "workflowRun": { "event": "pull_request", "workflow": { "name": "CI" } } }
            });
            json!({
                "data": {
                    "nodes": [
                        {
                            "id": "PR_42", "state": "OPEN", "number": 42, "headRefOid": "sha42",
                            "commits": { "nodes": [{ "commit": { "oid": "sha42", "statusCheckRollup": { "contexts": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [check.clone()] } }, "checkSuites": { "nodes": [] } } }] }
                        },
                        {
                            "id": "PR_43", "state": "OPEN", "number": 43, "headRefOid": "sha43",
                            "commits": { "nodes": [{ "commit": { "oid": "sha43", "statusCheckRollup": { "contexts": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [check] } }, "checkSuites": { "nodes": [] } } }] }
                        }
                    ]
                }
            })
        } else {
            // Pull requests list query (returns PR #42 approved on feat/eng-77-fix, PR #43 unapproved)
            json!({
                "data": {
                    "repository": {
                        "nameWithOwner": "acme/app",
                        "pullRequests": {
                            "pageInfo": { "hasNextPage": false, "endCursor": null },
                            "nodes": [
                                {
                                    "id": "PR_42", "databaseId": 42001, "number": 42, "title": "Fix checkout", "body": "Fixes bug",
                                    "url": "https://github.com/acme/app/pull/42", "author": { "login": "alice" },
                                    "isDraft": false, "isCrossRepository": false, "headRefName": "feat/eng-77-fix", "headRefOid": "sha42",
                                    "headRepository": { "nameWithOwner": "acme/app" }, "baseRefName": "main",
                                    "labels": { "nodes": [] }, "createdAt": t_ev_clone, "updatedAt": t_ev_clone, "mergedAt": null,
                                    "reviews": { "nodes": [{ "databaseId": 5001, "state": "APPROVED", "authorAssociation": "MEMBER", "body": "LGTM", "url": "https://github.com/acme/app/pull/42#pullrequestreview-5001", "submittedAt": t_ev_clone, "author": { "login": "bob" }, "comments": { "nodes": [] } }] },
                                    "commits": { "nodes": [{ "commit": { "oid": "sha42", "statusCheckRollup": { "state": "SUCCESS" } } }] }
                                },
                                {
                                    "id": "PR_43", "databaseId": 43001, "number": 43, "title": "Other PR", "body": "Other",
                                    "url": "https://github.com/acme/app/pull/43", "author": { "login": "carol" },
                                    "isDraft": false, "isCrossRepository": false, "headRefName": "feat/other", "headRefOid": "sha43",
                                    "headRepository": { "nameWithOwner": "acme/app" }, "baseRefName": "main",
                                    "labels": { "nodes": [] }, "createdAt": t_ev_clone, "updatedAt": t_ev_clone, "mergedAt": null,
                                    "reviews": { "nodes": [] },
                                    "commits": { "nodes": [{ "commit": { "oid": "sha43", "statusCheckRollup": { "state": "SUCCESS" } } }] }
                                }
                            ]
                        }
                    }
                }
            })
        }
    });
    let _gh_guard = github::TestApiGuard::set(gh_addr);

    // 1) GithubIssue OR LinearStatus
    let g_or = Graph {
        nodes: vec![
            node("t_gh", "GH Bug", NodeKind::Trigger { watch: Watch::GithubIssue { repo: "acme/app".into(), label: "bug".into() } }),
            node("t_lin", "Lin Ready", NodeKind::Trigger { watch: Watch::LinearStatus { from: String::new(), to: "Todo".into(), scope: LinearScope::default(), by: By::Anyone } }),
            node("talk", "Talk", NodeKind::Talk { prompt: "Handle {{trigger.identifier}}".into() }),
        ],
        edges: vec![edge("t_gh", "out", "talk"), edge("t_lin", "out", "talk")],
    };
    // 2) Join(GithubPr(approved), LinearLabel) correlated via PR branch feat/eng-77-fix -> ENG-77
    let g_pr_lin = Graph {
        nodes: vec![
            node("t_pr", "PR Approved", NodeKind::Trigger {
                watch: Watch::GithubPr { repo: "acme/app".into(), on: github::PrEvent::Approved, base: String::new(), label: String::new(), drafts: false, forks: false },
            }),
            node("t_lin", "Lin Bug", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("j1", "Wait", NodeKind::Join(Join { match_by: JoinMatch::Auto, window_minutes: 60 })),
            node("talk", "Talk", NodeKind::Talk { prompt: "Ship {{triggers.t_pr.identifier}} for {{triggers.t_lin.identifier}}".into() }),
        ],
        edges: vec![edge("t_pr", "out", "j1"), edge("t_lin", "out", "j1"), edge("j1", "out", "talk")],
    };
    // 3) Join(GithubPr(approved), GithubPr(checks-passed)) correlated by PR key (PR #42 joins; PR #43 does not)
    let g_pr_pr = Graph {
        nodes: vec![
            node("t_app", "Approved", NodeKind::Trigger {
                watch: Watch::GithubPr { repo: "acme/app".into(), on: github::PrEvent::Approved, base: String::new(), label: String::new(), drafts: false, forks: false },
            }),
            node("t_ci", "CI Passed", NodeKind::Trigger {
                watch: Watch::GithubPr { repo: "acme/app".into(), on: github::PrEvent::ChecksPassed, base: String::new(), label: String::new(), drafts: false, forks: false },
            }),
            node("j1", "Ready", NodeKind::Join(Join { match_by: JoinMatch::Auto, window_minutes: 60 })),
            node("talk", "Talk", NodeKind::Talk { prompt: "Merge {{triggers.t_app.identifier}}".into() }),
        ],
        edges: vec![edge("t_app", "out", "j1"), edge("t_ci", "out", "j1"), edge("j1", "out", "talk")],
    };

    let dir = temp_dir("r4-gh-multi-or-join");
    let connectors = setup_connectors(
        dir.clone(),
        vec![
            build_connector("w-or", g_or, ago(30)),
            build_connector("w-pr-lin", g_pr_lin, ago(30)),
            build_connector("w-pr-pr", g_pr_pr, ago(30)),
        ],
        "r4gh",
    );
    connectors.storage.write_key(GITHUB_KEY, "ghp_multi_test").unwrap();

    // Linear has ENG-76 moved to Todo (for w-or) and ENG-77 labeled Bug (for w-pr-lin)
    {
        let mut fake = lin_fake.lock().unwrap();
        fake.linear_issues = vec![linear_issue_json(
            "i-76",
            "ENG-76",
            "Todo",
            None,
            &[],
            recent(12),
            ago(60),
            vec![status_entry("hs-76", recent(12), "Backlog", "Todo")],
        )];
        fake.linear_labeled = vec![linear_issue_json(
            "i-77",
            "ENG-77",
            "Todo",
            None,
            &["Bug"],
            recent(12),
            ago(60),
            vec![label_entry("hl-77", recent(12), "Bug")],
        )];
    }

    // Poll 1:
    // - w-or fires for GH issue #12 AND Linear ENG-76 (2 runs)
    // - w-pr-lin joins PR #42 (branch feat/eng-77-fix) + Linear ENG-77 (1 run, primary subject = Linear issue!)
    // - w-pr-pr records PR #42 approved; ChecksPassed awaits 2nd consecutive green poll (0 runs yet)
    let (runs1, err1) = run_check(&connectors);
    assert_eq!(err1, None);
    let or_runs: Vec<_> = runs1.iter().filter(|r| r.connector == "w-or").collect();
    assert_eq!(or_runs.len(), 2, "w-or starts both GH issue #12 and Linear ENG-76");
    assert!(or_runs.iter().any(|r| r.subject == Subject::LinearIssue { issue: "github:acme/app#12".into() }));
    assert!(or_runs.iter().any(|r| r.subject == Subject::LinearIssue { issue: "i-76".into() }));

    let pr_lin_runs: Vec<_> = runs1.iter().filter(|r| r.connector == "w-pr-lin").collect();
    assert_eq!(pr_lin_runs.len(), 1, "Join(GithubPr, LinearLabel) correlates via branch ENG-77");
    assert_eq!(pr_lin_runs[0].subject, Subject::LinearIssue { issue: "i-77".into() }, "Linear issue wins primary subject over GithubPr");
    assert!(pr_lin_runs[0].args.last().unwrap().contains("acme/app#42"));
    assert!(pr_lin_runs[0].args.last().unwrap().contains("ENG-77"));

    assert_eq!(runs1.iter().filter(|r| r.connector == "w-pr-pr").count(), 0, "ChecksPassed awaits 2-poll green confirm");

    // Poll 2: ChecksPassed confirms green on PR #42 and PR #43; ONLY PR #42 joins with its Approved arrival!
    let (runs2, err2) = run_check(&connectors);
    assert_eq!(err2, None);
    let pr_pr_runs: Vec<_> = runs2.iter().filter(|r| r.connector == "w-pr-pr").collect();
    assert_eq!(pr_pr_runs.len(), 1, "Join(Approved, ChecksPassed) fires once for PR #42 and ignores unapproved PR #43");
    assert!(pr_pr_runs[0].args.last().unwrap().contains("acme/app#42"));

    // Poll 3: nothing replays.
    let (runs3, err3) = run_check(&connectors);
    assert_eq!(err3, None);
    assert!(runs3.is_empty(), "no multi-trigger GitHub workflow replays on poll 3");

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn r4_github_pr_multi_trigger_enforces_pr_guards_and_defers_on_start_failure() {
    let _api = slack::lock_api();
    let _restore = RestoreApis;

    struct FlakyAdmission {
        fail: AtomicBool,
    }
    impl Admission for FlakyAdmission {
        fn admit(&self, _event: Event) -> Pending<Result<Admitted, String>> {
            let fail = self.fail.load(Ordering::SeqCst);
            Box::pin(async move { if fail { Err("admission unavailable".into()) } else { Ok(Admitted::Go) } })
        }
        fn release(&self, _connector: String, _subject: Subject) -> Pending<()> {
            Box::pin(async {})
        }
    }

    let head_sha = Arc::new(Mutex::new("sha1".to_owned()));
    let head_sha_srv = head_sha.clone();
    let t_ev = stamp(recent(5));
    let gh_addr = serve_mock_github(move |_, body| {
        let sha = head_sha_srv.lock().unwrap().clone();
        let q = body["query"].as_str().unwrap_or_default();
        if q.contains("timelineItems(") {
            json!({ "data": { "repository": { "issues": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [] } } } })
        } else if q.contains("nodes(ids:") {
            let check = json!({
                "__typename": "CheckRun", "databaseId": 1, "name": "test",
                "status": "COMPLETED", "conclusion": "FAILURE", "completedAt": t_ev,
                "checkSuite": { "app": { "databaseId": 15368, "slug": "github-actions" }, "workflowRun": { "event": "pull_request", "workflow": { "name": "CI" } } }
            });
            json!({
                "data": {
                    "nodes": [{
                        "id": "PR_10", "state": "OPEN", "number": 10, "headRefOid": sha,
                        "commits": { "nodes": [{ "commit": { "oid": sha, "statusCheckRollup": { "contexts": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [check] } }, "checkSuites": { "nodes": [] } } }] }
                    }]
                }
            })
        } else {
            json!({
                "data": {
                    "repository": {
                        "pullRequests": {
                            "pageInfo": { "hasNextPage": false, "endCursor": null },
                            "nodes": [{
                                "id": "PR_10", "databaseId": 10001, "number": 10, "title": "Fix PR", "body": "Body",
                                "url": "https://github.com/acme/app/pull/10", "author": { "login": "alice" },
                                "isDraft": false, "headRefName": "fix/pr", "headRefOid": sha,
                                "headRepository": { "nameWithOwner": "acme/app" }, "baseRefName": "main",
                                "labels": { "nodes": [] }, "createdAt": t_ev, "updatedAt": t_ev, "mergedAt": null,
                                "commits": { "nodes": [{ "commit": { "oid": sha, "statusCheckRollup": { "state": "FAILURE" } } }] }
                            }]
                        }
                    }
                }
            })
        }
    });
    let _gh_guard = github::TestApiGuard::set(gh_addr);

    let graph = Graph {
        nodes: vec![
            node("t_pr", "CI Failed", NodeKind::Trigger {
                watch: Watch::GithubPr { repo: "acme/app".into(), on: github::PrEvent::ChecksFailed, base: String::new(), label: String::new(), drafts: false, forks: false },
            }),
            node("t_iss", "GH Issue", NodeKind::Trigger { watch: Watch::GithubIssue { repo: "acme/app".into(), label: "bug".into() } }),
            node("talk", "Talk", NodeKind::Talk { prompt: "Fix {{trigger.identifier}}".into() }),
        ],
        edges: vec![edge("t_pr", "out", "talk"), edge("t_iss", "out", "talk")],
    };
    let dir = temp_dir("r4-gh-pr-guards-defer");
    let connectors = setup_connectors(dir.clone(), vec![build_connector("w-pr", graph, ago(30))], "r4prg");
    connectors.storage.write_key(GITHUB_KEY, "ghp_guard_test").unwrap();
    let adm = Arc::new(FlakyAdmission { fail: AtomicBool::new(true) });
    connectors.set_admission(adm.clone());

    let key1 = "github-pr:acme/app#10:ci-fail:sha1";
    // 1) Admission fails on start_graph -> unclaims seen key and persists key1 in deferred_github_keys!
    let (runs1, err1) = run_check(&connectors);
    assert!(runs1.is_empty());
    assert!(err1.as_deref().is_some_and(|e| e.contains("admission unavailable")));
    {
        let store = connectors.store.lock().unwrap();
        assert!(store.connectors[0].pending_starts.is_empty(), "failed direct PR start moved to deferred_github_keys");
        assert!(!store.connectors[0].handled.iter().any(|k| k.ends_with(key1)), "failed direct PR start unclaimed seen key");
        assert!(store.deferred_github_keys.get("w-pr").is_some_and(|s| s.contains(key1)), "failed direct PR start persisted in deferred_github_keys");
    }

    // 2) Admission recovers -> deferred key1 retries and starts cleanly!
    adm.fail.store(false, Ordering::SeqCst);
    let (runs2, err2) = run_check(&connectors);
    assert_eq!(err2, None);
    assert_eq!(runs2.len(), 1, "deferred PR event retries and starts once admission recovers");
    assert!(!connectors.store.lock().unwrap().deferred_github_keys.get("w-pr").is_some_and(|s| s.contains(key1)));

    // 3) New failing SHA (sha2) while Run 1 on PR #10 is still live -> blocked by PR live-run/cooldown guard!
    *head_sha.lock().unwrap() = "sha2".into();
    let (runs3, err3) = run_check(&connectors);
    assert_eq!(err3, None);
    assert!(runs3.is_empty(), "live run / cooldown guard blocks sha2 on same PR #10");

    // 4) Run 1 finishes, but 24h PR cap is already reached -> sha2 stays blocked!
    for r in connectors.runs.lock().unwrap().iter_mut() {
        r.status = Status::Done;
    }
    let pr_key = pr_guard_key("acme/app", 10);
    {
        let mut g = connectors.guards.lock().unwrap();
        g.last_start.clear();
        let now = Utc::now();
        for h in 1..=PR_CAP {
            g.starts.entry(format!("w-pr\n{pr_key}")).or_default().push(now - chrono::Duration::hours(h as i64));
        }
    }
    let (runs4, err4) = run_check(&connectors);
    assert_eq!(err4, None);
    assert!(runs4.is_empty(), "24h PR cap blocks sha2 on multi-trigger PR workflow");

    // 5) Once cap clears, sha2 starts!
    connectors.guards.lock().unwrap().starts.clear();
    let (runs5, err5) = run_check(&connectors);
    assert_eq!(err5, None);
    assert_eq!(runs5.len(), 1, "sha2 starts once PR guards clear");

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn r4_save_connector_validates_and_resets_multi_trigger_github_triggers() {
    let dir = temp_dir("r4-gh-multi-save");
    let make_graph = |base: &str| Graph {
        nodes: vec![
            node("t_lin", "Lin", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Bug".into() } }),
            node("t_pr", "PR", NodeKind::Trigger {
                watch: Watch::GithubPr { repo: "acme/app".into(), on: github::PrEvent::Opened, base: base.into(), label: String::new(), drafts: false, forks: false },
            }),
            node("talk", "Talk", NodeKind::Talk { prompt: String::new() }),
        ],
        edges: vec![edge("t_lin", "out", "talk"), edge("t_pr", "out", "talk")],
    };
    let connectors = setup_connectors(dir.clone(), vec![], "r4ghsave");
    // Without GITHUB_KEY, saving an enabled multi-trigger workflow with a GitHub trigger fails.
    let err = connectors.save_connector(build_connector("w-gh", make_graph("main"), ago(30))).err().unwrap();
    assert_eq!(err, GITHUB_NOT_CONNECTED);

    // With GITHUB_KEY connected, save succeeds; changing base branch resets t_pr watermark & clears deferred_github_keys.
    connectors.storage.write_key(GITHUB_KEY, "ghp_save_test").unwrap();
    let mut saved = connectors.save_connector(build_connector("w-gh", make_graph("main"), ago(30))).unwrap();
    let old = "2025-01-01T00:00:00+00:00";
    {
        let mut store = connectors.store.lock().unwrap();
        let c = store.connectors.iter_mut().find(|c| c.id == saved.id).unwrap();
        c.trigger_since.insert("t_lin".into(), old.into());
        c.trigger_since.insert("t_pr".into(), old.into());
        store.deferred_github_keys.entry(saved.id.clone()).or_default().insert("github-pr:acme/app#1:open".into());
    }
    saved.graph = Some(make_graph("release"));
    let updated = connectors.save_connector(saved).unwrap();
    assert_ne!(updated.trigger_since.get("t_pr").map(String::as_str), Some(old), "changing PR base resets t_pr watermark");
    assert_eq!(updated.trigger_since.get("t_lin").map(String::as_str), Some(old), "sibling Linear trigger keeps watermark");
    assert!(!connectors.store.lock().unwrap().deferred_github_keys.contains_key(&updated.id), "resetting PR trigger clears deferred_github_keys");

    let _ = std::fs::remove_dir_all(dir);
}

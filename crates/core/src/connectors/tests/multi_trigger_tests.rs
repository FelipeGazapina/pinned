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
    slack_history: Vec<Value>,
    slack_replies: BTreeMap<String, Vec<Value>>,
    slack_posts: Vec<String>,
}

fn read_http_request(stream: &mut std::net::TcpStream) -> (String, String) {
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
                    json!({ "data": { "viewer": { "id": "u-me" } } })
                } else if query.contains("addedLabels") {
                    json!({ "data": { "issues": { "nodes": f.linear_labeled.clone() } } })
                } else if query.contains("issues(") {
                    json!({ "data": { "issues": { "nodes": f.linear_issues.clone(), "pageInfo": { "endCursor": "c-1" } } } })
                } else if query.contains("issue(id: $id)") {
                    let states = json!([
                        { "id": "s-todo", "name": "Todo" },
                        { "id": "s-review", "name": "Ready to Review" },
                        { "id": "s-progress", "name": "In Progress" }
                    ]);
                    json!({ "data": { "issue": { "identifier": "ENG-42", "team": { "name": "Engineering", "states": { "nodes": states } } } } })
                } else if query.contains("issueUpdate(") {
                    let issue = body["variables"]["id"].as_str().unwrap_or_default().to_owned();
                    f.linear_moves.push(issue);
                    json!({ "data": { "issueUpdate": { "success": true } } })
                } else {
                    json!({ "errors": [{ "message": format!("unexpected query: {query}") }] })
                }
            } else if first_line.contains("conversations.list") {
                json!({ "ok": true, "channels": [{ "id": "CQA", "name": "qa", "is_member": true }] })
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

struct RestoreApis;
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

fn node(id: &str, name: &str, kind: NodeKind) -> Node {
    Node { id: NodeId(id.into()), name: name.into(), position: [0, 0], group_name: None, kind }
}

fn edge(from: &str, port: &str, to: &str) -> Edge {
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

    // 1. Already assigned to Ana, moves to Ready to Review -> fires ONCE.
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

    // 2. Already in Ready to Review, assigned to Ana -> fires ONCE.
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

    // 3. Moves to Ready to Review while assigned to Bob -> does NOT fire.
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

    // 4. Simultaneous status + assignee in the SAME history entry -> fires ONCE.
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

    // 1. Already in Ready to Review, gets label Bug -> fires ONCE; second poll does NOT refire.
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

    // 2. Issue carries Bug label while in Todo (Poll A -> no fire), then moves to Ready to Review (Poll B -> fires ONCE).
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

    // 3. Issue WITHOUT Bug label moves to Ready to Review -> does NOT fire.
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

    // --- Subcase 1: Linear first, then Slack ---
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

    // Verify run.context["issue"] and connector.created are seeded with ENG-42.
    let runs = connectors.graph_runs();
    let run = runs.last().unwrap();
    assert_eq!(run.log[0].node, NodeId("j1".into()));
    assert_eq!(run.context["issue"]["identifier"], json!("ENG-42"));
    assert_eq!(run.context["issue"]["id"], json!("i-42"));
    let created = connectors.store.lock().unwrap().connectors[0].created.get(&thread_key("CQA", &ts42)).cloned().unwrap();
    assert_eq!(created.identifier, "ENG-42");

    // --- Subcase 2: Reverse order (Slack first, then Linear) ---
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

    // --- Subcase 3: Unrelated key OPS-99 does NOT match ENG-44 ---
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

    // --- Subcase 4: Expired arrival in joins.json does NOT fire after reload ---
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
    let mut stored: Vec<FileJoinArrival> = serde_json::from_slice(&std::fs::read(dir.join(JOINS_FILE)).unwrap()).unwrap();
    assert!(stored.iter().any(|e| e.correlation_key == "ENG-45"));
    for entry in &mut stored {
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

    // Poll 1: Slack arrives alone -> runs direct Reply `ack`, does NOT open `talk` via `j1`.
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

    // Poll 2: Linear ENG-77 arrives -> Join completes and opens `talk` from `j1`!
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

    // Save again: t1 unchanged (same kind), t2 changed from SlackMention -> LinearStatus (reset!), t3 added (reset!), old gone if dropped.
    let g2 = Graph {
        nodes: vec![
            node("t1", "Label", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Urgent".into() } }),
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
    assert_eq!(updated.trigger_since.get("t1"), Some(&old), "unchanged trigger kind preserves trigger_since");
    assert_ne!(updated.trigger_since.get("t2"), Some(&old), "kind-changed trigger resets trigger_since");
    assert!(updated.trigger_since.contains_key("t3"), "newly added trigger gets trigger_since");

    // Drop t3 and confirm its watermark is pruned.
    let g3 = Graph {
        nodes: vec![
            node("t1", "Label", NodeKind::Trigger { watch: Watch::LinearLabel { label: "Urgent".into() } }),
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

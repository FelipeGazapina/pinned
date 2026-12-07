//! A Linear ticket is owned per workflow: one workflow takes it once, and another workflow whose
//! trigger matches takes it too, after the run of the workflow that has it ended.
use super::multi_trigger_tests::{build_connector, edge, node, read_http_request, setup_connectors};
use super::*;
use std::sync::Arc;

/// A fake Linear that answers the label query with its issues carrying the label asked for.
fn serve_linear(issues: Arc<Mutex<Vec<Value>>>) -> String {
    install_rustls();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let (_, body) = read_http_request(&mut stream);
            let body: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let query = body["query"].as_str().unwrap_or_default();
            let reply = if query.contains("addedLabels") {
                let label = body["variables"]["label"].as_str().unwrap_or_default().to_lowercase();
                let carrying: Vec<Value> = issues
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|issue| issue["labels"].as_array().into_iter().flatten().any(|l| l.as_str().is_some_and(|l| l.to_lowercase() == label)))
                    .cloned()
                    .collect();
                json!({ "data": { "issues": { "nodes": carrying } } })
            } else {
                json!({ "errors": [{ "message": format!("unexpected query: {query}") }] })
            };
            let text = reply.to_string();
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
            let _ = std::io::Write::write_all(&mut stream, resp.as_bytes());
        }
    });
    format!("http://{addr}/graphql")
}

struct RestoreLinear;
impl Drop for RestoreLinear {
    fn drop(&mut self) {
        linear::set_api(None);
    }
}

fn ago(minutes: i64) -> DateTime<Utc> {
    Utc::now() - chrono::Duration::minutes(minutes)
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// A Linear issue as the label query answers it, with each label added at the time given.
fn ticket(id: &str, identifier: &str, created: DateTime<Utc>, labels: &[(&str, DateTime<Utc>)]) -> Value {
    let history: Vec<Value> = labels
        .iter()
        .enumerate()
        .map(|(n, (label, at))| json!({ "id": format!("{id}-h{n}"), "createdAt": stamp(*at), "addedLabels": [{ "name": label }] }))
        .collect();
    json!({
        "id": id,
        "identifier": identifier,
        "title": format!("Title for {identifier}"),
        "description": "",
        "url": format!("https://linear.example/{identifier}"),
        "createdAt": stamp(created),
        "labels": labels.iter().map(|(label, _)| *label).collect::<Vec<_>>(),
        "history": { "nodes": history },
    })
}

/// A workflow that opens one session on each issue that gets `label`.
fn on_label(id: &str, label: &str) -> Connector {
    let graph = Graph {
        nodes: vec![
            node("t", "Trigger", NodeKind::Trigger { watch: Watch::LinearLabel { label: label.into() } }),
            node("talk", "Work", NodeKind::Talk { prompt: format!("Work the ticket as {label}.") }),
        ],
        edges: vec![edge("t", "out", "talk")],
    };
    Connector { name: label.into(), ..build_connector(id, graph, ago(60)) }
}

/// Runs one check. Answers the sessions it opened, as (workflow, issue), each in a tab named after its workflow.
fn check(connectors: &Connectors) -> Vec<(String, String)> {
    let opened = Mutex::new(vec![]);
    let open = |work: Work| {
        let tab = match &work {
            Work::Run(run) => {
                opened.lock().unwrap().push((run.connector.clone(), subject_key(&run.subject)));
                format!("tab-{}", run.connector)
            }
            _ => "tab-other".into(),
        };
        async move { Ok::<Option<Placement>, String>(Some(Placement { machine: "m1".into(), tab })) }
    };
    let check = block_on(connectors.check_once(&open));
    assert_eq!(check.error, None);
    opened.into_inner().unwrap()
}

/// The tab of `workflow`'s session on `subject` says its turn ended, so its one-step run ends.
fn turn_ends(connectors: &Connectors, workflow: &str, subject: Subject) {
    let tab = TabView {
        id: format!("tab-{workflow}"),
        connector: Some(workflow.into()),
        subject: Some(subject),
        ..session_tab(Some(AgentStatus::Done), Some(&format!("claude-{workflow}")))
    };
    let open = |work: Work| placed(work);
    block_on(connectors.on_tabs("m1", unix_millis(), &[tab], open)).unwrap();
}

/// The status of `workflow`'s runs on `issue`, oldest first.
fn runs_on(connectors: &Connectors, workflow: &str, issue: &str) -> Vec<String> {
    let runs = connectors.runs.lock().unwrap();
    runs.iter()
        .filter(|run| run.connector == workflow && subject_key(&run.subject) == issue)
        .map(|run| match run.status {
            Status::Running => "running",
            Status::Waiting => "waiting",
            Status::Done => "done",
            Status::Failed { .. } => "failed",
        })
        .map(str::to_owned)
        .collect()
}

fn opened(workflow: &str, issue: &str) -> Vec<(String, String)> {
    vec![(workflow.to_owned(), issue.to_owned())]
}

#[test]
fn triage_hands_its_ticket_to_agentic_which_waits_for_triages_run_and_starts_once() {
    let _api = slack::lock_api();
    let _restore = RestoreLinear;
    let issues = Arc::new(Mutex::new(vec![ticket("uuid-t", "ENG-1", ago(5), &[("TRIAGE", ago(5))])]));
    linear::set_api(Some(serve_linear(issues.clone())));
    let dir = std::env::temp_dir().join(format!("pinned-ticket-handoff-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let connectors = setup_connectors(dir.clone(), vec![on_label("triage", "TRIAGE"), on_label("agentic", "AGENTIC")], "handoff");

    assert_eq!(check(&connectors), opened("triage", "uuid-t"), "TRIAGE takes the ticket");
    assert_eq!(check(&connectors), vec![], "TRIAGE takes it once");

    // TRIAGE's session adds AGENTIC, as Linear's addLabels does: an update of the issue.
    *issues.lock().unwrap() = vec![ticket("uuid-t", "ENG-1", ago(5), &[("TRIAGE", ago(5)), ("AGENTIC", ago(0))])];
    assert_eq!(check(&connectors), vec![], "AGENTIC waits while TRIAGE's run works on the ticket");
    assert_eq!(runs_on(&connectors, "agentic", "uuid-t"), Vec::<String>::new());

    turn_ends(&connectors, "triage", Subject::LinearIssue { issue: "uuid-t".into() });
    assert_eq!(runs_on(&connectors, "triage", "uuid-t"), ["done"]);
    assert_eq!(check(&connectors), opened("agentic", "uuid-t"), "AGENTIC starts once TRIAGE's run ended");
    assert_eq!(check(&connectors), vec![], "the same event opens no second session, in AGENTIC nor in TRIAGE");
    assert_eq!(runs_on(&connectors, "agentic", "uuid-t").len(), 1);
    assert_eq!(runs_on(&connectors, "triage", "uuid-t").len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_multi_trigger_workflow_keeps_its_start_queued_until_the_other_workflows_run_ends() {
    let _api = slack::lock_api();
    let _restore = RestoreLinear;
    let issues = Arc::new(Mutex::new(vec![ticket("uuid-m", "ENG-4", ago(5), &[("TRIAGE", ago(5))])]));
    linear::set_api(Some(serve_linear(issues.clone())));
    let dir = std::env::temp_dir().join(format!("pinned-ticket-multi-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let agentic = Graph {
        nodes: vec![
            node("agentic", "Agentic", NodeKind::Trigger { watch: Watch::LinearLabel { label: "AGENTIC".into() } }),
            node("urgent", "Urgent", NodeKind::Trigger { watch: Watch::LinearLabel { label: "URGENT".into() } }),
            node("talk", "Work", NodeKind::Talk { prompt: "Work the ticket.".into() }),
        ],
        edges: vec![edge("agentic", "out", "talk"), edge("urgent", "out", "talk")],
    };
    let connectors = setup_connectors(dir.clone(), vec![on_label("triage", "TRIAGE"), build_connector("agentic", agentic, ago(60))], "multi");

    assert_eq!(check(&connectors), opened("triage", "uuid-m"));
    *issues.lock().unwrap() = vec![ticket("uuid-m", "ENG-4", ago(5), &[("TRIAGE", ago(5)), ("AGENTIC", ago(0))])];
    assert_eq!(check(&connectors), vec![], "AGENTIC's start waits while TRIAGE's run works on the ticket");
    assert_eq!(check(&connectors), vec![], "and goes on waiting");

    turn_ends(&connectors, "triage", Subject::LinearIssue { issue: "uuid-m".into() });
    // Linear no longer lists the label's event: the waiting start alone opens AGENTIC's session.
    issues.lock().unwrap().clear();
    assert_eq!(check(&connectors), opened("agentic", "uuid-m"), "it starts once TRIAGE's run ended");
    assert_eq!(check(&connectors), vec![]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_ticket_another_workflow_filed_with_the_label_starts_the_labels_workflow_after_the_filers_run() {
    let _api = slack::lock_api();
    let _restore = RestoreLinear;
    let issues = Arc::new(Mutex::new(vec![ticket("uuid-f", "ENG-2", ago(1), &[("TRIAGE", ago(1))])]));
    linear::set_api(Some(serve_linear(issues)));
    let dir = std::env::temp_dir().join(format!("pinned-ticket-filed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // Workflow X's Slack thread filed ENG-2 with the label TRIAGE, and X's run is still on that thread.
    let thread = Subject::SlackThread { channel: "C0123ABCD".into(), thread: "1792400050.000200".into() };
    let filer = Connector {
        created: BTreeMap::from([(subject_key(&thread), Filed { id: "uuid-f".into(), identifier: "ENG-2".into(), url: "https://linear.example/ENG-2".into() })]),
        ..on_label("x", "SUPPORT")
    };
    let connectors = setup_connectors(dir.clone(), vec![filer, on_label("triage", "TRIAGE")], "filed");
    connectors.begin("x".into(), thread.clone(), slack_trigger(None), &ago(2).to_rfc3339()).unwrap();

    assert_eq!(check(&connectors), opened("x", &subject_key(&thread)), "TRIAGE waits while X's run works on the ticket it filed");
    turn_ends(&connectors, "x", thread.clone());
    assert_eq!(runs_on(&connectors, "x", &subject_key(&thread)), ["done"]);
    assert_eq!(check(&connectors), opened("triage", "uuid-f"), "the ticket X filed starts TRIAGE");
    assert_eq!(check(&connectors), vec![]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_label_added_after_the_issue_was_created_fires_the_label_trigger() {
    let _api = slack::lock_api();
    let _restore = RestoreLinear;
    // Created days before the workflow watched, without the label.
    let issues = Arc::new(Mutex::new(vec![ticket("uuid-l", "ENG-3", ago(3 * 24 * 60), &[])]));
    linear::set_api(Some(serve_linear(issues.clone())));
    let dir = std::env::temp_dir().join(format!("pinned-ticket-later-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let connectors = setup_connectors(dir.clone(), vec![on_label("agentic", "AGENTIC")], "later");
    assert_eq!(check(&connectors), vec![]);

    // The label it carried since before the watch started starts nothing.
    *issues.lock().unwrap() = vec![ticket("uuid-l", "ENG-3", ago(3 * 24 * 60), &[("AGENTIC", ago(2 * 24 * 60))])];
    assert_eq!(check(&connectors), vec![]);

    // Added now: an update of the issue, not its creation.
    *issues.lock().unwrap() = vec![ticket("uuid-l", "ENG-3", ago(3 * 24 * 60), &[("AGENTIC", ago(0))])];
    assert_eq!(check(&connectors), opened("agentic", "uuid-l"));
    let _ = std::fs::remove_dir_all(dir);
}

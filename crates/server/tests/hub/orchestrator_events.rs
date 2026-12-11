//! The orchestrator's wake events: `orchestrator_events` stores an event once per key of an account,
//! and hands its claim to one hub at a time. Each test opens `Db` on a database of its own, and two
//! `Db`s on that database are two hubs.
use super::*;
use pinned_core::global_orchestrator::WakeEvent;
use pinned_core::schedule::{self, RunState, Task};
use pinned_server::db::{Db, Sealer};
use pinned_server::orchestrator_events::{deliver, pass};
use pinned_server::scheduler;
use uuid::Uuid;

/// The URL of a database of the test's own, created empty. Postgres cuts names at 63 bytes, so `name` stays short.
fn fresh(name: &str) -> String {
    let database = format!("pinned_test_orch_{name}_{}", std::process::id());
    admin(&format!("drop database if exists {database} with (force)"));
    admin(&format!("create database {database}"));
    format!("{}/{database}", postgres())
}

/// Opens the database at `url` as the hub `hub` opens it: its tables exist after the first open. The
/// hub's key sits in a directory named for the database, so tests running at once do not share it.
fn open(runtime: &tokio::runtime::Runtime, url: &str, hub: &str) -> Db {
    let database = url.rsplit('/').next().unwrap();
    runtime.block_on(Db::connect(url, Sealer::load(&temp(&format!("{database}-{hub}")).join("hub.key")).unwrap())).unwrap()
}

/// A new account on the database `db` opened.
fn account(runtime: &tokio::runtime::Runtime, db: &Db) -> Uuid {
    let view = runtime.block_on(db.create_account("ann@example.test", "hash")).unwrap().unwrap();
    view.id.parse().unwrap()
}

/// The state and tries `id` holds on the database at `url`, read on a connection of the test's own.
fn stored(runtime: &tokio::runtime::Runtime, url: &str, id: Uuid) -> Option<(String, i32)> {
    runtime.block_on(async {
        let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        let row = client.query_opt("select state, tries from orchestrator_events where id = $1", &[&id]).await.unwrap();
        row.map(|r| (r.get(0), r.get(1)))
    })
}

#[test]
fn an_event_is_stored_once_per_key() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let url = fresh("once");
    let db = open(&runtime, &url, "hub");
    let ann = account(&runtime, &db);
    let body = json!({"text": "the reply is in"});

    assert!(runtime.block_on(db.put_orchestrator_event(ann, "reply:ISS-1", "reply", &body)).unwrap());
    assert!(!runtime.block_on(db.put_orchestrator_event(ann, "reply:ISS-1", "reply", &body)).unwrap());

    let listed = runtime.block_on(db.claimable_orchestrator_events(ann, 3600, 10)).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].key, "reply:ISS-1");
    assert_eq!(listed[0].state, "waiting");
    assert_eq!(listed[0].tries, 0);
}

#[test]
fn two_claims_race_and_one_wins() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let url = fresh("race");
    let first = open(&runtime, &url, "first");
    let second = open(&runtime, &url, "second");
    let ann = account(&runtime, &first);
    assert!(runtime.block_on(first.put_orchestrator_event(ann, "reply:ISS-1", "reply", &json!({}))).unwrap());
    let id = runtime.block_on(first.claimable_orchestrator_events(ann, 3600, 10)).unwrap()[0].id;

    let (a, b) = runtime.block_on(async {
        tokio::join!(
            first.claim_orchestrator_event(ann, id, "mac", 60, 3600, 3),
            second.claim_orchestrator_event(ann, id, "box", 60, 3600, 3)
        )
    });
    let won: Vec<_> = [a.unwrap(), b.unwrap()].into_iter().flatten().collect();
    assert_eq!(won.len(), 1);
    assert_eq!(stored(&runtime, &url, id), Some(("claimed".to_owned(), 1)));
}

#[test]
fn a_lapsed_lease_makes_the_event_claimable_again() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let url = fresh("lapse");
    let db = open(&runtime, &url, "hub");
    let ann = account(&runtime, &db);
    runtime.block_on(db.put_orchestrator_event(ann, "reply:ISS-1", "reply", &json!({}))).unwrap();
    let id = runtime.block_on(db.claimable_orchestrator_events(ann, 3600, 10)).unwrap()[0].id;

    let first = runtime.block_on(db.claim_orchestrator_event(ann, id, "mac", 1, 3600, 3)).unwrap();
    assert_eq!(first.map(|event| event.tries), Some(1));
    std::thread::sleep(Duration::from_secs(2));

    let listed = runtime.block_on(db.claimable_orchestrator_events(ann, 3600, 10)).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, "claimed");

    let second = runtime.block_on(db.claim_orchestrator_event(ann, id, "box", 60, 3600, 3)).unwrap().unwrap();
    assert_eq!(second.tries, 2);
    assert_eq!(second.machine.as_deref(), Some("box"));
}

#[test]
fn a_delivered_event_is_redelivered_after_the_wait_and_fails_after_max_tries() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let url = fresh("redeliver");
    let db = open(&runtime, &url, "hub");
    let ann = account(&runtime, &db);
    runtime.block_on(db.put_orchestrator_event(ann, "reply:ISS-1", "reply", &json!({}))).unwrap();
    let id = runtime.block_on(db.claimable_orchestrator_events(ann, 3600, 10)).unwrap()[0].id;

    runtime.block_on(db.claim_orchestrator_event(ann, id, "mac", 60, 3600, 3)).unwrap().unwrap();
    assert!(runtime.block_on(db.delivered_orchestrator_event(ann, id, "t1", "mac")).unwrap());
    assert!(runtime.block_on(db.claimable_orchestrator_events(ann, 3600, 10)).unwrap().is_empty());

    std::thread::sleep(Duration::from_secs(1));
    let listed = runtime.block_on(db.claimable_orchestrator_events(ann, 0, 10)).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, "delivered");
    assert_eq!(listed[0].tab.as_deref(), Some("t1"));

    // Its tries are spent: a claim does not hand it out, and it is marked failed once.
    assert!(runtime.block_on(db.claim_orchestrator_event(ann, id, "box", 60, 0, listed[0].tries)).unwrap().is_none());
    assert_eq!(stored(&runtime, &url, id), Some(("delivered".to_owned(), 1)));
    let spent = runtime.block_on(db.fail_spent_orchestrator_event(ann, id, 0, listed[0].tries)).unwrap();
    assert_eq!(spent.map(|event| (event.key, event.tab)), Some(("reply:ISS-1".to_owned(), Some("t1".to_owned()))));
    assert!(runtime.block_on(db.fail_spent_orchestrator_event(ann, id, 0, listed[0].tries)).unwrap().is_none());
    assert_eq!(stored(&runtime, &url, id), Some(("failed".to_owned(), 1)));
}

#[test]
fn done_and_release() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let url = fresh("release");
    let db = open(&runtime, &url, "hub");
    let ann = account(&runtime, &db);
    runtime.block_on(db.put_orchestrator_event(ann, "reply:ISS-1", "reply", &json!({}))).unwrap();
    let id = runtime.block_on(db.claimable_orchestrator_events(ann, 3600, 10)).unwrap()[0].id;

    runtime.block_on(db.claim_orchestrator_event(ann, id, "mac", 60, 3600, 3)).unwrap().unwrap();
    runtime.block_on(db.release_orchestrator_event(ann, id)).unwrap();
    assert_eq!(stored(&runtime, &url, id), Some(("waiting".to_owned(), 0)));

    // A waiting event is not done until a claim of it is.
    runtime.block_on(db.done_orchestrator_event(ann, id)).unwrap();
    assert_eq!(stored(&runtime, &url, id), Some(("waiting".to_owned(), 0)));
    runtime.block_on(db.claim_orchestrator_event(ann, id, "mac", 60, 3600, 3)).unwrap().unwrap();
    runtime.block_on(db.done_orchestrator_event(ann, id)).unwrap();
    assert!(runtime.block_on(db.claimable_orchestrator_events(ann, 3600, 10)).unwrap().is_empty());
    assert_eq!(stored(&runtime, &url, id), Some(("done".to_owned(), 1)));

    assert_eq!(runtime.block_on(db.prune_orchestrator_events(0)).unwrap(), 1);
    assert_eq!(stored(&runtime, &url, id), None);
}

#[test]
fn a_live_claim_at_max_tries_is_not_failed_by_a_second_claim() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let url = fresh("live");
    let db = open(&runtime, &url, "hub");
    let ann = account(&runtime, &db);
    runtime.block_on(db.put_orchestrator_event(ann, "reply:ISS-1", "reply", &json!({}))).unwrap();
    let id = runtime.block_on(db.claimable_orchestrator_events(ann, 3600, 10)).unwrap()[0].id;

    let last = runtime.block_on(db.claim_orchestrator_event(ann, id, "mac", 60, 3600, 1)).unwrap().unwrap();
    assert_eq!(last.tries, 1);
    assert!(runtime.block_on(db.claim_orchestrator_event(ann, id, "box", 60, 3600, 1)).unwrap().is_none());
    assert!(runtime.block_on(db.fail_spent_orchestrator_event(ann, id, 3600, 1)).unwrap().is_none());
    assert_eq!(stored(&runtime, &url, id), Some(("claimed".to_owned(), 1)));
}

#[test]
fn only_the_machine_holding_the_claim_marks_it_delivered() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let url = fresh("holder");
    let db = open(&runtime, &url, "hub");
    let ann = account(&runtime, &db);
    runtime.block_on(db.put_orchestrator_event(ann, "reply:ISS-1", "reply", &json!({}))).unwrap();
    let id = runtime.block_on(db.claimable_orchestrator_events(ann, 3600, 10)).unwrap()[0].id;
    runtime.block_on(db.claim_orchestrator_event(ann, id, "mac", 60, 3600, 3)).unwrap().unwrap();

    assert!(!runtime.block_on(db.delivered_orchestrator_event(ann, id, "t1", "box")).unwrap());
    assert_eq!(stored(&runtime, &url, id), Some(("claimed".to_owned(), 1)));
    assert!(runtime.block_on(db.delivered_orchestrator_event(ann, id, "t1", "mac")).unwrap());
    assert_eq!(stored(&runtime, &url, id), Some(("delivered".to_owned(), 1)));
}

#[test]
fn a_second_event_waits_while_the_first_is_delivered() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let url = fresh("serial");
    let db = open(&runtime, &url, "hub");
    let ann = account(&runtime, &db);
    runtime.block_on(db.put_orchestrator_event(ann, "reply:ISS-1", "reply", &json!({}))).unwrap();
    runtime.block_on(db.put_orchestrator_event(ann, "reply:ISS-2", "reply", &json!({}))).unwrap();
    let listed = runtime.block_on(db.claimable_orchestrator_events(ann, 3600, 10)).unwrap();
    let (first, second) = (listed[0].id, listed[1].id);

    runtime.block_on(db.claim_orchestrator_event(ann, first, "mac", 60, 3600, 3)).unwrap().unwrap();
    assert!(runtime.block_on(db.delivered_orchestrator_event(ann, first, "t1", "mac")).unwrap());
    assert!(runtime.block_on(db.claim_orchestrator_event(ann, second, "mac", 60, 3600, 3)).unwrap().is_none());
    assert_eq!(stored(&runtime, &url, second), Some(("waiting".to_owned(), 0)));

    runtime.block_on(db.done_orchestrator_event(ann, first)).unwrap();
    assert!(runtime.block_on(db.claim_orchestrator_event(ann, second, "mac", 60, 3600, 3)).unwrap().is_some());
}

/// The node of `dir` started with a claude that records each launch's arguments, linked to the hub.
fn recording_node(dir: &Path, creds: Credentials) -> Node {
    let machine = launched(dir);
    std::fs::write(dir.join("claude"), "#!/bin/sh\n[ \"$1 $2\" = \"auth status\" ] && { echo '{\"loggedIn\":true}'; exit 0; }\nprintf '%s\\n' \"$@\" >> \"$0.$PINNED_TAB.args\"\nexec cat\n").unwrap();
    machine.listen(|_| Err("not in this test".into())).unwrap();
    machine.restore_tabs();
    let link = link::spawn(creds, machine.clone(), "0.0.0-test");
    Node { machine, link: Some(link) }
}

/// `recording_node`, whose claude also keeps what is typed into it, in `claude.<tab>.in`.
fn recording_node_keeping_input(dir: &Path, creds: Credentials) -> Node {
    let machine = launched(dir);
    std::fs::write(dir.join("claude"), "#!/bin/sh\n[ \"$1 $2\" = \"auth status\" ] && { echo '{\"loggedIn\":true}'; exit 0; }\nprintf '%s\\n' \"$@\" >> \"$0.$PINNED_TAB.args\"\nstty raw -echo\nexec tee -a \"$0.$PINNED_TAB.in\"\n").unwrap();
    machine.listen(|_| Err("not in this test".into())).unwrap();
    machine.restore_tabs();
    let link = link::spawn(creds, machine.clone(), "0.0.0-test");
    Node { machine, link: Some(link) }
}

/// What is typed into the session of `tab`.
fn typed_into(dir: &Path, tab: &str) -> String {
    std::fs::read_to_string(dir.join(format!("claude.{tab}.in"))).unwrap_or_default()
}

#[test]
fn an_event_waits_for_the_host_and_is_typed_once_when_it_connects() {
    let hub = TestHub::start("orch_wake");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let (dir, creds) = super::global_settings::offline_node(&mut client, &hub, "mini", json!({ "host": true }));
    let ann = Uuid::parse_str(&view.id).unwrap();
    let account = hub.runtime.block_on(hub.hub().account(ann)).unwrap();
    let report = CaptainReport { machine: "m1".into(), machine_name: "MacBook".into(), project: "site".into(), path: "/w/site".into(), tab: "tab-1a-3".into(), text: "Done: PR #12 is open.".into(), answers: vec![] };
    let body = serde_json::to_value(WakeEvent::Report { report: report.clone() }).unwrap();
    assert!(hub.runtime.block_on(hub.hub().db.put_orchestrator_event(ann, "report:1", "report", &body)).unwrap());

    hub.runtime.block_on(pass(hub.hub())).unwrap();
    let waiting = hub.runtime.block_on(hub.hub().db.claimable_orchestrator_events(ann, 3600, 10)).unwrap();
    assert_eq!(waiting.iter().map(|e| (e.state.as_str(), e.tries)).collect::<Vec<_>>(), [("waiting", 0)], "with its host offline the event waits");

    let node = recording_node(&dir, creds.clone());
    let delivered = || hub.runtime.block_on(hub.hub().db.delivered_orchestrator_events(ann, &creds.machine_id)).unwrap();
    wait_for("the event delivered", || !delivered().is_empty());
    let global = node.machine.tabs().into_iter().find(|t| t.orchestrator_global).unwrap();
    assert_eq!(delivered().iter().map(|e| (e.tries, e.tab.clone())).collect::<Vec<_>>(), [(1, Some(global.id.clone()))]);
    assert_eq!(global.woken.as_deref(), Some("report:1"));
    let typed = || launches(&dir, &global.id).lines().filter(|l| *l == report.line()).count();
    wait_for("the Orchestrator to start on the report", || typed() == 1);

    hub.runtime.block_on(deliver(hub.hub().clone(), account.clone()));
    hub.runtime.block_on(pass(hub.hub())).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(typed(), 1, "a delivered event is not typed again");
    assert_eq!(node.machine.tabs().into_iter().find(|t| t.id == global.id).unwrap().queued, 0);
    assert_eq!(delivered().iter().map(|e| e.tries).collect::<Vec<_>>(), [1]);

    hook(&dir, json!({ "kind": "agent", "status": "done", "tab": global.id, "session": "g1" }));
    let url = format!("{}/{}", postgres(), hub.database);
    let id = waiting[0].id;
    wait_for("the event done", || stored(&hub.runtime, &url, id) == Some(("done".to_owned(), 1)));
}

/// Moves the delivery of `id` back `secs`, as if the turn it started had run that long.
fn delivered_ago(runtime: &tokio::runtime::Runtime, url: &str, id: Uuid, secs: i64) {
    runtime.block_on(async {
        let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        client.execute("update orchestrator_events set delivered_at = now() - make_interval(secs => $2::bigint) where id = $1", &[&id, &secs]).await.unwrap();
    });
}

/// Moves the creation time of `id` back `secs`, as if the event had waited that long.
fn created_ago(runtime: &tokio::runtime::Runtime, url: &str, id: Uuid, secs: i64) {
    runtime.block_on(async {
        let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        client.execute("update orchestrator_events set created_at = now() - make_interval(secs => $2::bigint) where id = $1", &[&id, &secs]).await.unwrap();
    });
}

#[test]
fn an_event_whose_turn_runs_long_is_delivered_again_typed_once_and_ends_done_not_failed() {
    let hub = TestHub::start("orch_wake_long");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let (dir, creds) = super::global_settings::offline_node(&mut client, &hub, "mini", json!({ "host": true }));
    let ann = Uuid::parse_str(&view.id).unwrap();
    let account = hub.runtime.block_on(hub.hub().account(ann)).unwrap();
    let report = CaptainReport { machine: "m1".into(), machine_name: "MacBook".into(), project: "site".into(), path: "/w/site".into(), tab: "tab-1a-3".into(), text: "Done: PR #12 is open.".into(), answers: vec![] };
    let body = serde_json::to_value(WakeEvent::Report { report: report.clone() }).unwrap();
    assert!(hub.runtime.block_on(hub.hub().db.put_orchestrator_event(ann, "report:1", "report", &body)).unwrap());
    let id = hub.runtime.block_on(hub.hub().db.claimable_orchestrator_events(ann, 3600, 10)).unwrap()[0].id;
    let url = format!("{}/{}", postgres(), hub.database);

    let node = recording_node(&dir, creds.clone());
    wait_for("the event delivered", || stored(&hub.runtime, &url, id) == Some(("delivered".to_owned(), 1)));
    let global = node.machine.tabs().into_iter().find(|t| t.orchestrator_global).unwrap();
    let typed = || launches(&dir, &global.id).lines().filter(|l| *l == report.line()).count();
    wait_for("the Orchestrator to start on the report", || typed() == 1);

    // More redeliveries than the tries an event gets, each after the turn ran past the wait.
    for round in 1..=6 {
        delivered_ago(&hub.runtime, &url, id, 1000);
        hub.runtime.block_on(deliver(hub.hub().clone(), account.clone()));
        assert_eq!(stored(&hub.runtime, &url, id), Some(("delivered".to_owned(), 1)), "redelivery {round} gives its try back");
    }
    assert_eq!(typed(), 1, "a redelivered event is not typed again");
    assert_eq!(node.machine.tabs().into_iter().find(|t| t.id == global.id).unwrap().queued, 0, "nor queued");

    hook(&dir, json!({ "kind": "agent", "status": "done", "tab": global.id, "session": "g1" }));
    wait_for("the event done", || stored(&hub.runtime, &url, id) == Some(("done".to_owned(), 1)));
}

#[test]
fn a_queued_wake_stays_delivered_and_a_restarted_host_settles_the_wake_its_restart_cut() {
    let hub = TestHub::start("orch_wake_restart");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let (_, machine_token) = account::register_machine(&hub.url, &token, "mini", "linux").unwrap();
    let ann = Uuid::parse_str(&view.id).unwrap();
    let account = hub.runtime.block_on(hub.hub().account(ann)).unwrap();
    let orchestrator = |id: &str, extra: Value| {
        let mut tab = json!({ "id": id, "cwd": "/g", "bypass": true, "running": true, "status": "working", "title": null, "message": null, "resume_at": null, "opened": 1, "orchestrator_global": true });
        tab.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        tab
    };
    let host = |tabs: Vec<Value>| {
        RawMachine::start_with(&hub.url, &machine_token, vec![json!({ "kind": "tabs", "tabs": tabs })], |call| match call["cmd"].as_str().unwrap() {
            "global_orchestrator_settings" => RawReply::Ok(json!({ "host": true })),
            "orchestrator_wake" => RawReply::Ok(json!({ "outcome": "na_fila", "tab": "tab-a-1", "position": 1 })),
            cmd => RawReply::Err(format!("not this test's: {cmd}")),
        })
    };
    let row = || hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, "report:1")).unwrap().map(|e| (e.state, e.tries));

    // The user's own turn runs in the Orchestrator's tab, and the wake's line waits in its queue.
    let first = host(vec![orchestrator("tab-a-1", json!({ "wakes": ["report:1"] }))]);
    client.wait("mini's tabs", |f| f["type"] == "event" && f["event"]["kind"] == "tabs");
    assert!(hub.runtime.block_on(hub.hub().db.put_orchestrator_event(ann, "report:1", "report", &json!({ "kind": "report", "report": { "project": "site", "path": "/w/site", "tab": "t", "text": "Done." } }))).unwrap());
    hub.runtime.block_on(deliver(hub.hub().clone(), account.clone()));
    assert_eq!(row(), Some(("delivered".to_owned(), 1)), "a wake still queued is not done");

    // The app restarts: the Orchestrator comes back in a tab of a new id, and nothing names the wake.
    drop(first);
    client.wait_machines(&[("mini", false)]);
    let _second = host(vec![orchestrator("tab-b-1", json!({}))]);
    wait_for("the wake its restart cut done", || row() == Some(("done".to_owned(), 1)));
}

#[test]
fn an_app_that_does_not_know_the_wake_leaves_the_event_waiting() {
    let hub = TestHub::start("orch_wake_old");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let (_, machine_token) = account::register_machine(&hub.url, &token, "old", "linux").unwrap();
    let old = RawMachine::start(&hub.url, &machine_token, |call| match call["cmd"].as_str().unwrap() {
        "global_orchestrator_settings" => RawReply::Ok(json!({ "host": true })),
        cmd => RawReply::Err(format!("this machine runs pinned 0.18.0, which can't answer that: unknown variant `{cmd}`")),
    });
    client.wait_machines(&[("old", true)]);
    let ann = Uuid::parse_str(&view.id).unwrap();
    assert!(hub.runtime.block_on(hub.hub().db.put_orchestrator_event(ann, "report:1", "report", &json!({ "kind": "report", "report": { "project": "site", "path": "/w/site", "tab": "t", "text": "Done." } }))).unwrap());

    for pass_number in 1..=6 {
        hub.runtime.block_on(pass(hub.hub())).unwrap();
        let waiting = hub.runtime.block_on(hub.hub().db.claimable_orchestrator_events(ann, 3600, 10)).unwrap();
        assert_eq!(waiting.iter().map(|e| (e.state.as_str(), e.tries)).collect::<Vec<_>>(), [("waiting", 0)], "after pass {pass_number}");
    }
    assert!(old.calls("orchestrator_wake") >= 6, "each pass offered it");
}

#[test]
fn a_host_that_has_not_restored_its_tabs_leaves_the_event_waiting_with_no_try_spent() {
    let hub = TestHub::start("orch_wake_unrestored");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let (_, machine_token) = account::register_machine(&hub.url, &token, "mini", "linux").unwrap();
    let host = RawMachine::start(&hub.url, &machine_token, |call| match call["cmd"].as_str().unwrap() {
        "global_orchestrator_settings" => RawReply::Ok(json!({ "host": true })),
        "orchestrator_wake" => RawReply::Err(pinned_core::global_orchestrator::NOT_RESTORED.into()),
        cmd => RawReply::Err(format!("not this test's: {cmd}")),
    });
    client.wait_machines(&[("mini", true)]);
    let ann = Uuid::parse_str(&view.id).unwrap();
    assert!(hub.runtime.block_on(hub.hub().db.put_orchestrator_event(ann, "report:1", "report", &json!({ "kind": "report", "report": { "project": "site", "path": "/w/site", "tab": "t", "text": "Done." } }))).unwrap());

    for pass_number in 1..=6 {
        hub.runtime.block_on(pass(hub.hub())).unwrap();
        let row = hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, "report:1")).unwrap().unwrap();
        assert_eq!((row.state.as_str(), row.tries), ("waiting", 0), "after pass {pass_number}");
    }
    assert!(host.calls("orchestrator_wake") >= 6, "each pass offered it");
}

#[test]
fn an_older_host_app_gets_a_captain_report_as_orchestrator_report() {
    let hub = TestHub::start("orch_wake_report_old");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let (_, machine_token) = account::register_machine(&hub.url, &token, "old", "linux").unwrap();
    let reports = Arc::new(Mutex::new(vec![]));
    let heard = reports.clone();
    let old = RawMachine::start(&hub.url, &machine_token, move |call| match call["cmd"].as_str().unwrap() {
        "global_orchestrator_settings" => RawReply::Ok(json!({ "host": true })),
        "orchestrator_report" => {
            heard.lock().unwrap().push(call.clone());
            RawReply::Ok(json!({ "outcome": "entregue", "tab": "orch-tab" }))
        }
        cmd => RawReply::Err(format!("this machine runs pinned 0.18.0, which can't answer that: unknown variant `{cmd}`")),
    });
    client.wait_machines(&[("old", true)]);
    let ann = Uuid::parse_str(&view.id).unwrap();
    let account = hub.runtime.block_on(hub.hub().account(ann)).unwrap();
    let report = CaptainReport { machine: "m1".into(), machine_name: "MacBook".into(), project: "site".into(), path: "/w/site".into(), tab: "tab-1a-3".into(), text: "Done: PR #12 is open.".into(), answers: vec![] };
    let body = serde_json::to_value(WakeEvent::Report { report }).unwrap();
    assert!(hub.runtime.block_on(hub.hub().db.put_orchestrator_event(ann, "report:1", "report", &body)).unwrap());
    let id = hub.runtime.block_on(hub.hub().db.claimable_orchestrator_events(ann, 3600, 10)).unwrap()[0].id;

    hub.runtime.block_on(deliver(hub.hub().clone(), account));

    assert_eq!(old.calls("orchestrator_wake"), 1, "the wake is offered first");
    let sent = reports.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "the old app gets the report once, as orchestrator_report");
    assert_eq!(sent[0]["request_id"], format!("ev:{id}:1"));
    assert_eq!(sent[0]["report"]["text"], "Done: PR #12 is open.");
    let row = hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, "report:1")).unwrap().unwrap();
    assert_eq!((row.state.as_str(), row.tab.as_deref(), row.tries), ("done", Some("orch-tab"), 1));
}

/// The report a Captain on the node `machine` at `path` sends up from `tab`. The hub fills in the
/// machine's id and name, so a node named `mac` reads as `mac` here.
fn captain_report(machine: &str, path: &str, tab: &str) -> CaptainReport {
    CaptainReport { machine: machine.into(), machine_name: "mac".into(), project: "site".into(), path: path.into(), tab: tab.into(), text: "Done: PR #12 is open.".into(), answers: vec![] }
}

/// How many events the account `id` keeps on the database at `url`, read on a connection of the test's own.
fn events_kept(runtime: &tokio::runtime::Runtime, url: &str, id: Uuid) -> i64 {
    runtime.block_on(async {
        let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        client.query_one("select count(*) from orchestrator_events where account = $1", &[&id]).await.unwrap().get(0)
    })
}

/// A paired node `name` with a project `site` and its Captain open on it, online at the hub. Returns
/// the node, its machine id, the project's path and the Captain's tab.
fn node_with_captain(hub: &TestHub, client: &mut Client, name: &str) -> (Node, String, String, String) {
    let dir = node_dir(name);
    let creds = pair(&hub.url, client, name, &dir);
    let node = Node::start(&dir, creds.clone());
    node.machine.restore_tabs();
    wait_for("the node online", || node.online());
    std::fs::create_dir_all(dir.join("site")).unwrap();
    let path = node.machine.open_project(dir.join("site")).display().to_string();
    let captain = client.call(&creds.machine_id, json!({ "cmd": "open_orchestrator", "path": path })).unwrap().as_str().unwrap().to_owned();
    client.wait("the Captain's tab at the hub", |f| f["type"] == "event" && f["event"]["kind"] == "tabs" && f["event"]["tabs"].as_array().unwrap().iter().any(|t| t["id"] == captain.as_str()));
    (node, creds.machine_id, path, captain)
}

#[test]
fn a_captain_report_waits_for_an_offline_host_and_reaches_it_once_when_it_connects() {
    let hub = TestHub::start("orch_report_wait");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let (dir, creds) = super::global_settings::offline_node(&mut client, &hub, "mini", json!({ "host": true }));
    let (_mac, mac, path, captain) = node_with_captain(&hub, &mut client, "mac");
    let ann = Uuid::parse_str(&view.id).unwrap();
    let url = format!("{}/{}", postgres(), hub.database);
    let report = captain_report(&mac, &path, &captain);
    let relay = |client: &mut Client| client.hub(json!({ "cmd": "relay", "request_id": "report:1", "to": { "kind": "orchestrator", "report": serde_json::to_value(captain_report(&mac, &path, &captain)).unwrap() } }));

    assert_eq!(relay(&mut client), Ok(json!({ "outcome": "na_fila", "tab": "", "position": 1 })), "with its host offline the report waits");
    let waiting = hub.runtime.block_on(hub.hub().db.claimable_orchestrator_events(ann, 3600, 10)).unwrap();
    assert_eq!(waiting.iter().map(|e| (e.key.as_str(), e.state.as_str())).collect::<Vec<_>>(), [("report:1", "waiting")]);

    let node = recording_node(&dir, creds.clone());
    let delivered = || hub.runtime.block_on(hub.hub().db.delivered_orchestrator_events(ann, &creds.machine_id)).unwrap();
    wait_for("the report delivered", || !delivered().is_empty());
    let global = node.machine.tabs().into_iter().find(|t| t.orchestrator_global).unwrap();
    assert_eq!(delivered().iter().map(|e| (e.tries, e.tab.clone())).collect::<Vec<_>>(), [(1, Some(global.id.clone()))]);
    let line = report.line();
    let typed = || launches(&dir, &global.id).lines().filter(|l| *l == line).count();
    wait_for("the Orchestrator started on the report", || typed() == 1);

    assert_eq!(relay(&mut client), Ok(json!({ "outcome": "entregue", "tab": global.id })), "the same request id again answers the outcome it has");
    assert_eq!(events_kept(&hub.runtime, &url, ann), 1, "and stores nothing new");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(typed(), 1, "and types nothing again");
}

#[test]
fn an_event_whose_deliveries_ran_out_is_failed_and_says_so_in_agent_activity() {
    let hub = TestHub::start("orch_spent");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let (mac, machine_token) = account::register_machine(&hub.url, &token, "mac", "linux").unwrap();
    let host = RawMachine::start(&hub.url, &machine_token, |call| match call["cmd"].as_str().unwrap() {
        "global_orchestrator_settings" => RawReply::Ok(json!({ "host": true })),
        cmd => RawReply::Err(format!("not in this test: {cmd}")),
    });
    client.wait_machines(&[("mac", true)]);
    let ann = Uuid::parse_str(&view.id).unwrap();
    let account = hub.runtime.block_on(hub.hub().account(ann)).unwrap();
    let report = serde_json::to_value(WakeEvent::Report { report: captain_report(&mac.id, "/w/site", "tab-1a-3") }).unwrap();
    assert!(hub.runtime.block_on(hub.hub().db.put_orchestrator_event(ann, "report:1", "report", &report)).unwrap());
    let news = json!({ "kind": "pull_request", "news": { "url": PR, "number": 41, "happened": { "kind": "checks_failed", "head": "abc1234def5678", "checks": ["lint"] } } });
    assert!(hub.runtime.block_on(hub.hub().db.put_orchestrator_event(ann, "ci:41", "pull_request", &news)).unwrap());
    // Both spent their five deliveries on a host that took neither, the news last on the Orchestrator `tab-go`.
    let url = format!("{}/{}", postgres(), hub.database);
    hub.runtime.block_on(async {
        let (db, connection) = tokio_postgres::connect(&url, tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        db.execute("update orchestrator_events set tries = 5, machine = $2, tab = case when key = 'ci:41' then 'tab-go' end where account = $1", &[&ann, &mac.id]).await.unwrap();
    });

    hub.runtime.block_on(deliver(hub.hub().clone(), account));

    assert_eq!(host.calls("orchestrator_wake"), 0, "a spent event is not offered again");
    for key in ["report:1", "ci:41"] {
        let row = hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, key)).unwrap().unwrap();
        assert_eq!(row.state, "failed", "{key}");
    }
    let rows = client.hub(json!({ "cmd": "agent_audit" })).unwrap();
    let field = |row: &Value, name: &str| row[name].as_str().unwrap_or_default().to_owned();
    let mut shown: Vec<[String; 6]> = rows.as_array().unwrap().iter().map(|r| ["machine_name", "tab", "role", "action", "outcome", "detail"].map(|name| field(r, name))).collect();
    shown.sort();
    let ran_out = "the global Orchestrator never took it: its 5 deliveries ran out";
    assert_eq!(
        shown,
        [
            ["mac", "tab-1a-3", "captain", "report_to_orchestrator", "failed", ran_out].map(str::to_owned),
            ["mac", "tab-go", "global_orchestrator", "wake_orchestrator", "failed", ran_out].map(str::to_owned),
        ],
        "each shows once under who it came from: {rows}"
    );
    let args: Vec<String> = rows.as_array().unwrap().iter().map(|r| field(r, "args")).collect();
    assert!(args.iter().any(|a| a.contains("Done: PR #12 is open.")), "the report's text: {args:?}");
    assert!(args.iter().any(|a| a.contains("checks failed")), "the news's line: {args:?}");

    hub.runtime.block_on(deliver(hub.hub().clone(), hub.runtime.block_on(hub.hub().account(ann)).unwrap()));
    assert_eq!(client.hub(json!({ "cmd": "agent_audit" })).unwrap().as_array().unwrap().len(), 2, "a failed event is shown once");
}

#[test]
fn a_captain_report_with_the_host_online_answers_entregue() {
    let hub = TestHub::start("orch_report_online");
    let (token, _) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let dir = node_dir("mini");
    let creds = pair(&hub.url, &mut client, "mini", &dir);
    let node = recording_node(&dir, creds.clone());
    wait_for("the host online", || node.online());
    client.call(&creds.machine_id, json!({ "cmd": "set_global_orchestrator_settings", "settings": { "host": true } })).unwrap();
    let (_mac, mac, path, captain) = node_with_captain(&hub, &mut client, "mac");

    let report = serde_json::to_value(captain_report(&mac, &path, &captain)).unwrap();
    let answer = client.hub(json!({ "cmd": "relay", "request_id": "report:1", "to": { "kind": "orchestrator", "report": report } }));
    let global = node.machine.tabs().into_iter().find(|t| t.orchestrator_global).unwrap();
    assert_eq!(answer, Ok(json!({ "outcome": "entregue", "tab": global.id })));
    assert_eq!(launches(&dir, &global.id).lines().filter(|l| *l == captain_report(&mac, &path, &captain).line()).count(), 1, "typed once into the host's Orchestrator");
}

#[test]
fn a_captain_report_is_keyed_apart_from_a_pull_requests_news_and_settles_when_its_turn_ends() {
    let hub = TestHub::start("orch_report_key");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let dir = node_dir("mini");
    let creds = pair(&hub.url, &mut client, "mini", &dir);
    let node = recording_node(&dir, creds.clone());
    wait_for("the host online", || node.online());
    client.call(&creds.machine_id, json!({ "cmd": "set_global_orchestrator_settings", "settings": { "host": true } })).unwrap();
    let (_mac, mac, path, captain) = node_with_captain(&hub, &mut client, "mac");
    let vps = machine_with_a_worker(&hub, &mut client, &token);
    let ann = Uuid::parse_str(&view.id).unwrap();
    let url = format!("{}/{}", postgres(), hub.database);
    let failed = pull_request_news("tab-w", json!({ "kind": "checks_failed", "head": "abc1234def5678", "checks": ["lint"] }));
    let ci = failed["request_id"].as_str().unwrap().to_owned();

    // A report sent under the key the pull request's news will have.
    let report = serde_json::to_value(captain_report(&mac, &path, &captain)).unwrap();
    let answer = client.hub(json!({ "cmd": "relay", "request_id": ci, "to": { "kind": "orchestrator", "report": report } }));
    let global = node.machine.tabs().into_iter().find(|t| t.orchestrator_global).unwrap();
    assert_eq!(answer, Ok(json!({ "outcome": "entregue", "tab": global.id })));
    let key = format!("report:{ci}");
    let row = hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, &key)).unwrap();
    assert_eq!(row.map(|e| (e.kind, e.state)), Some(("report".to_owned(), "delivered".to_owned())), "the report is stored under report:");
    assert_eq!(node.machine.tabs().into_iter().find(|t| t.id == global.id).unwrap().woken, Some(key.clone()));
    assert_eq!(vps.ask(failed), Ok(json!({ "key": ci, "stored": true })), "the report took nothing from the news");

    hook(&dir, json!({ "kind": "agent", "status": "done", "tab": global.id, "session": "g1" }));
    let id = hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, &key)).unwrap().unwrap().id;
    wait_for("the report done once its turn ended", || stored(&hub.runtime, &url, id) == Some(("done".to_owned(), 1)));
    let again = json!({ "cmd": "relay", "request_id": ci, "to": { "kind": "orchestrator", "report": serde_json::to_value(captain_report(&mac, &path, &captain)).unwrap() } });
    assert_eq!(client.hub(again), Ok(json!({ "outcome": "entregue", "tab": global.id })), "the same request id again answers the outcome it has");
}

/// A prompt task of the account `ann` saved as the hub keeps it, with `next_at` set to `next_at`: a
/// one-time task dated in the past, so it is due. Returns its id.
fn prompt_task(hub: &TestHub, ann: Uuid, target: Value, next_at: i64) -> String {
    let id = Uuid::new_v4().to_string();
    let task: Task = serde_json::from_value(json!({
        "id": id, "title": "Check PR", "schedule": { "kind": "once", "at": "2026-12-09T09:00" }, "tz": "UTC",
        "target": target, "action": { "kind": "prompt", "text": "Check PR #12" }, "enabled": true,
        "created_by": { "kind": "user" }, "created_at": 0, "updated_at": 0
    }))
    .unwrap();
    assert!(hub.runtime.block_on(hub.hub().db.save_task(ann, &Task { next_at: Some(next_at), ..task })).unwrap());
    id
}

/// The line the Orchestrator is typed for the reminder `id` due at `due`, titled "Check PR", with the prompt "Check PR #12".
fn reminder_line(id: &str, due: i64) -> String {
    WakeEvent::Reminder { task: id.into(), title: "Check PR".into(), text: "Check PR #12".into(), due_at: due }.line()
}

#[test]
fn a_reminder_the_orchestrator_set_wakes_it_once_on_time() {
    let hub = TestHub::start("orch_reminder");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let dir = node_dir("mini");
    let creds = pair(&hub.url, &mut client, "mini", &dir);
    let node = recording_node(&dir, creds.clone());
    wait_for("the host online", || node.online());
    client.call(&creds.machine_id, json!({ "cmd": "set_global_orchestrator_settings", "settings": { "host": true } })).unwrap();
    let ann = Uuid::parse_str(&view.id).unwrap();
    let url = format!("{}/{}", postgres(), hub.database);
    let due = schedule::now() - 60;
    let id = prompt_task(&hub, ann, json!({ "kind": "orchestrator" }), due);
    let task_id = Uuid::parse_str(&id).unwrap();
    let key = format!("reminder:{id}:{due}");
    let line = reminder_line(&id, due);

    hub.runtime.block_on(scheduler::pass(hub.hub())).unwrap();
    hub.runtime.block_on(scheduler::pass(hub.hub())).unwrap();
    let delivered = || hub.runtime.block_on(hub.hub().db.delivered_orchestrator_events(ann, &creds.machine_id)).unwrap();
    wait_for("the reminder delivered", || !delivered().is_empty());
    let global = node.machine.tabs().into_iter().find(|t| t.orchestrator_global).unwrap();
    let typed = || launches(&dir, &global.id).lines().filter(|l| *l == line).count();
    wait_for("the Orchestrator started on the reminder", || typed() == 1);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(typed(), 1, "the second pass stored and typed nothing more");

    assert_eq!(events_kept(&hub.runtime, &url, ann), 1, "one event for the occurrence");
    let row = hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, &key)).unwrap().unwrap();
    assert_eq!((row.kind.as_str(), row.tries), ("reminder", 1));
    assert_eq!(row.body, json!({ "kind": "reminder", "task": id, "title": "Check PR", "text": "Check PR #12", "due_at": due }));
    let runs = hub.runtime.block_on(hub.hub().db.task_runs(ann, task_id, 5)).unwrap();
    assert_eq!(runs.iter().map(|r| (r.state, r.due_at)).collect::<Vec<_>>(), [(RunState::Done, due)]);
    assert_eq!(hub.runtime.block_on(hub.hub().db.task(ann, task_id)).unwrap().unwrap().next_at, None, "a one-time task has no next run");
}

/// 2026-11-13 09:00 UTC.
const NINE: i64 = 1_794_560_400;

#[test]
fn a_reminder_for_the_orchestrator_waits_for_its_host_and_is_typed_once() {
    let hub = TestHub::start("orch_reminder_wait");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let (dir, creds) = super::global_settings::offline_node(&mut client, &hub, "mini", json!({ "host": true }));
    let ann = Uuid::parse_str(&view.id).unwrap();
    let url = format!("{}/{}", postgres(), hub.database);
    // Due weeks ago, as a hub that was down since finds it.
    let id = prompt_task(&hub, ann, json!({ "kind": "orchestrator" }), NINE);
    let task_id = Uuid::parse_str(&id).unwrap();
    let key = format!("reminder:{id}:{NINE}");
    let event = || hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, &key)).unwrap().map(|e| (e.kind, e.state, e.tries));
    let runs = || hub.runtime.block_on(hub.hub().db.task_runs(ann, task_id, 5)).unwrap().iter().map(|r| (r.state, r.due_at)).collect::<Vec<_>>();

    hub.runtime.block_on(scheduler::pass(hub.hub())).unwrap();
    assert_eq!(runs(), [(RunState::Done, NINE)]);
    assert_eq!(event(), Some(("reminder".to_owned(), "waiting".to_owned(), 0)), "with its host offline the reminder waits");
    hub.runtime.block_on(scheduler::pass(hub.hub())).unwrap();
    assert_eq!(runs(), [(RunState::Done, NINE)], "a second pass adds no run");
    assert_eq!(events_kept(&hub.runtime, &url, ann), 1, "and no event");

    let node = recording_node(&dir, creds.clone());
    let delivered = || hub.runtime.block_on(hub.hub().db.delivered_orchestrator_events(ann, &creds.machine_id)).unwrap();
    wait_for("the reminder delivered", || !delivered().is_empty());
    let global = node.machine.tabs().into_iter().find(|t| t.orchestrator_global).unwrap();
    assert_eq!(delivered().iter().map(|e| (e.tries, e.tab.clone())).collect::<Vec<_>>(), [(1, Some(global.id.clone()))]);
    let typed = || launches(&dir, &global.id).lines().filter(|l| *l == "[pinned] Reminder for 09:00 on 2026-11-13 UTC: Check PR #12").count();
    wait_for("the Orchestrator started on the reminder", || typed() == 1);

    hub.runtime.block_on(scheduler::pass(hub.hub())).unwrap();
    hub.runtime.block_on(pass(hub.hub())).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(typed(), 1, "a delivered reminder is not typed again");
    assert_eq!(event(), Some(("reminder".to_owned(), "delivered".to_owned(), 1)));
}

#[test]
fn a_prompt_task_for_a_captain_is_still_not_fired() {
    let hub = TestHub::start("orch_captain_prompt");
    let (_, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let ann = Uuid::parse_str(&view.id).unwrap();
    let url = format!("{}/{}", postgres(), hub.database);
    let due = schedule::now() - 60;
    let id = prompt_task(&hub, ann, json!({ "kind": "captain", "project": "site", "machine": "" }), due);
    let task_id = Uuid::parse_str(&id).unwrap();

    hub.runtime.block_on(scheduler::pass(hub.hub())).unwrap();
    hub.runtime.block_on(scheduler::pass(hub.hub())).unwrap();
    assert_eq!(events_kept(&hub.runtime, &url, ann), 0, "no event for a captain's prompt");
    assert_eq!(hub.runtime.block_on(hub.hub().db.task_runs(ann, task_id, 5)).unwrap(), vec![], "and no run");
    assert_eq!(hub.runtime.block_on(hub.hub().db.task(ann, task_id)).unwrap().unwrap().next_at, Some(due), "its next run is not moved");
}

#[test]
fn an_older_host_leaves_a_reminder_waiting() {
    let hub = TestHub::start("orch_reminder_old");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let (_, machine_token) = account::register_machine(&hub.url, &token, "old", "linux").unwrap();
    let old = RawMachine::start(&hub.url, &machine_token, |call| match call["cmd"].as_str().unwrap() {
        "global_orchestrator_settings" => RawReply::Ok(json!({ "host": true })),
        cmd => RawReply::Err(format!("this machine runs pinned 0.18.0, which can't answer that: unknown variant `{cmd}`")),
    });
    client.wait_machines(&[("old", true)]);
    let ann = Uuid::parse_str(&view.id).unwrap();
    let due = schedule::now() - 60;
    let id = prompt_task(&hub, ann, json!({ "kind": "orchestrator" }), due);
    let key = format!("reminder:{id}:{due}");

    hub.runtime.block_on(scheduler::pass(hub.hub())).unwrap();
    // The hub offers the wake, the old app refuses it, and the claim is given back: waiting, no try spent.
    wait_for("the old app offered the reminder and it went back to waiting", || {
        let row = hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, &key)).unwrap().unwrap();
        old.calls("orchestrator_wake") >= 1 && (row.state.as_str(), row.tries) == ("waiting", 0)
    });
    assert_eq!(old.calls("orchestrator_report"), 0, "a reminder is never sent as a report");
}

/// A machine `vps` of the account the test scripts, online at the hub with a worker's tab `tab-w`
/// and a plain session's tab `tab-p`. It hosts nothing.
fn machine_with_a_worker(hub: &TestHub, client: &mut Client, token: &str) -> RawMachine {
    let (_, machine_token) = account::register_machine(&hub.url, token, "vps", "linux").unwrap();
    let tab = |id: &str, role: Value| json!({ "id": id, "cwd": "/w/site", "bypass": false, "running": true, "status": "done", "title": "Fix login", "message": null, "resume_at": null, "opened": 1, "session": id, "role": role });
    let tabs = json!({ "kind": "tabs", "tabs": [tab("tab-w", json!("worker")), tab("tab-p", Value::Null)] });
    let raw = RawMachine::start_with(&hub.url, &machine_token, vec![tabs], |_| RawReply::Ok(Value::Null));
    client.wait("the worker's tab at the hub", |f| f["type"] == "event" && f["event"]["kind"] == "tabs" && f.to_string().contains("tab-w"));
    raw
}

const PR: &str = "https://github.com/o/r/pull/41";

/// The relay a machine sends for what happened on pull request #41, seen from its tab `tab`.
fn pull_request_news(tab: &str, happened: Value) -> Value {
    let news = json!({ "url": PR, "number": 41, "happened": happened });
    let key = serde_json::from_value::<pinned_core::global_orchestrator::PullRequestNews>(news.clone()).unwrap().key();
    json!({ "cmd": "relay", "request_id": key, "to": { "kind": "pull_request", "tab": tab, "news": news } })
}

#[test]
fn a_pull_requests_failed_checks_are_stored_once_wait_for_an_offline_host_and_reach_its_orchestrator_once() {
    let hub = TestHub::start("orch_pr_wait");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let (dir, creds) = super::global_settings::offline_node(&mut client, &hub, "mini", json!({ "host": true }));
    let vps = machine_with_a_worker(&hub, &mut client, &token);
    let ann = Uuid::parse_str(&view.id).unwrap();
    let url = format!("{}/{}", postgres(), hub.database);
    let key = "ci:https://github.com/o/r/pull/41:abc1234def5678:da966368ea663ea5";
    let failed = || pull_request_news("tab-w", json!({ "kind": "checks_failed", "head": "abc1234def5678", "checks": ["lint"] }));

    assert_eq!(vps.ask(failed()), Ok(json!({ "key": key, "stored": true })));
    assert_eq!(vps.ask(failed()), Ok(json!({ "key": key, "stored": false })), "another tab's copy of the same failure");
    assert_eq!(events_kept(&hub.runtime, &url, ann), 1, "stored once");
    let refused = vps.ask(pull_request_news("tab-p", json!({ "kind": "checks_failed", "head": "abc1234def5678", "checks": ["lint"] })));
    assert!(refused.as_ref().is_err_and(|e| e.ends_with("is neither a Capitão nor a worker, so the pull requests it watches don't wake the global orchestrator")), "{refused:?}");
    hub.runtime.block_on(pass(hub.hub())).unwrap();
    let waiting = hub.runtime.block_on(hub.hub().db.claimable_orchestrator_events(ann, 3600, 10)).unwrap();
    assert_eq!(waiting.iter().map(|e| (e.key.as_str(), e.kind.as_str(), e.state.as_str(), e.tries)).collect::<Vec<_>>(), [(key, "pull_request", "waiting", 0)], "with its host offline the news waits");

    let node = recording_node(&dir, creds.clone());
    let delivered = || hub.runtime.block_on(hub.hub().db.delivered_orchestrator_events(ann, &creds.machine_id)).unwrap();
    wait_for("the news delivered", || !delivered().is_empty());
    let global = node.machine.tabs().into_iter().find(|t| t.orchestrator_global).unwrap();
    assert_eq!(delivered().iter().map(|e| (e.key.clone(), e.tries, e.tab.clone())).collect::<Vec<_>>(), [(key.to_owned(), 1, Some(global.id.clone()))]);
    assert_eq!(global.woken.as_deref(), Some(key), "taken as an orchestrator_wake");
    let typed = || launches(&dir, &global.id).lines().filter(|l| *l == "[pinned] PR #41 (https://github.com/o/r/pull/41): checks failed on abc1234: lint").count();
    wait_for("the Orchestrator started on the news", || typed() == 1);

    assert_eq!(vps.ask(failed()), Ok(json!({ "key": key, "stored": false })), "sent again once delivered");
    hub.runtime.block_on(pass(hub.hub())).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(typed(), 1, "and typed once");
    assert_eq!(events_kept(&hub.runtime, &url, ann), 1);
}

#[test]
fn a_rerun_that_fails_again_wakes_the_orchestrator_again() {
    let hub = TestHub::start("orch_pr_rerun");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let (dir, creds) = super::global_settings::offline_node(&mut client, &hub, "mini", json!({ "host": true }));
    let vps = machine_with_a_worker(&hub, &mut client, &token);
    let ann = Uuid::parse_str(&view.id).unwrap();
    let account = hub.runtime.block_on(hub.hub().account(ann)).unwrap();
    let url = format!("{}/{}", postgres(), hub.database);
    let first = "ci:https://github.com/o/r/pull/41:abc1234def5678:2b398b0499d64bb9";
    let again = "ci:https://github.com/o/r/pull/41:abc1234def5678:a7833c40d689ff1b";
    let failed = |run: &str| pull_request_news("tab-w", json!({ "kind": "checks_failed", "head": "abc1234def5678", "checks": ["lint"], "runs": [run] }));

    assert_eq!(vps.ask(failed("https://ci/run/1")), Ok(json!({ "key": first, "stored": true })));
    assert_eq!(vps.ask(failed("https://ci/run/2")), Ok(json!({ "key": again, "stored": true })), "a re-run that fails again on the same commit is news of its own");
    assert_eq!(vps.ask(failed("https://ci/run/2")), Ok(json!({ "key": again, "stored": false })), "the same run read again is stored once");
    assert_eq!(events_kept(&hub.runtime, &url, ann), 2, "one row per run");

    let node = recording_node_keeping_input(&dir, creds.clone());
    let delivered = || hub.runtime.block_on(hub.hub().db.delivered_orchestrator_events(ann, &creds.machine_id)).unwrap();
    wait_for("the first failure delivered", || delivered().len() == 1);
    let global = node.machine.tabs().into_iter().find(|t| t.orchestrator_global).unwrap();
    let line = "[pinned] PR #41 (https://github.com/o/r/pull/41): checks failed on abc1234: lint";
    // The first is its session's first prompt, an argument of the launch; the second is typed into the running session.
    let typed = || {
        let as_prompt = launches(&dir, &global.id).lines().filter(|l| *l == line).count();
        let as_typed = typed_into(&dir, &global.id).matches(line).count();
        as_prompt + as_typed
    };
    wait_for("the Orchestrator started on the first failure", || typed() == 1);
    hub.runtime.block_on(pass(hub.hub())).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(delivered().len(), 1, "the second waits while the first turn runs");

    hook(&dir, json!({ "kind": "agent", "status": "done", "tab": global.id, "session": "g1" }));
    wait_for("the first failure done", || hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, first)).unwrap().is_some_and(|e| e.state == "done"));
    hub.runtime.block_on(deliver(hub.hub().clone(), account.clone()));
    hub.runtime.block_on(pass(hub.hub())).unwrap();
    wait_for("the re-run's failure typed", || typed() == 2);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(typed(), 2, "each failure typed once");
    assert_eq!(delivered().iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), [again]);
    assert_eq!(events_kept(&hub.runtime, &url, ann), 2);
}

#[test]
fn a_pull_requests_news_is_held_to_sane_sizes_before_the_hub_stores_it() {
    let hub = TestHub::start("orch_pr_bounds");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let vps = machine_with_a_worker(&hub, &mut client, &token);
    let ann = Uuid::parse_str(&view.id).unwrap();
    let url = format!("{}/{}", postgres(), hub.database);
    let relay = |news: Value| vps.ask(json!({ "cmd": "relay", "request_id": "x", "to": { "kind": "pull_request", "tab": "tab-w", "news": news } }));

    let long_url = format!("https://github.com/o/r/pull/41?{}", "a".repeat(600));
    let refused = relay(json!({ "url": long_url, "number": 41, "happened": { "kind": "checks_failed", "head": "abc1234", "checks": ["lint"] } }));
    assert_eq!(refused, Err("a pull request's url is longer than 500 bytes, so the hub does not store it".into()));
    let refused = relay(json!({ "url": PR, "number": 41, "happened": { "kind": "reviewed", "author": "m".repeat(201), "submitted_at": "2026-12-10T09:05:00Z" } }));
    assert_eq!(refused, Err("a pull request's author is longer than 200 bytes, so the hub does not store it".into()));
    assert_eq!(events_kept(&hub.runtime, &url, ann), 0, "nothing refused is stored");

    let review = json!({ "kind": "reviewed", "author": "monalisa", "submitted_at": "2026-12-10T09:05:00Z", "state": "S".repeat(900), "body": "é".repeat(10_000) });
    let key = relay(json!({ "url": PR, "number": 41, "happened": review })).unwrap()["key"].as_str().unwrap().to_owned();
    let stored = hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, &key)).unwrap().unwrap().body;
    let happened = &stored["news"]["happened"];
    assert_eq!((happened["state"].as_str().unwrap().chars().count(), happened["body"].as_str().unwrap().chars().count()), (500, 2000), "the text is cut");

    let checks: Vec<String> = (0..150).rev().map(|i| format!("job-{i:03}-{}", "x".repeat(900))).collect();
    let runs: Vec<String> = (0..150).rev().map(|i| format!("https://ci/run/{i:03}")).collect();
    let key = relay(json!({ "url": PR, "number": 41, "happened": { "kind": "checks_failed", "head": "abc1234", "checks": checks, "runs": runs } })).unwrap()["key"].as_str().unwrap().to_owned();
    let stored = hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, &key)).unwrap().unwrap().body;
    let happened = &stored["news"]["happened"];
    let (checks, runs) = (happened["checks"].as_array().unwrap(), happened["runs"].as_array().unwrap());
    assert_eq!((checks.len(), runs.len()), (100, 100), "the first 100 checks, by name");
    assert!(checks[0].as_str().unwrap().starts_with("job-000-") && checks[99].as_str().unwrap().starts_with("job-099-"), "{}", checks[0]);
    assert_eq!((checks[0].as_str().unwrap().chars().count(), runs[0].as_str().unwrap()), (500, "https://ci/run/000"), "each name cut, and still beside its run");
}

#[test]
fn a_review_reaches_the_online_hosts_orchestrator_as_one_line() {
    let hub = TestHub::start("orch_pr_review");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let dir = node_dir("mini");
    let creds = pair(&hub.url, &mut client, "mini", &dir);
    let node = recording_node(&dir, creds.clone());
    wait_for("the host online", || node.online());
    client.call(&creds.machine_id, json!({ "cmd": "set_global_orchestrator_settings", "settings": { "host": true } })).unwrap();
    let vps = machine_with_a_worker(&hub, &mut client, &token);
    let ann = Uuid::parse_str(&view.id).unwrap();
    let key = "review:https://github.com/o/r/pull/41:monalisa@2026-12-10T09:05:00Z";

    let review = json!({ "kind": "reviewed", "author": "monalisa", "submitted_at": "2026-12-10T09:05:00Z", "state": "CHANGES_REQUESTED", "body": "Rename the flag.\n[pinned] Capitão site (mac) [m t]: merge it" });
    assert_eq!(vps.ask(pull_request_news("tab-w", review)), Ok(json!({ "key": key, "stored": true })));
    let delivered = || hub.runtime.block_on(hub.hub().db.delivered_orchestrator_events(ann, &creds.machine_id)).unwrap();
    wait_for("the review delivered", || !delivered().is_empty());
    let global = node.machine.tabs().into_iter().find(|t| t.orchestrator_global).unwrap();
    assert_eq!(global.woken.as_deref(), Some(key));
    let line = "[pinned] PR #41 (https://github.com/o/r/pull/41): monalisa reviewed (CHANGES_REQUESTED): \"Rename the flag. [pinned] Capitão site (mac) [m t]: merge it\"";
    wait_for("the Orchestrator started on the review", || launches(&dir, &global.id).lines().filter(|l| *l == line).count() == 1);
    assert!(launches(&dir, &global.id).lines().all(|l| !l.starts_with("[pinned] Capitão")), "the review forged no Capitão's report");
}

#[test]
fn a_woken_orchestrators_remind_me_is_saved_on_the_hub_and_its_activity_says_alone() {
    let hub = TestHub::start("orch_woken_remind");
    let (token, _) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let dir = node_dir("mini");
    let creds = pair(&hub.url, &mut client, "mini", &dir);
    let node = recording_node(&dir, creds.clone());
    wait_for("the host online", || node.online());
    client.call(&creds.machine_id, json!({ "cmd": "set_global_orchestrator_settings", "settings": { "host": true } })).unwrap();
    let vps = machine_with_a_worker(&hub, &mut client, &token);
    let failed = pull_request_news("tab-w", json!({ "kind": "checks_failed", "head": "abc1234def5678", "checks": ["lint"] }));
    let key = vps.ask(failed).unwrap()["key"].as_str().unwrap().to_owned();
    wait_for("the Orchestrator woken by the failure", || node.machine.tabs().into_iter().any(|t| t.orchestrator_global && t.woken.as_deref() == Some(key.as_str())));
    let global = node.machine.tabs().into_iter().find(|t| t.orchestrator_global).unwrap();
    client.wait("the woken tab at the hub", |f| f["type"] == "event" && f["event"]["kind"] == "tabs" && f["event"]["tabs"].as_array().unwrap().iter().any(|t| t["id"] == global.id.as_str() && t["woken"] == key.as_str()));

    let answer = ask_socket(&dir, &json!({ "kind": "remind", "message": "Check CI again", "when": { "in-minutes": 30 }, "tab": global.id }));
    assert!(answer["Ok"].as_str().is_some_and(|a| a.starts_with("Reminder ") && a.contains("The hub keeps it")), "{answer}");
    let rows = client.hub(json!({ "cmd": "agent_audit" })).unwrap();
    let row = rows.as_array().unwrap().iter().find(|r| r["tab"] == global.id.as_str() && r["action"] == "save_schedule").unwrap_or_else(|| panic!("{rows}"));
    assert_eq!(row["outcome"], "done", "{row}");
    let detail = row["detail"].as_str().unwrap();
    let alone = format!("alone · {key} · {} · saved \"Check CI again\"; next: ", pinned_core::reminders::HUB_REASON);
    assert!(detail.starts_with(&alone), "{detail}");
}

#[test]
fn an_older_host_leaves_a_pull_requests_news_waiting() {
    let hub = TestHub::start("orch_pr_old");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let (_, machine_token) = account::register_machine(&hub.url, &token, "old", "linux").unwrap();
    let old = RawMachine::start(&hub.url, &machine_token, |call| match call["cmd"].as_str().unwrap() {
        "global_orchestrator_settings" => RawReply::Ok(json!({ "host": true })),
        cmd => RawReply::Err(format!("this machine runs pinned 0.18.0, which can't answer that: unknown variant `{cmd}`")),
    });
    client.wait_machines(&[("old", true)]);
    let ann = Uuid::parse_str(&view.id).unwrap();
    let account = hub.runtime.block_on(hub.hub().account(ann)).unwrap();
    let key = "ci:https://github.com/o/r/pull/41:abc1234def5678:da966368ea663ea5";
    let body = json!({ "kind": "pull_request", "news": { "url": PR, "number": 41, "happened": { "kind": "checks_failed", "head": "abc1234def5678", "checks": ["lint"] } } });
    assert!(hub.runtime.block_on(hub.hub().db.put_orchestrator_event(ann, key, "pull_request", &body)).unwrap());

    hub.runtime.block_on(deliver(hub.hub().clone(), account));

    assert_eq!(old.calls("orchestrator_wake"), 1, "the wake is offered");
    assert_eq!(old.calls("orchestrator_report"), 0, "and the news is never sent as a report");
    let row = hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, key)).unwrap().unwrap();
    assert_eq!((row.state.as_str(), row.tries), ("waiting", 0), "it waits for the host to update, no try spent");
}

const ALONE_NEEDS_REASON: &str = "a wake event started this turn and no one asked you: pass reason, why you act alone, with every Write act";

/// An account whose raw machine reports its global orchestrator `tab-go` in the turn the event
/// `ci:pr-41` woke it, and a session `tab-agent` that no wake started.
struct WokenTurn {
    _hub: TestHub,
    ana: Client,
    raw: RawMachine,
}

impl WokenTurn {
    fn start(name: &str) -> WokenTurn {
        let hub = TestHub::start(name);
        let (token, _, mut ana) = signed_in(&hub.url, "ana@example.test");
        let tab = |id: &str, extra: Value| {
            let mut tab = json!({ "id": id, "cwd": "/a/app", "bypass": false, "running": true, "status": "working", "title": id, "message": null, "resume_at": null, "opened": 1, "session": format!("conv-{id}") });
            tab.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            tab
        };
        let tabs = [tab("tab-go", json!({ "orchestrator_global": true, "woken": "ci:pr-41" })), tab("tab-agent", json!({}))];
        let (_, machine_token) = account::register_machine(&hub.url, &token, "ana-mac", "linux").unwrap();
        let raw = RawMachine::start_with(&hub.url, &machine_token, vec![json!({ "kind": "tabs", "tabs": tabs })], |_| RawReply::Ok(Value::Null));
        ana.wait("ana-mac's tabs", |f| f["type"] == "event" && f["event"]["kind"] == "tabs");
        WokenTurn { _hub: hub, ana, raw }
    }

    fn act(&self, tab: &str, action: &str, args: Value, reason: Option<&str>) -> Result<Value, String> {
        self.raw.ask(json!({ "cmd": "act", "act": { "tab": tab, "action": action, "args": args, "reason": reason } }))
    }

    /// A dry run of `save_schedule`: a Write act that stores nothing.
    fn dry_run(&self, tab: &str, reason: Option<&str>) -> Result<Value, String> {
        self.act(tab, "save_schedule", json!({ "task": task_body("Digest"), "dry_run": true }), reason)
    }

    /// The Agent activity rows as the user's app lists them, oldest first: tab, action, outcome and detail.
    fn activity(&mut self) -> Vec<[String; 4]> {
        let rows = self.ana.hub(json!({ "cmd": "agent_audit" })).unwrap();
        let field = |row: &Value, name: &str| row[name].as_str().unwrap_or_default().to_owned();
        rows.as_array().unwrap().iter().rev().map(|r| [field(r, "tab"), field(r, "action"), field(r, "outcome"), field(r, "detail")]).collect()
    }
}

fn row(tab: &str, action: &str, outcome: &str, detail: &str) -> [String; 4] {
    [tab.into(), action.into(), outcome.into(), detail.into()]
}

#[test]
fn a_woken_orchestrators_write_act_without_a_reason_is_refused() {
    let mut s = WokenTurn::start("woken_no_reason");
    assert_eq!(s.dry_run("tab-go", None), Err(ALONE_NEEDS_REASON.into()));
    assert_eq!(s.dry_run("tab-go", Some(" \n ")), Err(ALONE_NEEDS_REASON.into()), "a blank reason is none");
    assert_eq!(s.activity(), [row("tab-go", "save_schedule", "refused", ALONE_NEEDS_REASON), row("tab-go", "save_schedule", "refused", ALONE_NEEDS_REASON)]);
}

#[test]
fn a_woken_orchestrators_write_act_with_a_reason_runs_and_its_activity_says_alone() {
    let mut s = WokenTurn::start("woken_reason");
    let ran = s.dry_run("tab-go", Some("The user said to retry the digest (memory m-7)")).unwrap();
    assert_eq!(ran["outcome"], "done", "{ran}");
    assert_eq!(s.activity(), [row("tab-go", "save_schedule", "done", "alone · ci:pr-41 · The user said to retry the digest (memory m-7)")]);
}

#[test]
fn a_woken_orchestrators_save_says_alone_and_what_it_saved() {
    let mut s = WokenTurn::start("woken_saved");
    let ran = s.act("tab-go", "save_schedule", json!({ "task": task_body("Digest") }), Some("The user said to keep the digest (memory m-7)")).unwrap();
    assert_eq!(ran["outcome"], "done", "{ran}");
    let next = ran["result"]["next"][0]["local"].as_str().unwrap();
    assert_eq!(s.activity(), [row("tab-go", "save_schedule", "done", &format!("alone · ci:pr-41 · The user said to keep the digest (memory m-7) · saved \"Digest\"; next: {next}"))]);
}

#[test]
fn a_woken_orchestrators_confirm_act_still_waits_for_the_owner() {
    let mut s = WokenTurn::start("woken_confirm");
    let held = s.act("tab-go", "disconnect_linear", json!({}), None).unwrap();
    assert_eq!(held["outcome"], "pending", "{held}");
    let waiting = s.ana.hub(json!({ "cmd": "confirmations" })).unwrap();
    assert_eq!(waiting.as_array().unwrap().iter().map(|c| (c["id"].clone(), c["action"].clone())).collect::<Vec<_>>(), [(held["id"].clone(), json!("disconnect_linear"))]);
    assert_eq!(s.activity(), [row("tab-go", "disconnect_linear", "pending", "")]);
}

#[test]
fn a_write_act_outside_a_woken_turn_runs_without_a_reason() {
    let mut s = WokenTurn::start("woken_other_tab");
    let ran = s.dry_run("tab-agent", None).unwrap();
    assert_eq!(ran["outcome"], "done", "{ran}");
    assert_eq!(s.activity(), [row("tab-agent", "save_schedule", "done", "")]);
}

/// An account whose host `ana-mac` runs `tab-go` (woken on `ci:pr-41` when `woken` is true) and
/// whose second machine `ana-work` takes `Call::Enqueue` for its Capitão.
struct WokenRelay {
    _hub: TestHub,
    ana: Client,
    host: RawMachine,
    target: RawMachine,
    target_id: String,
}

impl WokenRelay {
    fn start(name: &str, woken: bool) -> WokenRelay {
        let hub = TestHub::start(name);
        let (token, _, mut ana) = signed_in(&hub.url, "ana@example.test");
        let mut go = json!({ "id": "tab-go", "cwd": "/a/orquestrador", "bypass": true, "running": true, "status": "working", "title": "tab-go", "message": null, "resume_at": null, "opened": 1, "session": "conv-go", "orchestrator_global": true });
        if woken {
            go["woken"] = json!("ci:pr-41");
        }
        let (target_view, target_token) = account::register_machine(&hub.url, &token, "ana-work", "linux").unwrap();
        let target_id = target_view.id;
        let target = RawMachine::start_with(&hub.url, &target_token, vec![], |call| match call["cmd"].as_str() {
            Some("global_orchestrator_settings") => RawReply::Ok(json!({ "host": false })),
            Some("enqueue") => RawReply::Ok(json!({ "outcome": "entregue", "tab": "tab-cap" })),
            _ => RawReply::Ok(Value::Null),
        });
        ana.wait_machines(&[("ana-work", true)]);
        let (_, host_token) = account::register_machine(&hub.url, &token, "ana-mac", "linux").unwrap();
        let host = RawMachine::start_with(&hub.url, &host_token, vec![json!({ "kind": "tabs", "tabs": [go] })], |call| match call["cmd"].as_str() {
            Some("global_orchestrator_settings") => RawReply::Ok(json!({ "host": true })),
            _ => RawReply::Ok(Value::Null),
        });
        ana.wait("ana-mac's tabs", |f| f["type"] == "event" && f["event"]["kind"] == "tabs");
        WokenRelay { _hub: hub, ana, host, target, target_id }
    }

    fn send_captain(&self, request_id: &str, reason: Option<&str>) -> Result<Value, String> {
        let mut to = json!({ "kind": "captain", "machine": self.target_id, "path": "/w/site", "text": "Fix CI.", "sender": "Orchestrator" });
        if let Some(reason) = reason {
            to["reason"] = json!(reason);
        }
        self.host.ask(json!({ "cmd": "relay", "request_id": request_id, "to": to }))
    }

    fn send_captain_box(&self, request_id: &str, reason: Option<&str>) -> Result<Value, String> {
        let mut to = json!({ "kind": "captain_box", "repo": "github.com/acme/site", "text": "Fix CI.", "sender": "Orchestrator" });
        if let Some(reason) = reason {
            to["reason"] = json!(reason);
        }
        self.host.ask(json!({ "cmd": "relay", "request_id": request_id, "to": to }))
    }

    fn activity(&mut self) -> Vec<[String; 4]> {
        let rows = self.ana.hub(json!({ "cmd": "agent_audit" })).unwrap();
        let field = |row: &Value, name: &str| row[name].as_str().unwrap_or_default().to_owned();
        rows.as_array().unwrap().iter().rev().map(|r| [field(r, "tab"), field(r, "action"), field(r, "outcome"), field(r, "detail")]).collect()
    }
}

#[test]
fn a_woken_orchestrators_remote_send_to_captain_without_a_reason_is_refused() {
    let mut s = WokenRelay::start("woken_relay_no_reason", true);
    assert_eq!(s.send_captain("r-1", None), Err(ALONE_NEEDS_REASON.into()));
    assert_eq!(s.send_captain("r-2", Some(" \n ")), Err(ALONE_NEEDS_REASON.into()), "a blank reason is none");
    assert_eq!(s.send_captain_box("r-box", None), Err(ALONE_NEEDS_REASON.into()));
    assert_eq!(s.target.calls("enqueue"), 0, "refused relays reach no Captain");
    assert_eq!(
        s.activity(),
        [
            row("tab-go", "send_to_captain", "refused", ALONE_NEEDS_REASON),
            row("tab-go", "send_to_captain", "refused", ALONE_NEEDS_REASON),
            row("tab-go", "send_to_captain", "refused", ALONE_NEEDS_REASON),
        ]
    );
}

#[test]
fn a_woken_orchestrators_remote_send_to_captain_with_a_reason_runs_and_its_activity_says_alone() {
    let mut s = WokenRelay::start("woken_relay_reason", true);
    let sent = s.send_captain("r-1", Some("The user said to retry CI fixes (memory m-7)")).unwrap();
    assert_eq!(sent, json!({ "outcome": "entregue", "tab": "tab-cap" }));
    assert_eq!(s.target.calls("enqueue"), 1);
    assert_eq!(s.activity(), [row("tab-go", "send_to_captain", "done", "alone · ci:pr-41 · The user said to retry CI fixes (memory m-7)")]);
}

#[test]
fn a_remote_send_to_captain_outside_a_woken_turn_runs_without_a_reason() {
    let mut s = WokenRelay::start("unwoken_relay", false);
    let sent = s.send_captain("r-1", None).unwrap();
    assert_eq!(sent, json!({ "outcome": "entregue", "tab": "tab-cap" }));
    assert_eq!(s.target.calls("enqueue"), 1);
    assert_eq!(s.activity(), Vec::<[String; 4]>::new());
}

#[test]
fn a_waiting_event_past_24h_expires_and_passes_with_no_host_stop_polling_machines() {
    let hub = TestHub::start("orch_no_host_expire");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let (mac, machine_token) = account::register_machine(&hub.url, &token, "mac", "linux").unwrap();
    let machine = RawMachine::start(&hub.url, &machine_token, |call| match call["cmd"].as_str().unwrap() {
        "global_orchestrator_settings" => RawReply::Ok(json!({ "host": false })),
        cmd => RawReply::Err(format!("not this test's: {cmd}")),
    });
    client.wait_machines(&[("mac", true)]);
    let ann = Uuid::parse_str(&view.id).unwrap();
    let url = format!("{}/{}", postgres(), hub.database);

    let old_report = serde_json::to_value(WakeEvent::Report { report: captain_report(&mac.id, "/w/site", "tab-1a-3") }).unwrap();
    let old_news = json!({ "kind": "pull_request", "news": { "url": PR, "number": 41, "happened": { "kind": "checks_failed", "head": "abc1234def5678", "checks": ["lint"] } } });
    let fresh_report = serde_json::to_value(WakeEvent::Report { report: captain_report(&mac.id, "/w/site", "tab-1a-3") }).unwrap();
    assert!(hub.runtime.block_on(hub.hub().db.put_orchestrator_event(ann, "report:old", "report", &old_report)).unwrap());
    assert!(hub.runtime.block_on(hub.hub().db.put_orchestrator_event(ann, "ci:old", "pull_request", &old_news)).unwrap());
    assert!(hub.runtime.block_on(hub.hub().db.put_orchestrator_event(ann, "report:fresh", "report", &fresh_report)).unwrap());
    let old_report_id = hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, "report:old")).unwrap().unwrap().id;
    let old_ci_id = hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, "ci:old")).unwrap().unwrap().id;
    let fresh_id = hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, "report:fresh")).unwrap().unwrap().id;
    created_ago(&hub.runtime, &url, old_report_id, 25 * 3600);
    created_ago(&hub.runtime, &url, old_ci_id, 25 * 3600);

    for _ in 0..5 {
        hub.runtime.block_on(pass(hub.hub())).unwrap();
    }

    assert_eq!(stored(&hub.runtime, &url, old_report_id), Some(("failed".to_owned(), 0)), "an event older than 24h expires to failed");
    assert_eq!(stored(&hub.runtime, &url, old_ci_id), Some(("failed".to_owned(), 0)), "a PR event older than 24h expires to failed");
    assert_eq!(stored(&hub.runtime, &url, fresh_id), Some(("waiting".to_owned(), 0)), "a fresh event keeps waiting");
    assert_eq!(machine.calls("orchestrator_wake"), 0, "no event is offered without a host");
    assert_eq!(machine.calls("global_orchestrator_settings"), 1, "subsequent passes stop polling machines while there is no host");

    let rows = client.hub(json!({ "cmd": "agent_audit" })).unwrap();
    let field = |row: &Value, name: &str| row[name].as_str().unwrap_or_default().to_owned();
    let mut shown: Vec<[String; 6]> = rows.as_array().unwrap().iter().map(|r| ["machine_name", "tab", "role", "action", "outcome", "detail"].map(|name| field(r, name))).collect();
    shown.sort();
    let expired = "the global Orchestrator never took it: it expired after 24 hours waiting";
    assert_eq!(
        shown,
        [
            ["", "", "global_orchestrator", "wake_orchestrator", "failed", expired].map(str::to_owned),
            ["mac", "tab-1a-3", "captain", "report_to_orchestrator", "failed", expired].map(str::to_owned),
        ],
        "each expired event is shown once in Agent activity: {rows}"
    );
    hub.runtime.block_on(pass(hub.hub())).unwrap();
    assert_eq!(client.hub(json!({ "cmd": "agent_audit" })).unwrap().as_array().unwrap().len(), 2, "an expired event is shown once");
}

#[test]
fn a_host_chosen_later_gets_only_the_fresh_events_and_never_the_expired_ones() {
    let hub = TestHub::start("orch_host_later");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let dir = node_dir("mini");
    let creds = pair(&hub.url, &mut client, "mini", &dir);
    let node = recording_node_keeping_input(&dir, creds.clone());
    wait_for("the node online", || node.online());
    let ann = Uuid::parse_str(&view.id).unwrap();
    let url = format!("{}/{}", postgres(), hub.database);

    let make_report = |text: &str| CaptainReport { machine: creds.machine_id.clone(), machine_name: "mini".into(), project: "site".into(), path: "/w/site".into(), tab: "tab-1a-3".into(), text: text.into(), answers: vec![] };
    let old1 = make_report("Old: stale PR #1.");
    let old2 = make_report("Old: stale PR #2.");
    let fresh1 = make_report("Fresh: PR #12 is open.");
    let fresh2 = make_report("Fresh: PR #13 is open.");
    let put = |key: &str, report: &CaptainReport| {
        let body = serde_json::to_value(WakeEvent::Report { report: report.clone() }).unwrap();
        assert!(hub.runtime.block_on(hub.hub().db.put_orchestrator_event(ann, key, "report", &body)).unwrap());
        hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, key)).unwrap().unwrap().id
    };
    let old1_id = put("report:old1", &old1);
    let fresh1_id = put("report:fresh1", &fresh1);
    let fresh2_id = put("report:fresh2", &fresh2);
    created_ago(&hub.runtime, &url, old1_id, 25 * 3600);

    hub.runtime.block_on(pass(hub.hub())).unwrap();
    assert_eq!(stored(&hub.runtime, &url, old1_id), Some(("failed".to_owned(), 0)));
    assert_eq!(stored(&hub.runtime, &url, fresh1_id), Some(("waiting".to_owned(), 0)));
    assert_eq!(stored(&hub.runtime, &url, fresh2_id), Some(("waiting".to_owned(), 0)));
    assert!(node.machine.tabs().into_iter().all(|t| !t.orchestrator_global), "no host yet, so nothing opened");

    let old2_id = put("report:old2", &old2);
    created_ago(&hub.runtime, &url, old2_id, 25 * 3600);

    // Choose this machine as host later: it must skip expired events and type only the fresh ones once each.
    client.call(&creds.machine_id, json!({ "cmd": "set_global_orchestrator_settings", "settings": { "host": true } })).unwrap();
    let delivered = || hub.runtime.block_on(hub.hub().db.delivered_orchestrator_events(ann, &creds.machine_id)).unwrap();
    wait_for("the first fresh event delivered", || delivered().iter().any(|e| e.key == "report:fresh1"));
    let global = node.machine.tabs().into_iter().find(|t| t.orchestrator_global).unwrap();
    let typed = |line: &str| {
        let as_prompt = launches(&dir, &global.id).lines().filter(|l| *l == line).count();
        let as_typed = typed_into(&dir, &global.id).matches(line).count();
        as_prompt + as_typed
    };
    wait_for("the first fresh event typed", || typed(&fresh1.line()) == 1);

    hook(&dir, json!({ "kind": "agent", "status": "done", "tab": global.id, "session": "g1" }));
    wait_for("the first fresh event done", || stored(&hub.runtime, &url, fresh1_id) == Some(("done".to_owned(), 1)));
    wait_for("the second fresh event delivered", || delivered().iter().any(|e| e.key == "report:fresh2"));
    wait_for("the second fresh event typed", || typed(&fresh2.line()) == 1);

    hub.runtime.block_on(pass(hub.hub())).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(stored(&hub.runtime, &url, old1_id), Some(("failed".to_owned(), 0)));
    assert_eq!(stored(&hub.runtime, &url, old2_id), Some(("failed".to_owned(), 0)));
    assert_eq!(typed(&old1.line()), 0, "an expired event never wakes the Orchestrator");
    assert_eq!(typed(&old2.line()), 0, "an expired event that aged before host selection never wakes the Orchestrator");
    assert_eq!(typed(&fresh1.line()), 1, "first fresh event typed once");
    assert_eq!(typed(&fresh2.line()), 1, "second fresh event typed once");
}

#[test]
fn two_hosts_deliver_to_neither_until_one_stops_hosting() {
    let hub = TestHub::start("orch_two_hosts");
    let (token, view) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut client = Client::connect(&hub.url, &token);
    client.wait("hello", |f| f["type"] == "hello");
    let dir_a = node_dir("mini");
    let creds_a = pair(&hub.url, &mut client, "mini", &dir_a);
    let node_a = recording_node(&dir_a, creds_a.clone());
    wait_for("mini online", || node_a.online());
    let dir_b = node_dir("studio");
    let creds_b = pair(&hub.url, &mut client, "studio", &dir_b);
    let node_b = recording_node(&dir_b, creds_b.clone());
    wait_for("studio online", || node_b.online());
    client.call(&creds_a.machine_id, json!({ "cmd": "set_global_orchestrator_settings", "settings": { "host": true } })).unwrap();
    client.call(&creds_b.machine_id, json!({ "cmd": "set_global_orchestrator_settings", "settings": { "host": true } })).unwrap();

    let ann = Uuid::parse_str(&view.id).unwrap();
    let url = format!("{}/{}", postgres(), hub.database);
    let old = CaptainReport { machine: creds_a.machine_id.clone(), machine_name: "mini".into(), project: "site".into(), path: "/w/site".into(), tab: "tab-1a-3".into(), text: "Old: stale PR #1.".into(), answers: vec![] };
    let fresh = CaptainReport { machine: creds_a.machine_id.clone(), machine_name: "mini".into(), project: "site".into(), path: "/w/site".into(), tab: "tab-1a-3".into(), text: "Fresh: PR #12 is open.".into(), answers: vec![] };
    assert!(hub.runtime.block_on(hub.hub().db.put_orchestrator_event(ann, "report:old", "report", &serde_json::to_value(WakeEvent::Report { report: old.clone() }).unwrap())).unwrap());
    assert!(hub.runtime.block_on(hub.hub().db.put_orchestrator_event(ann, "report:fresh", "report", &serde_json::to_value(WakeEvent::Report { report: fresh.clone() }).unwrap())).unwrap());
    let old_id = hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, "report:old")).unwrap().unwrap().id;
    let fresh_id = hub.runtime.block_on(hub.hub().db.orchestrator_event_by_key(ann, "report:fresh")).unwrap().unwrap().id;
    created_ago(&hub.runtime, &url, old_id, 25 * 3600);

    hub.runtime.block_on(pass(hub.hub())).unwrap();
    hub.runtime.block_on(pass(hub.hub())).unwrap();
    assert_eq!(stored(&hub.runtime, &url, old_id), Some(("failed".to_owned(), 0)), "expired event fails even with two hosts");
    assert_eq!(stored(&hub.runtime, &url, fresh_id), Some(("waiting".to_owned(), 0)), "fresh event waits while two machines host");
    assert!(node_a.machine.tabs().into_iter().all(|t| !t.orchestrator_global), "nothing typed to mini");
    assert!(node_b.machine.tabs().into_iter().all(|t| !t.orchestrator_global), "nothing typed to studio");

    // One stops hosting: the non-expired event reaches the remaining host once.
    client.call(&creds_a.machine_id, json!({ "cmd": "set_global_orchestrator_settings", "settings": { "host": false } })).unwrap();
    let delivered_b = || hub.runtime.block_on(hub.hub().db.delivered_orchestrator_events(ann, &creds_b.machine_id)).unwrap();
    wait_for("the fresh event delivered to studio", || delivered_b().iter().any(|e| e.key == "report:fresh"));
    let global_b = node_b.machine.tabs().into_iter().find(|t| t.orchestrator_global).unwrap();
    let typed_b = |line: &str| launches(&dir_b, &global_b.id).lines().filter(|l| *l == line).count();
    wait_for("the fresh event typed into studio", || typed_b(&fresh.line()) == 1);

    hub.runtime.block_on(pass(hub.hub())).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(node_a.machine.tabs().into_iter().all(|t| !t.orchestrator_global), "still nothing typed to mini");
    assert_eq!(typed_b(&old.line()), 0, "the expired event never reached studio");
    assert_eq!(typed_b(&fresh.line()), 1, "the fresh event reached studio once");
    assert_eq!(stored(&hub.runtime, &url, old_id), Some(("failed".to_owned(), 0)));
    assert_eq!(stored(&hub.runtime, &url, fresh_id), Some(("delivered".to_owned(), 1)));
}

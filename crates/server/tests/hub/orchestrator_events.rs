//! The orchestrator's wake events: `orchestrator_events` stores an event once per key of an account,
//! and hands its claim to one hub at a time. Each test opens `Db` on a database of its own, and two
//! `Db`s on that database are two hubs.
use super::*;
use pinned_server::db::{Db, Sealer};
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

    // Its tries are spent: a claim now marks it failed instead of handing it out.
    let spent = runtime.block_on(db.claim_orchestrator_event(ann, id, "box", 60, 0, listed[0].tries)).unwrap();
    assert!(spent.is_none());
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

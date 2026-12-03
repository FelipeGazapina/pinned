//! One run per trigger event: `trigger_fires` keeps each key an account's workflow claimed, so two
//! hubs on one database, each with its own `Connectors` of the account, that see one event start
//! one run (`two_hubs_that_see_one_linear_change_start_one_run` counts the runs; the claim test
//! below counts claims). The hub's hourly expiry drops claims older than 7 days; the key can be
//! claimed again. A claim whose insert timed out but was stored is won by its own claimer's retry.
use super::*;
use pinned_core::connectors::{Connectors, Keys};
use std::sync::atomic::AtomicUsize;

const KEY: &str = "linear:ISS-1#h-1";

/// The account's `Connectors` on the hub `hub`, as its check uses them.
fn connectors_of(runtime: &tokio::runtime::Runtime, hub: &Arc<pinned_server::hub::Hub>, account: uuid::Uuid) -> Arc<Connectors> {
    runtime.block_on(async {
        let account = hub.account(account).await.unwrap();
        hub.connectors(&account).await.unwrap()
    })
}

#[test]
fn a_trigger_fire_is_claimed_once_per_account_across_two_hubs_until_its_claim_expires() {
    let hub = TestHub::start("trigger_fires");
    let id = |email: &str| {
        let (_, view) = account::signup(&hub.url, email, "correct horse").unwrap();
        uuid::Uuid::parse_str(&view.id).unwrap()
    };
    let (ana, bob) = (id("ana@acme.dev"), id("bob@acme.dev"));
    let (twin, running) = hub.twin();
    let ana_here = connectors_of(&hub.runtime, hub.hub(), ana);
    let ana_there = connectors_of(&twin, &running.hub, ana);
    let bob_here = connectors_of(&hub.runtime, hub.hub(), bob);

    // Another account with the same workflow id and key claims its own fire.
    assert_eq!(bob_here.claim_fire("wf-1", KEY), Ok(true), "the first claim of an account wins");

    // Both hubs claim one event of one account at the same moment, from inside their checks' runtimes.
    let gate = Arc::new(tokio::sync::Barrier::new(2));
    let claim = |runtime: &tokio::runtime::Runtime, connectors: &Arc<Connectors>| {
        let (connectors, gate) = (connectors.clone(), gate.clone());
        runtime.spawn(async move {
            gate.wait().await;
            connectors.claim_fire("wf-1", KEY)
        })
    };
    let (here, there) = (claim(&hub.runtime, &ana_here), claim(&twin, &ana_there));
    let mut claims = vec![hub.runtime.block_on(here).unwrap(), twin.block_on(there).unwrap()];
    claims.sort();
    assert_eq!(claims, [Ok(false), Ok(true)], "exactly one of the two hubs claims the fire, despite the other account's claim");
    assert_eq!(ana_here.claim_fire("wf-1", KEY), Ok(false), "a claimed key stays claimed");
    assert_eq!(ana_there.claim_fire("wf-1", KEY), Ok(false), "on either hub");
    assert_eq!(bob_here.claim_fire("wf-1", KEY), Ok(false), "for the other account too");

    // The hourly expiry drops a claim older than 7 days, and keeps a younger one.
    admin_on(&hub.database, &format!(
        "update trigger_fires set at = now() - interval '8 days' where account = '{ana}';
         update trigger_fires set at = now() - interval '6 days' where account = '{bob}';"
    ));
    hub.runtime.block_on(hub.hub().expire_held_ends());
    assert_eq!(ana_there.claim_fire("wf-1", KEY), Ok(true), "an expired claim's key can be claimed again");
    assert_eq!(ana_here.claim_fire("wf-1", KEY), Ok(false), "once");
    assert_eq!(bob_here.claim_fire("wf-1", KEY), Ok(false), "a claim of 6 days stays");
}

/// Two hubs, each with its own `Connectors` of a person's account, check at the same moment and
/// both read one Linear move into Ready to Dev: exactly one run starts, and the next checks start
/// none.
#[test]
fn two_hubs_that_see_one_linear_change_start_one_run() {
    super::teams_admission::standins();
    let at = super::teams_admission::CHANGE_AT.get_or_init(|| (chrono::Utc::now() - chrono::Duration::minutes(2)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    let at = chrono::DateTime::parse_from_rfc3339(at).unwrap();
    let hub = TestHub::start("trigger_fires_runs");
    let (_, view) = account::signup(&hub.url, "cara@acme.dev", "correct horse").unwrap();
    let cara = uuid::Uuid::parse_str(&view.id).unwrap();
    let (twin, running) = hub.twin();
    let here = connectors_of(&hub.runtime, hub.hub(), cara);
    let there = connectors_of(&twin, &running.hub, cara);
    let since = (at - chrono::Duration::minutes(8)).to_rfc3339();
    let store = json!({ "connectors": [{
        "id": "wf-change", "name": "Pick up", "enabled": true, "trigger": { "kind": "linear-status", "to": "Ready to Dev" },
        "folder": "/repo", "model": "", "effort": "high", "permissionMode": "acceptEdits", "worktree": false, "instructions": "", "since": since,
    }] });
    for connectors in [&here, &there] {
        connectors.import(store.clone(), Keys { linear: Some("lin_tf_change".into()), ..Keys::default() }).unwrap();
    }

    let opened = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(tokio::sync::Barrier::new(2));
    let check = |runtime: &tokio::runtime::Runtime, connectors: &Arc<Connectors>| {
        let (connectors, opened, gate) = (connectors.clone(), opened.clone(), gate.clone());
        runtime.spawn(async move {
            gate.wait().await;
            let open = move |work: Work| {
                if matches!(work, Work::Run(_)) {
                    opened.fetch_add(1, Ordering::SeqCst);
                }
                async { Ok::<(), String>(()) }
            };
            connectors.check_once(&open).await.error
        })
    };
    let (a, b) = (check(&hub.runtime, &here), check(&twin, &there));
    assert_eq!((hub.runtime.block_on(a).unwrap(), twin.block_on(b).unwrap()), (None, None));
    assert_eq!(opened.load(Ordering::SeqCst), 1, "exactly one run starts for one change seen by two hubs");

    let (a, b) = (check(&hub.runtime, &here), check(&twin, &there));
    assert_eq!((hub.runtime.block_on(a).unwrap(), twin.block_on(b).unwrap()), (None, None));
    assert_eq!(opened.load(Ordering::SeqCst), 1, "the next checks start none");
}

/// A claim whose insert timed out may still be stored. Its claimer's retry wins it; another
/// claimer's retry, and a claim that is not a retry, lose it.
#[test]
fn a_claim_stored_by_a_timed_out_insert_is_won_by_its_claimers_retry_only() {
    let hub = TestHub::start("trigger_fires_retry");
    let (_, view) = account::signup(&hub.url, "dan@acme.dev", "correct horse").unwrap();
    let dan = uuid::Uuid::parse_str(&view.id).unwrap();
    let (twin, running) = hub.twin();
    let here = connectors_of(&hub.runtime, hub.hub(), dan);
    let there = connectors_of(&twin, &running.hub, dan);
    assert_ne!(here.claimer(), there.claimer());
    admin_on(&hub.database, &format!(
        "insert into trigger_fires (account, workflow, key, claimer) values ('{dan}', 'wf-1', '{KEY}', '{}');",
        here.claimer()
    ));
    let retry = |runtime: &tokio::runtime::Runtime, connectors: &Arc<Connectors>, again: bool| {
        let connectors = connectors.clone();
        runtime.block_on(runtime.spawn(async move {
            match again {
                true => connectors.claim_fire_retry("wf-1", KEY),
                false => connectors.claim_fire("wf-1", KEY),
            }
        })).unwrap()
    };
    assert_eq!(retry(&twin, &there, true), Ok(false), "another claimer's retry loses");
    assert_eq!(retry(&hub.runtime, &here, true), Ok(true), "its claimer's retry wins");
    assert_eq!(retry(&hub.runtime, &here, false), Ok(false), "a claim that is not a retry loses");
}

#[test]
fn join_arrivals_isolate_accounts_serialize_concurrent_hubs_and_expire() {
    use pinned_core::connectors::TriggerInput;
    use pinned_core::trigger_join::JoinArrival;

    let hub = TestHub::start("join_arrivals_pg");
    let id = |email: &str| {
        let (_, view) = account::signup(&hub.url, email, "correct horse").unwrap();
        uuid::Uuid::parse_str(&view.id).unwrap()
    };
    let (ana, bob) = (id("ana-join@acme.dev"), id("bob-join@acme.dev"));
    let (twin, running) = hub.twin();
    let expected = vec!["t1".to_owned(), "t2".to_owned()];

    let mk_arrival = |node: &str, ev: &str, ident: &str| -> (JoinArrival, Value) {
        let arrival = JoinArrival {
            trigger_node: node.into(),
            trigger_name: node.into(),
            event_key: ev.into(),
            subject: Subject::LinearIssue { issue: ident.into() },
            input: TriggerInput::Issue {
                id: ident.into(),
                identifier: ident.into(),
                title: format!("Title {ident}"),
                description: None,
                url: format!("https://linear.example/{ident}"),
                change: None,
            },
            at: "2026-11-16T10:00:00Z".into(),
        };
        let payload = serde_json::to_value(&arrival).unwrap();
        (arrival, payload)
    };

    let (ana_t1, ana_t1_val) = mk_arrival("t1", "ev-ana-1", "ENG-42");
    let (_, bob_t2_val) = mk_arrival("t2", "ev-bob-2", "ENG-42");
    let (ana_t2, ana_t2_val) = mk_arrival("t2", "ev-ana-2", "ENG-42");

    let r1 = hub.runtime.block_on(hub.hub().db.record_join_arrival(
        ana, "wf-1", "j1", "ENG-42", &expected, "t1", &ana_t1_val, 3600, "hub-a",
    )).unwrap();
    assert!(r1.is_none());

    let r2 = hub.runtime.block_on(hub.hub().db.record_join_arrival(
        bob, "wf-1", "j1", "ENG-42", &expected, "t2", &bob_t2_val, 3600, "hub-a",
    )).unwrap();
    assert!(r2.is_none(), "Bob's arrival must not complete with Ana's arrival");

    let r3 = hub.runtime.block_on(hub.hub().db.record_join_arrival(
        ana, "wf-1", "j1", "ENG-42", &expected, "t2", &ana_t2_val, 3600, "hub-a",
    )).unwrap();
    let completed = r3.expect("Ana completes with her own t1 and t2");
    assert!(completed.fire_key.starts_with("join:j1:ENG-42:"));
    assert_eq!(completed.join_node, "j1");
    assert_eq!(completed.correlation_key, "ENG-42");
    assert_eq!(completed.arrivals, vec![ana_t1, ana_t2]);

    let listed = hub.runtime.block_on(hub.hub().db.list_completed_joins(ana, "wf-1")).unwrap();
    assert_eq!(listed, vec![completed.clone()], "completed join is durably persisted for readback");
    assert!(
        hub.runtime.block_on(hub.hub().db.list_completed_joins(bob, "wf-1")).unwrap().is_empty(),
        "completed joins are isolated by account"
    );
    hub.runtime.block_on(hub.hub().db.ack_completed_join(ana, "wf-1", &completed.fire_key)).unwrap();
    assert!(
        hub.runtime.block_on(hub.hub().db.list_completed_joins(ana, "wf-1")).unwrap().is_empty(),
        "acknowledged completed join is removed"
    );

    let (_, race_t1_val) = mk_arrival("t1", "ev-race-1", "ENG-99");
    let (_, race_t2_val) = mk_arrival("t2", "ev-race-2", "ENG-99");
    assert!(hub.runtime.block_on(hub.hub().db.record_join_arrival(
        ana, "wf-race", "j1", "ENG-99", &expected, "t1", &race_t1_val, 3600, "hub-a",
    )).unwrap().is_none());

    let gate = Arc::new(tokio::sync::Barrier::new(2));
    let spawn_race = |runtime: &tokio::runtime::Runtime, db: pinned_server::db::Db, claimer: &'static str| {
        let (gate, expected, payload) = (gate.clone(), expected.clone(), race_t2_val.clone());
        runtime.spawn(async move {
            gate.wait().await;
            db.record_join_arrival(ana, "wf-race", "j1", "ENG-99", &expected, "t2", &payload, 3600, claimer).await
        })
    };
    let h1 = spawn_race(&hub.runtime, hub.hub().db.clone(), "hub-a");
    let h2 = spawn_race(&twin, running.hub.db.clone(), "hub-b");
    let res1 = hub.runtime.block_on(h1).unwrap().unwrap();
    let res2 = twin.block_on(h2).unwrap().unwrap();
    let winners = usize::from(res1.is_some()) + usize::from(res2.is_some());
    assert_eq!(winners, 1, "strictly one concurrent hub may claim and complete the join");

    let (_, exp_t1_val) = mk_arrival("t1", "ev-exp-1", "ENG-50");
    let (_, exp_t2_val) = mk_arrival("t2", "ev-exp-2", "ENG-50");
    assert!(hub.runtime.block_on(hub.hub().db.record_join_arrival(
        ana, "wf-exp", "j1", "ENG-50", &expected, "t1", &exp_t1_val, 60, "hub-a",
    )).unwrap().is_none());
    admin_on(&hub.database, &format!(
        "update join_arrivals set expires_at = now() - interval '5 minutes' where account = '{ana}' and workflow = 'wf-exp';"
    ));
    let expired = hub.runtime.block_on(hub.hub().db.expire_join_arrivals()).unwrap();
    assert_eq!(expired, 1);
    let after_exp = hub.runtime.block_on(hub.hub().db.record_join_arrival(
        ana, "wf-exp", "j1", "ENG-50", &expected, "t2", &exp_t2_val, 3600, "hub-a",
    )).unwrap();
    assert!(after_exp.is_none(), "t2 must not complete after t1 expired");

    let (_, keep_t1_val) = mk_arrival("t1", "ev-keep-1", "ENG-77");
    let (_, keep_t2_val) = mk_arrival("t2", "ev-keep-2", "ENG-77");
    assert!(hub.runtime.block_on(hub.hub().db.record_join_arrival(
        ana, "wf-keep", "j1", "ENG-77", &expected, "t1", &keep_t1_val, 3600, "hub-a",
    )).unwrap().is_none());
    let cleared = hub.runtime.block_on(hub.hub().db.clear_join_arrivals(ana, "wf-exp")).unwrap();
    assert_eq!(cleared, 1, "clear removes wf-exp's arrivals");
    let keep_done = hub.runtime.block_on(hub.hub().db.record_join_arrival(
        ana, "wf-keep", "j1", "ENG-77", &expected, "t2", &keep_t2_val, 3600, "hub-a",
    )).unwrap();
    assert!(keep_done.is_some(), "clear_join_arrivals must not touch another workflow's arrivals");
}

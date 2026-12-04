//! What apps measured of themselves, and where machines panicked, goes to the PostHog of whoever runs
//! the hub, and the account's switch decides whether any of it does. PostHog is a listener on 127.0.0.1.
use super::*;

fn with_posthog(hub: &mut TestHub, runtime: &tokio::runtime::Runtime) -> Arc<Mutex<Vec<Value>>> {
    let heard: Arc<Mutex<Vec<Value>>> = Arc::default();
    let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let posthog = listener.local_addr().unwrap();
    let hears = heard.clone();
    let batch = axum::routing::post(move |body: String| async move { hears.lock().unwrap().push(serde_json::from_str(&body).unwrap()) });
    runtime.spawn(async move { axum::serve(listener, axum::Router::new().route("/batch/", batch)).await });
    hub.telemetry = Some(pinned_server::telemetry::Config { host: format!("http://{posthog}"), key: "phc_test".into() });
    hub.restart();
    heard
}

#[test]
fn posthog_hears_the_account_that_shares_by_its_id_and_nothing_of_the_one_that_does_not() {
    let mut hub = TestHub::start("telemetry");
    let (ana_token, _) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let (bob_token, bob) = account::signup(&hub.url, "bob@acme.dev", "correct horse").unwrap();
    let telemetry = |app: &mut Client, batch: Value| app.hub(json!({ "cmd": "telemetry", "batch": batch })).unwrap();
    let mut ana_app = Client::app(&hub.url, &ana_token);
    assert_eq!(telemetry(&mut ana_app, json!({})), json!({ "state": "unavailable" }), "a hub with no key sends nothing");
    assert_eq!(ana_app.hub(json!({ "cmd": "set_telemetry", "on": false })), Ok(json!({ "state": "unavailable" })));

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let heard = with_posthog(&mut hub, &runtime);

    let measured = json!({
        "build": { "version": "0.18.17", "shell": "desktop", "os": "macos" },
        "acts": [{ "via": "local", "op": "prompt", "outcome": "ok", "ms": 120, "place": { "page": "thread" }, "ago_ms": 0 }],
        "faults": [{ "name": "TypeError", "count": 1, "page": "thread", "ago_ms": 0, "frames": [{ "file": "gui.js", "function": "boot", "line": 1 }] }],
    });
    let mut ana_app = Client::app(&hub.url, &ana_token);
    let mut ana_phone = Client::app(&hub.url, &ana_token);
    assert_eq!(telemetry(&mut ana_app, measured.clone()), json!({ "state": "off" }), "the switch outlives the hub");
    assert_eq!(telemetry(&mut ana_phone, measured.clone()), json!({ "state": "off" }), "and is off in each of her apps");
    let mut bob_app = Client::app(&hub.url, &bob_token);
    let on = telemetry(&mut bob_app, measured);
    assert_eq!(on["state"], "on");
    assert!(on["acts"]["node"].as_array().unwrap().contains(&json!("prompt")));

    wait_for("a post to PostHog", || !heard.lock().unwrap().is_empty());
    let posts = heard.lock().unwrap().clone();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0]["api_key"], "phc_test");
    let events: Vec<_> = posts[0]["batch"].as_array().unwrap().iter().map(|e| (e["event"].clone(), e["distinct_id"].clone(), e["properties"]["$session_id"].clone())).collect();
    assert_eq!(events, [(json!("action"), json!(bob.id), on["session"].clone()), (json!("$exception"), json!(bob.id), on["session"].clone())]);

    assert_eq!(ana_app.hub(json!({ "cmd": "set_telemetry", "on": true })).unwrap()["state"], "on");
    assert_eq!(telemetry(&mut ana_phone, json!({}))["state"], "on");
}

#[test]
fn a_machines_kept_panic_reaches_posthog_under_its_account_when_it_connects() {
    let mut hub = TestHub::start("telemetry_panics");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let heard = with_posthog(&mut hub, &runtime);
    let (token, ana) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let mut app = Client::connect(&hub.url, &token);
    let dir = hub.dir.join("node");
    std::fs::create_dir_all(dir.join("panics")).unwrap();
    let creds = pair(&hub.url, &mut app, "box", &dir);
    let connect = |line: u32| {
        let kept = dir.join(format!("panics/src-main.rs-{line}.json"));
        let batch = json!({ "build": { "version": "0.18.16", "shell": "node", "os": "linux" }, "faults": [{ "name": "panic", "count": 1, "ago_ms": 0, "frames": [{ "file": "src/main.rs", "line": line }] }] });
        std::fs::write(&kept, batch.to_string()).unwrap();
        let node = Node::start(&dir, creds.clone());
        wait_for("the hub to answer the kept panic", || !kept.exists());
        node
    };
    app.hub(json!({ "cmd": "set_telemetry", "on": false })).unwrap();
    drop(connect(12));
    app.hub(json!({ "cmd": "set_telemetry", "on": true })).unwrap();
    let node = connect(34);

    wait_for("a post to PostHog", || !heard.lock().unwrap().is_empty());
    let posts = heard.lock().unwrap().clone();
    let events: Vec<_> = posts.iter().flat_map(|post| post["batch"].as_array().unwrap()).map(|e| (e["distinct_id"].clone(), e["properties"]["$exception_fingerprint"].clone(), e["properties"]["app_version"].clone())).collect();
    assert_eq!(events, [(json!(ana.id), json!("panic|src/main.rs|34"), json!("0.18.16"))]);

    let switched = node.link.as_ref().unwrap().call_hub(HubCall::SetTelemetry { on: false });
    assert_eq!(switched, Err("a machine may only forward a workflow session's callbacks".into()));
}

//! What apps measured of themselves goes to the PostHog of whoever runs the hub, and the account's
//! switch decides whether any of it does. PostHog is a listener on 127.0.0.1.
use super::*;

#[test]
fn posthog_hears_the_account_that_shares_by_its_id_and_nothing_of_the_one_that_does_not() {
    let mut hub = TestHub::start("telemetry");
    let (ana_token, _) = account::signup(&hub.url, "ana@acme.dev", "correct horse").unwrap();
    let (bob_token, bob) = account::signup(&hub.url, "bob@acme.dev", "correct horse").unwrap();
    let telemetry = |app: &mut Client, batch: Value| app.hub(json!({ "cmd": "telemetry", "batch": batch })).unwrap();
    let mut ana_app = Client::app(&hub.url, &ana_token);
    assert_eq!(telemetry(&mut ana_app, json!({})), json!({ "state": "unavailable" }), "a hub with no key sends nothing");
    assert_eq!(ana_app.hub(json!({ "cmd": "set_telemetry", "on": false })), Ok(json!({ "state": "unavailable" })));

    let heard: Arc<Mutex<Vec<Value>>> = Arc::default();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let posthog = listener.local_addr().unwrap();
    let hears = heard.clone();
    let batch = axum::routing::post(move |body: String| async move { hears.lock().unwrap().push(serde_json::from_str(&body).unwrap()) });
    runtime.spawn(async move { axum::serve(listener, axum::Router::new().route("/batch/", batch)).await });
    hub.telemetry = Some(pinned_server::telemetry::Config { host: format!("http://{posthog}"), key: "phc_test".into() });
    hub.restart();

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

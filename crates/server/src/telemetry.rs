//! pinned's own telemetry: takes what an app or a machine says of itself (`pinned_core::telemetry`) and
//! posts it to the PostHog project of whoever runs the hub. PostHog's names and JSON are in this file alone.
//! `pinned_core::posthog` is another thing, the connector to the PostHog of a user.

use chrono::{DateTime, SecondsFormat};
use pinned_core::telemetry::{self, Batch, Code, Event, Origin, Spot, Spread, Standing, Subject};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use uuid::{NoContext, Timestamp, Uuid};

/// The project key of the PostHog project that hears from this hub. Without it nothing is sent.
pub const KEY_ENV: &str = "PINNED_TELEMETRY_KEY";
/// `us` (the default), `eu`, or the https:// address of another PostHog.
pub const HOST_ENV: &str = "PINNED_TELEMETRY_HOST";

const QUEUE: usize = 8192;
const POST: usize = 500;
const ROWS_AN_HOUR: u32 = 2000;
const FAULTS_AN_HOUR: u32 = 100;
const OWN_PANICS_A_RUN: u64 = 200;
const HOUR: Duration = Duration::from_secs(60 * 60);
/// How long before its session an event may be dated and still be in it.
const BEFORE_MS: u64 = 60_000;
/// PostHog takes no session longer than this.
const SESSION_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Clone)]
pub struct Config {
    /// Where `/batch/` is, with no slash at the end.
    pub host: String,
    pub key: String,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config").field("host", &self.host).finish_non_exhaustive()
    }
}

impl Config {
    /// None without a key. A key or a host it can't use is warned about once, and telemetry stays off. A
    /// `dev` hub may have the real hub's key in its environment, so it posts only to this machine.
    pub fn from_env(dev: bool, env: &dyn Fn(&str) -> Option<String>, warn: &mut dyn FnMut(String)) -> Option<Config> {
        let given = |name: &str| env(name).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        let key = given(KEY_ENV)?;
        // A personal key (`phx_`) reads and changes the whole project.
        if !key.starts_with("phc_") {
            warn(format!("{KEY_ENV} is not a PostHog project key, which starts with phc_; telemetry is off"));
            return None;
        }
        let host = match given(HOST_ENV).as_deref() {
            None | Some("us") => "https://us.i.posthog.com".to_owned(),
            Some("eu") => "https://eu.i.posthog.com".to_owned(),
            Some(address) if keeps_the_key(address) => address.trim_end_matches('/').to_owned(),
            Some(_) => {
                warn(format!("{HOST_ENV} is not us, eu or an https:// address; telemetry is off"));
                return None;
            }
        };
        // `keeps_the_key` lets http through to this machine alone.
        if dev && !host.starts_with("http://") {
            warn(format!("a --dev hub posts only to a {HOST_ENV} on this machine; telemetry is off"));
            return None;
        }
        Some(Config { host, key })
    }
}

fn keeps_the_key(address: &str) -> bool {
    let Ok(url) = url::Url::parse(address) else { return false };
    match url.scheme() {
        "https" => url.has_host(),
        "http" => url.host_str().is_some_and(crate::dev::is_loopback_host),
        _ => false,
    }
}

pub struct Telemetry {
    queue: Option<mpsc::Sender<Value>>,
    spent: Mutex<HashMap<Uuid, Spent>>,
    lost: Arc<AtomicU64>,
}

struct Spent {
    since: Instant,
    rows: u32,
    faults: u32,
}

impl Telemetry {
    pub fn start(config: Option<Config>) -> Telemetry {
        let lost = Arc::new(AtomicU64::new(0));
        let queue = config.map(|config| {
            let (queue, waiting) = mpsc::channel(QUEUE);
            tokio::spawn(deliver(config, Pace::HUB, waiting, lost.clone()));
            queue
        });
        Telemetry { queue, spent: Mutex::default(), lost }
    }

    /// Queues what of `batch` may leave for `account`, which has its switch on when it `shares`, and
    /// answers where it stands. It never waits for PostHog and never fails.
    pub fn take(&self, account: Uuid, shares: bool, batch: Batch) -> Standing {
        let Some(queue) = &self.queue else { return Standing::Unavailable };
        if !shares {
            return Standing::Off;
        }
        let now_ms = now_ms();
        let session = session(&batch.session, now_ms);
        let said = telemetry::read(batch);
        for event in self.within_budget(account, said.events) {
            if queue.try_send(posted(Who::Account { id: account, session }, &said.from, event, now_ms)).is_err() {
                self.lost.fetch_add(1, Ordering::Relaxed);
            }
        }
        Standing::On { session: session.to_string(), acts: telemetry::acts().clone() }
    }

    /// What `telemetry::on_panic` tells of the hub's own panics. None on a hub with no key. It stays out of
    /// `spent`, which the thread that panicked may hold.
    pub fn own_panics(&self) -> Option<impl Fn(Batch) + Send + Sync + 'static> {
        let (queue, lost, sent) = (self.queue.clone()?, self.lost.clone(), AtomicU64::new(0));
        Some(move |batch| {
            if sent.fetch_add(1, Ordering::Relaxed) >= OWN_PANICS_A_RUN {
                return;
            }
            let said = telemetry::read(batch);
            for event in said.events {
                if queue.try_send(posted(Who::Hub, &said.from, event, now_ms())).is_err() {
                    lost.fetch_add(1, Ordering::Relaxed);
                }
            }
        })
    }

    fn within_budget(&self, account: Uuid, mut events: Vec<Event>) -> Vec<Event> {
        let mut spent = self.spent.lock().unwrap();
        spent.retain(|_, spent| spent.since.elapsed() < HOUR);
        let spent = spent.entry(account).or_insert_with(|| Spent { since: Instant::now(), rows: 0, faults: 0 });
        events.retain(|event| {
            let (used, most) = if matches!(event, Event::Fault { .. } | Event::Panic { .. }) { (&mut spent.faults, FAULTS_AN_HOUR) } else { (&mut spent.rows, ROWS_AN_HOUR) };
            *used += 1;
            *used <= most
        });
        events
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// The id of a session says when it began, so the hub remembers none.
fn session(given: &str, now_ms: u64) -> Uuid {
    let kept = Uuid::parse_str(given).ok().filter(|id| id.get_version_num() == 7 && began(*id) <= now_ms && now_ms - began(*id) < SESSION_MS);
    kept.unwrap_or_else(|| Uuid::new_v7(Timestamp::from_unix(NoContext, now_ms / 1000, (now_ms % 1000) as u32 * 1_000_000)))
}

fn began(session: Uuid) -> u64 {
    session.get_timestamp().map_or(0, |at| {
        let (seconds, nanos) = at.to_unix();
        seconds * 1000 + u64::from(nanos / 1_000_000)
    })
}

enum Who {
    Account { id: Uuid, session: Uuid },
    Hub,
}

/// PostHog leaves an event dated before its session out of it, and the act that starts a session happens
/// just before the hub names it, so that act is dated at the session's start. An older one is of an earlier
/// sitting that the app could not send, and a panic may be days old: both keep their dates and are in no
/// session. Timings are in none either: an app left open sends them all night, and its session would last
/// as long. The hub's own panics pass here inside the panic hook, where a second one ends the hub.
fn posted(who: Who, from: &Origin, event: Event, now_ms: u64) -> Value {
    let (id, session, profile) = match who {
        Who::Account { id, session } => (json!(id), Some(session), None),
        Who::Hub => (json!("hub"), None, Some(false)),
    };
    let session = session.filter(|_| !matches!(event, Event::Panic { .. } | Event::Timing { .. }));
    let (name, ago_ms, mut properties) = match event {
        Event::Act { via, op, outcome, ms, page, team, ago_ms } => ("action", ago_ms, json!({ "op": op, "via": via, "outcome": outcome, "duration_ms": ms, "page": page, "team": team })),
        Event::View { page, team, ms, ago_ms } => ("$screen", ago_ms, json!({ "$screen_name": page, "team": team, "duration_ms": ms })),
        Event::Timing { of, spread } => ("timing", 0, timing(of, spread)),
        Event::Fault { name, count, page, at, callers, ago_ms } => ("$exception", ago_ms, exception(name.as_str(), "javascript", count, page, &at, &callers)),
        Event::Panic { count, at, ago_ms } => ("$exception", ago_ms, exception("panic", "rust", count, None, &at, &[])),
    };
    let at = now_ms.saturating_sub(ago_ms.into());
    let session = session.filter(|session| at + BEFORE_MS >= began(*session));
    let every = [
        ("app_version", json!(from.version)),
        ("shell", json!(from.shell)),
        ("os", json!(from.os)),
        ("hub_version", json!(env!("CARGO_PKG_VERSION"))),
        ("$session_id", json!(session)),
        ("$process_person_profile", json!(profile)),
        // The address PostHog sees is the hub's.
        ("$geoip_disable", json!(true)),
    ];
    if let Value::Object(properties) = &mut properties {
        properties.extend(every.map(|(key, value)| (key.to_owned(), value)));
        properties.retain(|_, value| !value.is_null());
    }
    let timestamp = DateTime::from_timestamp_millis(at.max(session.map_or(0, began)) as i64).map(|at| at.to_rfc3339_opts(SecondsFormat::Millis, true));
    json!({ "event": name, "distinct_id": id, "timestamp": timestamp, "properties": properties })
}

fn timing(of: Subject, spread: Spread) -> Value {
    let (kind, via, op, page) = match of {
        Subject::Call(via, op) => ("call", Some(via), Some(op), None),
        Subject::Interaction(page) => ("interaction", None, None, Some(page)),
        Subject::Stall(page) => ("stall", None, None, Some(page)),
    };
    json!({
        "kind": kind,
        "via": via,
        "op": op,
        "page": page,
        "count": spread.count,
        "failed": spread.failed,
        "total_ms": spread.total_ms,
        "max_ms": spread.max_ms,
        "over_100": spread.over_100,
        "over_200": spread.over_200,
        "over_500": spread.over_500,
        "over_1000": spread.over_1000,
        "over_3000": spread.over_3000,
    })
}

/// PostHog groups by the fingerprint. It has no line where there is a function: a line moves in every
/// release, which would open the same issue again.
fn exception(class: &str, lang: &str, count: u32, page: Option<Code>, at: &Spot, callers: &[Spot]) -> Value {
    let file = at.file.as_str();
    let spot = format!("{file}:{}:{}", at.line, at.column);
    let (value, place) = match &at.function {
        Some(function) => (format!("{} at {spot}", function.as_str()), function.as_str().to_owned()),
        None => (spot, at.line.to_string()),
    };
    // PostHog reads the line that threw last.
    let frames: Vec<Value> = callers.iter().rev().chain([at]).map(|spot| frame(spot, lang)).collect();
    json!({
        "$exception_list": [{
            "type": class,
            "value": value,
            "mechanism": { "handled": false, "synthetic": false },
            "stacktrace": { "type": "raw", "frames": frames },
        }],
        "$exception_fingerprint": format!("{class}|{file}|{place}"),
        "count": count,
        "page": page,
    })
}

/// A frame PostHog takes as it is, with no source map to look for. It asks for a function in each.
fn frame(spot: &Spot, lang: &str) -> Value {
    json!({
        "platform": "custom",
        "lang": lang,
        "function": spot.function.as_ref().unwrap_or(&spot.file),
        "filename": spot.file,
        "lineno": spot.line,
        "colno": spot.column,
        "in_app": true,
        "resolved": true,
    })
}

#[derive(Clone, Copy)]
struct Pace {
    gather: Duration,
    connect: Duration,
    answer: Duration,
    again: [Duration; 3],
}

impl Pace {
    const HUB: Pace = Pace {
        gather: Duration::from_secs(5),
        connect: Duration::from_secs(5),
        answer: Duration::from_secs(10),
        again: [Duration::from_secs(1), Duration::from_secs(5), Duration::from_secs(30)],
    };
}

async fn deliver(config: Config, pace: Pace, mut queue: mpsc::Receiver<Value>, lost: Arc<AtomicU64>) {
    let client = reqwest::Client::builder().connect_timeout(pace.connect).timeout(pace.answer).redirect(reqwest::redirect::Policy::none()).build().expect("main installs rustls's provider first");
    let url = format!("{}/batch/", config.host);
    while let Some(first) = queue.recv().await {
        if queue.len() < POST {
            tokio::time::sleep(pace.gather).await;
        }
        let mut batch = vec![first];
        while batch.len() < POST {
            let Ok(next) = queue.try_recv() else { break };
            batch.push(next);
        }
        let count = batch.len();
        if let Err(why) = post(&client, &url, json!({ "api_key": config.key, "batch": batch }).to_string(), &pace).await {
            eprintln!("pinned-server: telemetry: {count} events dropped: {why}");
        }
        let full = lost.swap(0, Ordering::Relaxed);
        if full > 0 {
            eprintln!("pinned-server: telemetry: {full} events dropped: too many were waiting");
        }
    }
}

/// Sends again only what PostHog cannot have kept: no connection, a 429 or a 503. It may have kept what
/// any other failure carried, and it would count those events twice.
async fn post(client: &reqwest::Client, url: &str, body: String, pace: &Pace) -> Result<(), String> {
    let mut waits = pace.again.into_iter();
    loop {
        let (again, why) = match client.post(url).header("content-type", "application/json").body(body.clone()).send().await {
            Ok(answer) if answer.status().is_success() => return Ok(()),
            Ok(answer) => (matches!(answer.status().as_u16(), 429 | 503), answer.status().to_string()),
            Err(e) => (e.is_connect(), e.without_url().to_string()),
        };
        match waits.next().filter(|_| again) {
            Some(wait) => tokio::time::sleep(wait).await,
            None => return Err(why),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::State;
    use axum::http::StatusCode;

    const ANA: Uuid = Uuid::from_u128(0xa1);
    const BOB: Uuid = Uuid::from_u128(0xb2);
    const NOW: u64 = 1_796_299_200_000;
    const MINUTE: u64 = 60_000;

    fn batch(batch: Value) -> Batch {
        serde_json::from_value(batch).unwrap()
    }

    fn v7(at_ms: u64) -> Uuid {
        Uuid::new_v7(Timestamp::from_unix(NoContext, at_ms / 1000, (at_ms % 1000) as u32 * 1_000_000))
    }

    fn posts(rows: Value) -> (Uuid, Vec<Value>) {
        let mut rows = batch(rows);
        rows.build = serde_json::from_value(json!({ "version": "0.18.17", "shell": "desktop", "os": "macos" })).unwrap();
        let session = v7(NOW - MINUTE);
        let said = telemetry::read(rows);
        (session, said.events.into_iter().map(|event| posted(Who::Account { id: ANA, session }, &said.from, event, NOW)).collect())
    }

    #[test]
    fn an_act_is_posted_as_an_action() {
        let (session, posted) = posts(json!({ "acts": [{ "via": "remote", "op": "prompt", "outcome": "refused", "ms": 120, "place": { "page": "thread", "team": true }, "ago_ms": 800 }] }));
        assert_eq!(
            posted,
            [json!({
                "event": "action",
                "distinct_id": "00000000-0000-0000-0000-0000000000a1",
                "timestamp": "2026-12-03T11:59:59.200Z",
                "properties": {
                    "op": "prompt", "via": "remote", "outcome": "refused", "duration_ms": 120, "page": "thread", "team": true,
                    "app_version": "0.18.17", "shell": "desktop", "os": "macos", "hub_version": env!("CARGO_PKG_VERSION"),
                    "$session_id": session, "$geoip_disable": true,
                },
            })]
        );
    }

    #[test]
    fn a_view_is_posted_as_a_screen() {
        let (session, posted) = posts(json!({ "views": [{ "place": { "page": "settings:account" }, "ms": 43, "ago_ms": 1200 }] }));
        assert_eq!(
            posted,
            [json!({
                "event": "$screen",
                "distinct_id": "00000000-0000-0000-0000-0000000000a1",
                "timestamp": "2026-12-03T11:59:58.800Z",
                "properties": {
                    "$screen_name": "settings:account", "team": false, "duration_ms": 43,
                    "app_version": "0.18.17", "shell": "desktop", "os": "macos", "hub_version": env!("CARGO_PKG_VERSION"),
                    "$session_id": session, "$geoip_disable": true,
                },
            })]
        );
    }

    #[test]
    fn a_timing_is_posted_with_its_call_or_its_page() {
        let spread = json!({ "count": 9, "failed": 8, "total_ms": 7000, "max_ms": 6000, "over_100": 5, "over_200": 4, "over_500": 3, "over_1000": 2, "over_3000": 1 });
        let (_, posted) = posts(json!({ "timings": [
            { "what": { "kind": "call", "via": "hub", "op": "get_settings" }, "spread": spread },
            { "what": { "kind": "stall", "page": "thread" }, "spread": { "count": 1, "total_ms": 250, "max_ms": 250, "over_100": 1, "over_200": 1 } },
        ] }));
        assert_eq!(
            posted,
            [
                json!({
                    "event": "timing",
                    "distinct_id": "00000000-0000-0000-0000-0000000000a1",
                    "timestamp": "2026-12-03T12:00:00.000Z",
                    "properties": {
                        "kind": "call", "via": "hub", "op": "get_settings",
                        "count": 9, "failed": 8, "total_ms": 7000, "max_ms": 6000, "over_100": 5, "over_200": 4, "over_500": 3, "over_1000": 2, "over_3000": 1,
                        "app_version": "0.18.17", "shell": "desktop", "os": "macos", "hub_version": env!("CARGO_PKG_VERSION"),
                        "$geoip_disable": true,
                    },
                }),
                json!({
                    "event": "timing",
                    "distinct_id": "00000000-0000-0000-0000-0000000000a1",
                    "timestamp": "2026-12-03T12:00:00.000Z",
                    "properties": {
                        "kind": "stall", "page": "thread",
                        "count": 1, "failed": 0, "total_ms": 250, "max_ms": 250, "over_100": 1, "over_200": 1, "over_500": 0, "over_1000": 0, "over_3000": 0,
                        "app_version": "0.18.17", "shell": "desktop", "os": "macos", "hub_version": env!("CARGO_PKG_VERSION"),
                        "$geoip_disable": true,
                    },
                }),
            ]
        );
    }

    #[test]
    fn a_fault_is_posted_as_an_exception_of_its_place() {
        let frames = json!([
            { "file": "gui-timeline.js", "function": "renderThread", "line": 1234, "column": 17 },
            { "file": "gui.js", "line": 56, "column": 7 },
            { "file": "main.js", "function": "async bootApp", "line": 89, "column": 3 },
        ]);
        let (session, posted) = posts(json!({ "faults": [{ "name": "TypeError", "count": 2, "page": "thread", "ago_ms": 300, "frames": frames }] }));
        assert_eq!(
            posted,
            [json!({
                "event": "$exception",
                "distinct_id": "00000000-0000-0000-0000-0000000000a1",
                "timestamp": "2026-12-03T11:59:59.700Z",
                "properties": {
                    "$exception_list": [{
                        "type": "TypeError",
                        "value": "renderThread at gui-timeline.js:1234:17",
                        "mechanism": { "handled": false, "synthetic": false },
                        "stacktrace": { "type": "raw", "frames": [
                            { "platform": "custom", "lang": "javascript", "function": "bootApp", "filename": "main.js", "lineno": 89, "colno": 3, "in_app": true, "resolved": true },
                            { "platform": "custom", "lang": "javascript", "function": "gui.js", "filename": "gui.js", "lineno": 56, "colno": 7, "in_app": true, "resolved": true },
                            { "platform": "custom", "lang": "javascript", "function": "renderThread", "filename": "gui-timeline.js", "lineno": 1234, "colno": 17, "in_app": true, "resolved": true },
                        ] },
                    }],
                    "$exception_fingerprint": "TypeError|gui-timeline.js|renderThread",
                    "count": 2, "page": "thread",
                    "app_version": "0.18.17", "shell": "desktop", "os": "macos", "hub_version": env!("CARGO_PKG_VERSION"),
                    "$session_id": session, "$geoip_disable": true,
                },
            })]
        );
    }

    const DAY: u64 = 24 * 60 * MINUTE;

    fn panics(count: usize, ago_ms: u64) -> Value {
        json!(vec![json!({ "name": "panic", "count": 1, "ago_ms": ago_ms, "frames": [{ "file": "crates/core/src/link.rs", "line": 845, "column": 17 }] }); count])
    }

    fn panic_list() -> Value {
        json!([{
            "type": "panic",
            "value": "crates/core/src/link.rs:845:17",
            "mechanism": { "handled": false, "synthetic": false },
            "stacktrace": { "type": "raw", "frames": [
                { "platform": "custom", "lang": "rust", "function": "crates/core/src/link.rs", "filename": "crates/core/src/link.rs", "lineno": 845, "colno": 17, "in_app": true, "resolved": true },
            ] },
        }])
    }

    #[test]
    fn a_panic_is_posted_as_an_exception_of_its_line_on_the_day_it_happened() {
        let (_, posted) = posts(json!({ "faults": panics(1, 2 * DAY) }));
        assert_eq!(
            posted,
            [json!({
                "event": "$exception",
                "distinct_id": "00000000-0000-0000-0000-0000000000a1",
                "timestamp": "2026-12-01T12:00:00.000Z",
                "properties": {
                    "$exception_list": panic_list(),
                    "$exception_fingerprint": "panic|crates/core/src/link.rs|845",
                    "count": 1,
                    "app_version": "0.18.17", "shell": "desktop", "os": "macos", "hub_version": env!("CARGO_PKG_VERSION"),
                    "$geoip_disable": true,
                },
            })]
        );
    }

    #[test]
    fn an_event_is_never_dated_before_its_session_and_one_of_an_earlier_sitting_is_in_none() {
        let view = |ago_ms: u32| json!({ "place": { "page": "thread" }, "ms": 1, "ago_ms": ago_ms });
        let (session, posted) = posts(json!({ "views": [view(59_999), view(120_000), view(120_001)] }));
        let at: Vec<(&Value, &Value)> = posted.iter().map(|event| (&event["timestamp"], &event["properties"]["$session_id"])).collect();
        let (session, none) = (json!(session), Value::Null);
        assert_eq!(
            at,
            [
                (&json!("2026-12-03T11:59:00.001Z"), &session),
                (&json!("2026-12-03T11:59:00.000Z"), &session),
                (&json!("2026-12-03T11:57:59.999Z"), &none),
            ]
        );
    }

    #[test]
    fn a_session_lasts_a_day_and_anything_else_gets_a_new_one() {
        let kept = v7(NOW - 24 * 60 * MINUTE + 1);
        assert_eq!(session(&kept.to_string(), NOW), kept);
        let day_old = v7(NOW - 24 * 60 * MINUTE).to_string();
        let from_the_future = v7(NOW + MINUTE).to_string();
        for given in ["", "the acme login", "0f4b4d1c-2f0e-4c55-9c56-0d6a3f8a1f11", &day_old, &from_the_future] {
            let new = session(given, NOW);
            assert_ne!(new.to_string(), given);
            assert_eq!((new.get_version_num(), began(new)), (7, NOW), "for {given:?}");
        }
    }

    #[test]
    fn the_environment_gives_a_project_key_and_a_host_or_one_warning() {
        let read_by = |dev: bool, key: &str, host: &str| {
            let mut warnings = vec![];
            let given = HashMap::from([(KEY_ENV, key.to_owned()), (HOST_ENV, host.to_owned())]);
            let config = Config::from_env(dev, &|name| given.get(name).cloned(), &mut |warning| warnings.push(warning));
            (config.map(|config| (config.host, config.key)), warnings)
        };
        let read = |key: &str, host: &str| read_by(false, key, host);
        let on = |host: &str| (Some((host.to_owned(), "phc_abc".to_owned())), vec![]);
        assert_eq!(read("", "eu"), (None, vec![]), "a hub with no key is a hub with no telemetry, not a mistake");
        assert_eq!(read("phc_abc", ""), on("https://us.i.posthog.com"));
        assert_eq!(read(" phc_abc\n", "us"), on("https://us.i.posthog.com"));
        assert_eq!(read("phc_abc", "eu"), on("https://eu.i.posthog.com"));
        assert_eq!(read("phc_abc", "https://ph.acme.dev/"), on("https://ph.acme.dev"));
        assert_eq!(read("phc_abc", "http://127.0.0.1:8000"), on("http://127.0.0.1:8000"));
        assert_eq!(read("phc_abc", "http://localhost:8000/"), on("http://localhost:8000"));
        let refused = |why: &str| (None, vec![why.to_owned()]);
        assert_eq!(read("phx_secret", "us"), refused("PINNED_TELEMETRY_KEY is not a PostHog project key, which starts with phc_; telemetry is off"));
        for host in ["http://ph.acme.dev", "http://localhost.acme.dev", "ph.acme.dev", "ftp://127.0.0.1", "asia"] {
            assert_eq!(read("phc_abc", host), refused("PINNED_TELEMETRY_HOST is not us, eu or an https:// address; telemetry is off"), "{host}");
        }
        assert_eq!(read_by(true, "phc_abc", "http://127.0.0.1:8000"), on("http://127.0.0.1:8000"));
        for host in ["", "eu", "https://ph.acme.dev"] {
            assert_eq!(read_by(true, "phc_abc", host), refused("a --dev hub posts only to a PINNED_TELEMETRY_HOST on this machine; telemetry is off"), "{host}");
        }
    }

    #[test]
    fn the_key_is_not_in_what_a_log_prints() {
        let config = Config { host: "https://eu.i.posthog.com".into(), key: "phc_abc".into() };
        assert_eq!(format!("{config:?}"), r#"Config { host: "https://eu.i.posthog.com", .. }"#);
    }

    fn held(size: usize) -> (Telemetry, mpsc::Receiver<Value>) {
        let (queue, waiting) = mpsc::channel(size);
        (Telemetry { queue: Some(queue), spent: Mutex::default(), lost: Arc::default() }, waiting)
    }

    fn sent(waiting: &mut mpsc::Receiver<Value>, account: Uuid, event: &str) -> usize {
        let mut seen = vec![];
        while let Ok(event) = waiting.try_recv() {
            seen.push(event);
        }
        seen.iter().filter(|posted| posted["distinct_id"] == json!(account) && posted["event"] == event).count()
    }

    fn views(count: usize) -> Value {
        json!(vec![json!({ "place": { "page": "thread" }, "ms": 1, "ago_ms": 0 }); count])
    }

    fn faults(count: usize) -> Value {
        json!(vec![json!({ "name": "TypeError", "count": 1, "ago_ms": 0, "frames": [{ "file": "gui.js", "line": 1 }] }); count])
    }

    #[test]
    fn one_account_that_floods_the_hub_leaves_the_others_share_and_its_own_faults_whole() {
        let (telemetry, mut waiting) = held(QUEUE);
        for _ in 0..30 {
            telemetry.take(ANA, true, batch(json!({ "views": views(200) })));
        }
        assert_eq!(sent(&mut waiting, ANA, "$screen"), 2000);
        for _ in 0..30 {
            telemetry.take(ANA, true, batch(json!({ "faults": faults(20) })));
        }
        assert_eq!(sent(&mut waiting, ANA, "$exception"), 100);
        telemetry.take(ANA, true, batch(json!({ "faults": panics(1, 0) })));
        assert_eq!(sent(&mut waiting, ANA, "$exception"), 0, "a panic is of the same share");
        telemetry.take(BOB, true, batch(json!({ "views": views(200) })));
        assert_eq!(sent(&mut waiting, BOB, "$screen"), 200);
        telemetry.take(BOB, true, batch(json!({ "faults": panics(1, 0) })));
        assert_eq!(sent(&mut waiting, BOB, "$exception"), 1);
    }

    #[test]
    fn the_hubs_own_panic_is_posted_as_the_hubs_and_never_waits_for_the_thread_that_panicked() {
        let (telemetry, mut waiting) = held(QUEUE);
        let report = telemetry.own_panics().unwrap();
        let _held = telemetry.spent.lock().unwrap();
        let mut own = batch(json!({ "faults": panics(1, 0) }));
        own.build = serde_json::from_value(json!({ "version": "0.18.17", "shell": "hub", "os": "linux" })).unwrap();
        report(own.clone());
        let mut posted = waiting.try_recv().unwrap();
        assert!(posted["timestamp"].take().is_string());
        assert_eq!(
            posted,
            json!({
                "event": "$exception",
                "distinct_id": "hub",
                "timestamp": null,
                "properties": {
                    "$exception_list": panic_list(),
                    "$exception_fingerprint": "panic|crates/core/src/link.rs|845",
                    "count": 1,
                    "app_version": "0.18.17", "shell": "hub", "os": "linux", "hub_version": env!("CARGO_PKG_VERSION"),
                    "$process_person_profile": false, "$geoip_disable": true,
                },
            })
        );

        for _ in 0..1000 {
            report(own.clone());
        }
        let rest = std::iter::from_fn(|| waiting.try_recv().ok()).count();
        assert_eq!(rest, 199, "a panic in a loop sends 200 until the hub is started again");
        assert!(Telemetry { queue: None, spent: Mutex::default(), lost: Arc::default() }.own_panics().is_none());
    }

    #[test]
    fn a_panic_of_the_hub_reaches_the_queue_without_its_message() {
        let (telemetry, mut waiting) = held(QUEUE);
        // The hook stays for the tests beside this one: theirs runs first, and then finds no one at the queue.
        telemetry::on_panic(telemetry::Build { version: "0.18.17".into(), shell: telemetry::Shell::Hub, os: "linux".into() }, telemetry.own_panics().unwrap());
        let line = line!() + 1;
        assert!(std::thread::spawn(|| panic!("no login for ana@acme.com")).join().is_err());
        let here = json!(format!("panic|crates/server/src/telemetry.rs|{line}"));
        let posted: Vec<Value> = std::iter::from_fn(|| waiting.try_recv().ok()).filter(|event| event["properties"]["$exception_fingerprint"] == here).collect();
        assert_eq!(posted.len(), 1);
        assert!(!posted[0].to_string().contains("acme"), "{posted:?}");
    }

    #[test]
    fn the_answer_says_where_the_account_stands_and_only_a_shared_batch_is_queued() {
        let (telemetry, mut waiting) = held(QUEUE);
        assert_eq!(telemetry.take(ANA, false, batch(json!({ "views": views(1) }))), Standing::Off);
        assert_eq!(sent(&mut waiting, ANA, "$screen"), 0);

        let Standing::On { session, acts } = telemetry.take(ANA, true, Batch::default()) else { panic!("the switch is on") };
        assert!(acts.node.contains(&"prompt".to_owned()) && acts.hub.contains(&"set_telemetry".to_owned()) && acts.team.contains(&"add_card".to_owned()));
        let Standing::On { session: again, .. } = telemetry.take(ANA, true, batch(json!({ "session": session, "views": views(1) }))) else { panic!("the switch is on") };
        assert_eq!(again, session);
        assert_eq!(waiting.try_recv().unwrap()["properties"]["$session_id"], json!(session));

        let none = Telemetry { queue: None, spent: Mutex::default(), lost: Arc::default() };
        assert_eq!(none.take(ANA, true, batch(json!({ "views": views(1) }))), Standing::Unavailable);
    }

    struct Fake {
        answers: Mutex<std::vec::IntoIter<Option<u16>>>,
        bodies: Mutex<Vec<Value>>,
    }

    fn serve(listener: tokio::net::TcpListener, answers: Vec<Option<u16>>) -> Arc<Fake> {
        async fn heard(State(fake): State<Arc<Fake>>, body: String) -> StatusCode {
            fake.bodies.lock().unwrap().push(serde_json::from_str(&body).unwrap());
            let answer = fake.answers.lock().unwrap().next().unwrap_or(Some(200));
            match answer {
                Some(status) => StatusCode::from_u16(status).unwrap(),
                None => std::future::pending().await,
            }
        }
        let fake = Arc::new(Fake { answers: Mutex::new(answers.into_iter()), bodies: Mutex::default() });
        let app = axum::Router::new().route("/batch/", axum::routing::post(heard)).with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        fake
    }

    async fn posthog(answers: Vec<Option<u16>>) -> (Arc<Fake>, Config) {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        (serve(listener, answers), Config { host, key: "phc_abc".into() })
    }

    const SOON: Duration = Duration::from_millis(20);
    const TEST: Pace = Pace { gather: SOON, connect: Duration::from_secs(2), answer: Duration::from_secs(2), again: [SOON; 3] };

    async fn deliver_501(config: Config, pace: Pace) {
        let (queue, waiting) = mpsc::channel(QUEUE);
        for n in 0..501 {
            queue.send(json!({ "n": n })).await.unwrap();
        }
        drop(queue);
        deliver(config, pace, waiting, Arc::default()).await;
    }

    #[tokio::test]
    async fn events_are_posted_to_the_batch_address_with_the_key() {
        let (fake, config) = posthog(vec![]).await;
        deliver_501(config, TEST).await;
        let first: Vec<Value> = (0..500).map(|n| json!({ "n": n })).collect();
        assert_eq!(*fake.bodies.lock().unwrap(), [json!({ "api_key": "phc_abc", "batch": first }), json!({ "api_key": "phc_abc", "batch": [{ "n": 500 }] })]);
    }

    #[tokio::test]
    async fn only_what_posthog_turned_away_is_sent_again_and_the_next_post_goes_out_either_way() {
        let cases = [
            (vec![Some(503), Some(429), Some(200)], vec![500, 500, 500, 1]),
            (vec![Some(503); 4], vec![500, 500, 500, 500, 1]),
            (vec![Some(400)], vec![500, 1]),
            (vec![Some(500)], vec![500, 1]),
            (vec![None], vec![500, 1]),
        ];
        for (answers, posts) in cases {
            let (fake, config) = posthog(answers.clone()).await;
            deliver_501(config, TEST).await;
            let heard: Vec<usize> = fake.bodies.lock().unwrap().iter().map(|body| body["batch"].as_array().unwrap().len()).collect();
            assert_eq!(heard, posts, "a PostHog that answers {answers:?}");
        }
    }

    #[tokio::test]
    async fn a_post_that_could_not_connect_is_sent_again() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let free = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
        let posting = tokio::spawn(deliver_501(Config { host: format!("http://{free}"), key: "phc_abc".into() }, Pace { again: [Duration::from_millis(500); 3], ..TEST }));
        tokio::time::sleep(SOON * 5).await;
        let fake = serve(tokio::net::TcpListener::bind(free).await.unwrap(), vec![]);
        posting.await.unwrap();
        assert_eq!(fake.bodies.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_dead_posthog_delays_no_one_and_what_does_not_fit_is_counted() {
        let (_fake, config) = posthog(vec![None; 100]).await;
        let telemetry = Telemetry::start(Some(config));
        // Nothing else runs on this test's one thread, so a `take` that waited for the queue would never end.
        for account in 0..5 {
            for _ in 0..10 {
                assert!(matches!(telemetry.take(Uuid::from_u128(account), true, batch(json!({ "views": views(200) }))), Standing::On { .. }));
            }
        }
        assert_eq!(telemetry.lost.load(Ordering::Relaxed), 5 * 2000 - 8192);
    }
}

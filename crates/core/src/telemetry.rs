//! What pinned tells its makers about itself: which actions people use, how long things take and
//! where its own code breaks. An app or a machine sends a `Batch` to its hub, and `read` is the only
//! way from what it sent to what may leave the hub.

use crate::surface::{self, Class, Side};
use crate::teams::{self, TeamOp};
use crate::wire::HubCall;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::sync::OnceLock;

/// What an app or a machine says about itself. It never names an account: the hub knows that from
/// the connection. The kinds are lists, so a hub skips a list it does not know and refuses no batch.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, schemars::JsonSchema)]
#[serde(default)]
pub struct Batch {
    /// The `session` of the hub's last answer. The hub starts a new one for anything else.
    pub session: String,
    pub build: Build,
    pub acts: Vec<Act>,
    pub views: Vec<View>,
    pub timings: Vec<Timing>,
    pub faults: Vec<Fault>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, schemars::JsonSchema)]
#[serde(default)]
pub struct Build {
    pub version: String,
    pub shell: Shell,
    /// As `account::os` names it, or `ios` and `android` from a phone's browser.
    pub os: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Shell {
    Desktop,
    #[default]
    Web,
    Node,
    Hub,
}

/// Where a call ran: `Local` and `Remote` are a machine's `Call`, `Hub` a `HubCall`, `Team` a `TeamOp`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Via {
    Local,
    Remote,
    Hub,
    Team,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Ok,
    /// Nobody answered: the hub or the machine was offline, or the connection dropped.
    Unreachable,
    /// An older hub or machine that does not know the call.
    Unsupported,
    Refused,
}

/// What was on screen, as `readContext` in `ui/perf.js` names it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Place {
    /// `thread`, `terminal`, `page:<slug>` or `settings:<slug>`.
    pub page: String,
    #[serde(default)]
    pub team: bool,
}

/// One call a person made.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Act {
    pub via: Via,
    pub op: String,
    pub outcome: Outcome,
    pub ms: u32,
    pub place: Place,
    /// How long before the send it happened. The hub's clock dates every event, so a wrong clock on
    /// the sender moves none.
    pub ago_ms: u32,
}

/// One page opened, and how long it took to its first paint.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct View {
    pub place: Place,
    pub ms: u32,
    pub ago_ms: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Timing {
    pub what: Measured,
    pub spread: Spread,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Measured {
    Call { via: Via, op: String },
    /// From a click or a key to the next paint.
    Interaction { page: String },
    /// The page answered nothing for this long.
    Stall { page: String },
}

/// How many were measured and how many took longer than each step. Two spreads add up field by
/// field, which percentiles do not.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, schemars::JsonSchema)]
#[serde(default)]
pub struct Spread {
    pub count: u32,
    /// The calls that were refused.
    pub failed: u32,
    pub total_ms: u64,
    pub max_ms: u32,
    pub over_100: u32,
    pub over_200: u32,
    pub over_500: u32,
    pub over_1000: u32,
    pub over_3000: u32,
}

/// Where pinned's own code broke. It has no message: `JSON.parse` quotes the text it could not read,
/// and an error from a call may name a repository.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Fault {
    /// The error's class.
    pub name: String,
    pub count: u32,
    #[serde(default)]
    pub page: String,
    pub ago_ms: u32,
    /// The line that threw first, then its callers.
    pub frames: Vec<Frame>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Frame {
    pub file: String,
    #[serde(default)]
    pub function: String,
    pub line: u32,
    #[serde(default)]
    pub column: u32,
}

/// What the hub answers every `Telemetry` and `SetTelemetry`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Standing {
    /// This hub sends nothing to anyone, so the app has no switch to show.
    Unavailable,
    /// The account's switch is off.
    Off,
    /// `acts` are the calls that count as a person's act. The app records no other.
    On { session: String, acts: Acts },
}

/// Calls by name: a machine's, the hub's and a team's.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Acts {
    pub node: Vec<String>,
    pub hub: Vec<String>,
    pub team: Vec<String>,
}

/// A call's name out of this binary's own tables, never the string that arrived.
#[derive(Serialize, Clone, Copy, Debug, PartialEq)]
pub struct Op(&'static str);

impl Op {
    fn find(via: Via, op: &str) -> Option<Op> {
        match via {
            Via::Local | Via::Remote => surface::of_cmd(Side::Node, op).map(|action| Op(action.cmd)),
            Via::Hub => surface::of_cmd(Side::Hub, op).map(|action| Op(action.cmd)),
            Via::Team => team_ops().iter().find(|known| *known == op).map(|known| Op(known)),
        }
    }

    fn act(via: Via, op: &str) -> Option<Op> {
        let acts = acts();
        let names = match via {
            Via::Local | Via::Remote => &acts.node,
            Via::Hub => &acts.hub,
            Via::Team => &acts.team,
        };
        Op::find(via, op).filter(|op| names.iter().any(|name| name == op.0))
    }
}

/// A name out of pinned's own source, by its shape: no table here has the app's pages and functions.
/// No shape takes a space, a quote or an `@`, so a sentence and an address fit none.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Code(String);

impl Code {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn of(text: &str, most: usize, allowed: impl Fn(char) -> bool) -> Option<Code> {
        let fits = !text.is_empty() && text.len() <= most && text.chars().all(allowed);
        (fits && surface::mask_secrets(text) == text).then(|| Code(text.to_owned()))
    }

    fn slug(text: &str) -> Option<Code> {
        Code::of(text, 40, |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    }

    fn page(text: &str) -> Option<Code> {
        if matches!(text, "thread" | "terminal") {
            return Some(Code(text.to_owned()));
        }
        let slug = text.strip_prefix("page:").or_else(|| text.strip_prefix("settings:"))?;
        Code::slug(slug).map(|_| Code(text.to_owned()))
    }

    fn file(text: &str) -> Option<Code> {
        Code::slug(text.strip_suffix(".js")?).map(|_| Code(text.to_owned()))
    }

    fn rust_file(text: &str) -> Option<Code> {
        let versioned = |folder: &str| folder.split('-').any(|part| part.starts_with(|c: char| c.is_ascii_digit()) && part.contains('.'));
        let known = text.split_once('/').is_none_or(|(root, _)| matches!(root, "crates" | "src" | "library") || versioned(root));
        Code::of(text, 160, |c| c.is_ascii_alphanumeric() || "_-+./".contains(c)).filter(|_| known && text.ends_with(".rs"))
    }

    /// A function as a stack names it. V8 writes `async` and `new` before the name and WebKit does not,
    /// so they go, and the same function reads the same from both. V8 also names one that has no name, after
    /// what it was called on (`HTMLDocument.<anonymous>`), which would make one of two that are not.
    fn function(text: &str) -> Option<Code> {
        let name = text.strip_prefix("async ").or_else(|| text.strip_prefix("new ")).unwrap_or(text);
        Code::of(name, 80, |c| c.is_ascii_alphanumeric() || "_$#.<>".contains(c)).filter(|_| !name.starts_with(|c: char| c.is_ascii_digit()) && !name.ends_with("<anonymous>"))
    }

    fn class(text: &str) -> Code {
        Code::of(text, 60, |c| c.is_ascii_alphanumeric()).filter(|_| text.ends_with("Error")).unwrap_or_else(|| Code("Error".to_owned()))
    }

    fn version(text: &str) -> Option<Code> {
        let numbers: Vec<&str> = text.split('.').collect();
        (numbers.len() == 3 && numbers.iter().all(|n| (1..=5).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))).then(|| Code(text.to_owned()))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub from: Origin,
    pub events: Vec<Event>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Origin {
    pub version: Option<Code>,
    pub shell: Shell,
    pub os: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Act { via: Via, op: Op, outcome: Outcome, ms: u32, page: Code, team: bool, ago_ms: u32 },
    View { page: Code, team: bool, ms: u32, ago_ms: u32 },
    Timing { of: Subject, spread: Spread },
    Fault { name: Code, count: u32, page: Option<Code>, at: Spot, callers: Vec<Spot>, ago_ms: u32 },
    Panic { count: u32, at: Spot, ago_ms: u32 },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Subject {
    Call(Via, Op),
    Interaction(Code),
    Stall(Code),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub file: Code,
    pub function: Option<Code>,
    pub line: u32,
    pub column: u32,
}

const SYSTEMS: [&str; 6] = ["macos", "windows", "linux", "wsl", "ios", "android"];

const ACTS: usize = 200;
const VIEWS: usize = 200;
const TIMINGS: usize = 150;
const FAULTS: usize = 20;
const FRAMES: usize = 10;

const PANIC: &str = "panic";

/// What of `batch` may leave the hub. A row it can't place is dropped, and the rows beside it stay.
pub fn read(batch: Batch) -> Said {
    let from = Origin {
        version: Code::version(&batch.build.version),
        shell: batch.build.shell,
        os: SYSTEMS.into_iter().find(|os| *os == batch.build.os),
    };
    let acts = batch.acts.into_iter().filter_map(|act| {
        let Act { via, op, outcome, ms, place, ago_ms } = act;
        Some(Event::Act { via, op: Op::act(via, &op)?, outcome, ms, page: Code::page(&place.page)?, team: place.team, ago_ms })
    });
    let views = batch.views.into_iter().filter_map(|View { place, ms, ago_ms }| Some(Event::View { page: Code::page(&place.page)?, team: place.team, ms, ago_ms }));
    let timings = batch.timings.into_iter().filter_map(|Timing { what, spread }| {
        let of = match what {
            Measured::Call { via, op } => Subject::Call(via, Op::find(via, &op)?),
            Measured::Interaction { page } => Subject::Interaction(Code::page(&page)?),
            Measured::Stall { page } => Subject::Stall(Code::page(&page)?),
        };
        Some(Event::Timing { of, spread })
    });
    let faults = batch.faults.into_iter().filter_map(|fault| {
        if fault.name == PANIC {
            let frame = fault.frames.first()?;
            let at = Spot { file: Code::rust_file(&frame.file)?, function: None, line: frame.line, column: frame.column };
            return Some(Event::Panic { count: fault.count, at, ago_ms: fault.ago_ms });
        }
        let mut spots = fault.frames.iter().filter_map(|frame| Some(Spot { file: Code::file(&frame.file)?, function: Code::function(&frame.function), line: frame.line, column: frame.column }));
        let at = spots.next()?;
        Some(Event::Fault { name: Code::class(&fault.name), count: fault.count, page: Code::page(&fault.page), at, callers: spots.take(FRAMES - 1).collect(), ago_ms: fault.ago_ms })
    });
    Said { from, events: acts.take(ACTS).chain(views.take(VIEWS)).chain(timings.take(TIMINGS)).chain(faults.take(FAULTS)).collect() }
}

/// The calls that are a person's act.
pub fn acts() -> &'static Acts {
    static NAMES: OnceLock<Acts> = OnceLock::new();
    NAMES.get_or_init(|| {
        let on = |side| surface::ACTIONS.iter().filter(|action| action.side == side && action.class != Class::Read && !action.quiet).map(|action| action.cmd.to_owned()).collect();
        Acts { node: on(Side::Node), hub: on(Side::Hub), team: team_ops().iter().filter(|op| !teams::READS.contains(&op.as_str())).cloned().collect() }
    })
}

fn team_ops() -> &'static [String] {
    static OPS: OnceLock<Vec<String>> = OnceLock::new();
    OPS.get_or_init(|| surface::tags::<TeamOp>("op"))
}

/// Has `report` hear of every panic of this process from now on, after the hook that was there. It gets
/// the panic's place and not its message, which may quote what a person wrote. `report` runs inside the
/// hook, where a second panic ends the process, so it must not lock, wait, unwrap or index.
pub fn on_panic(build: Build, report: impl Fn(Batch) + Send + Sync + 'static) {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        before(panic);
        if let Some(at) = panic.location() {
            report(panicked(&build, at.file(), at.line(), at.column()));
        }
    }));
}

fn panicked(build: &Build, file: &str, line: u32, column: u32) -> Batch {
    let frames = vec![Frame { file: source(file), function: String::new(), line, column }];
    let fault = Fault { name: PANIC.to_owned(), count: 1, page: String::new(), ago_ms: 0, frames };
    Batch { build: build.clone(), faults: vec![fault], ..Batch::default() }
}

/// What a `Location` says before the sources of a crate and of std. One folder more, which names the
/// registry or the compiler, and the path is the same on every machine that builds pinned.
const ROOTS: [&str; 3] = ["/registry/src/", "/rustc/", "/rustlib/src/"];

/// `file` of a `Location`, as pinned's repository, std or a crate names it. Any other absolute path
/// keeps its last part alone: the rest is the folders of whoever built this.
fn source(file: &str) -> String {
    let file = file.replace('\\', "/");
    let absolute = file.starts_with('/') || file.contains(':');
    let shared = ROOTS.iter().find_map(|root| Some(file.split_once(root)?.1.split_once('/')?.1));
    shared.or_else(|| file.rsplit('/').next().filter(|_| absolute)).unwrap_or(&file).to_owned()
}

const KEPT: &str = "panics";
/// The first ones stay: the panics after them are often their doing.
const PLACES: usize = 20;

/// Writes each panic of this machine down, as it may end the process, and the link to the hub with it.
/// The next connection sends them (`send_kept`).
pub fn keep_panics(config: &Path, build: Build) {
    let dir = config.join(KEPT);
    let _ = std::fs::create_dir_all(&dir);
    on_panic(build, move |batch| keep(&dir, &batch));
}

fn keep(dir: &Path, batch: &Batch) {
    let Some(at) = batch.faults.first().and_then(|fault| fault.frames.first()) else { return };
    let file = dir.join(format!("{}-{}.json", at.file.replace('/', "-"), at.line));
    let full = || std::fs::read_dir(dir).map_or(true, |kept| kept.count() >= PLACES);
    if !file.exists() && full() {
        return;
    }
    if let Ok(text) = serde_json::to_vec(batch) {
        let _ = std::fs::write(file, text);
    }
}

/// Sends the panics `keep_panics` kept in `config`, and removes each once the hub answered, a refusal
/// included: an older hub or a switch that is off would say the same again. One nobody answered waits
/// for the next connection, with the rest.
pub fn send_kept(config: &Path, call: impl Fn(HubCall) -> Result<Value, String>) {
    let Ok(files) = std::fs::read_dir(config.join(KEPT)) else { return };
    for file in files.flatten().map(|file| file.path()) {
        if let Some(batch) = kept(&file) {
            if call(HubCall::Telemetry { batch }).is_err_and(|e| crate::link::is_unanswered(&e)) {
                return;
            }
        }
        let _ = std::fs::remove_file(file);
    }
}

fn kept(file: &Path) -> Option<Batch> {
    let mut batch: Batch = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    let ago = std::fs::metadata(file).ok()?.modified().ok()?.elapsed().unwrap_or_default();
    for fault in &mut batch.faults {
        fault.ago_ms = ago.as_millis().try_into().unwrap_or(u32::MAX);
    }
    Some(batch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime};

    fn said(batch: Value) -> Said {
        read(serde_json::from_value(batch).expect("a batch"))
    }

    fn act(via: &str, op: &str) -> Value {
        json!({ "via": via, "op": op, "outcome": "ok", "ms": 120, "place": { "page": "thread" }, "ago_ms": 800 })
    }

    fn call(via: &str, op: &str) -> Value {
        json!({ "what": { "kind": "call", "via": via, "op": op }, "spread": { "count": 1 } })
    }

    fn named(said: &Said) -> (Vec<&str>, Vec<&str>) {
        let acts = said.events.iter().filter_map(|event| if let Event::Act { op, .. } = event { Some(op.0) } else { None });
        let timed = said.events.iter().filter_map(|event| if let Event::Timing { of: Subject::Call(_, op), .. } = event { Some(op.0) } else { None });
        (acts.collect(), timed.collect())
    }

    fn strings(value: &Value, at: &str, found: &mut Vec<String>) {
        match value {
            Value::String(_) => found.push(at.to_owned()),
            Value::Array(items) => items.iter().enumerate().for_each(|(i, item)| strings(item, &format!("{at}/{i}"), found)),
            Value::Object(fields) => fields.iter().for_each(|(key, field)| strings(field, &format!("{at}/{key}"), found)),
            _ => {}
        }
    }

    #[test]
    fn nothing_of_a_persons_work_passes_in_any_field() {
        let rows = |op: &str, hub: &str, page: &str, file: &str, rust: &str| {
            json!({
                "acts": [{ "via": "local", "op": op, "outcome": "ok", "ms": 120, "place": { "page": page, "team": false }, "ago_ms": 800 }],
                "views": [{ "place": { "page": page, "team": true }, "ms": 43, "ago_ms": 1200 }],
                "timings": [
                    { "what": { "kind": "call", "via": "hub", "op": hub }, "spread": { "count": 3 } },
                    { "what": { "kind": "interaction", "page": page }, "spread": { "count": 4 } },
                    { "what": { "kind": "stall", "page": page }, "spread": { "count": 5 } },
                ],
                "faults": [
                    { "name": "TypeError", "count": 2, "page": page, "ago_ms": 300, "frames": [{ "file": file, "function": "renderThread", "line": 1234, "column": 17 }] },
                    { "name": "panic", "count": 1, "page": "", "ago_ms": 300, "frames": [{ "file": rust, "function": "", "line": 845, "column": 17 }] },
                ],
            })
        };
        let good = rows("prompt", "get_settings", "thread", "gui-timeline.js", "crates/core/src/link.rs");
        let kept = said(good.clone()).events;
        assert_eq!(kept.len(), 7);

        let mut batch = rows("rename_tab", "get_agent_audit", "settings:account", "gui.js", "library/core/src/option.rs");
        for kind in ["acts", "views", "timings", "faults"] {
            let beside = good[kind].as_array().unwrap().clone();
            batch[kind].as_array_mut().unwrap().extend(beside);
        }
        batch["session"] = json!("0199aaaa-0000-7000-8000-000000000000");
        batch["build"] = json!({ "version": "0.18.17", "shell": "desktop", "os": "macos" });
        let mut fields = vec![];
        strings(&batch, "", &mut fields);
        // These are the good rows beside the ones to spoil.
        fields.retain(|at| !["/acts/1", "/views/1", "/timings/3", "/timings/4", "/timings/5", "/faults/2", "/faults/3"].iter().any(|row| at.starts_with(row)));

        let mine = [
            "fix the login of Acme",
            "new acme login",
            "/Users/ana/acme/gui.js",
            "../acme/gui.js",
            "C:\\acme\\gui.js",
            "/Users/ana/acme/src/login.rs",
            "acme/src/login.rs",
            "../acme/src/login.rs",
            "C:\\acme\\src\\login.rs",
            "src/acme login.rs",
            "src/sk-ant-acme0123456789abcdef.rs",
            "github.com/acme/site",
            "acme/site",
            "acme-site",
            "ana@acme.com",
            "https://acme.dev/?token=1",
            "\"acme\"",
            "Error: acme",
            "page:acme/site",
            "settings:ana@acme.com",
            "thread\nacme",
            "ghp_acme0123456789abcdef0123456789abcdef",
            "sk-ant-acme0123456789abcdef0123456789",
            "page:sk-ant-acme0123456789abcdef",
            "páginadaacme",
        ];
        let mut refused = vec![];
        for at in &fields {
            for text in mine {
                let mut spoiled = batch.clone();
                *spoiled.pointer_mut(at).unwrap() = json!(text);
                let Ok(spoiled) = serde_json::from_value::<Batch>(spoiled) else {
                    refused.push(at.rsplit('/').next().unwrap());
                    break;
                };
                let said = read(spoiled);
                assert!(!format!("{said:?}").to_lowercase().contains("acme"), "{at} let {text:?} through: {said:?}");
                assert!(kept.iter().all(|event| said.events.contains(event)), "{text:?} in {at} took a good row with it");
            }
        }
        assert_eq!(refused, ["via", "outcome", "kind", "via", "kind", "kind", "shell"], "only a closed word refuses its batch");
    }

    #[test]
    fn a_call_nobody_declared_is_neither_an_act_nor_a_timing() {
        let said = said(json!({ "acts": [act("hub", "made_up"), act("local", "prompt")], "timings": [call("team", "made_up"), call("hub", "prompt")] }));
        assert_eq!(named(&said), (vec!["prompt"], vec![]), "prompt is a machine's call, not the hub's");
    }

    #[test]
    fn a_read_and_a_call_the_app_makes_by_itself_are_timed_and_are_no_acts() {
        let calls = [("local", "prompt"), ("remote", "pr_status"), ("remote", "diff"), ("hub", "telemetry"), ("hub", "get_settings"), ("hub", "set_telemetry"), ("team", "add_card"), ("team", "board")];
        let said = said(json!({ "acts": calls.map(|(via, op)| act(via, op)), "timings": calls.map(|(via, op)| call(via, op)) }));
        assert_eq!(named(&said), (vec!["prompt", "set_telemetry", "add_card"], vec!["prompt", "pr_status", "diff", "telemetry", "get_settings", "set_telemetry", "add_card", "board"]));
    }

    #[test]
    fn the_hub_asks_for_the_acts_it_records() {
        for (via, names) in [("local", &acts().node), ("hub", &acts().hub), ("team", &acts().team)] {
            for name in names {
                assert_eq!(named(&said(json!({ "acts": [act(via, name)] }))).0, [name]);
            }
        }
    }

    #[test]
    fn one_batch_says_at_most_so_much_and_a_bad_row_takes_no_good_ones_place() {
        let frames = |n: usize| (0..n).map(|line| json!({ "file": "gui.js", "line": line })).collect::<Vec<_>>();
        let fault = json!({ "name": "TypeError", "count": 1, "ago_ms": 0, "frames": frames(25) });
        let view = json!({ "place": { "page": "thread" }, "ms": 1, "ago_ms": 0 });
        let many = |bad: Value, good: Value| vec![bad; 300].into_iter().chain(vec![good; 300]).collect::<Vec<_>>();
        let said = said(json!({
            "acts": many(act("hub", "made_up"), act("local", "prompt")),
            "views": many(json!({ "place": { "page": "my page" }, "ms": 1, "ago_ms": 0 }), view),
            "timings": many(call("hub", "made_up"), call("hub", "get_settings")),
            "faults": many(json!({ "name": "TypeError", "count": 1, "ago_ms": 0, "frames": [] }), fault),
        }));
        let count = |kind: fn(&Event) -> bool| said.events.iter().filter(|event| kind(event)).count();
        assert_eq!(count(|event| matches!(event, Event::Act { .. })), 200);
        assert_eq!(count(|event| matches!(event, Event::View { .. })), 200);
        assert_eq!(count(|event| matches!(event, Event::Timing { .. })), 150);
        assert_eq!(count(|event| matches!(event, Event::Fault { callers, .. } if callers.len() == 9)), 20, "the line that threw and nine callers");
    }

    #[test]
    fn a_fault_keeps_its_place_when_its_name_and_its_functions_have_no_shape() {
        let frames = json!([
            { "file": "chrome-extension://abc/x.js", "line": 1 },
            { "file": "gui-timeline.js", "function": "async Store.#load", "line": 12, "column": 3 },
            { "file": "gui.js", "function": "Object.show [as onclick]", "line": 34 },
            { "file": "gui.js", "function": "HTMLDocument.<anonymous>", "line": 56, "column": 7 },
        ]);
        let said = said(json!({ "faults": [{ "name": "Can't read acme", "count": 1, "page": "my page", "ago_ms": 5, "frames": frames }] }));
        let code = |text: &str| Code(text.to_owned());
        assert_eq!(
            said.events,
            [Event::Fault {
                name: code("Error"),
                count: 1,
                page: None,
                at: Spot { file: code("gui-timeline.js"), function: Some(code("Store.#load")), line: 12, column: 3 },
                callers: vec![Spot { file: code("gui.js"), function: None, line: 34, column: 0 }, Spot { file: code("gui.js"), function: None, line: 56, column: 7 }],
                ago_ms: 5,
            }]
        );
    }

    fn build() -> Build {
        Build { version: "0.18.17".into(), shell: Shell::Node, os: "linux".into() }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pinned-telemetry-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn files(config: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(config.join("panics")).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn a_script_is_no_panic_and_a_rust_file_is_no_scripts() {
        let fault = |name: &str, file: &str| said(json!({ "faults": [{ "name": name, "count": 1, "ago_ms": 5, "frames": [{ "file": file, "function": "acme", "line": 12, "column": 3 }] }] })).events;
        let spot = |file: &str, function: Option<&str>| Spot { file: Code(file.to_owned()), function: function.map(|f| Code(f.to_owned())), line: 12, column: 3 };
        assert_eq!(fault("panic", "src/main.rs"), [Event::Panic { count: 1, at: spot("src/main.rs", None), ago_ms: 5 }]);
        assert_eq!(fault("TypeError", "gui.js"), [Event::Fault { name: Code("TypeError".into()), count: 1, page: None, at: spot("gui.js", Some("acme")), callers: vec![], ago_ms: 5 }]);
        assert_eq!(fault("panic", "gui.js"), []);
        assert_eq!(fault("TypeError", "src/main.rs"), []);
    }

    #[test]
    fn a_panics_file_leaves_as_the_source_names_it_and_never_with_a_home_folder() {
        for (built, leaves) in [
            ("crates/core/src/link.rs", "crates/core/src/link.rs"),
            ("crates\\core\\src\\link.rs", "crates/core/src/link.rs"),
            ("src/main.rs", "src/main.rs"),
            ("/Users/ana/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tokio-1.47.1/src/runtime/task/core.rs", "tokio-1.47.1/src/runtime/task/core.rs"),
            ("C:\\Users\\ana\\.cargo\\registry\\src\\index.crates.io-1949cf8c6b5b557f\\zstd-sys-2.0.13+zstd.1.5.6\\src\\lib.rs", "zstd-sys-2.0.13+zstd.1.5.6/src/lib.rs"),
            ("/usr/local/cargo/registry/src/index.crates.io-1949cf8c6b5b557f/getrandom-0.3.4/src/backends/../util_libc.rs", "getrandom-0.3.4/src/backends/../util_libc.rs"),
            ("/rustc/58cf8f9c35b355199727627d07ae34a4e2846d67/library/core/src/option.rs", "library/core/src/option.rs"),
            ("/rustc/58cf8f9c35b355199727627d07ae34a4e2846d67\\library\\core\\src\\option.rs", "library/core/src/option.rs"),
            ("/home/ana/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/lib/rustlib/src/rust/library/std/src/sync/mutex.rs", "library/std/src/sync/mutex.rs"),
            ("/home/ana/acme/target/release/build/acme-0f1e2d/out/schema.rs", "schema.rs"),
            ("D:\\a\\acme\\login.rs", "login.rs"),
        ] {
            let said = read(panicked(&build(), built, 845, 17));
            assert_eq!(said.events, [Event::Panic { count: 1, at: Spot { file: Code(leaves.to_owned()), function: None, line: 845, column: 17 }, ago_ms: 0 }], "{built}");
        }
    }

    #[test]
    fn a_panic_is_kept_with_its_place_and_version_and_without_its_message() {
        let config = temp("hook");
        // The hook stays for the tests beside this one: theirs runs first, and then finds no folder to write in.
        keep_panics(&config, build());
        let line = line!() + 1;
        assert!(std::thread::spawn(|| panic!("no login for ana@acme.com")).join().is_err());
        let text = std::fs::read_to_string(config.join(format!("panics/crates-core-src-telemetry.rs-{line}.json"))).unwrap();
        assert!(!text.contains("acme"), "{text}");
        let mut kept: Value = serde_json::from_str(&text).unwrap();
        assert!(kept["faults"][0]["frames"][0]["column"].take().as_u64().unwrap() > 0);
        assert_eq!(kept["build"], json!({ "version": "0.18.17", "shell": "node", "os": "linux" }));
        assert_eq!(kept["faults"], json!([{ "name": "panic", "count": 1, "page": "", "ago_ms": 0, "frames": [{ "file": "crates/core/src/telemetry.rs", "function": "", "line": line, "column": null }] }]));
        std::fs::remove_dir_all(config).unwrap();
    }

    #[test]
    fn a_panic_in_a_loop_is_one_file_and_twenty_places_are_all_that_are_kept() {
        let config = temp("loop");
        let dir = config.join("panics");
        std::fs::create_dir(&dir).unwrap();
        for _ in 0..1000 {
            keep(&dir, &panicked(&build(), "crates/core/src/link.rs", 845, 17));
        }
        assert_eq!(files(&config), ["crates-core-src-link.rs-845.json"]);
        for line in 1..100 {
            keep(&dir, &panicked(&build(), "src/main.rs", line, 1));
        }
        std::fs::write(dir.join("crates-core-src-link.rs-845.json"), "").unwrap();
        keep(&dir, &panicked(&build(), "crates/core/src/link.rs", 845, 17));
        assert_eq!(files(&config).len(), 20);
        assert!(std::fs::read_to_string(dir.join("crates-core-src-link.rs-845.json")).unwrap().contains("845"), "a place already kept is written again in a full folder");
        std::fs::remove_dir_all(config).unwrap();
    }

    #[test]
    fn a_kept_panic_waits_for_an_answer_of_any_kind_and_says_how_old_it_is() {
        let config = temp("send");
        let dir = config.join("panics");
        std::fs::create_dir(&dir).unwrap();
        let heard = RefCell::new(vec![]);
        let send = |answer: Result<Value, &str>| {
            send_kept(&config, |call| {
                let HubCall::Telemetry { batch } = call else { panic!("not telemetry") };
                heard.borrow_mut().push(batch);
                answer.clone().map_err(str::to_owned)
            });
            (heard.take(), files(&config))
        };
        for unanswered in ["not connected to the hub", "the connection to the hub dropped", "the hub did not answer within 60 seconds"] {
            keep(&dir, &panicked(&build(), "src/main.rs", 1, 1));
            keep(&dir, &panicked(&build(), "src/main.rs", 2, 1));
            let (heard, kept) = send(Err(unanswered));
            assert_eq!((heard.len(), kept.len()), (1, 2), "{unanswered}");
        }

        let two_days = Duration::from_secs(2 * 24 * 60 * 60);
        std::fs::remove_file(dir.join("src-main.rs-2.json")).unwrap();
        std::fs::File::options().write(true).open(dir.join("src-main.rs-1.json")).unwrap().set_modified(SystemTime::now() - two_days).unwrap();
        let (heard, kept) = send(Ok(json!({ "state": "off" })));
        assert_eq!(kept, [""; 0]);
        assert_eq!((heard.len(), &heard[0].build), (1, &build()));
        let late = heard[0].faults[0].ago_ms - 172_800_000;
        assert!(late < 60_000, "{late} ms over two days");

        keep(&dir, &panicked(&build(), "src/main.rs", 1, 1));
        let (heard, kept) = send(Err("this hub runs pinned 0.18.17, which can't answer that: unknown variant `telemetry`"));
        assert_eq!((heard.len(), kept), (1, vec![]));

        std::fs::write(dir.join("src-main.rs-1.json"), "{\"build\":").unwrap();
        assert_eq!(send(Ok(Value::Null)), (vec![], vec![]), "a file that is no batch goes without a call");
        std::fs::remove_dir_all(config).unwrap();
    }

    #[test]
    fn the_build_is_a_release_and_a_known_system_or_nothing() {
        let from = |version: &str, os: &str| {
            let Origin { version, os, .. } = said(json!({ "build": { "version": version, "shell": "web", "os": os } })).from;
            (version.map(|v| v.0), os)
        };
        assert_eq!(from("0.18.17", "macos"), (Some("0.18.17".to_owned()), Some("macos")));
        assert_eq!(from("192.168.0.12", "ana-macbook"), (None, None));
        assert_eq!(from("0.18.x", ""), (None, None));
        assert_eq!(from("+1.2.3", "wsl"), (None, Some("wsl")));
    }
}

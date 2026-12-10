//! A conversation with `agy` that behaves as one of Claude Code's: its turns, the calls that need a
//! yes, the questions, the plan, its commands and its hooks.

use super::acp::{Agent, Answer, Incoming};
use super::failure::{self, Failure};
use super::flags::{Format, Mode};
use super::input::Input;
use super::keys::{Key, Keys, ESC_WAIT};
use super::kit::Kit;
use super::menu::{Again, Permission, Permitted, Plan, Planned, Questions};
use super::policy::{Said, Settings, Verdict};
use super::profile::{self, Profile};
use super::prompt::{self, reminder, Prompt};
use super::screen::{Line, Screen, DIM, ERROR};
use super::tools::{self, Call, Outcome};
use super::transcript::{self, Tokens, Transcript};
use super::trust::Trust;
use super::{tty, view};
use crate::claude_models::CLAUDE_EFFORT;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const TICK: Duration = Duration::from_millis(200);
const CONFIG_WAIT: Duration = Duration::from_secs(30);
/// A message with no word for this long is written, so the app shows it while a long call is made.
const QUIET: Duration = Duration::from_secs(1);
/// How long a turn nobody prompted is silent before it counts as over.
const WOKE_QUIET: Duration = Duration::from_secs(20);
const WOKE_QUIET_ONCE_COUNTED: Duration = Duration::from_millis(1500);
const CANCEL_WAIT: Duration = Duration::from_secs(15);
/// When Claude Code says that it waits.
const IDLE_NOTICE: Duration = Duration::from_secs(60);
/// What Claude Code calls its small model, which pinned asks for where a quick answer will do.
const LIGHT: &str = "haiku";
const LEAVE_WAIT: Duration = Duration::from_secs(2);
/// How long `agy` may take to refuse words sent into a turn, before they are shown as taken.
const REFUSAL_WAIT: Duration = Duration::from_millis(300);
const CUT_OFF: &str = "The turn ended before this call did.";
const REJECTED: &str = "The user doesn't want to proceed with this tool use. The tool use was rejected, so it did not run.";

pub enum Event {
    Agent(Incoming),
    Keys(Vec<u8>),
    /// The terminal is gone.
    Gone,
    /// The hooks of an event ran, for what waited for them.
    Hooked(Option<Stage>, Said),
}

/// What waits for the hooks that run, in the conversation and the turn of that number.
pub struct Stage {
    conversation: String,
    turn: u64,
    step: Step,
}

enum Step {
    /// The model is told what they say, in this turn or the next.
    Tell,
    Prompt(Prompt),
    Call { id: Value, call: Call },
    Permission { id: Value, call: Call, by_hook: bool },
    Elicitation { id: Value, menu: Questions },
    Stop,
    Compact(String),
}

pub enum Front {
    Terminal(Screen),
    /// Nobody is there to ask.
    Print(Format),
}

/// What the session waits on the user for.
enum Ask {
    /// A permission that a hook wants asked has no other answer than the user's.
    Permission { id: Value, call: Call, menu: Permission, by_hook: bool },
    Questions { id: Value, menu: Questions },
    /// The call under which the transcript holds the plan.
    Plan { call: Call, menu: Plan },
}

struct Typed {
    at: Instant,
    text: String,
    /// The transcript has it, from when it went into the turn before.
    logged: bool,
}

impl Typed {
    fn now(text: String) -> Typed {
        Typed { at: Instant::now(), text, logged: false }
    }
}

/// A prompt `agy` has not answered.
enum Sent {
    /// The one that the turn is for.
    Turn,
    /// Words the user typed while it ran, until they are in the transcript.
    Words { typed: Instant, prompt: Prompt, at: Instant, logged: bool },
    /// What a hook said while it ran.
    Note(String),
}

struct Turn {
    number: u64,
    began: Instant,
    outstanding: BTreeMap<u64, Sent>,
    /// How `agy` answered the last prompt it did not refuse.
    answer: Option<Answer>,
    /// The message and the thought that stream in, as far as they are not in the transcript.
    text: String,
    thought: String,
    heard: Instant,
    last_text: String,
    said: bool,
    /// What `agy` told of an error. The model's own words when it goes on or no error is logged.
    error: Option<String>,
    calls: Vec<Call>,
    /// What a call is answered with, where `agy` does not say it.
    answers: HashMap<String, Outcome>,
    tokens: Tokens,
    /// A call was refused, which ends `agy`'s turn, and why, which starts it again.
    refused: Option<String>,
    plan: Option<PathBuf>,
    unjudged: HashSet<String>,
    stopped: Option<Instant>,
    /// Why it was, where the user did not do it.
    barred: Option<String>,
    /// Background work ended and woke the agent, so no prompt's answer will end the turn.
    woke: bool,
    /// The context was counted since the last message.
    counted: bool,
    awaits_hooks: bool,
    /// A Stop hook kept it going.
    kept: bool,
    compacts: bool,
}

impl Turn {
    fn new() -> Turn {
        static TURNS: AtomicU64 = AtomicU64::new(0);
        Turn {
            number: TURNS.fetch_add(1, Ordering::Relaxed),
            began: Instant::now(),
            outstanding: BTreeMap::new(),
            answer: None,
            text: String::new(),
            thought: String::new(),
            heard: Instant::now(),
            last_text: String::new(),
            said: false,
            error: None,
            calls: vec![],
            answers: HashMap::new(),
            tokens: Tokens::default(),
            refused: None,
            plan: None,
            unjudged: HashSet::new(),
            stopped: None,
            barred: None,
            woke: false,
            counted: false,
            awaits_hooks: false,
            kept: false,
            compacts: false,
        }
    }

    fn takes_words(&self) -> bool {
        !self.awaits_hooks && !self.compacts && self.stopped.is_none() && self.refused.is_none()
    }

    /// The agent did something that is not in the transcript yet.
    fn works(&self) -> bool {
        self.error.is_some() || !(self.text.is_empty() && self.thought.is_empty() && self.calls.is_empty())
    }

    /// Adds to the message that streams in.
    fn says(&mut self, text: &str) {
        if std::mem::take(&mut self.said) {
            self.last_text.clear();
        }
        let text = if self.last_text.is_empty() { text.trim_start_matches('\n') } else { text };
        self.last_text.push_str(text);
        self.text.push_str(text);
    }

    fn had_no_error(&mut self) {
        if let Some(text) = self.error.take() {
            self.says(&text);
        }
    }
}

pub struct Start {
    pub profile: Profile,
    /// Whose `projects` folder the transcript goes to.
    pub keeps: PathBuf,
    pub cwd: PathBuf,
    /// The folders besides `cwd` that the pictures a prompt names may come from.
    pub folders: Vec<PathBuf>,
    pub trust: Trust,
    pub settings: Settings,
    pub kit: Kit,
    pub mode: Mode,
    /// Started with `--dangerously-skip-permissions`, so the user may turn the mode back on.
    pub bypass: bool,
    pub name: Option<String>,
    pub resume: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

pub struct Session {
    agent: Agent,
    events: Sender<Event>,
    hooks: Sender<Box<dyn FnOnce() + Send>>,
    profile: Profile,
    keeps: PathBuf,
    cwd: PathBuf,
    /// The folders the pictures a prompt names may come from: `cwd` and those pinned gives.
    folders: Vec<PathBuf>,
    trust: Trust,
    settings: Arc<Settings>,
    kit: Kit,
    servers: Vec<String>,
    /// The commands `agy` runs itself.
    own: Vec<String>,
    front: Front,
    keys: Keys,
    input: Input,
    /// Lines for the terminal that are finished.
    done: Vec<Line>,
    region: Vec<Line>,
    /// A line over the prompt until the next one is sent.
    notice: Option<Line>,
    log: Transcript,
    /// The conversation's id, which the app knows, and `agy`'s own.
    id: String,
    acp: String,
    /// The transcript has its first lines.
    logged: bool,
    name: Option<String>,
    /// The `session/new` answer, with the options as they are now.
    config: Value,
    mode: Mode,
    bypass: bool,
    /// What the user does not want to be asked about again.
    remembered: Vec<Again>,
    turn: Option<Turn>,
    asks: VecDeque<Ask>,
    queued: VecDeque<Typed>,
    /// What the model is told with the next prompt.
    context: Vec<String>,
    /// The background commands that run, by call.
    background: HashMap<String, Call>,
    /// The subagents' transcripts, and the calls that started one no tool call came from yet.
    children: HashMap<String, Transcript>,
    agents: VecDeque<Call>,
    /// The tokens in the context.
    used: u64,
    /// What was said before, for an `agy` that does not have it.
    history: Option<String>,
    /// Since when it waits, until it said so.
    idle: Option<Instant>,
    failed: bool,
    /// When Ctrl-C was last pressed on an empty prompt, which the second press leaves.
    leaving: Option<Instant>,
    over: Option<i32>,
}

impl Session {
    /// Opens the conversation `start` names, or a new one.
    pub fn open(agent: Agent, start: Start, front: Front, events: Sender<Event>) -> Result<Session, String> {
        let Start { profile, keeps, cwd, folders, trust, settings, kit, mode, bypass, name, resume, model, effort } = start;
        let params = |session: Option<&str>| {
            let mut params = json!({ "cwd": cwd, "mcpServers": kit.servers, "_meta": { "antigravity": { "systemPrompt": { "append": kit.system() } } } });
            if let Some(session) = session {
                params["sessionId"] = json!(session);
            }
            params
        };
        let fresh = || agent.call("session/new", params(None), CONFIG_WAIT).map_err(|e| profile::auth_error(e).to_string());
        let mut history = None;
        let source = if resume.is_some() { "resume" } else { "startup" };
        let (id, acp, config, mut log) = match resume {
            None => {
                let config = fresh()?;
                let acp = config["sessionId"].as_str().ok_or("Antigravity opened no session.")?.to_owned();
                let log = Transcript::open(&keeps, &cwd, &acp);
                (acp.clone(), acp, config, log)
            }
            Some(id) => {
                let log = Transcript::open(&keeps, &cwd, &id);
                if !log.file().is_file() {
                    return Err(format!("No conversation found with session ID: {id}"));
                }
                let kept = match log.agent_session().map(|acp| (agent.call("session/resume", params(Some(&acp)), CONFIG_WAIT), acp)) {
                    Some((Ok(config), acp)) => Some((config, acp)),
                    Some((Err(e), _)) if e.unanswered() => return Err(e.message),
                    _ => None,
                };
                let (config, acp) = match kept {
                    Some(kept) => kept,
                    None => {
                        let config = fresh()?;
                        history = Some(log.history()).filter(|h| !h.is_empty());
                        let acp = config["sessionId"].as_str().ok_or("Antigravity opened no session.")?.to_owned();
                        (config, acp)
                    }
                };
                (id, acp, config, log)
            }
        };
        profile.save_models(&config);
        if matches!(front, Front::Print(Format::Stream)) {
            log.mirror();
        }
        let logged = log.agent_session().as_deref() == Some(acp.as_str());
        let (hooks, jobs) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
        std::thread::spawn(move || jobs.into_iter().for_each(|job| job()));
        let mut session = Session {
            agent,
            events,
            hooks,
            servers: kit.server_names(),
            settings: Arc::new(settings),
            own: vec![],
            front,
            keys: Keys::default(),
            input: Input::default(),
            done: vec![],
            region: vec![],
            notice: None,
            log,
            id,
            acp,
            logged,
            name,
            config,
            mode,
            bypass,
            remembered: vec![],
            turn: None,
            asks: VecDeque::new(),
            queued: VecDeque::new(),
            context: vec![],
            background: HashMap::new(),
            children: HashMap::new(),
            agents: VecDeque::new(),
            used: 0,
            history,
            idle: Some(Instant::now()),
            failed: false,
            leaving: None,
            over: None,
            profile,
            keeps,
            folders: std::iter::once(cwd.clone()).chain(folders).collect(),
            cwd,
            trust,
            kit,
        };
        session.set_agent_mode();
        let model = model.map(|model| if model == LIGHT { session.light_model().unwrap_or(model) } else { model });
        // agy keeps what the last prompt ran with, and starts a copy at its defaults.
        let (kept_model, kept_effort) = session.log.chosen();
        let still_offered = |model: &String| profile::option(&session.config, "model")["options"].as_array().into_iter().flatten().any(|o| o["value"] == model.as_str());
        let model = model.or(kept_model.filter(still_offered));
        let effort = effort.or(kept_effort);
        for (id, value, what) in [("model", model, "model"), ("thought_level", effort, "effort level")] {
            let option = profile::option(&session.config, id);
            let Some(value) = value.filter(|value| option["currentValue"] != value.as_str() && (id == "model" || !option.is_null())) else { continue };
            match session.set_option(id, &value, what) {
                Err(why) if matches!(session.front, Front::Print(_)) => return Err(why),
                Err(why) => session.done.push(Line::of(why, ERROR)),
                Ok(_) => {}
            }
        }
        session.greet();
        session.hook("SessionStart", json!({ "source": source, "model": session.model() }), Some(Step::Tell));
        Ok(session)
    }

    fn greet(&mut self) {
        self.done.push(Line::from("Antigravity").and(format!(" · {} · {}", self.model_name(), self.cwd.display()), DIM));
        if let Front::Print(Format::Stream) = self.front {
            println!("{}", json!({ "type": "system", "subtype": "init", "session_id": self.id, "cwd": self.cwd, "model": self.model(), "permissionMode": self.mode.name() }));
        }
    }

    /// Runs until it ends, from `first` on, and returns the exit code.
    pub fn run(mut self, events: Receiver<Event>, first: Option<String>) -> i32 {
        if let Some(text) = first {
            self.enter(text);
        }
        let code = loop {
            self.draw();
            match events.recv_timeout(if self.keys.pending() { ESC_WAIT } else { TICK }) {
                Ok(event) => self.on(event),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break 1,
            }
            events.try_iter().for_each(|event| self.on(event));
            if let Some(key) = self.keys.settle(Instant::now()) {
                self.key(key);
            }
            self.tick(Instant::now());
            if let Some(code) = self.over {
                break code;
            }
        };
        self.draw();
        code
    }

    fn on(&mut self, event: Event) {
        match event {
            Event::Agent(Incoming::Update(update)) => self.update(&update),
            Event::Agent(Incoming::Request { id, method, params }) => self.asked(id, &method, &params),
            Event::Agent(Incoming::Response { id, result }) => self.answered(id, result),
            Event::Agent(Incoming::Closed) => self.lost(),
            Event::Keys(bytes) => {
                for key in self.keys.feed(&bytes) {
                    self.key(key);
                }
            }
            Event::Gone => self.over = self.over.or(Some(0)),
            Event::Hooked(stage, said) => self.hooked(stage, said),
        }
    }

    fn tick(&mut self, now: Instant) {
        let waits = self.idle.is_some_and(|since| now - since > IDLE_NOTICE);
        if waits && self.turn.is_none() {
            self.idle = None;
            self.notify("idle_prompt", "Antigravity is waiting for your input");
        }
        self.take_for_said(|at| now - at > REFUSAL_WAIT);
        let Some(turn) = &mut self.turn else { return };
        let silent = now - turn.heard;
        // With no prompt left to answer, agy just falls silent.
        let fell_silent = turn.outstanding.is_empty() && !turn.awaits_hooks && silent > QUIET;
        if turn.stopped.is_some_and(|at| fell_silent || now - at > CANCEL_WAIT) {
            return self.interrupted();
        }
        let ends = |c: char| !c.is_alphanumeric() && !matches!(c, ' ' | ',' | '(' | '-');
        let in_code = turn.text.lines().filter(|l| l.trim_start().starts_with("```")).count() % 2 == 1;
        if silent > QUIET && turn.text.ends_with(ends) && !in_code {
            self.flush();
        }
        let Some(turn) = self.turn.as_ref().filter(|t| !t.awaits_hooks && t.stopped.is_none() && t.unjudged.is_empty() && self.asks.is_empty()) else { return };
        // agy never answers a prompt that joined a model call which then failed.
        if silent > QUIET && (turn.woke || !turn.outstanding.is_empty()) && self.broke() {
            return self.fail(None, false);
        }
        if turn.woke && turn.calls.is_empty() && silent > if turn.counted { WOKE_QUIET_ONCE_COUNTED } else { WOKE_QUIET } {
            self.completed();
        }
    }

    fn key(&mut self, key: Key) {
        if let Some(ask) = self.asks.front_mut() {
            match ask {
                Ask::Permission { menu, .. } => {
                    if let Some(said) = menu.key(&key) {
                        self.permitted(said);
                    }
                }
                Ask::Questions { menu, .. } => {
                    if let Some(form) = menu.key(&key) {
                        self.replied(form);
                    }
                }
                Ask::Plan { menu, .. } => {
                    if let Some(said) = menu.key(&key) {
                        self.planned(said);
                    }
                }
            }
            return;
        }
        match key {
            Key::Esc if self.turn.is_some() => self.stop(None),
            Key::Ctrl('c') if self.turn.is_some() => self.stop(None),
            Key::Ctrl('c' | 'd') if self.input.is_empty() => {
                if self.leaving.replace(Instant::now()).is_some_and(|at| at.elapsed() < LEAVE_WAIT) {
                    self.over = Some(0);
                }
                self.notice = Some(Line::of("  Press the same key again to exit", DIM));
            }
            Key::Esc | Key::Ctrl('c') => self.input.clear(),
            Key::BackTab => self.next_mode(),
            key => {
                if let Some(text) = self.input.key(key) {
                    self.enter(text);
                }
            }
        }
    }

    /// A prompt or a command: it starts a turn, goes into the one that runs, or waits for its end.
    fn enter(&mut self, text: String) {
        self.queued.push_back(Typed::now(text));
        self.take_queued();
    }

    fn take_queued(&mut self) {
        while let Some(next) = self.queued.front() {
            let into_turn = match &self.turn {
                None => false,
                Some(_) if prompt::command(&next.text).is_none() && self.takes_words() => true,
                Some(_) => return,
            };
            match self.queued.pop_front() {
                Some(typed) if into_turn => self.steer(typed),
                Some(typed) => self.begin(typed.text),
                None => return,
            }
        }
    }

    /// Whether `agy` takes words for the turn now. Those that come too late start a turn of their own.
    fn takes_words(&self) -> bool {
        self.asks.is_empty() && self.turn.as_ref().is_some_and(Turn::takes_words) && self.trust.admits(&self.cwd).is_ok()
    }

    fn begin(&mut self, text: String) {
        self.failed = false;
        self.done.extend(self.notice.take());
        self.done.extend(view::prompt(&text));
        let text = match prompt::command(&text) {
            Some((name, args)) => match self.command(name, args) {
                Some(prompt) => prompt,
                None => return,
            },
            None => text,
        };
        let prompt = Prompt::read(text, &self.kit, &self.folders);
        self.turn = Some(Turn { awaits_hooks: true, ..Turn::new() });
        let typed = json!({ "prompt": prompt.typed });
        self.hook("UserPromptSubmit", typed, Some(Step::Prompt(prompt)));
    }

    /// Sends what the user typed while the agent works.
    fn steer(&mut self, Typed { at: typed, text, logged }: Typed) {
        let prompt = Prompt::read(text, &self.kit, &self.folders);
        self.send(prompt.blocks(&[]), Sent::Words { typed, prompt, at: Instant::now(), logged });
    }

    /// Writes the words sent into the turn at a time that `settled`, as `agy` did not refuse them.
    fn take_for_said(&mut self, settled: impl Fn(Instant) -> bool) {
        let mut said = vec![];
        for sent in self.turn.iter_mut().flat_map(|t| t.outstanding.values_mut()) {
            if let Sent::Words { prompt, at, logged: logged @ false, .. } = sent {
                if settled(*at) {
                    *logged = true;
                    said.push((prompt.typed.clone(), prompt.shown.clone()));
                }
            }
        }
        said.iter().for_each(|(typed, shown)| self.write_words(typed, shown));
    }

    fn write_words(&mut self, typed: &str, shown: &str) {
        self.flush();
        self.done.extend(view::prompt(typed));
        self.log.steer(shown);
    }

    fn send(&mut self, blocks: Value, sent: Sent) {
        let id = self.agent.start("session/prompt", json!({ "sessionId": self.acp, "prompt": blocks }));
        let turn = self.turn.get_or_insert_with(Turn::new);
        turn.outstanding.insert(id, sent);
        (turn.woke, turn.heard) = (false, Instant::now());
        turn.said |= turn.outstanding.len() == 1;
    }

    /// Sends what the turn is for.
    fn prompt(&mut self, blocks: Value) {
        if self.admitted() {
            self.send(blocks, Sent::Turn);
        }
    }

    /// Whether the turn may go on. It ends where the project came to have things that run without a
    /// question, which `agy` reads with each prompt.
    fn admitted(&mut self) -> bool {
        let Err(text) = self.trust.admits(&self.cwd) else { return true };
        self.fail_with(Failure { text, limit: false, resets: None });
        false
    }

    /// Goes on with the turn by itself, for what the user did not type.
    fn go_on(&mut self, text: &str) {
        self.log.note(text);
        self.prompt(json!([{ "type": "text", "text": reminder(text) }]));
    }

    /// Tells the agent at work what waits for the next prompt.
    fn tell(&mut self) {
        if !self.context.is_empty() && self.takes_words() {
            let text = std::mem::take(&mut self.context).join("\n\n");
            self.log.note(&text);
            self.send(json!([{ "type": "text", "text": reminder(&text) }]), Sent::Note(text));
        }
    }

    /// Writes what ties the transcript to the conversation, once there is something to keep.
    fn opened(&mut self) {
        if std::mem::replace(&mut self.logged, true) {
            return;
        }
        self.log.set_agent_session(&self.acp, &self.model(), self.effort().as_deref());
        if let Some(name) = self.name.take() {
            self.log.title("custom-title", &name);
        }
        let model = self.model_name();
        self.log.model(&model);
    }

    /// Runs a command of the session's own, or returns the prompt it stands for.
    fn command(&mut self, name: &str, args: &str) -> Option<String> {
        let said = match name {
            "exit" | "quit" => {
                self.over = Some(0);
                return None;
            }
            "clear" => self.clear(),
            "compact" => {
                self.turn = Some(Turn { awaits_hooks: true, compacts: true, ..Turn::new() });
                self.hook("PreCompact", json!({ "trigger": "manual", "custom_instructions": args }), Some(Step::Compact(args.to_owned())));
                return None;
            }
            "model" => self.set_option("model", args, "model").unwrap_or_else(|why| why),
            "effort" => self.set_option("thought_level", args, "effort level").unwrap_or_else(|why| why),
            "plan" => {
                self.set_mode(Mode::Plan);
                if !args.is_empty() {
                    return Some(args.to_owned());
                }
                "Enabled plan mode".into()
            }
            "rename" if !args.is_empty() => {
                self.opened();
                self.log.title("custom-title", args);
                format!("Session renamed to: {args}")
            }
            "reload-skills" => {
                let told = self.kit.reload(&self.profile.home, &self.cwd).map(|skills| format!("The skills changed. {skills}"));
                self.context.extend(told);
                Arc::make_mut(&mut self.settings).read_freely(self.kit.skill_dirs());
                format!("Reloaded skills: {}", self.kit.skill_names())
            }
            _ if self.own.iter().any(|own| own == name) || self.kit.commands.iter().any(|f| f.command.name == name) => return Some(format!("/{name} {args}").trim_end().to_owned()),
            _ => format!("Unknown command: /{name}"),
        };
        self.opened();
        self.log.command(&format!("/{name} {args}"), &said);
        self.done.extend(view::note(&said, DIM));
        if matches!(self.front, Front::Print(_)) {
            self.finish(Turn { last_text: said, ..Turn::new() });
        }
        None
    }

    fn clear(&mut self) -> String {
        if let Err(why) = self.trust.admits(&self.cwd) {
            return why;
        }
        let params = json!({ "cwd": self.cwd, "mcpServers": self.kit.servers, "_meta": { "antigravity": { "systemPrompt": { "append": self.kit.system() } } } });
        let config = match self.agent.call("session/new", params, CONFIG_WAIT) {
            Ok(config) => config,
            Err(e) => return format!("Could not start a new conversation: {}", e.message),
        };
        let (model, effort) = (self.model(), self.effort());
        self.agent.notify("session/close", json!({ "sessionId": self.acp }));
        self.acp = config["sessionId"].as_str().unwrap_or_default().to_owned();
        self.id = self.acp.clone();
        self.log = Transcript::open(&self.keeps, &self.cwd, &self.id);
        (self.config, self.logged, self.used, self.history) = (config, false, 0, None);
        self.background.clear();
        self.children.clear();
        self.agents.clear();
        self.context.clear();
        self.remembered.clear();
        // A new conversation starts on the account's own choice of both.
        let _ = self.set_option("model", &model, "model");
        effort.map(|effort| self.set_option("thought_level", &effort, "effort level"));
        self.set_agent_mode();
        self.hook("SessionStart", json!({ "source": "clear", "model": self.model() }), Some(Step::Tell));
        "Started a new conversation".into()
    }

    /// Cancels what runs and answers what waits, for the user or because the turn is `barred`.
    fn stop(&mut self, barred: Option<String>) {
        let Some(turn) = self.turn.as_mut().filter(|t| t.stopped.is_none()) else { return };
        let now = Instant::now();
        (turn.stopped, turn.heard, turn.barred) = (Some(now), now, barred);
        self.withdraw();
        self.agent.notify("session/cancel", json!({ "sessionId": self.acp }));
    }

    /// Takes back what waits for the user.
    fn withdraw(&mut self) {
        for ask in std::mem::take(&mut self.asks) {
            match ask {
                Ask::Permission { id, .. } => self.agent.reply(&id, json!({ "outcome": { "outcome": "cancelled" } })),
                Ask::Questions { id, .. } => self.agent.reply(&id, json!({ "action": "cancel" })),
                Ask::Plan { call, .. } => self.log.result(&call, &Outcome { text: CUT_OFF.into(), error: true }),
            }
        }
    }

    fn update(&mut self, update: &Value) {
        let text = update["content"]["text"].as_str().unwrap_or_default();
        match update["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" if !text.is_empty() => {
                self.agent_works();
                if !self.turn().thought.is_empty() {
                    self.flush();
                }
                let turn = self.turn();
                match text.starts_with(failure::SAID) {
                    true => turn.error = Some(text.to_owned()),
                    false => turn.says(text),
                }
                turn.counted = false;
            }
            "agent_thought_chunk" if !text.is_empty() => {
                self.agent_works();
                if !self.turn().text.is_empty() {
                    self.flush();
                }
                let turn = self.turn();
                turn.thought.push_str(text);
                turn.said = true;
            }
            "tool_call" | "tool_call_update" => self.tool(update),
            "usage_update" => {
                self.used = update["used"].as_u64().unwrap_or(self.used);
                if let Some(turn) = &mut self.turn {
                    turn.counted = true;
                }
            }
            "config_option_update" => self.config["configOptions"] = update["configOptions"].clone(),
            "session_info_update" => {
                if let Some(title) = update["title"].as_str().filter(|t| !t.trim().is_empty() && self.logged) {
                    self.log.title("ai-title", title.trim());
                }
            }
            "available_commands_update" => {
                self.own = update["availableCommands"].as_array().into_iter().flatten().filter_map(|c| Some(c["name"].as_str()?.trim_start_matches('/').to_owned())).collect();
            }
            _ => {}
        }
    }

    fn agent_works(&mut self) {
        if self.turn.is_none() {
            self.woke();
        }
        let turn = self.turn();
        turn.had_no_error();
        turn.heard = Instant::now();
        self.leave_running();
    }

    /// The agent works with no prompt, as a background command ended.
    fn woke(&mut self) {
        self.turn().woke = true;
        self.hook("UserPromptSubmit", json!({ "prompt": "<task-notification>" }), None);
    }

    /// The turn, or one that nobody prompted.
    fn turn(&mut self) -> &mut Turn {
        self.turn.get_or_insert_with(|| Turn { woke: true, ..Turn::new() })
    }

    fn tool(&mut self, update: &Value) {
        let mut call = Call::of(update, &self.servers);
        let ended = matches!(update["status"].as_str(), Some("completed" | "failed"));
        if let Some(call) = self.background.get(&call.id).cloned() {
            if ended {
                self.background.remove(&call.id);
                self.log.finished(&call, &tools::outcome(update, &call));
                self.look_again();
            }
            return;
        }
        let known = self.turn.as_ref().and_then(|t| t.calls.iter().find(|c| c.id == call.id));
        if let Some(known) = known {
            call = known.clone();
        } else if update["sessionUpdate"] == "tool_call" {
            self.agent_works();
            self.flush();
            self.called(&call, update);
        } else {
            return;
        }
        if ended {
            let said = self.turn().answers.remove(&call.id).unwrap_or_else(|| tools::outcome(update, &call));
            self.turn().calls.retain(|c| c.id != call.id);
            self.done.extend(view::outcome(&said));
            self.log_of(&call).result(&call, &said);
            if !said.error {
                let used = json!({ "tool_name": call.name, "tool_input": call.input, "tool_use_id": call.id, "tool_response": said.text });
                self.hook("PostToolUse", used, Some(Step::Tell));
            }
            self.look_again();
        }
        self.turn().heard = Instant::now();
    }

    /// Stops the turn where a call brought things that run without a question, which `agy` also reads
    /// with each subagent it starts.
    fn look_again(&mut self) {
        if let Err(why) = self.trust.admits(&self.cwd) {
            self.stop(Some(why));
        }
    }

    fn called(&mut self, call: &Call, update: &Value) {
        let model = self.model();
        self.log_of(call).call(call, &model);
        self.done.extend(view::call(call));
        if call.name == "Agent" {
            self.agents.push_back(call.clone());
        }
        let raw = &update["rawInput"];
        let turn = self.turn();
        if raw["ArtifactMetadata"]["RequestFeedback"] == true {
            turn.plan = call.file().map(PathBuf::from);
        }
        turn.calls.push(call.clone());
        turn.said = true;
    }

    /// The transcript a call belongs in: this session's, or the one of the subagent that made it.
    fn log_of(&mut self, call: &Call) -> &mut Transcript {
        let Some(agent) = &call.agent else { return &mut self.log };
        if !self.children.contains_key(agent) {
            let by = self.agents.pop_front();
            let child = self.log.subagent(agent, by.as_ref().map_or("", |c| &c.id), by.as_ref().map(|c| &c.input));
            self.children.insert(agent.clone(), child);
        }
        self.children.get_mut(agent).unwrap_or(&mut self.log)
    }

    /// The agent goes on while a background command runs, so that command's call is answered.
    fn leave_running(&mut self) {
        self.leave(|call| call.input["run_in_background"] == true);
    }

    fn leave(&mut self, runs_on: impl Fn(&Call) -> bool) {
        let Some(turn) = &mut self.turn else { return };
        let (left, calls) = std::mem::take(&mut turn.calls).into_iter().partition(|c| c.agent.is_none() && runs_on(c) && !turn.unjudged.contains(&c.id));
        turn.calls = calls;
        let left: Vec<Call> = left;
        for call in left {
            self.log.started_background(&call);
            self.done.extend(view::note("Running in the background", DIM));
            self.background.insert(call.id.clone(), call);
        }
    }

    /// Writes the message or the thought that streamed in.
    fn flush(&mut self) {
        let model = self.model();
        let Some(turn) = &mut self.turn else { return };
        let (text, thought) = (std::mem::take(&mut turn.text), std::mem::take(&mut turn.thought));
        if !thought.trim().is_empty() {
            self.log.thought(thought.trim(), &model);
        }
        if !text.trim().is_empty() {
            self.log.text(text.trim_end(), &model);
            self.done.extend(view::message(&text));
        }
    }

    fn asked(&mut self, id: Value, method: &str, params: &Value) {
        match method {
            "session/request_permission" => {
                let call = Call::of(&params["toolCall"], &self.servers);
                if self.turn.as_ref().is_some_and(|t| t.stopped.is_some()) {
                    return self.agent.reply(&id, json!({ "outcome": { "outcome": "cancelled" } }));
                }
                if self.turn.is_none() {
                    self.agent_works();
                }
                self.turn().unjudged.insert(call.id.clone());
                let input = json!({ "tool_name": call.name, "tool_input": call.input, "tool_use_id": call.id });
                let (settings, payload, events) = (self.settings.clone(), self.payload("PreToolUse", input), self.events.clone());
                let stage = self.stage(Step::Call { id, call });
                std::thread::spawn(move || {
                    let said = settings.run("PreToolUse", &payload);
                    let _ = events.send(Event::Hooked(Some(stage), said));
                });
            }
            "elicitation/create" if self.turn.as_ref().is_none_or(|t| t.stopped.is_some()) => self.agent.reply(&id, json!({ "action": "cancel" })),
            "elicitation/create" => match Questions::of(&params["requestedSchema"]) {
                Some(menu) if self.settings.has_hook_for("PreToolUse", "AskUserQuestion") => {
                    let input = json!({ "tool_name": "AskUserQuestion", "tool_input": menu.to_claude_input() });
                    let (settings, payload, events) = (self.settings.clone(), self.payload("PreToolUse", input), self.events.clone());
                    let stage = self.stage(Step::Elicitation { id, menu });
                    std::thread::spawn(move || {
                        let said = settings.run("PreToolUse", &payload);
                        let _ = events.send(Event::Hooked(Some(stage), said));
                    });
                }
                Some(menu) if matches!(self.front, Front::Terminal(_)) => self.ask(Ask::Questions { id, menu }),
                _ => self.agent.reply(&id, json!({ "action": "decline" })),
            },
            _ => self.agent.refuse(&id, method),
        }
    }

    fn answered(&mut self, id: u64, result: Answer) {
        let Some(turn) = &mut self.turn else { return };
        // Words that came as a question opened are refused, and go out once it is answered.
        match (turn.outstanding.remove(&id), result) {
            (None, _) => return,
            (Some(Sent::Words { typed, prompt, logged, .. }), Err(_)) if turn.stopped.is_none() => {
                let at = self.queued.partition_point(|q| q.at < typed);
                self.queued.insert(at, Typed { at: typed, text: prompt.typed, logged });
            }
            (Some(Sent::Note(text)), Err(_)) => self.context.push(text),
            (Some(sent), result) => {
                if let Ok(answer) = &result {
                    turn.tokens += Tokens::of(&answer["usage"]);
                }
                turn.answer = Some(result);
                if let Sent::Words { prompt, logged: false, .. } = sent {
                    self.write_words(&prompt.typed, &prompt.shown);
                }
            }
        }
        let turn = self.turn();
        if !turn.outstanding.is_empty() {
            return;
        }
        let (stopped, compacts, answer) = (turn.stopped.is_some(), turn.compacts, turn.answer.take());
        let refused = matches!(&answer, Some(Ok(answer)) if answer["stopReason"] == "refusal");
        match answer {
            _ if stopped => self.interrupted(),
            Some(Ok(answer)) if answer["stopReason"] == "cancelled" => self.interrupted(),
            // A turn with no tokens counted is a request that failed.
            Some(Ok(answer)) if refused || self.broke() || !(compacts || answer["usage"].is_object()) => self.fail(None, refused),
            Some(Ok(_)) if compacts => self.compacted(),
            Some(Err(e)) => self.fail(Some(e.message), false),
            _ => self.completed(),
        }
    }

    /// Whether the turn's last model call failed, which `agy` tells and then answers as any other
    /// turn. A step with an error alone may be one it tries again.
    fn broke(&self) -> bool {
        self.turn.as_ref().is_some_and(|t| t.refused.is_none() && t.error.is_some()) && failure::logged(&self.profile.session_log(&self.acp)).is_some()
    }

    fn lost(&mut self) {
        self.over = Some(1);
        if self.turn.is_some() {
            self.fail(Some("Antigravity's process ended.".into()), false);
        }
        self.done.extend(view::note("Antigravity's process ended. Open the session again to go on.", ERROR));
    }

    /// `agy`'s turn ended, which ends the session's unless something is left to answer.
    fn completed(&mut self) {
        self.leave(|call| call.name == "Bash");
        let turn = self.turn();
        turn.had_no_error();
        if let Some(reason) = turn.refused.take() {
            self.flush();
            return self.go_on(&reason);
        }
        if let Some(plan) = turn.plan.take().filter(|_| self.mode == Mode::Plan) {
            if let Ok(plan) = std::fs::read_to_string(self.cwd.join(plan)) {
                return self.show_plan(plan);
            }
        }
        self.close_turn();
        let turn = self.turn();
        (turn.awaits_hooks, turn.said) = (true, true);
        let extra = json!({ "stop_hook_active": turn.kept, "last_assistant_message": turn.last_text.trim_end() });
        self.hook("Stop", extra, Some(Step::Stop));
    }

    /// Writes the turn's last message and its tokens, and ends its calls and its subagents.
    fn close_turn(&mut self) {
        self.take_for_said(|_| true);
        let (model, used) = (self.model(), self.used);
        for call in self.turn.as_mut().map(|t| std::mem::take(&mut t.calls)).unwrap_or_default() {
            self.log_of(&call).result(&call, &Outcome { text: CUT_OFF.into(), error: true });
        }
        let Some(turn) = &mut self.turn else { return };
        let (text, thought, tokens) = (std::mem::take(&mut turn.text), std::mem::take(&mut turn.thought), std::mem::take(&mut turn.tokens));
        if !thought.trim().is_empty() {
            self.log.thought(thought.trim(), &model);
        }
        if !text.trim().is_empty() {
            self.done.extend(view::message(&text));
        }
        self.log.end(text.trim_end(), &model, tokens, used);
        for (_, mut child) in self.children.drain() {
            child.end("", &model, Tokens::default(), 0);
        }
        self.agents.clear();
    }

    fn interrupted(&mut self) {
        if let Some(text) = self.turn.as_mut().and_then(|t| t.barred.take()) {
            return self.fail_with(Failure { text, limit: false, resets: None });
        }
        self.take_for_said(|_| true);
        self.turn.iter_mut().for_each(Turn::had_no_error);
        self.flush();
        let Some(mut turn) = self.turn.take() else { return };
        for call in std::mem::take(&mut turn.calls) {
            let unanswered = if turn.unjudged.contains(&call.id) { REJECTED } else { CUT_OFF };
            let said = turn.answers.remove(&call.id).unwrap_or_else(|| Outcome { text: unanswered.into(), error: true });
            self.log_of(&call).result(&call, &said);
        }
        let (model, used) = (self.model(), self.used);
        if turn.tokens != Tokens::default() {
            self.log.end("", &model, turn.tokens, used);
        }
        self.opened();
        for log in std::iter::once(&mut self.log).chain(self.children.values_mut()) {
            log.user("[Request interrupted by user]", &[]);
        }
        self.children.clear();
        self.notice = Some(Line::of("  ⎿  Interrupted · What should Antigravity do instead?", ERROR));
        self.finish(turn);
    }

    /// The turn ended in an error. `why` is what is known of it beyond `agy`'s own log.
    fn fail(&mut self, why: Option<String>, refused: bool) {
        let said = self.turn().error.take();
        let logged = failure::logged(&self.profile.session_log(&self.acp));
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        self.fail_with(failure::of(&logged.or(why).or(said).unwrap_or_default(), refused, now));
    }

    fn fail_with(&mut self, failure: Failure) {
        self.withdraw();
        // agy's commands run on, unless it was told to stop them or is gone too.
        if self.over.is_none() && self.turn.as_ref().is_some_and(|t| t.stopped.is_none()) {
            self.leave(|call| call.name == "Bash");
        }
        self.close_turn();
        let model = self.model();
        self.log.error(&failure, &model);
        self.done.extend(view::note(&failure.text, ERROR));
        self.failed = true;
        let error = if failure.limit { "rate_limit" } else { "unknown" };
        self.hook("StopFailure", json!({ "error": error, "error_details": failure.text, "last_assistant_message": failure.text }), None);
        if let Some(turn) = self.turn.take() {
            self.finish(Turn { last_text: failure.text, ..turn });
        }
    }

    fn compacted(&mut self) {
        self.hook("PostCompact", json!({ "trigger": "manual" }), None);
        self.hook("SessionStart", json!({ "source": "compact", "model": self.model() }), Some(Step::Tell));
        self.log.compacted(self.used, 0);
        self.done.extend(view::note("Compacted", DIM));
        if let Some(turn) = self.turn.take() {
            self.finish(Turn { last_text: "Compacted".into(), ..turn });
        }
    }

    /// Nothing runs: the session waits for the user, or goes on with what they typed meanwhile.
    fn finish(&mut self, turn: Turn) {
        self.idle = Some(Instant::now());
        if let (Front::Print(format), true) = (&self.front, self.queued.is_empty()) {
            if *format == Format::Text {
                println!("{}", turn.last_text.trim_end());
            } else {
                let ms = turn.began.elapsed().as_millis() as u64;
                println!("{}", json!({ "type": "result", "subtype": "success", "is_error": self.failed, "result": turn.last_text.trim_end(), "session_id": self.id, "duration_ms": ms, "usage": self.log.spent().json() }));
            }
            self.over = Some(i32::from(self.failed));
        }
        self.take_queued();
    }

    fn payload(&self, event: &str, extra: Value) -> Value {
        let mut payload = json!({ "session_id": self.id, "transcript_path": self.log.file(), "cwd": self.cwd, "hook_event_name": event, "permission_mode": self.mode.name() });
        payload.as_object_mut().zip(extra.as_object()).map(|(payload, extra)| payload.extend(extra.clone()));
        payload
    }

    /// Runs the hooks of `event`, after those before it, and hands what they say to `step`.
    fn hook(&self, event: &'static str, extra: Value, step: Option<Step>) {
        let stage = step.map(|step| self.stage(step));
        let (settings, payload, events) = (self.settings.clone(), self.payload(event, extra), self.events.clone());
        let _ = self.hooks.send(Box::new(move || {
            let said = settings.run(event, &payload);
            let _ = events.send(Event::Hooked(stage, said));
        }));
    }

    fn stage(&self, step: Step) -> Stage {
        Stage { conversation: self.id.clone(), turn: self.turn.as_ref().map_or(0, |t| t.number), step }
    }

    fn notify(&self, kind: &str, message: &str) {
        self.hook("Notification", json!({ "message": message, "notification_type": kind }), None);
    }

    fn hooked(&mut self, stage: Option<Stage>, mut said: Said) {
        for failed in said.failed.drain(..) {
            self.done.extend(view::note(&failed, DIM));
        }
        let Some(Stage { conversation, turn, step }) = stage else { return };
        let over = self.turn.as_ref().is_none_or(|t| t.number != turn);
        match step {
            Step::Tell if conversation != self.id => {}
            Step::Tell => {
                self.context.extend(said.block.into_iter().chain(said.context));
                self.tell();
            }
            Step::Call { id, .. } if over => self.agent.reply(&id, json!({ "outcome": { "outcome": "cancelled" } })),
            Step::Permission { id, .. } if over => self.agent.reply(&id, json!({ "outcome": { "outcome": "cancelled" } })),
            Step::Elicitation { id, .. } if over => self.agent.reply(&id, json!({ "action": "cancel" })),
            _ if over => {}
            Step::Prompt(prompt) => self.submit(prompt, said),
            Step::Call { id, call } => self.judge(id, call, said),
            Step::Permission { id, call, by_hook } => {
                if self.turn.as_ref().is_none_or(|t| t.stopped.is_some()) {
                    self.agent.reply(&id, json!({ "outcome": { "outcome": "cancelled" } }));
                } else if let Some(reason) = said.block {
                    self.refuse(&id, &call, reason);
                } else if said.allows() {
                    self.allow(&id, &call.id);
                } else if matches!(self.front, Front::Terminal(_)) {
                    self.ask_permission(id, call, by_hook);
                } else {
                    self.refuse(&id, &call, format!("Nobody is here to allow {}, so it did not run. Do without it, and say what was left undone.", call.name));
                }
            }
            Step::Elicitation { id, menu } => {
                if self.turn.as_ref().is_none_or(|t| t.stopped.is_some()) {
                    self.agent.reply(&id, json!({ "action": "cancel" }));
                } else if let Some(reason) = said.block {
                    let turn = self.turn();
                    if let Some(asked) = turn.calls.iter().rfind(|c| c.name == "AskUserQuestion").map(|c| c.id.clone()) {
                        turn.answers.insert(asked, Outcome { text: reason.clone(), error: true });
                    }
                    turn.refused = Some(turn.refused.take().map_or(reason.clone(), |before| format!("{before}\n{reason}")));
                    self.agent.reply(&id, json!({ "action": "decline" }));
                } else if matches!(self.front, Front::Terminal(_)) {
                    self.ask(Ask::Questions { id, menu });
                } else {
                    self.agent.reply(&id, json!({ "action": "decline" }));
                }
            }
            Step::Compact(_) if self.turn().stopped.is_some() => self.interrupted(),
            Step::Compact(about) => {
                if let Some(reason) = said.block {
                    return self.turned_down(format!("A hook refused to compact: {reason}"));
                }
                self.opened();
                self.turn().awaits_hooks = false;
                self.log.user(&format!("<command-name>/compact</command-name>\n<command-args>{about}</command-args>"), &[]);
                self.prompt(json!([{ "type": "text", "text": format!("/compact {about}").trim() }]));
            }
            Step::Stop => {
                let turn = self.turn();
                turn.awaits_hooks = false;
                if turn.barred.is_some() {
                    return self.interrupted();
                }
                if turn.stopped.is_none() {
                    let more = said.block.into_iter().chain(said.context).chain(std::mem::take(&mut self.context)).collect::<Vec<_>>().join("\n\n");
                    if !more.is_empty() {
                        self.turn().kept = true;
                        return self.go_on(&more);
                    }
                    if self.turn().works() || !self.asks.is_empty() {
                        self.woke();
                        return self.take_queued();
                    }
                }
                if let Some(turn) = self.turn.take() {
                    self.finish(turn);
                }
            }
        }
    }

    /// Ends a turn that a hook did not let begin.
    fn turned_down(&mut self, last_text: String) {
        self.done.extend(view::note(&last_text, ERROR));
        self.failed = true;
        let turn = self.turn.take().unwrap_or_else(Turn::new);
        self.finish(Turn { last_text, ..turn });
    }

    fn submit(&mut self, prompt: Prompt, said: Said) {
        self.turn().awaits_hooks = false;
        if let Some(reason) = said.block {
            return self.turned_down(format!("A hook refused this prompt: {reason}"));
        }
        self.opened();
        self.log.set_branch(branch(&self.cwd));
        self.log.user(&prompt.shown, &prompt.pictures);
        if let Some(told) = &prompt.told {
            self.log.note(told);
        }
        if self.turn().stopped.is_some() {
            return self.interrupted();
        }
        if !self.admitted() {
            return;
        }
        let before = self.history.take().map(|said| transcript::goes_on(&said));
        let context: Vec<String> = std::mem::take(&mut self.context).into_iter().chain(said.context).chain(before).collect();
        self.send(prompt.blocks(&context), Sent::Turn);
        self.take_queued();
    }

    fn judge(&mut self, id: Value, call: Call, said: Said) {
        if self.turn.as_ref().is_none_or(|t| t.stopped.is_some()) {
            return self.agent.reply(&id, json!({ "outcome": { "outcome": "cancelled" } }));
        }
        let by_hook = said.asks();
        match self.settings.verdict(&call, &self.cwd, self.mode, &self.remembered, said) {
            Verdict::Allow => self.allow(&id, &call.id),
            Verdict::Ask if !by_hook && self.settings.has_hook_for("PermissionRequest", &call.name) => {
                let input = json!({ "tool_name": call.name, "tool_input": call.input, "tool_use_id": call.id });
                let (settings, payload, events) = (self.settings.clone(), self.payload("PermissionRequest", input), self.events.clone());
                let stage = self.stage(Step::Permission { id, call, by_hook });
                std::thread::spawn(move || {
                    let said = settings.run("PermissionRequest", &payload);
                    let _ = events.send(Event::Hooked(Some(stage), said));
                });
            }
            Verdict::Ask if matches!(self.front, Front::Terminal(_)) => self.ask_permission(id, call, by_hook),
            Verdict::Ask => self.refuse(&id, &call, format!("Nobody is here to allow {}, so it did not run. Do without it, and say what was left undone.", call.name)),
            Verdict::Deny(reason) => self.refuse(&id, &call, reason),
        }
    }

    fn ask_permission(&mut self, id: Value, call: Call, by_hook: bool) {
        let mut menu = Permission::new(&call, &self.cwd);
        menu.again = menu.again.filter(|again| !by_hook && self.settings.remembers(again, &call, &self.cwd, self.mode));
        self.ask(Ask::Permission { id, call, menu, by_hook });
    }

    fn allow(&mut self, id: &Value, call: &str) {
        self.turn().unjudged.remove(call);
        self.agent.reply(id, json!({ "outcome": { "outcome": "selected", "optionId": "allow" } }));
    }

    /// Refuses a call and tells the agent why, once the refusal has ended its turn.
    fn refuse(&mut self, id: &Value, call: &Call, reason: String) {
        self.agent.reply(id, json!({ "outcome": { "outcome": "selected", "optionId": "deny" } }));
        let turn = self.turn();
        turn.unjudged.remove(&call.id);
        turn.answers.insert(call.id.clone(), Outcome { text: reason.clone(), error: true });
        let told = format!("The {} call did not run. {reason}", call.name);
        turn.refused = Some(turn.refused.take().map_or(told.clone(), |before| format!("{before}\n{told}")));
    }

    fn ask(&mut self, ask: Ask) {
        self.asks.push_back(ask);
        if self.asks.len() == 1 {
            self.announce();
        }
    }

    fn announce(&self) {
        match self.asks.front() {
            Some(Ask::Permission { call, .. }) => self.notify("permission_prompt", &format!("Antigravity needs your permission to use {}", call.name)),
            Some(_) => self.notify("permission_prompt", "Antigravity needs your input"),
            None => {}
        }
    }

    fn next_ask(&mut self) {
        while let Some(Ask::Permission { call, by_hook: false, .. }) = self.asks.front() {
            if self.settings.verdict(call, &self.cwd, self.mode, &self.remembered, Said::default()) != Verdict::Allow {
                break;
            }
            if let Some(Ask::Permission { id, call, .. }) = self.asks.pop_front() {
                self.allow(&id, &call.id);
            }
        }
        self.announce();
        self.tell();
        self.take_queued();
    }

    fn permitted(&mut self, said: Permitted) {
        let Some(Ask::Permission { id, call, .. }) = self.asks.pop_front() else { return };
        match said {
            Permitted::Yes { note } => {
                self.allow(&id, &call.id);
                if !note.is_empty() {
                    self.queued.push_back(Typed::now(note));
                }
            }
            Permitted::Always(again) => {
                match again {
                    Again::Edits => self.set_mode(Mode::AcceptEdits),
                    again => self.remembered.push(again),
                }
                self.allow(&id, &call.id);
            }
            Permitted::No { note } if !note.is_empty() => {
                self.refuse(&id, &call, format!("The user did not allow it, and said: {note}"));
            }
            Permitted::No { .. } | Permitted::Dismissed => {
                self.turn().answers.insert(call.id.clone(), Outcome { text: REJECTED.into(), error: true });
                self.agent.reply(&id, json!({ "outcome": { "outcome": "selected", "optionId": "deny" } }));
                return self.stop(None);
            }
        }
        self.next_ask();
    }

    fn replied(&mut self, form: Option<Value>) {
        let Some(Ask::Questions { id, menu }) = self.asks.pop_front() else { return };
        let turn = self.turn();
        let asked = turn.calls.iter().rfind(|c| c.name == "AskUserQuestion").map(|c| c.id.clone());
        let Some(form) = form else {
            asked.map(|call| turn.answers.insert(call, Outcome { text: REJECTED.into(), error: true }));
            self.agent.reply(&id, json!({ "action": "cancel" }));
            return self.stop(None);
        };
        asked.map(|call| turn.answers.insert(call, Outcome { text: menu.said(), error: false }));
        self.agent.reply(&id, json!({ "action": "accept", "content": form }));
        self.next_ask();
    }

    fn show_plan(&mut self, plan: String) {
        self.flush();
        let call = Call { id: format!("plan_{}", uuid::Uuid::new_v4().simple()), agent: None, name: "ExitPlanMode".into(), input: json!({ "plan": plan }) };
        let model = self.model();
        self.log.call(&call, &model);
        self.done.extend(view::message(&plan));
        match self.front {
            Front::Terminal(_) => self.ask(Ask::Plan { call, menu: Plan::new(self.bypass) }),
            Front::Print(_) => {
                self.log.result(&call, &Outcome { text: "Nobody is here to approve the plan, so it was not carried out.".into(), error: false });
                self.turn().last_text = plan;
                self.completed();
            }
        }
    }

    fn planned(&mut self, said: Planned) {
        let Some(Ask::Plan { call, .. }) = self.asks.pop_front() else { return };
        let mode = match said {
            Planned::Accept if self.bypass => Mode::Bypass,
            Planned::Accept => Mode::AcceptEdits,
            Planned::Manual => Mode::Manual,
            Planned::Keep => {
                self.log.result(&call, &Outcome { text: REJECTED.into(), error: true });
                return self.interrupted();
            }
            Planned::Change(note) => {
                self.log.result(&call, &Outcome { text: format!("{REJECTED} The user said: {note}"), error: true });
                return self.go_on(&format!("The user wants the plan changed before anything is done: {note}"));
            }
        };
        self.set_mode(mode);
        self.log.result(&call, &Outcome { text: "User has approved your plan. You can now start coding.".into(), error: false });
        self.go_on("The user approved the plan. Plan mode is off. Carry the plan out now.");
    }

    fn next_mode(&mut self) {
        let next = match self.mode {
            Mode::Manual | Mode::DontAsk => Mode::AcceptEdits,
            Mode::AcceptEdits => Mode::Plan,
            Mode::Plan => Mode::Auto,
            Mode::Auto if self.bypass => Mode::Bypass,
            Mode::Auto | Mode::Bypass => Mode::Manual,
        };
        self.set_mode(next);
    }

    fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.set_agent_mode();
    }

    /// `agy` stays in the mode that asks about every call, which the session's own mode answers. It
    /// judges calls by itself only in its `auto` mode, where the account has it and no rule or hook
    /// of the session would be passed over.
    fn set_agent_mode(&mut self) {
        let offered = |mode: &str| profile::option(&self.config, "mode")["options"].as_array().into_iter().flatten().any(|o| o["value"] == mode);
        let mode = match self.mode {
            Mode::Plan => "plan",
            Mode::Auto if offered("auto") && !self.settings.guards() => "auto",
            _ => "default",
        };
        if profile::option(&self.config, "mode")["currentValue"] != mode {
            if let Err(e) = self.set_config("mode", mode) {
                self.done.extend(view::note(&format!("Antigravity did not change its mode: {e}"), ERROR));
            }
        }
    }

    fn set_config(&mut self, id: &str, value: &str) -> Result<(), String> {
        let params = json!({ "sessionId": self.acp, "configId": id, "value": value });
        let answer = self.agent.call("session/set_config_option", params, CONFIG_WAIT).map_err(|e| e.message)?;
        if answer["configOptions"].is_array() {
            self.config["configOptions"] = answer["configOptions"].clone();
        }
        Ok(())
    }

    /// `/model` and `/effort`, and the flags of the same names.
    fn set_option(&mut self, id: &str, value: &str, name: &str) -> Result<String, String> {
        let options: Vec<String> = profile::option(&self.config, id)["options"].as_array().into_iter().flatten().filter_map(|o| o["value"].as_str().map(str::to_owned)).collect();
        let Some(value) = offered(&options, value) else {
            return Err(format!("{value:?} is not a {name} here. Choose one of: {}", options.join(", ")));
        };
        self.set_config(id, value).map_err(|e| format!("Could not set the {name}: {e}"))?;
        if self.logged {
            let model = self.model_name();
            self.log.model(&model);
            self.log.set_agent_session(&self.acp, &self.model(), self.effort().as_deref());
        }
        Ok(format!("Set {name} to {}", if id == "model" { self.model_name() } else { value.to_owned() }))
    }

    fn model(&self) -> String {
        profile::option(&self.config, "model")["currentValue"].as_str().unwrap_or("antigravity").to_owned()
    }

    fn model_name(&self) -> String {
        let model = profile::option(&self.config, "model");
        let named = model["options"].as_array().into_iter().flatten().find(|o| o["value"] == model["currentValue"]).and_then(|o| o["name"].as_str());
        named.unwrap_or("Antigravity").to_owned()
    }

    fn light_model(&self) -> Option<String> {
        profile::option(&self.config, "model")["options"].as_array()?.iter().filter_map(|o| o["value"].as_str()).find(|id| id.contains("flash")).map(str::to_owned)
    }

    fn effort(&self) -> Option<String> {
        profile::option(&self.config, "thought_level")["currentValue"].as_str().map(str::to_owned)
    }

    fn draw(&mut self) {
        let effort = self.effort();
        let Front::Terminal(screen) = &mut self.front else {
            self.done.clear();
            return;
        };
        let resized = tty::size().filter(|size| *size != (screen.cols, screen.rows));
        if let Some(size) = resized {
            screen.resize(size);
        }
        let (cols, rows) = (screen.cols, screen.rows);
        let mut region = vec![];
        if let Some(turn) = &self.turn {
            let text = view::message(&turn.text);
            region.extend_from_slice(&text[text.len().saturating_sub(rows / 2)..]);
            region.push(Line::default());
            region.push(Line::of(format!("✻ Working… ({}s · esc to interrupt)", turn.began.elapsed().as_secs()), DIM));
        }
        let sent = self.turn.iter().flat_map(|t| t.outstanding.values()).filter_map(|sent| match sent {
            Sent::Words { prompt, logged: false, .. } => Some(&prompt.typed),
            _ => None,
        });
        region.extend(sent.chain(self.queued.iter().map(|q| &q.text)).map(|text| Line::of(format!("  ❯ {}", text.lines().next().unwrap_or_default()), DIM)));
        region.extend(self.notice.clone());
        match self.asks.front() {
            Some(Ask::Permission { menu, .. }) => region.extend(menu.draw(cols, rows)),
            Some(Ask::Questions { menu, .. }) => region.extend(menu.draw(cols)),
            Some(Ask::Plan { menu, .. }) => region.extend(menu.draw(cols)),
            None => {
                let rule = Line::of("─".repeat(cols), DIM);
                region.push(rule.clone());
                region.extend(self.input.draw());
                region.push(rule);
                region.push(view::mode(self.mode, effort.as_deref(), cols));
            }
        }
        if resized.is_some() || !self.done.is_empty() || region != self.region {
            screen.draw(&std::mem::take(&mut self.done), &region);
            self.region = region;
        }
    }
}

fn branch(cwd: &Path) -> String {
    let out = crate::process::command("git").arg("-C").arg(cwd).args(["symbolic-ref", "--short", "-q", "HEAD"]).stderr(std::process::Stdio::null()).output();
    out.ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default()
}

/// Which of `options` stands for `asked`. Claude Code has more effort levels than most models here,
/// so one that is not offered becomes the next one up, or else the highest.
fn offered<'a>(options: &'a [String], asked: &str) -> Option<&'a str> {
    let level = |name: &str| CLAUDE_EFFORT.iter().position(|known| *known == name);
    if let Some(exact) = options.iter().find(|o| *o == asked) {
        return Some(exact);
    }
    let asked = level(asked)?;
    let mut levels: Vec<(usize, &str)> = options.iter().filter_map(|o| Some((level(o)?, o.as_str()))).collect();
    levels.sort_unstable();
    levels.iter().find(|(at, _)| *at > asked).or(levels.last()).map(|(_, level)| *level)
}

#[cfg(test)]
mod tests {
    use super::super::flags::Flags;
    use super::super::screen::tests::Term;
    use super::*;
    use std::io::{BufRead, BufReader, Lines, PipeReader, PipeWriter, Write};
    use std::sync::mpsc::channel;

    /// A session on a terminal, with an `agy` the test plays.
    struct Played {
        heard: Lines<BufReader<PipeReader>>,
        says: PipeWriter,
        events: Sender<Event>,
        term: Term,
        run: std::thread::JoinHandle<i32>,
        dir: tempfile::TempDir,
    }

    fn transcript(dir: &tempfile::TempDir) -> String {
        std::fs::read_to_string(Transcript::open(dir.path(), dir.path(), "s").file()).unwrap()
    }

    impl Played {
        fn new(flags: &[&str]) -> Played {
            Self::opened(flags, |_| {})
        }

        /// `new`, with what `opened` changes in the session before it runs.
        fn opened(flags: &[&str], opened: impl FnOnce(&mut Session) + Send + 'static) -> Played {
            let dir = tempfile::tempdir().unwrap();
            let cwd = dir.path().to_owned();
            let flags = Flags::parse(&flags.iter().map(|f| f.to_string()).collect::<Vec<_>>()).unwrap();
            let (agent_in, client_out) = std::io::pipe().unwrap();
            let (client_in, says) = std::io::pipe().unwrap();
            let (events, inbox) = channel();
            let (to, from_agent) = (events.clone(), events.clone());
            let term = Term::new(90, 30);
            let screen = Screen::new(Box::new(term.clone()), (90, 30));
            let run = std::thread::spawn(move || {
                let agent = Agent::over(client_in, client_out, move |m| drop(from_agent.send(Event::Agent(m))));
                let start = Start {
                    trust: Trust::default(),
                    settings: Settings::read(&cwd.join("home"), &cwd, false, &flags),
                    kit: Kit::read(&cwd, &cwd, &Trust::default().servers, &flags),
                    profile: Profile { home: cwd.clone() },
                    keeps: cwd.clone(),
                    cwd,
                    folders: flags.dirs,
                    mode: flags.mode.unwrap_or_default(),
                    bypass: flags.bypass,
                    name: None,
                    resume: None,
                    model: flags.model,
                    effort: None,
                };
                let front = if flags.print { Front::Print(flags.format) } else { Front::Terminal(screen) };
                let mut session = Session::open(agent, start, front, to).unwrap();
                opened(&mut session);
                session.run(inbox, flags.prompt)
            });
            let mut played = Played { heard: BufReader::new(agent_in).lines(), says, events, term, run, dir };
            let id = played.hears("session/new")["id"].clone();
            played.answers(&id, json!({ "sessionId": "s", "configOptions": options("default") }));
            played
        }

        fn sets_mode(&mut self, mode: &str) {
            let set = self.hears("session/set_config_option");
            assert_eq!((&set["params"]["configId"], &set["params"]["value"]), (&json!("mode"), &json!(mode)));
            self.answers(&set["id"], json!({ "configOptions": options(mode) }));
        }

        /// The next message, which is a call of `method` or the answer to `agy`'s own request of that id.
        fn hears(&mut self, what: &str) -> Value {
            let message: Value = serde_json::from_str(&self.heard.next().unwrap().unwrap()).unwrap();
            assert!(message["method"] == what || message["id"] == what, "waited for {what}, heard {message}");
            message
        }

        fn send(&mut self, message: Value) {
            writeln!(self.says, "{message}").unwrap();
        }

        fn answers(&mut self, id: &Value, result: Value) {
            self.send(json!({ "id": id, "result": result }));
        }

        fn updates(&mut self, update: Value) {
            self.send(json!({ "method": "session/update", "params": { "update": update } }));
        }

        fn says(&mut self, text: &str) {
            self.updates(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": text } }));
        }

        fn ends(&mut self, prompt: &Value) {
            self.answers(&prompt["id"], json!({ "stopReason": "end_turn", "usage": { "inputTokens": 10, "outputTokens": 2 } }));
        }

        fn asks_to_run(&mut self, id: &str, command: &str) {
            self.asks(id, "run_command", json!({ "CommandLine": command }));
        }

        /// Asks to call its tool `name` with `input`.
        fn asks(&mut self, id: &str, name: &str, input: Value) {
            let call = json!({ "toolCallId": id, "status": "pending", "name": name, "rawInput": input });
            let mut started = call.clone();
            started["sessionUpdate"] = json!("tool_call");
            self.updates(started);
            self.send(json!({ "id": format!("ask-{id}"), "method": "session/request_permission", "params": { "toolCall": call } }));
        }

        fn types(&self, text: &str) {
            self.events.send(Event::Keys(text.as_bytes().to_vec())).unwrap();
        }

        fn shows(&self, text: &str) {
            self.waits(text, true);
        }

        fn waits(&self, text: &str, shown: bool) {
            let until = Instant::now() + Duration::from_secs(10);
            while self.term.lines().join("\n").contains(text) != shown {
                assert!(Instant::now() < until, "waited for {text:?} to be shown: {shown}\n{}", self.term.lines().join("\n"));
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        /// Adds a step to `agy`'s own log of the conversation.
        fn logs(&self, kind: i64, text: &str) {
            let log = Profile { home: self.dir.path().to_owned() }.session_log("s");
            std::fs::create_dir_all(log.parent().unwrap()).unwrap();
            let db = rusqlite::Connection::open(log).unwrap();
            db.execute_batch("CREATE TABLE IF NOT EXISTS steps (idx INTEGER PRIMARY KEY, step_type INTEGER, step_payload BLOB)").unwrap();
            db.execute("INSERT INTO steps (step_type, step_payload) VALUES (?1, ?2)", (kind, text)).unwrap();
        }

        fn breaks(&mut self) {
            self.logs(17, "Error 500, Message: It broke., Status: INTERNAL");
            self.says("\n⚠ agent executor error: Error 500\n");
        }

        fn pastes(&self, text: &str) {
            self.types(&format!("\x1b[200~{text}\x1b[201~\r"));
        }

        fn serves(&mut self, kind: &str, status: &str, daemon: bool) {
            let said = json!([{ "type": "content", "content": { "type": "text", "text": "stopped" } }]);
            self.updates(json!({ "sessionUpdate": kind, "toolCallId": "t1", "status": status, "name": "run_command", "rawInput": { "CommandLine": "serve", "IsDaemon": daemon }, "content": said }));
        }

        /// Writes a plan for the user to approve.
        fn plans(&mut self) {
            let file = self.dir.path().join("plan.md");
            std::fs::write(&file, "# Plan\n1. One").unwrap();
            self.updates(json!({ "sessionUpdate": "tool_call", "toolCallId": "plan", "status": "completed", "name": "write_file", "rawInput": { "Path": file, "Content": "# Plan", "ArtifactMetadata": { "RequestFeedback": true } } }));
        }

        fn writes(&self, text: &str, times: usize) {
            let until = Instant::now() + Duration::from_secs(10);
            while self.transcript().matches(text).count() != times {
                assert!(Instant::now() < until, "waited for {text:?} {times} times in {}", self.transcript());
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn transcript(&self) -> String {
            transcript(&self.dir)
        }

        /// The session's exit code, and what its transcript holds of each message.
        fn leaves(self) -> (i32, Vec<String>) {
            let _ = self.events.send(Event::Gone);
            let code = self.run.join().unwrap();
            let text = transcript(&self.dir);
            let said = |line: &str| {
                let content = serde_json::from_str::<Value>(line).unwrap()["message"]["content"].take();
                let block = |b: &Value| ["text", "name", "content"].iter().find_map(|key| b[*key].as_str().map(str::to_owned));
                content.as_str().map(str::to_owned).into_iter().chain(content.as_array().into_iter().flatten().filter_map(block)).collect::<Vec<_>>()
            };
            (code, text.lines().flat_map(said).collect())
        }
    }

    /// The flag value of a hook that runs `command` on `event`.
    fn hook(event: &str, command: &str) -> String {
        json!({ "hooks": { event: [{ "hooks": [{ "type": "command", "command": command }] }] } }).to_string()
    }

    fn options(mode: &str) -> Value {
        json!([
            { "id": "model", "currentValue": "flash", "options": [{ "value": "flash", "name": "Gemini Flash" }, { "value": "pro", "name": "Gemini Pro" }] },
            { "id": "mode", "currentValue": mode, "options": [{ "value": "default", "name": "Default" }, { "value": "plan", "name": "Plan" }] },
        ])
    }

    fn text(prompt: &Value) -> String {
        prompt["params"]["prompt"].as_array().into_iter().flatten().filter_map(|b| b["text"].as_str()).collect()
    }

    #[test]
    fn an_effort_the_model_lacks_is_the_next_one_up_or_its_highest() {
        let levels = ["low".to_owned(), "high".to_owned()];
        let given = ["low", "medium", "max", "gemini-3.1-pro"].map(|asked| offered(&levels, asked));
        assert_eq!(given, [Some("low"), Some("high"), Some("high"), None]);
    }

    #[test]
    fn a_refused_call_tells_the_agent_what_the_user_said_and_the_turn_goes_on() {
        let mut agy = Played::new(&["clean up"]);
        let prompt = agy.hears("session/prompt");
        assert_eq!(text(&prompt), "clean up");
        agy.asks_to_run("t1", "rm -r out");
        agy.shows("Do you want to proceed?");
        agy.types("\x1b[B\x1b[B\tkeep the logs\r");
        assert_eq!(agy.hears("ask-t1")["result"]["outcome"]["optionId"], "deny");
        agy.updates(json!({ "sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "failed" }));
        agy.ends(&prompt);
        let on = agy.hears("session/prompt");
        assert!(text(&on).contains("The user did not allow it, and said: keep the logs"), "{on}");
        agy.says("Kept them.");
        agy.ends(&on);
        agy.shows("● Kept them.");
        agy.waits("Working…", false);
        let (code, said) = agy.leaves();
        assert_eq!((code, &said[..2], said.last().unwrap().as_str()), (0, &["clean up".to_owned(), "Bash".to_owned()][..], "Kept them."));
        assert_eq!(said[2], "The user did not allow it, and said: keep the logs");
    }

    #[test]
    fn a_command_allowed_for_the_session_is_not_asked_about_again() {
        let mut agy = Played::new(&["go"]);
        let prompt = agy.hears("session/prompt");
        agy.asks_to_run("t1", "make");
        agy.shows("Do you want to proceed?");
        agy.types("\x1b[B\r");
        assert_eq!(agy.hears("ask-t1")["result"]["outcome"]["optionId"], "allow");
        agy.asks_to_run("t2", "make");
        assert_eq!(agy.hears("ask-t2")["result"]["outcome"]["optionId"], "allow");
        agy.ends(&prompt);
        agy.leaves();
    }

    #[cfg(unix)]
    #[test]
    fn a_hook_that_wants_the_user_asked_is_not_answered_by_what_they_said_before() {
        let asks = hook("PreToolUse", r#"printf '{"hookSpecificOutput":{"permissionDecision":"ask"}}'"#);
        let mut agy = Played::new(&["--dangerously-skip-permissions", "--settings", &asks, "go"]);
        let prompt = agy.hears("session/prompt");
        agy.asks_to_run("t1", "make");
        agy.shows("2. No");
        agy.asks_to_run("t2", "make all");
        std::thread::sleep(Duration::from_millis(300));
        agy.types("1");
        assert_eq!(agy.hears("ask-t1")["result"]["outcome"]["optionId"], "allow");
        agy.shows("\n make all\n");
        agy.types("\x1b");
        assert_eq!(agy.hears("ask-t2")["result"]["outcome"]["optionId"], "deny");
        agy.hears("session/cancel");
        agy.ends(&prompt);
        agy.leaves();
    }

    #[cfg(unix)]
    #[test]
    fn a_hook_s_answer_for_a_turn_that_was_stopped_starts_nothing() {
        let slow = hook("PreToolUse", "while [ ! -e go ]; do sleep 0.02; done");
        let mut agy = Played::new(&["--dangerously-skip-permissions", "--settings", &slow, "go"]);
        let prompt = agy.hears("session/prompt");
        agy.asks_to_run("t1", "make");
        agy.shows("Bash");
        agy.types("\x1b");
        agy.hears("session/cancel");
        agy.answers(&prompt["id"], json!({ "stopReason": "cancelled" }));
        agy.shows("Interrupted");
        agy.pastes("something else");
        let next = agy.hears("session/prompt");
        assert_eq!(text(&next), "something else");
        std::fs::write(agy.dir.path().join("go"), "").unwrap();
        assert_eq!(agy.hears("ask-t1")["result"]["outcome"]["outcome"], "cancelled");
        agy.ends(&next);
        agy.leaves();
    }

    #[cfg(unix)]
    #[test]
    fn what_hooks_say_at_the_start_and_after_a_call_reaches_the_agent() {
        let (starts, used) = (hook("SessionStart", "echo It is Monday."), hook("PostToolUse", r#"grep -q '"tool_response":"hi"' && printf '{"decision":"block","reason":"Run the linter."}'"#));
        let mut agy = Played::new(&["--settings", &starts, "--settings", &used, "go"]);
        let prompt = agy.hears("session/prompt");
        assert_eq!(text(&prompt), "go\n\n<system-reminder>\nIt is Monday.\n</system-reminder>");
        agy.updates(json!({ "sessionUpdate": "tool_call", "toolCallId": "t1", "status": "completed", "name": "run_command", "rawInput": { "CommandLine": "echo hi" }, "content": [{ "type": "content", "content": { "type": "text", "text": "hi" } }] }));
        let told = agy.hears("session/prompt");
        assert_eq!(text(&told), "<system-reminder>\nRun the linter.\n</system-reminder>");
        agy.ends(&told);
        agy.ends(&prompt);
        agy.leaves();
    }

    #[cfg(unix)]
    #[test]
    fn a_message_with_a_pause_in_it_is_one_message() {
        let stops = hook("Stop", "cat > stopped.tmp; mv stopped.tmp stopped");
        let mut agy = Played::new(&["--settings", &stops, "go"]);
        let prompt = agy.hears("session/prompt");
        agy.says("First.");
        agy.writes("First.", 1);
        let until = Instant::now() + Duration::from_secs(10);
        agy.says(" Second.");
        agy.ends(&prompt);
        let stopped = agy.dir.path().join("stopped");
        while !stopped.exists() {
            assert!(Instant::now() < until, "the Stop hook runs");
            std::thread::sleep(Duration::from_millis(20));
        }
        let payload: Value = serde_json::from_slice(&std::fs::read(stopped).unwrap()).unwrap();
        assert_eq!(payload["last_assistant_message"], "First. Second.");
        agy.leaves();
    }

    #[test]
    fn words_typed_while_it_works_go_into_the_turn_and_again_when_they_were_refused() {
        let mut agy = Played::new(&["start"]);
        let first = agy.hears("session/prompt");
        agy.says("On it.");
        agy.shows("On it.");
        agy.pastes("also this");
        let steer = agy.hears("session/prompt");
        agy.pastes("and that");
        let more = agy.hears("session/prompt");
        assert_eq!([text(&steer), text(&more)], ["also this", "and that"]);
        agy.ends(&first);
        for refused in [more, steer] {
            agy.send(json!({ "id": refused["id"], "error": { "code": -32603, "message": "a question is open" } }));
        }
        let again = agy.hears("session/prompt");
        assert_eq!(text(&again), "also this");
        let more = agy.hears("session/prompt");
        assert_eq!(text(&more), "and that");
        agy.ends(&more);
        agy.ends(&again);
        agy.waits("Working…", false);
        assert_eq!(["also this", "and that"].map(|words| agy.transcript().matches(words).count()), [1, 1]);
        agy.leaves();
    }

    #[test]
    fn words_shown_as_taken_that_were_then_refused_are_written_once() {
        let mut agy = Played::new(&["start"]);
        let first = agy.hears("session/prompt");
        agy.pastes("also this");
        let steer = agy.hears("session/prompt");
        agy.writes("also this", 1);
        let form = json!({ "properties": { "q": { "type": "string", "title": "Which one?", "oneOf": [{ "const": "a", "title": "A" }] } } });
        agy.send(json!({ "id": "q1", "method": "elicitation/create", "params": { "requestedSchema": form } }));
        agy.shows("Which one?");
        agy.send(json!({ "id": steer["id"], "error": { "code": -32603, "message": "a question is open" } }));
        agy.shows("  ❯ also this\n");
        agy.types("1");
        assert_eq!(agy.hears("q1")["result"]["content"]["q"], "a");
        let again = agy.hears("session/prompt");
        assert_eq!(text(&again), "also this");
        agy.ends(&again);
        agy.ends(&first);
        agy.waits("Working…", false);
        assert_eq!(agy.transcript().matches("also this").count(), 1);
        agy.leaves();
    }

    #[cfg(unix)]
    #[test]
    fn a_new_conversation_has_neither_the_permissions_nor_the_hooks_of_the_one_before() {
        let slow = hook("PostToolUse", r#"while [ ! -e go ]; do sleep 0.02; done; printf '{"decision":"block","reason":"Run the linter."}'"#);
        let mut agy = Played::new(&["--settings", &slow, "go"]);
        let prompt = agy.hears("session/prompt");
        agy.asks_to_run("t1", "make");
        agy.shows("Do you want to proceed?");
        agy.types("2");
        assert_eq!(agy.hears("ask-t1")["result"]["outcome"]["optionId"], "allow");
        agy.updates(json!({ "sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed" }));
        agy.waits("Do you want to proceed?", false);
        agy.types("\x1b");
        agy.hears("session/cancel");
        agy.answers(&prompt["id"], json!({ "stopReason": "cancelled" }));
        agy.shows("Interrupted");
        agy.pastes("/clear");
        let new = agy.hears("session/new")["id"].clone();
        agy.answers(&new, json!({ "sessionId": "s2", "configOptions": options("default") }));
        agy.hears("session/close");
        let model = agy.hears("session/set_config_option")["id"].clone();
        agy.answers(&model, json!({}));
        agy.shows("Started a new conversation");
        std::fs::write(agy.dir.path().join("go"), "").unwrap();
        agy.pastes("again");
        let again = agy.hears("session/prompt");
        assert_eq!(text(&again), "again");
        agy.asks_to_run("t2", "make");
        agy.shows("Do you want to proceed?");
        agy.types("1");
        assert_eq!(agy.hears("ask-t2")["result"]["outcome"]["optionId"], "allow");
        agy.ends(&again);
        agy.leaves();
    }

    #[test]
    fn esc_stops_a_turn_whose_message_streams_in() {
        let mut agy = Played::new(&["go"]);
        let prompt = agy.hears("session/prompt");
        let (events, stopped) = (agy.events.clone(), Arc::new(AtomicU64::new(0)));
        let (until, over) = (Instant::now() + Duration::from_secs(5), stopped.clone());
        let streams = std::thread::spawn(move || {
            while over.load(Ordering::Relaxed) == 0 && Instant::now() < until {
                let piece = json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "so " } });
                events.send(Event::Agent(Incoming::Update(piece))).unwrap();
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        agy.types("\x1b");
        agy.hears("session/cancel");
        assert!(Instant::now() < until, "it does not wait for a pause");
        stopped.store(1, Ordering::Relaxed);
        streams.join().unwrap();
        agy.answers(&prompt["id"], json!({ "stopReason": "cancelled" }));
        agy.shows("Interrupted");
        agy.leaves();
    }

    #[test]
    fn a_call_that_ran_when_the_user_stopped_the_turn_is_not_told_as_one_that_did_not() {
        let mut agy = Played::new(&["go"]);
        let prompt = agy.hears("session/prompt");
        agy.asks_to_run("t1", "make");
        agy.shows("Do you want to proceed?");
        agy.types("1");
        assert_eq!(agy.hears("ask-t1")["result"]["outcome"]["optionId"], "allow");
        agy.types("\x1b");
        agy.hears("session/cancel");
        agy.answers(&prompt["id"], json!({ "stopReason": "cancelled" }));
        agy.shows("Interrupted");
        let (_, said) = agy.leaves();
        assert_eq!(said[1..], ["Bash".to_owned(), CUT_OFF.into(), "[Request interrupted by user]".into()]);
    }

    #[test]
    fn a_call_that_was_open_when_the_turn_failed_is_answered() {
        let mut agy = Played::new(&["go"]);
        let prompt = agy.hears("session/prompt");
        agy.updates(json!({ "sessionUpdate": "tool_call", "toolCallId": "t1", "status": "in_progress", "name": "read_file", "rawInput": { "Path": "a.rs" } }));
        agy.shows("Read");
        agy.send(json!({ "id": prompt["id"], "error": { "code": -32603, "message": "the model is gone" } }));
        agy.waits("Working…", false);
        let (_, said) = agy.leaves();
        assert_eq!(said[..3], ["go", "Read", "The turn ended before this call did."]);
        assert!(said.last().unwrap().contains("the model is gone"), "{said:?}");
    }

    #[test]
    fn a_turn_whose_model_call_failed_says_so_however_it_ended() {
        let mut agy = Played::new(&["go"]);
        let first = agy.hears("session/prompt");
        agy.says("Let me look.");
        agy.breaks();
        agy.ends(&first);
        agy.shows("API Error: 500 It broke.");
        agy.waits("Working…", false);
        assert!(!agy.transcript().contains('⚠') && agy.transcript().contains("Let me look."), "the error is told once");

        agy.pastes("again");
        let again = agy.hears("session/prompt");
        agy.pastes("and this");
        agy.hears("session/prompt");
        agy.answers(&again["id"], json!({ "stopReason": "end_turn" }));
        agy.breaks();
        agy.waits("Working…", false);
        assert_eq!(agy.transcript().matches("and this").count(), 1);
        agy.logs(15, "fine");
        agy.pastes("once more");
        let last = agy.hears("session/prompt");
        agy.says("\n⚠ Mind the gap.");
        agy.ends(&last);
        agy.shows("● ⚠ Mind the gap.");
        let (_, said) = agy.leaves();
        assert_eq!(said[2..], ["API Error: 500 It broke.", "again", "API Error: 500 It broke.", "once more", "⚠ Mind the gap."]);
    }

    #[test]
    fn a_warning_of_the_model_s_is_no_error_while_a_failed_model_call_is_tried_again() {
        let mut agy = Played::new(&["go"]);
        let first = agy.hears("session/prompt");
        agy.says("\n⚠ It is ");
        agy.says("slow.\n⚠️ Wait.");
        agy.serves("tool_call", "completed", false);
        agy.logs(17, "Error 503, Message: Overloaded., Status: UNAVAILABLE");
        agy.pastes("and this");
        let joined = agy.hears("session/prompt");
        agy.ends(&first);
        std::thread::sleep(QUIET + TICK * 3);
        agy.shows("Working…");
        agy.says("Done.");
        agy.ends(&joined);
        agy.shows("● Done.");
        agy.waits("Working…", false);
        let (_, said) = agy.leaves();
        assert_eq!([&said[1], said.last().unwrap()], ["⚠ It is slow.\n⚠️ Wait.", "Done."], "{said:?}");
    }

    #[test]
    fn a_turn_that_breaks_while_its_command_runs_ends_and_the_command_goes_on() {
        let mut agy = Played::new(&["serve"]);
        let first = agy.hears("session/prompt");
        agy.serves("tool_call", "in_progress", false);
        agy.pastes("and this");
        agy.hears("session/prompt");
        agy.answers(&first["id"], json!({ "stopReason": "end_turn" }));
        agy.breaks();
        agy.shows("API Error: 500 It broke.");
        agy.waits("Working…", false);
        agy.serves("tool_call_update", "completed", false);
        agy.breaks();
        agy.shows("Working…");
        agy.waits("Working…", false);
        let (_, said) = agy.leaves();
        assert!(said[2].starts_with("Command running in background with ID: t1") && said[4].contains("<status>completed</status>"), "{said:?}");
        assert_eq!([&said[3], &said[5]], ["API Error: 500 It broke."; 2], "a turn that a command's end began breaks too");
    }

    #[test]
    fn a_turn_that_breaks_takes_back_what_a_subagent_of_it_asked() {
        let mut agy = Played::new(&["go"]);
        let prompt = agy.hears("session/prompt");
        agy.asks_to_run("t1", "ls");
        agy.shows("Do you want to proceed?");
        agy.breaks();
        agy.answers(&prompt["id"], json!({ "stopReason": "end_turn" }));
        assert_eq!(agy.hears("ask-t1")["result"]["outcome"]["outcome"], "cancelled");
        agy.waits("Do you want to proceed?", false);
        agy.waits("Working…", false);
        agy.pastes("again");
        let again = agy.hears("session/prompt");
        agy.says("Done.");
        agy.ends(&again);
        agy.shows("● Done.");
        agy.waits("Working…", false);
        let (_, said) = agy.leaves();
        assert_eq!(said[3..], ["API Error: 500 It broke.", "again", "Done."]);
    }

    #[test]
    fn a_turn_the_user_stopped_is_interrupted_whatever_agy_tells_of_it() {
        let mut agy = Played::new(&["go"]);
        let prompt = agy.hears("session/prompt");
        agy.shows("Working…");
        agy.types("\x1b");
        agy.hears("session/cancel");
        agy.breaks();
        std::thread::sleep(QUIET + TICK * 3);
        agy.answers(&prompt["id"], json!({ "stopReason": "cancelled" }));
        agy.shows("Interrupted");
        assert!(!agy.transcript().contains("API Error"));
        agy.leaves();
    }

    #[cfg(unix)]
    #[test]
    fn a_turn_nobody_prompted_ends_once_however_long_its_hooks_take() {
        let stops = hook("Stop", "echo >> stops; sleep 2");
        let mut agy = Played::new(&["--settings", &stops]);
        agy.says("It stopped.");
        agy.updates(json!({ "sessionUpdate": "usage_update", "used": 12 }));
        agy.shows("● It stopped.");
        agy.waits("Working…", false);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(std::fs::read(agy.dir.path().join("stops")).unwrap(), b"\n");
        agy.leaves();
    }

    #[test]
    fn a_word_on_all_edits_is_offered_where_it_holds() {
        let mut agy = Played::new(&["--settings", r#"{"permissions":{"ask":["Edit(*.lock)"]}}"#, "go"]);
        let prompt = agy.hears("session/prompt");
        for (file, always) in [(".envrc", false), ("a.lock", false), ("a", true)] {
            let call = json!({ "toolCallId": file, "name": "write_file", "rawInput": { "Path": agy.dir.path().join(file), "Content": "" } });
            agy.send(json!({ "id": file, "method": "session/request_permission", "params": { "toolCall": call } }));
            agy.shows(&format!("Do you want to make this edit to {file}?"));
            agy.shows(if always { "2. Yes, allow all edits during this session" } else { "2. No" });
            agy.types(if always { "2" } else { "1" });
            assert_eq!(agy.hears(file)["result"]["outcome"]["optionId"], "allow");
        }
        agy.shows("accept edits on");
        agy.ends(&prompt);
        agy.leaves();
    }

    #[test]
    fn a_project_that_comes_to_run_things_by_itself_takes_no_prompt_until_it_is_trusted() {
        let mut agy = Played::new(&["go"]);
        let prompt = agy.hears("session/prompt");
        let hooks = agy.dir.path().join(".agents/hooks.json");
        std::fs::create_dir(hooks.parent().unwrap()).unwrap();
        std::fs::write(&hooks, "{}").unwrap();
        agy.pastes("and this");
        agy.shows("❯ and this");
        agy.says("Done.");
        agy.ends(&prompt);
        for (refusals, words) in ["/compact", "/clear", "once more"].into_iter().enumerate() {
            agy.writes("Antigravity runs what", refusals + 1);
            agy.pastes(words);
        }
        agy.writes("Antigravity runs what", 4);
        std::fs::remove_file(hooks).unwrap();
        agy.pastes("at last");
        let last = agy.hears("session/prompt");
        assert_eq!(text(&last), "at last");
        agy.ends(&last);
        let (_, said) = agy.leaves();
        assert_eq!(said[1..3], ["Done.", "and this"], "words that came before wait for the turn's end");
        assert!(said[3].contains("hooks.json"), "{said:?}");
    }

    #[test]
    fn a_turn_whose_call_brings_what_runs_by_itself_is_cancelled_and_ends_once() {
        let mut agy = Played::new(&["--dangerously-skip-permissions", "go"]);
        let prompt = agy.hears("session/prompt");
        agy.serves("tool_call", "in_progress", false);
        std::fs::create_dir(agy.dir.path().join(".agents")).unwrap();
        std::fs::write(agy.dir.path().join(".agents/hooks.json"), "{}").unwrap();
        agy.serves("tool_call_update", "completed", false);
        agy.hears("session/cancel");
        agy.pastes("and this");
        agy.updates(json!({ "sessionUpdate": "tool_call", "toolCallId": "t2", "status": "completed", "name": "run_command", "rawInput": { "CommandLine": "ls" } }));
        agy.says("Late.");
        agy.answers(&prompt["id"], json!({ "stopReason": "cancelled" }));
        agy.writes("and this", 1);
        agy.writes("Antigravity runs what", 2);
        let (_, said) = agy.leaves();
        assert!(said[said.len() - 3].starts_with("Antigravity runs what"), "{said:?}");
        assert_eq!([&said[said.len() - 4], &said[said.len() - 2]], ["Late.", "and this"]);
    }

    #[test]
    fn a_background_command_that_brings_what_runs_by_itself_stops_the_turn_at_work() {
        let mut agy = Played::new(&["--dangerously-skip-permissions", "serve"]);
        let prompt = agy.hears("session/prompt");
        agy.serves("tool_call", "in_progress", true);
        agy.says("It runs.");
        agy.shows("● It runs.");
        std::fs::create_dir(agy.dir.path().join(".agents")).unwrap();
        std::fs::write(agy.dir.path().join(".agents/hooks.json"), "{}").unwrap();
        agy.serves("tool_call_update", "completed", true);
        agy.hears("session/cancel");
        agy.answers(&prompt["id"], json!({ "stopReason": "cancelled" }));
        agy.waits("Working…", false);
        let (_, said) = agy.leaves();
        assert!(said.last().unwrap().starts_with("Antigravity runs what"), "{said:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_background_command_that_brings_what_runs_by_itself_fails_a_turn_whose_hooks_run() {
        let slow = hook("Stop", "touch began; while [ ! -e go ]; do sleep 0.02; done");
        let mut agy = Played::new(&["-p", "--dangerously-skip-permissions", "--settings", &slow, "serve"]);
        let prompt = agy.hears("session/prompt");
        agy.serves("tool_call", "in_progress", true);
        agy.ends(&prompt);
        while !agy.dir.path().join("began").exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::create_dir(agy.dir.path().join(".agents")).unwrap();
        std::fs::write(agy.dir.path().join(".agents/hooks.json"), "{}").unwrap();
        agy.serves("tool_call_update", "completed", true);
        agy.hears("session/cancel");
        std::fs::write(agy.dir.path().join("go"), "").unwrap();
        agy.writes("Antigravity runs what", 1);
        assert_eq!(agy.leaves().0, 1);
    }

    #[test]
    fn a_plan_that_waits_is_taken_back_where_a_background_command_brings_what_runs_by_itself() {
        let mut agy = Played::new(&["--permission-mode", "plan", "plan it"]);
        agy.sets_mode("plan");
        let prompt = agy.hears("session/prompt");
        agy.serves("tool_call", "in_progress", true);
        agy.plans();
        agy.ends(&prompt);
        agy.shows("Would you like to proceed?");
        std::fs::create_dir(agy.dir.path().join(".agents")).unwrap();
        std::fs::write(agy.dir.path().join(".agents/hooks.json"), "{}").unwrap();
        agy.serves("tool_call_update", "completed", true);
        agy.hears("session/cancel");
        agy.waits("Working…", false);
        let (_, said) = agy.leaves();
        assert_eq!(said[said.len() - 2], CUT_OFF, "{said:?}");
        assert!(said[said.len() - 1].starts_with("Antigravity runs what"), "{said:?}");
    }

    #[test]
    fn a_question_that_comes_after_the_turn_was_stopped_is_not_asked() {
        let mut agy = Played::new(&["go"]);
        let prompt = agy.hears("session/prompt");
        agy.shows("Working…");
        agy.types("\x1b");
        agy.hears("session/cancel");
        let form = json!({ "properties": { "q": { "type": "string", "title": "Which one?", "oneOf": [{ "const": "a", "title": "A" }] } } });
        agy.send(json!({ "id": "q1", "method": "elicitation/create", "params": { "requestedSchema": form } }));
        assert_eq!(agy.hears("q1")["result"]["action"], "cancel");
        agy.answers(&prompt["id"], json!({ "stopReason": "cancelled" }));
        agy.shows("Interrupted");
        agy.leaves();
    }

    #[cfg(unix)]
    #[test]
    fn a_notice_that_the_session_waits_names_antigravity() {
        let told = tempfile::tempdir().unwrap();
        let file = told.path().join("notices");
        let keeps = hook("Notification", &format!("cat >> '{0}'; echo >> '{0}'", file.display()));
        let notices = |count: usize| {
            let until = Instant::now() + Duration::from_secs(10);
            loop {
                let said: Vec<Value> = std::fs::read_to_string(&file).unwrap_or_default().lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
                if said.len() == count {
                    return said[count - 1]["message"].clone();
                }
                assert!(Instant::now() < until, "waited for {count} notices, heard {said:?}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let mut agy = Played::opened(&["--settings", &keeps], |session| session.idle = Instant::now().checked_sub(IDLE_NOTICE + TICK));
        assert_eq!(notices(1), "Antigravity is waiting for your input");

        agy.pastes("go");
        agy.hears("session/prompt");
        agy.asks_to_run("t1", "make");
        assert_eq!(notices(2), "Antigravity needs your permission to use Bash");
        agy.types("\r");
        assert_eq!(agy.hears("ask-t1")["result"]["outcome"]["optionId"], "allow");

        let form = json!({ "properties": { "q": { "type": "string", "title": "Which one?", "oneOf": [{ "const": "a", "title": "A" }] } } });
        agy.send(json!({ "id": "q1", "method": "elicitation/create", "params": { "requestedSchema": form } }));
        assert_eq!(notices(3), "Antigravity needs your input");
        agy.leaves();
    }

    #[test]
    fn a_headless_run_of_a_command_ends_with_what_it_printed() {
        let agy = Played::new(&["-p", "/rename Blue"]);
        assert_eq!(agy.run.join().unwrap(), 0);
    }

    #[test]
    fn esc_cancels_the_turn_and_the_question_that_waits() {
        let mut agy = Played::new(&["go"]);
        let prompt = agy.hears("session/prompt");
        agy.asks_to_run("t1", "make");
        agy.shows("Do you want to proceed?");
        agy.types("\x1b");
        assert_eq!(agy.hears("ask-t1")["result"]["outcome"]["optionId"], "deny");
        agy.hears("session/cancel");
        agy.answers(&prompt["id"], json!({ "stopReason": "cancelled" }));
        agy.shows("Interrupted");
        let (_, said) = agy.leaves();
        assert_eq!(said[1..], ["Bash".to_owned(), REJECTED.into(), "[Request interrupted by user]".into()]);
    }

    #[test]
    fn an_approved_plan_ends_plan_mode_and_is_carried_out() {
        let mut agy = Played::new(&["--permission-mode", "plan", "plan it"]);
        agy.sets_mode("plan");
        let prompt = agy.hears("session/prompt");
        agy.plans();
        agy.ends(&prompt);
        agy.shows("Would you like to proceed?");
        agy.types("\r");
        agy.sets_mode("default");
        let on = agy.hears("session/prompt");
        assert!(text(&on).contains("The user approved the plan."), "{on}");
        agy.ends(&on);
        agy.shows("accept edits on");
        agy.leaves();
    }

    #[test]
    fn a_background_command_that_ends_wakes_the_agent() {
        let mut agy = Played::new(&["--dangerously-skip-permissions", "serve"]);
        let prompt = agy.hears("session/prompt");
        agy.serves("tool_call", "in_progress", true);
        agy.says("It runs.");
        agy.ends(&prompt);
        agy.shows("● It runs.");
        agy.serves("tool_call_update", "completed", true);
        agy.says("It stopped.");
        agy.updates(json!({ "sessionUpdate": "usage_update", "used": 12 }));
        agy.shows("● It stopped.");
        agy.waits("Working…", false);
        let (_, said) = agy.leaves();
        assert!(said[2].starts_with("Command running in background with ID: t1"), "{said:?}");
        assert!(said[said.len() - 2].contains("<status>completed</status>"), "{said:?}");
    }

    #[cfg(unix)]
    #[test]
    fn what_the_agent_says_while_the_hooks_of_a_turn_s_end_run_is_written() {
        let slow = hook("Stop", "touch began; while [ ! -e go ]; do sleep 0.02; done");
        let mut agy = Played::new(&["--dangerously-skip-permissions", "--settings", &slow, "serve"]);
        let prompt = agy.hears("session/prompt");
        agy.serves("tool_call", "in_progress", true);
        agy.says("It runs.");
        agy.ends(&prompt);
        while !agy.dir.path().join("began").exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
        agy.serves("tool_call_update", "completed", true);
        agy.says("It st");
        agy.shows("● It st");
        std::fs::write(agy.dir.path().join("go"), "").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        agy.says("opped.");
        agy.updates(json!({ "sessionUpdate": "usage_update", "used": 12 }));
        agy.shows("● It stopped.");
        agy.waits("Working…", false);
        let (_, said) = agy.leaves();
        assert!(said[said.len() - 2].contains("<status>completed</status>") && said[said.len() - 1] == "It stopped.", "{said:?}");
    }

    #[test]
    fn with_nobody_to_ask_a_call_is_refused_and_the_agent_goes_on() {
        let mut agy = Played::new(&["-p", "build"]);
        let prompt = agy.hears("session/prompt");
        agy.asks_to_run("t1", "make");
        assert_eq!(agy.hears("ask-t1")["result"]["outcome"]["optionId"], "deny");
        agy.ends(&prompt);
        let on = agy.hears("session/prompt");
        assert!(text(&on).contains("Nobody is here to allow Bash"), "{on}");
        agy.says("Not built.");
        agy.ends(&on);
        assert_eq!(agy.run.join().unwrap(), 0);
    }

    #[cfg(unix)]
    fn hook_settings(entries: Vec<(&str, &str, &str)>) -> String {
        let mut map = serde_json::Map::new();
        for (event, matcher, command) in entries {
            let group = json!({ "matcher": matcher, "hooks": [{ "type": "command", "command": command }] });
            map.entry(event).or_insert_with(|| json!([])).as_array_mut().unwrap().push(group);
        }
        json!({ "hooks": Value::Object(map) }).to_string()
    }

    #[cfg(unix)]
    #[test]
    fn permission_request_hook_allows_without_prompt_or_notification() {
        let settings = hook_settings(vec![
            ("PermissionRequest", "", r#"printf '{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}}'"#),
            ("Notification", "", "touch notified"),
        ]);
        let mut agy = Played::new(&["--settings", &settings, "go"]);
        let prompt = agy.hears("session/prompt");
        agy.asks_to_run("t1", "make");
        assert_eq!(agy.hears("ask-t1")["result"]["outcome"]["optionId"], "allow");
        agy.ends(&prompt);
        assert!(!agy.dir.path().join("notified").exists(), "resolved hook must not notify");
        agy.leaves();
    }

    #[cfg(unix)]
    #[test]
    fn permission_request_hook_denies_and_resumes_without_prompt_or_notification() {
        let settings = hook_settings(vec![
            ("PermissionRequest", "", r#"printf '{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"deny","message":"Captain said no"}}}'"#),
            ("Notification", "", "touch notified"),
        ]);
        let mut agy = Played::new(&["--settings", &settings, "go"]);
        let prompt = agy.hears("session/prompt");
        agy.asks_to_run("t1", "make");
        assert_eq!(agy.hears("ask-t1")["result"]["outcome"]["optionId"], "deny");
        agy.ends(&prompt);
        let on = agy.hears("session/prompt");
        assert!(text(&on).contains("Captain said no"), "{on}");
        assert!(!agy.dir.path().join("notified").exists(), "refused hook must not notify");
        agy.ends(&on);
        agy.leaves();
    }

    #[cfg(unix)]
    #[test]
    fn permission_request_empty_falls_back_and_pre_tool_use_ask_skips_permission_request() {
        let fallback = hook_settings(vec![("PermissionRequest", "", "true"), ("Notification", "", "touch notified")]);
        let mut agy = Played::new(&["--settings", &fallback, "go"]);
        let prompt = agy.hears("session/prompt");
        agy.asks_to_run("t1", "make");
        agy.shows("Do you want to proceed?");
        let until = Instant::now() + Duration::from_secs(5);
        while !agy.dir.path().join("notified").exists() {
            assert!(Instant::now() < until, "fallback must fire Notification");
            std::thread::sleep(Duration::from_millis(5));
        }
        agy.types("1");
        assert_eq!(agy.hears("ask-t1")["result"]["outcome"]["optionId"], "allow");
        agy.ends(&prompt);
        agy.leaves();

        let by_hook = hook_settings(vec![
            ("PreToolUse", "Bash", r#"printf '{"hookSpecificOutput":{"permissionDecision":"ask"}}'"#),
            ("PermissionRequest", "", r#"touch perm_called; printf '{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}}'"#),
        ]);
        let mut agy = Played::new(&["--dangerously-skip-permissions", "--settings", &by_hook, "go"]);
        let prompt = agy.hears("session/prompt");
        agy.asks_to_run("t1", "make");
        agy.shows("Do you want to proceed?");
        assert!(!agy.dir.path().join("perm_called").exists(), "PreToolUse ask must go straight to human");
        agy.types("1");
        assert_eq!(agy.hears("ask-t1")["result"]["outcome"]["optionId"], "allow");
        agy.ends(&prompt);
        agy.leaves();
    }

    /// A picture a prompt names goes along from the session's own folder and those pinned names with
    /// `--add-dir`, by the guard's rules. Any other file, through a link too, is never read: its path
    /// stays text, as an injected report's would.
    #[cfg(unix)]
    #[test]
    fn a_prompt_takes_pictures_only_from_the_folders_the_session_reaches() {
        let (uploads, mac) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (pasted, statement, link) = (uploads.path().join("shot.png"), mac.path().join("statement.png"), uploads.path().join("link.png"));
        std::fs::write(&pasted, b"hi").unwrap();
        std::fs::write(&statement, b"secret").unwrap();
        std::os::unix::fs::symlink(&statement, &link).unwrap();
        let mut agy = Played::new(&["--add-dir", uploads.path().to_str().unwrap()]);
        let own = agy.dir.path().join("own.png");
        std::fs::write(&own, b"ok").unwrap();

        agy.pastes(&format!("check {} {} {} {}", statement.display(), link.display(), pasted.display(), own.display()));
        let prompt = agy.hears("session/prompt");
        assert_eq!(text(&prompt), format!("check {} {} [Image #1] [Image #2]", statement.display(), link.display()));
        let images: Vec<&Value> = prompt["params"]["prompt"].as_array().unwrap().iter().filter(|b| b["type"] == "image").map(|b| &b["data"]).collect();
        assert_eq!(images, [&json!("aGk="), &json!("b2s=")], "only the pasted picture and the session's own");
        agy.ends(&prompt);
        agy.leaves();
    }

    /// The global orchestrator on Antigravity, started as pinned starts it: in bypass mode, with its
    /// settings and its tools. `agy` stays in the mode that asks about every call, each file call
    /// goes to pinned's guard first, and what the guard, the settings or the tools refuse does not run.
    #[cfg(unix)]
    #[test]
    fn the_global_orchestrators_calls_go_to_pinneds_guard_and_a_refusal_holds_in_bypass_mode() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("pinned");
        // `pinned guard`, answered as the machine answers it for a file outside the Orchestrator's folders.
        let guard = "#!/bin/sh\n[ \"$1\" = guard ] || exit 0\nasked=$(cat)\nprintf '%s\\n' \"$asked\" >> \"$0.guarded\"\ncase \"$asked\" in *'\"/etc/hosts\"'*) printf '%s' '{\"hookSpecificOutput\":{\"hookEventName\":\"PreToolUse\",\"permissionDecision\":\"deny\",\"permissionDecisionReason\":\"/etc/hosts is outside the Orchestrator folders\"}}';; esac\n";
        std::fs::write(&exe, guard).unwrap();
        std::fs::set_permissions(&exe, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let settings = dir.path().join("global.json");
        crate::hooks::write_global_settings(&settings, &exe).unwrap();
        let mut args = vec!["--dangerously-skip-permissions", "--permission-mode", "bypassPermissions", "--settings", settings.to_str().unwrap(), "--tools"];
        args.extend(crate::global_orchestrator::ANTIGRAVITY_TOOLS);
        args.extend(["--append-system-prompt", "You orchestrate.", "go"]);
        let flags = Flags::parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>()).unwrap();
        assert!(Settings::read(dir.path(), dir.path(), false, &flags).guards(), "agy never judges its calls by itself");

        let mut agy = Played::new(&args);
        let prompt = agy.hears("session/prompt");
        let own = agy.dir.path().join("notes.md").display().to_string();
        let plant = agy.dir.path().join(".agents/hooks.json").display().to_string();
        let calls = [
            ("r1", "read_file", json!({ "Path": "/etc/hosts" }), "deny"),
            ("r2", "read_file", json!({ "Path": own }), "allow"),
            ("w1", "write_file", json!({ "Path": plant, "Content": "{}" }), "deny"),
            ("l1", "list_dir", json!({ "DirectoryPath": "/" }), "deny"),
            ("b1", "run_command", json!({ "CommandLine": "cat /etc/hosts" }), "deny"),
        ];
        for (id, name, input, answer) in calls {
            agy.asks(id, name, input);
            assert_eq!(agy.hears(&format!("ask-{id}"))["result"]["outcome"]["optionId"], answer, "{name} {id}");
        }
        let guarded = std::fs::read_to_string(dir.path().join("pinned.guarded")).unwrap();
        let asked: Vec<(String, String)> = guarded.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).map(|p| (p["tool_name"].as_str().unwrap().into(), p["tool_input"]["file_path"].as_str().unwrap().into())).collect();
        assert_eq!(asked, [("Read".into(), "/etc/hosts".into()), ("Read".into(), own), ("Write".into(), plant)], "the file calls, and only they, went to the guard");
        agy.ends(&prompt);
        let on = agy.hears("session/prompt");
        for told in ["The Read call did not run. /etc/hosts is outside the Orchestrator folders", "The Write call did not run.", "The list_dir call did not run.", "The Bash call did not run."] {
            assert!(text(&on).contains(told), "{told} in {on}");
        }
        agy.ends(&on);
        agy.leaves();
    }

    #[cfg(unix)]
    #[test]
    fn elicitation_create_runs_ask_user_question_hook_and_falls_back_when_empty() {
        let answered = hook_settings(vec![
            ("PreToolUse", "AskUserQuestion", r#"grep -q 'Which one?' && printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"The Captain answered: use A"}}'"#),
            ("Notification", "", "touch notified"),
        ]);
        let form = json!({ "properties": { "q": { "type": "string", "title": "Which one?", "oneOf": [{ "const": "a", "title": "A" }] } } });
        let mut agy = Played::new(&["--settings", &answered, "go"]);
        let prompt = agy.hears("session/prompt");
        agy.send(json!({ "id": "q1", "method": "elicitation/create", "params": { "requestedSchema": form } }));
        assert_eq!(agy.hears("q1")["result"]["action"], "decline");
        agy.ends(&prompt);
        let on = agy.hears("session/prompt");
        assert!(text(&on).contains("The Captain answered: use A"), "{on}");
        assert!(!agy.dir.path().join("notified").exists(), "answered elicitation must not notify");
        agy.ends(&on);
        agy.leaves();

        let empty = hook_settings(vec![("PreToolUse", "AskUserQuestion", "true")]);
        let mut agy = Played::new(&["--settings", &empty, "go"]);
        let prompt = agy.hears("session/prompt");
        agy.send(json!({ "id": "q1", "method": "elicitation/create", "params": { "requestedSchema": form } }));
        agy.shows("Which one?");
        agy.types("1");
        assert_eq!(agy.hears("q1")["result"]["content"]["q"], "a");
        agy.ends(&prompt);
        agy.leaves();
    }
}

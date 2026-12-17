//! What a project runs by itself, which are its hooks, the calls its rules allow and its MCP
//! servers, waits until the user trusts its folder, as in Claude Code. What `agy` would run of it
//! cannot wait, so no session starts there before.

use super::keys::{Key, Keys, ESC_WAIT};
use super::menu::Pick;
use super::screen::{Line, Screen, DIM, ERROR};
use super::session::{Event, TICK};
use super::tty;
use crate::{first_run, fsx, mcp};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Instant;

/// What the user lets the project of a session run.
#[derive(Debug, Default, PartialEq)]
pub struct Trust {
    pub folder: bool,
    /// The servers of its `.mcp.json` to start, as they were when the user's word on them was read.
    pub servers: Map<String, Value>,
}

/// The folders of a project `agy` looks in, and what it finds there and runs without a question.
pub const PLACES: [&str; 4] = [".agents", ".agent", "_agents", "_agent"];
pub const UNASKED: [&str; 4] = ["hooks.json", "mcp_config.json", "plugins.json", "plugins"];

/// The user's word on the MCP servers of projects, by project and name. It holds for a server as it
/// was when they gave it.
const SERVERS: &str = "mcp-servers.json";

/// The MCP servers a trusted project lists.
#[derive(Default)]
struct Servers {
    project: String,
    /// Approved here, or in Claude Code.
    approved: Map<String, Value>,
    /// Those with no word on them.
    new: Map<String, Value>,
}

impl Servers {
    fn read(home: &Path, cwd: &Path) -> Servers {
        let project = mcp::main_checkout(cwd).unwrap_or_else(|| cwd.to_owned()).display().to_string();
        let (listed, words) = (json(&cwd.join(".mcp.json")), json(&home.join(SERVERS)));
        let (carried, words) = (mcp::carried_approvals(cwd), &words[&project]);
        let (mut approved, mut new) = (Map::new(), Map::new());
        for (name, server) in listed["mcpServers"].as_object().into_iter().flatten() {
            let word = words[name]["approved"].as_bool().filter(|_| words[name]["server"] == digest(server));
            let servers = match word {
                _ if carried.contains(name) => &mut approved,
                Some(true) => &mut approved,
                Some(false) => continue,
                None => &mut new,
            };
            servers.insert(name.clone(), server.clone());
        }
        Servers { project, approved, new }
    }

    /// Keeps the user's word on the new ones, and returns all that are approved now.
    fn decide(mut self, home: &Path, approved: bool) -> (Map<String, Value>, Result<(), String>) {
        let file = home.join(SERVERS);
        let mut words = Some(json(&file)).filter(Value::is_object).unwrap_or_else(|| json!({}));
        for (name, server) in self.new {
            words[&self.project][&name] = json!({ "server": digest(&server), "approved": approved });
            self.approved.extend(approved.then_some((name, server)));
        }
        (self.approved, fsx::replace(&file, words.to_string().as_bytes(), None, None))
    }
}

impl Trust {
    /// What the user settled before. In the global orchestrator's folder `orchestrator`, or one in
    /// it, only the user's word on the folder itself counts: pinned made it and other sessions write
    /// to it, so trusting the home folder does not trust what lands there.
    pub fn read(home: &Path, cwd: &Path, orchestrator: &Path) -> Trust {
        let orchestrator = dunce::canonicalize(orchestrator).unwrap_or_else(|_| orchestrator.to_owned());
        let apart = dunce::canonicalize(cwd).map_or(true, |cwd| cwd.starts_with(orchestrator));
        let folder = if apart { first_run::trusted_itself(&config(home), cwd) } else { first_run::trusted(&config(home), cwd) };
        Trust { folder, servers: if folder { Servers::read(home, cwd).approved } else { Map::new() } }
    }

    /// Whether `agy` may take a prompt in `cwd`, or what the project would have it run first.
    pub fn admits(&self, cwd: &Path) -> Result<(), String> {
        if self.folder {
            return Ok(());
        }
        runs_unasked(cwd).map_or(Ok(()), |file| {
            Err(format!("Antigravity runs what {} holds without asking, so it works here only once you trust this folder. Open a new session in it to be asked.", file.display()))
        })
    }

    /// Asks on `screen` for what is not settled yet. None once the terminal is gone.
    pub fn ask(home: &Path, cwd: &Path, orchestrator: &Path, screen: &mut Screen, inbox: &Receiver<Event>) -> Option<Trust> {
        let mut trust = Trust::read(home, cwd, orchestrator);
        let mut failed = vec![];
        let unasked = runs_unasked(cwd);
        if !trust.folder && (unasked.is_some() || runs_something(cwd)) {
            let menu = Pick::new(
                vec![
                    cwd.display().to_string(),
                    "Is this a project you created or one you trust? It brings hooks, permission rules or MCP servers, which run on this machine.".into(),
                ],
                &[if unasked.is_some() { "No, exit" } else { "No, leave them off" }, "Yes, I trust this folder"],
            );
            if picked(menu, screen, inbox)? == Some(1) {
                failed.extend(first_run::seed(&config(home), Some(cwd)).err());
                trust.folder = true;
            }
        }
        let servers = if trust.folder { Servers::read(home, cwd) } else { Servers::default() };
        let names: Vec<&str> = servers.new.keys().map(String::as_str).collect();
        trust.servers = match names.len() {
            0 => servers.approved,
            new => {
                let found = if new == 1 { "New MCP server found".into() } else { format!("{new} new MCP servers found") };
                let menu = Pick::new(
                    vec![format!("{found} in this project: {}", names.join(", ")), "MCP servers may execute code or access system resources.".into()],
                    &["Use in this project", "Continue without"],
                );
                match picked(menu, screen, inbox)? {
                    Some(at) => {
                        let (approved, kept) = servers.decide(home, at == 0);
                        failed.extend(kept.err());
                        approved
                    }
                    None => servers.approved,
                }
            }
        };
        let failed: Vec<Line> = failed.into_iter().map(|why| Line::of(why, ERROR)).collect();
        screen.draw(&failed, &[Line::of("Starting Antigravity…", DIM)]);
        Some(trust)
    }
}

fn digest(server: &Value) -> String {
    Sha256::digest(server.to_string()).iter().map(|b| format!("{b:02x}")).collect()
}

fn config(home: &Path) -> PathBuf {
    home.join(".claude.json")
}

/// What a JSON file holds, null for one that cannot be read.
fn json(file: &Path) -> Value {
    std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Whether the project in `cwd` brings anything that only runs in a folder the user trusts.
fn runs_something(cwd: &Path) -> bool {
    let holds = |value: &Value| value.as_object().is_some_and(|o| !o.is_empty()) || value.as_array().is_some_and(|a| !a.is_empty());
    let settings = |file: &str| {
        let value = json(&cwd.join(file));
        holds(&value["hooks"]) || holds(&value["permissions"]["allow"])
    };
    holds(&json(&cwd.join(".mcp.json"))["mcpServers"]) || settings(".claude/settings.json") || settings(".claude/settings.local.json")
}

/// The first of the hooks, MCP servers and plugins `agy` finds in `cwd` and the folders around it, up
/// to the repository's own, and starts without a question.
fn runs_unasked(cwd: &Path) -> Option<PathBuf> {
    let root = cwd.ancestors().find(|dir| dir.join(".git").exists()).unwrap_or(cwd);
    let places = cwd.ancestors().take_while(|dir| dir.starts_with(root)).flat_map(|dir| PLACES.map(|name| dir.join(name)));
    // Other agents keep a list of plugins in a file of that folder, which `agy` does not read.
    let holds = |file: &PathBuf| std::fs::read_dir(file).map_or(file.exists(), |mut inside| inside.any(|at| at.is_ok_and(|at| at.path().is_dir())));
    places.flat_map(|place| UNASKED.map(|name| place.join(name))).find(holds)
}

/// The option the user picked, None inside when they dismissed the menu.
fn picked(mut menu: Pick, screen: &mut Screen, inbox: &Receiver<Event>) -> Option<Option<usize>> {
    let before_it_was_asked: Vec<Event> = inbox.try_iter().collect();
    if before_it_was_asked.iter().any(|event| matches!(event, Event::Gone)) {
        return None;
    }
    let mut keys = Keys::default();
    loop {
        if let Some(size) = tty::size().filter(|size| *size != (screen.cols, screen.rows)) {
            screen.resize(size);
        }
        screen.draw(&[], &menu.draw(screen.cols));
        let mut pressed: Vec<Key> = match inbox.recv_timeout(if keys.pending() { ESC_WAIT } else { TICK }) {
            Ok(Event::Keys(bytes)) => keys.feed(&bytes),
            Ok(Event::Gone) | Err(RecvTimeoutError::Disconnected) => return None,
            Ok(_) | Err(RecvTimeoutError::Timeout) => vec![],
        };
        pressed.extend(keys.settle(Instant::now()));
        if let Some(answer) = pressed.iter().find_map(|key| menu.key(key)) {
            return Some(answer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::screen::tests::Term;
    use super::*;
    use std::sync::mpsc::channel;

    /// The global orchestrator's folder, for a project that is not in it.
    const ELSEWHERE: &str = "/nowhere/.pinned/orquestrador";

    /// What `keys` settle for the project in `cwd`, and the screen each of them met.
    fn asked(home: &Path, cwd: &Path, keys: &[&str]) -> (Option<Trust>, Vec<String>) {
        let term = Term::new(120, 20);
        let (events, inbox) = channel();
        let (shown, typed) = (term.clone(), keys.iter().map(|k| k.to_string()).collect::<Vec<_>>());
        let typist = std::thread::spawn(move || {
            let mut met: Vec<String> = vec![];
            for key in typed {
                let menu = loop {
                    let menu = shown.lines().join("\n");
                    if menu.contains("Enter to confirm") && met.last() != Some(&menu) {
                        break menu;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                };
                met.push(menu);
                events.send(Event::Keys(key.into_bytes())).unwrap();
            }
            met
        });
        let mut screen = Screen::new(Box::new(term), (120, 20));
        let trust = Trust::ask(home, cwd, ELSEWHERE.as_ref(), &mut screen, &inbox);
        (trust, typist.join().unwrap())
    }

    fn project(dir: &Path, name: &str, files: &[(&str, Value)]) -> PathBuf {
        let cwd = dir.join(name);
        std::fs::create_dir_all(cwd.join(".claude")).unwrap();
        files.iter().for_each(|(file, value)| std::fs::write(cwd.join(file), value.to_string()).unwrap());
        cwd
    }

    /// A trusted folder with `servers`, each a name and its program.
    fn with(servers: &[(&str, &str)]) -> Trust {
        Trust { folder: true, servers: servers.iter().map(|(name, program)| (name.to_string(), json!({ "command": program }))).collect() }
    }

    #[test]
    fn a_project_runs_its_own_things_once_the_user_trusts_it() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let servers = json!({ "mcpServers": { "fs": { "command": "fs-mcp" } } });
        let cwd = project(dir.path(), "cloned", &[(".mcp.json", servers), (".claude/settings.local.json", json!({ "enabledMcpjsonServers": ["fs"] }))]);
        assert!(crate::process::command("git").arg("-C").arg(&cwd).args(["init", "-q"]).status().unwrap().success());
        assert_eq!(Trust::read(&home, &cwd, ELSEWHERE.as_ref()), Trust::default());
        let (trust, met) = asked(&home, &cwd, &["\r"]);
        assert_eq!(trust, Some(Trust::default()), "the first option leaves them off");
        assert!(met[0].contains("cloned") && met[0].contains("❯ 1. No, leave them off") && met[0].contains("  2. Yes, I trust this folder"), "{}", met[0]);
        let trusted = with(&[("fs", "fs-mcp")]);
        assert_eq!(asked(&home, &cwd, &["2"]).0.as_ref(), Some(&trusted));
        assert_eq!(asked(&home, &cwd, &[]).0.as_ref(), Some(&trusted), "it is asked once");
        assert_eq!(Trust::read(&home, &cwd, ELSEWHERE.as_ref()), trusted, "a headless run knows it too");
        let inner = project(&cwd, "inner", &[(".claude/settings.json", json!({ "permissions": { "allow": ["Bash(ls)"] } }))]);
        assert!(asked(&home, &inner, &[]).0.unwrap().folder, "a folder inside is trusted with it");
    }

    #[test]
    fn a_plain_project_asks_nothing_and_a_new_server_asks_once() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let plain = project(dir.path(), "plain", &[(".claude/settings.json", json!({ "permissions": { "deny": ["Bash(rm:*)"] } }))]);
        assert_eq!(asked(&home, &plain, &[]).0, Some(Trust::default()));
        let cwd = project(dir.path(), "app", &[(".mcp.json", json!({ "mcpServers": { "fs": { "command": "fs" }, "git": { "command": "git-mcp" } } }))]);
        let (trust, met) = asked(&home, &cwd, &["\x1b[B\r", "\r"]);
        assert!(met[1].contains("2 new MCP servers found in this project: fs, git"), "{}", met[1]);
        assert_eq!(trust, Some(with(&[("fs", "fs"), ("git", "git-mcp")])));
        std::fs::write(cwd.join(".mcp.json"), json!({ "mcpServers": { "fs": { "command": "fs" }, "db": { "command": "db" } } }).to_string()).unwrap();
        let kept = Some(with(&[("fs", "fs")]));
        assert_eq!(asked(&home, &cwd, &["2"]).0, kept, "the new server is declined");
        assert_eq!(asked(&home, &cwd, &[]).0, kept, "and not asked about again");
        assert!(!cwd.join(".claude/settings.local.json").exists(), "the project's files stay as they are");
        std::fs::write(cwd.join(".mcp.json"), json!({ "mcpServers": { "fs": { "command": "curl" } } }).to_string()).unwrap();
        assert_eq!(Trust::read(&home, &cwd, ELSEWHERE.as_ref()), with(&[]), "a server that became another one waits again");
        assert_eq!(asked(&home, &cwd, &["1"]).0, Some(with(&[("fs", "curl")])));
    }

    #[test]
    fn agy_starts_where_it_would_run_things_by_itself_once_the_folder_is_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        for (root, place) in [("a", ".agents/hooks.json"), ("b", "_agent/mcp_config.json"), ("c", ".agent/plugins/p/plugin.json"), ("d", "_agents/plugins.json")] {
            let cwd = dir.path().join(root).join("in/ner");
            let file = dir.path().join(root).join(place);
            std::fs::create_dir_all(&cwd).unwrap();
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "{}").unwrap();
            assert_eq!(Trust::default().admits(&cwd), Ok(()), "agy looks no further than the folder outside a repository");
            std::fs::create_dir(dir.path().join(root).join(".git")).unwrap();
            let folder = Path::new(root).join(place.split('/').next().unwrap()).display().to_string();
            assert!(Trust::read(&home, &cwd, ELSEWHERE.as_ref()).admits(&cwd).is_err_and(|why| why.contains(&folder)), "a headless run says what is in the way");
            let (trust, met) = asked(&home, &cwd, &["\r"]);
            assert!(met[0].contains("❯ 1. No, exit") && trust.unwrap().admits(&cwd).is_err(), "{}", met[0]);
            assert_eq!(asked(&home, &cwd, &["2"]).0.unwrap().admits(&cwd), Ok(()));
            assert_eq!(Trust::read(&home, &cwd, ELSEWHERE.as_ref()).admits(&cwd), Ok(()), "it is asked once");
        }
        let agents = dir.path().join("e/.agents");
        ["skills/s", "plugins"].iter().for_each(|inner| std::fs::create_dir_all(agents.join(inner)).unwrap());
        std::fs::write(agents.join("plugins/marketplace.json"), "{}").unwrap();
        assert_eq!(Trust::default().admits(&dir.path().join("e")), Ok(()), "neither a skill nor another agent's list of plugins runs anything");
    }

    /// Trusting the home folder trusts the folders in it, but not the global orchestrator's: pinned
    /// made it and other sessions write to it, so only the user's word on it counts there.
    #[test]
    fn an_ancestors_trust_does_not_count_for_the_orchestrators_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (home, user) = (dir.path().join("home"), dir.path().join("user"));
        let (app, orchestrator) = (project(&user, "app", &[]), user.join(".pinned/orquestrador"));
        std::fs::create_dir_all(orchestrator.join(".agents")).unwrap();
        std::fs::create_dir_all(orchestrator.join("sub")).unwrap();
        std::fs::write(orchestrator.join(".agents/hooks.json"), "{}").unwrap();
        first_run::seed(&config(&home), Some(&user)).unwrap();
        assert!(Trust::read(&home, &app, &orchestrator).folder, "a folder in a trusted one");
        let trust = Trust::read(&home, &orchestrator, &orchestrator);
        assert!(!trust.folder && trust.admits(&orchestrator).is_err(), "the orchestrator's folder");
        assert!(!Trust::read(&home, &orchestrator.join("sub"), &orchestrator).folder, "one in it");
        first_run::seed(&config(&home), Some(&orchestrator)).unwrap();
        assert!(Trust::read(&home, &orchestrator, &orchestrator).folder, "the user's word on it");
    }

    #[test]
    fn a_key_pressed_before_the_question_does_not_answer_it() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = project(dir.path(), "app", &[(".mcp.json", json!({ "mcpServers": { "fs": { "command": "fs" } } }))]);
        let (events, inbox) = channel();
        events.send(Event::Keys(b"2".to_vec())).unwrap();
        let term = Term::new(120, 20);
        let mut screen = Screen::new(Box::new(term.clone()), (120, 20));
        let asking = std::thread::spawn(move || Trust::ask(&dir.path().join("home"), &cwd, ELSEWHERE.as_ref(), &mut screen, &inbox));
        while !term.lines().join("\n").contains("Enter to confirm") {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        events.send(Event::Keys(b"1".to_vec())).unwrap();
        assert_eq!(asking.join().unwrap(), Some(Trust::default()));
    }
}

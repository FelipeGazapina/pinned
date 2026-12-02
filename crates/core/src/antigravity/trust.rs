//! What a project runs by itself, which are its hooks, the calls its rules allow and its MCP
//! servers, waits until the user trusts its folder, as in Claude Code.

use super::keys::{Key, Keys};
use super::menu::Pick;
use super::screen::{Line, Screen, DIM, ERROR};
use super::session::{Event, ESC_WAIT, TICK};
use super::tty;
use crate::{first_run, mcp};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};

/// What the user lets the project of a session run.
#[derive(Debug, Default, PartialEq)]
pub struct Trust {
    pub folder: bool,
    /// The servers of its `.mcp.json` to start.
    pub servers: Vec<String>,
}

impl Trust {
    /// What the user settled before, in this account for the folder and in any for its servers.
    pub fn read(home: &Path, cwd: &Path) -> Trust {
        let folder = first_run::trusted(&config(home), cwd);
        Trust { folder, servers: if folder { mcp::carried_approvals(cwd) } else { vec![] } }
    }

    /// Asks on `screen` for what is not settled yet. None once the terminal is gone.
    pub fn ask(home: &Path, cwd: &Path, screen: &mut Screen, inbox: &Receiver<Event>) -> Option<Trust> {
        let mut trust = Trust::read(home, cwd);
        let mut failed = vec![];
        if !trust.folder && runs_something(cwd) {
            let menu = Pick::new(
                vec![
                    cwd.display().to_string(),
                    "Is this a project you created or one you trust? It brings hooks, permission rules or MCP servers, which run on this machine.".into(),
                ],
                &["No, leave them off", "Yes, I trust this folder"],
            );
            if picked(menu, screen, inbox)? == Some(1) {
                failed.extend(first_run::seed(&config(home), Some(cwd)).err());
                trust = Trust { folder: true, servers: mcp::carried_approvals(cwd) };
            }
        }
        let new = if trust.folder { mcp::undecided_servers(cwd) } else { vec![] };
        if !new.is_empty() {
            let found = if new.len() == 1 { "New MCP server found".into() } else { format!("{} new MCP servers found", new.len()) };
            let menu = Pick::new(
                vec![format!("{found} in this project: {}", new.join(", ")), "MCP servers may execute code or access system resources.".into()],
                &["Use in this project", "Continue without"],
            );
            if let Some(at) = picked(menu, screen, inbox)? {
                failed.extend(mcp::decide_servers(cwd, &new, at == 0).err());
                trust.servers.extend(new.into_iter().filter(|_| at == 0));
            }
        }
        let failed: Vec<Line> = failed.into_iter().map(|why| Line::of(why, ERROR)).collect();
        screen.draw(&failed, &[Line::of("Starting Antigravity…", DIM)]);
        Some(trust)
    }
}

fn config(home: &Path) -> PathBuf {
    home.join(".claude.json")
}

/// Whether the project in `cwd` brings anything that only runs in a folder the user trusts.
fn runs_something(cwd: &Path) -> bool {
    let json = |file: &str| std::fs::read(cwd.join(file)).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).unwrap_or_default();
    let holds = |value: &Value| value.as_object().is_some_and(|o| !o.is_empty()) || value.as_array().is_some_and(|a| !a.is_empty());
    let settings = |file: &str| {
        let value = json(file);
        holds(&value["hooks"]) || holds(&value["permissions"]["allow"])
    };
    holds(&json(".mcp.json")["mcpServers"]) || settings(".claude/settings.json") || settings(".claude/settings.local.json")
}

/// The option the user picked, None inside when they dismissed the menu.
fn picked(mut menu: Pick, screen: &mut Screen, inbox: &Receiver<Event>) -> Option<Option<usize>> {
    let mut keys = Keys::default();
    loop {
        if let Some(size) = tty::size().filter(|size| *size != (screen.cols, screen.rows)) {
            screen.resize(size);
        }
        screen.draw(&[], &menu.draw(screen.cols));
        let pressed: Vec<Key> = match inbox.recv_timeout(if keys.pending() { ESC_WAIT } else { TICK }) {
            Ok(Event::Keys(bytes)) => keys.feed(&bytes),
            Ok(Event::Gone) | Err(RecvTimeoutError::Disconnected) => return None,
            Ok(_) => vec![],
            Err(RecvTimeoutError::Timeout) => keys.settle(),
        };
        if let Some(answer) = pressed.iter().find_map(|key| menu.key(key)) {
            return Some(answer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::screen::tests::Term;
    use super::*;
    use serde_json::json;
    use std::sync::mpsc::channel;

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
        let trust = Trust::ask(home, cwd, &mut screen, &inbox);
        (trust, typist.join().unwrap())
    }

    fn project(dir: &Path, name: &str, files: &[(&str, Value)]) -> PathBuf {
        let cwd = dir.join(name);
        std::fs::create_dir_all(cwd.join(".claude")).unwrap();
        files.iter().for_each(|(file, value)| std::fs::write(cwd.join(file), value.to_string()).unwrap());
        cwd
    }

    #[test]
    fn a_project_runs_its_own_things_once_the_user_trusts_it() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let servers = json!({ "mcpServers": { "fs": { "command": "fs-mcp" } } });
        // A repository may come with its own approvals, which are nobody's word.
        let cwd = project(dir.path(), "cloned", &[(".mcp.json", servers), (".claude/settings.local.json", json!({ "enabledMcpjsonServers": ["fs"] }))]);
        assert_eq!(Trust::read(&home, &cwd), Trust::default());
        let (trust, met) = asked(&home, &cwd, &["\r"]);
        assert_eq!(trust, Some(Trust::default()), "the first option leaves them off");
        assert!(met[0].contains("cloned") && met[0].contains("❯ 1. No, leave them off") && met[0].contains("  2. Yes, I trust this folder"), "{}", met[0]);
        let trusted = Trust { folder: true, servers: vec!["fs".into()] };
        assert_eq!(asked(&home, &cwd, &["2"]).0.as_ref(), Some(&trusted));
        assert_eq!(asked(&home, &cwd, &[]).0.as_ref(), Some(&trusted), "it is asked once");
        assert_eq!(Trust::read(&home, &cwd), trusted, "a headless run knows it too");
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
        assert_eq!(trust, Some(Trust { folder: true, servers: vec!["fs".into(), "git".into()] }));
        std::fs::write(cwd.join(".mcp.json"), json!({ "mcpServers": { "fs": { "command": "fs" }, "db": { "command": "db" } } }).to_string()).unwrap();
        let kept = Some(Trust { folder: true, servers: vec!["fs".into()] });
        assert_eq!(asked(&home, &cwd, &["2"]).0, kept, "the new server is declined");
        assert_eq!(asked(&home, &cwd, &[]).0, kept, "and not asked about again");
    }
}

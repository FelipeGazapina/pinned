//! Antigravity sessions, over the Agent Client Protocol server in Google's own CLI, `agy acp`.
//!
//! `pinned antigravity <agy> <flags>` takes the command line pinned starts Claude Code with and
//! behaves as Claude Code does to the rest of pinned: the same keys, menus, transcript and hooks.
//! Google's login, its models and its tools stay with `agy`, which runs on a profile of its own.

mod acp;
mod failure;
mod flags;
mod input;
mod install;
mod keys;
mod kit;
mod menu;
mod policy;
mod profile;
mod prompt;
mod screen;
mod session;
mod tools;
mod transcript;
mod trust;
mod tty;
mod view;

pub use profile::{saved_models, DEFAULT_HOME, HOME_ENV};

use flags::{Flags, Format, Mode};
use kit::Kit;
use policy::Settings;
use profile::{Profile, Running};
use screen::Screen;
use serde_json::json;
use session::{Event, Front, Session, Start};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use trust::Trust;

pub const SUBCOMMAND: &str = "antigravity";
pub const LOGIN: &str = "--login";
pub const STATUS: &str = "--status";
const INSTALL: &str = "--install";

/// The commands a session runs itself, as the composer's `/` menu lists them.
pub const COMMANDS: &[(&str, &str)] = &[
    ("clear", "Start a new conversation with empty context"),
    ("compact", "Free up context by summarizing the conversation so far"),
    ("effort", "Set how long the model thinks"),
    ("exit", "End this session"),
    ("model", "Set the model of this session"),
    ("plan", "Turn plan mode on"),
    ("reload-skills", "Pick up skills added or changed on disk during this session"),
    ("rename", "Rename the current conversation"),
];

/// Runs `args`, the path of `agy` and then the flags, and returns the exit code.
pub fn main(args: &[String]) -> i32 {
    let Some((agy, rest)) = args.split_first() else {
        eprintln!("usage: pinned {SUBCOMMAND} <path to agy> [{LOGIN} | {STATUS} | {INSTALL} | Claude Code's flags]");
        return 2;
    };
    let (agy, profile) = (Path::new(agy), Profile::of_env());
    let flags = match Flags::parse(rest) {
        Ok(flags) => flags,
        Err(why) => {
            eprintln!("{why}");
            return 1;
        }
    };
    let ended = match rest.first().map(String::as_str) {
        Some(LOGIN) => login(&profile, agy),
        Some(STATUS) => {
            println!("{}", json!({ "loggedIn": profile.signed_in(agy) }));
            Ok(0)
        }
        Some(INSTALL) => {
            if agy.is_file() {
                Ok(0)
            } else {
                install::newest(agy).map(|()| 0)
            }
        }
        _ => std::env::current_dir().map_err(|e| e.to_string()).and_then(|here| converse(profile, agy, &flags, here)),
    };
    ended.unwrap_or_else(|why| {
        if flags.format != Format::Text {
            println!("{}", json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": why }));
        }
        eprintln!("{why}");
        1
    })
}

/// Signs in to Google as `agy` does it by itself, and keeps the models of the account.
fn login(profile: &Profile, agy: &Path) -> Result<i32, String> {
    if !agy.is_file() {
        install::offer(agy)?;
    }
    let signed = profile.login(agy)?;
    if signed == 0 {
        profile.read_models(agy).map_err(|e| e.to_string())?;
        println!("Signed in to Antigravity.");
    }
    Ok(signed)
}

fn converse(profile: Profile, agy: &Path, flags: &Flags, here: PathBuf) -> Result<i32, String> {
    let cwd = flags.worktree.as_ref().map_or(Ok(here.clone()), |name| crate::branches::named_worktree(&here, name))?;
    let first = if flags.print { Some(asked(flags)?) } else { flags.prompt.clone() };
    let ephemeral = flags.ephemeral.then(tempfile::tempdir).transpose().map_err(|e| e.to_string())?;
    let (events, inbox) = channel();
    let (mut front, _raw) = if flags.print {
        (Front::Print(flags.format), None)
    } else {
        let raw = tty::Raw::start().map_err(|e| format!("this needs a terminal: {e}"))?;
        read_keys(events.clone());
        (Front::Terminal(Screen::new(Box::new(std::io::stdout()), tty::size().unwrap_or((80, 24)))), Some(raw))
    };
    let trust = match &mut front {
        Front::Terminal(screen) => match Trust::ask(&profile.home, &cwd, screen, &inbox) {
            Some(trust) => trust,
            None => return Ok(0),
        },
        Front::Print(_) => Trust::read(&profile.home, &cwd),
    };
    trust.admits(&cwd)?;
    let kit = Kit::read(&profile.home, &cwd, &trust.servers, flags);
    let mut settings = Settings::read(&profile.home, &cwd, trust.folder, flags);
    settings.read_freely(kit.skill_dirs());
    let from_agent = events.clone();
    let Running { agent, child } = profile.start(agy, &cwd, move |message| drop(from_agent.send(Event::Agent(message)))).map_err(|e| e.to_string())?;
    let start = Start {
        keeps: ephemeral.as_ref().map_or_else(|| profile.home.clone(), |dir| dir.path().to_owned()),
        profile,
        cwd,
        trust,
        settings,
        kit,
        mode: flags.mode.unwrap_or(if flags.bypass { Mode::Bypass } else { Mode::Manual }),
        bypass: flags.bypass,
        name: flags.name.clone(),
        resume: flags.resume.clone(),
        model: flags.model.clone(),
        effort: flags.effort.clone(),
    };
    let ended = Session::open(agent, start, front, events).map(|session| session.run(inbox, first));
    profile::stop(child);
    ended
}

/// The prompt of a headless run, from its arguments or its stdin.
fn asked(flags: &Flags) -> Result<String, String> {
    let mut prompt = flags.prompt.clone().unwrap_or_default();
    if flags.prompt.is_none() {
        std::io::stdin().read_to_string(&mut prompt).map_err(|e| e.to_string())?;
    }
    if let Some(schema) = &flags.schema {
        prompt.push_str(&format!("\n\nAnswer with JSON alone, in no code block, that fits this JSON schema:\n{schema}"));
    }
    Ok(prompt)
}

fn read_keys(events: Sender<Event>) {
    std::thread::spawn(move || {
        let mut bytes = [0; 4096];
        loop {
            let event = match std::io::stdin().read(&mut bytes) {
                Ok(read) if read > 0 => Event::Keys(bytes[..read].to_vec()),
                _ => Event::Gone,
            };
            let gone = matches!(event, Event::Gone);
            if events.send(event).is_err() || gone {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_keeps_an_agy_that_is_there_and_downloads_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let agy = dir.path().join("agy");
        std::fs::write(&agy, "kept").unwrap();
        assert_eq!(main(&[agy.display().to_string(), INSTALL.to_owned()]), 0);
        assert_eq!(std::fs::read(&agy).unwrap(), b"kept");
    }

    #[test]
    fn a_headless_run_starts_nothing_where_the_project_would_run_things_first() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".agents")).unwrap();
        std::fs::write(dir.path().join(".agents/hooks.json"), "{}").unwrap();
        let flags = Flags::parse(&["-p".to_owned(), "hi".to_owned()]).unwrap();
        let run = || converse(Profile { home: dir.path().join("home") }, Path::new("no-agy"), &flags, dir.path().to_owned()).unwrap_err();
        assert!(run().contains("hooks.json"), "{}", run());
        std::fs::remove_dir_all(dir.path().join(".agents")).unwrap();
        assert!(!run().contains(".agents"), "{}", run());
    }
}

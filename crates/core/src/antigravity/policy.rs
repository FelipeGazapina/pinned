//! What may run: Claude Code's permission rules and hooks, read from the settings a session
//! starts with and applied to the calls `agy` asks about.

use super::flags::{Flags, Mode};
use super::menu::Again;
use super::tools::Call;
use super::trust::{PLACES, UNASKED};
use crate::preauth::never::{command_lines, walk};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default)]
pub struct Settings {
    hooks: Vec<Hook>,
    allow: Vec<String>,
    ask: Vec<String>,
    deny: Vec<String>,
    /// The only tools of `agy`'s own that may run, where a session names them.
    tools: Option<Vec<String>>,
    /// The account's own folder, whose settings every later session has.
    home: Option<PathBuf>,
}

#[derive(Clone, Debug)]
struct Hook {
    event: String,
    matcher: String,
    command: String,
    /// The arguments of a command that runs without a shell.
    args: Option<Vec<String>>,
    wait: Duration,
}

/// What a session does with a call.
#[derive(Debug, PartialEq)]
pub enum Verdict {
    Allow,
    Ask,
    Deny(String),
}

/// What the hooks of one event said.
#[derive(Debug, Default, PartialEq)]
pub struct Said {
    /// Text for the model.
    pub context: Vec<String>,
    /// A hook refused the prompt or the call, or wants the turn to go on.
    pub block: Option<String>,
    /// What went wrong with the hooks that failed, which stops nothing.
    pub failed: Vec<String>,
    /// A hook let the call run, or wants the user asked.
    permission: Option<Verdict>,
}

const HOOK_WAIT: Duration = Duration::from_secs(60);
const LONGEST_HOOK_WAIT: Duration = Duration::from_secs(24 * 60 * 60);
/// How long the output of a hook that ended may stay open, as it does in a program it left behind.
const DRAIN_WAIT: Duration = Duration::from_millis(500);
/// What an edit without a question stays out of, as it decides what runs next or with which rules:
/// Claude Code's protected paths, and the folder `agy` reads its own settings from.
const PROTECTED: &[&str] = &[
    ".git", ".vscode", ".idea", ".husky", ".cargo", ".devcontainer", ".yarn", ".mvn", ".claude",
    ".gitconfig", ".gitmodules",
    ".bashrc", ".bash_profile", ".bash_login", ".bash_aliases", ".bash_logout", ".zshrc", ".zprofile", ".zshenv", ".zlogin", ".zlogout", ".profile", ".envrc",
    ".npmrc", ".yarnrc", ".yarnrc.yml", ".pnp.cjs", ".pnp.loader.mjs", ".pnpmfile.cjs", "bunfig.toml", ".bunfig.toml",
    ".bazelrc", ".bazelversion", ".bazeliskrc", ".pre-commit-config.yaml", "lefthook.yml", "lefthook.yaml", ".lefthook.yml", ".lefthook.yaml",
    "gradle-wrapper.properties", "maven-wrapper.properties", ".devcontainer.json", ".ripgreprc", "pyrightconfig.json", ".mcp.json", ".claude.json",
    ".gemini",
];

impl Settings {
    /// The rules and hooks in the account's `settings.json`, the session's `--settings`, its tool
    /// flags and the project's own settings, of which only the denials hold in a folder the user
    /// has not `trusted`.
    pub fn read(home: &Path, cwd: &Path, trusted: bool, flags: &Flags) -> Settings {
        let json = |path: PathBuf| std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        let mut settings = Settings { allow: flags.allowed.clone(), deny: flags.disallowed.clone(), tools: flags.tools.clone(), home: Some(real(home)), ..Settings::default() };
        let (project, refusals): (Vec<Value>, Vec<Value>) = ["settings.json", "settings.local.json"].into_iter().filter_map(|name| json(cwd.join(".claude").join(name))).partition(|_| trusted);
        let values: Vec<Value> = json(home.join("settings.json")).into_iter().chain(project).chain(flags.settings.iter().cloned()).collect();
        let hooks_run = !values.iter().any(|value| value["disableAllHooks"] == true);
        for value in values {
            if hooks_run {
                settings.add_hooks(&value["hooks"]);
            }
            settings.allow.extend(strings(&value["permissions"]["allow"]));
            settings.add_refusals(&value);
        }
        refusals.iter().for_each(|value| settings.add_refusals(value));
        settings
    }

    fn add_refusals(&mut self, value: &Value) {
        self.ask.extend(strings(&value["permissions"]["ask"]));
        self.deny.extend(strings(&value["permissions"]["deny"]));
    }

    /// Whether a rule or a hook may refuse a call, so none may run unseen.
    pub fn guards(&self) -> bool {
        !self.deny.is_empty()
            || !self.ask.is_empty()
            || self.tools.is_some()
            || self.hooks.iter().any(|h| h.event == "PreToolUse" && h.matcher != "AskUserQuestion")
    }

    /// Whether any hook is configured for `event` matching `about`.
    pub fn has_hook_for(&self, event: &str, about: &str) -> bool {
        self.hooks.iter().any(|h| h.event == event && matches(&h.matcher, about))
    }

    pub fn read_freely<'a>(&mut self, dirs: impl Iterator<Item = &'a Path>) {
        self.allow.extend(dirs.map(|dir| format!("Read(/{}/**)", dir.display())));
    }

    fn add_hooks(&mut self, hooks: &Value) {
        for (event, groups) in hooks.as_object().into_iter().flatten() {
            for group in groups.as_array().into_iter().flatten() {
                for hook in group["hooks"].as_array().into_iter().flatten() {
                    let Some(command) = hook["command"].as_str().filter(|_| hook["type"] == "command") else { continue };
                    self.hooks.push(Hook {
                        event: event.clone(),
                        matcher: group["matcher"].as_str().unwrap_or_default().into(),
                        command: command.into(),
                        args: hook["args"].is_array().then(|| strings(&hook["args"]).collect()),
                        wait: hook["timeout"].as_u64().map_or(HOOK_WAIT, |secs| Duration::from_secs(secs).min(LONGEST_HOOK_WAIT)),
                    });
                }
            }
        }
    }

    /// Runs the hooks of `event` that match what it is about, with `payload` on their stdin.
    pub fn run(&self, event: &str, payload: &Value) -> Said {
        let about = match event {
            "Notification" => &payload["notification_type"],
            "PostCompact" | "PreCompact" => &payload["trigger"],
            "SessionStart" => &payload["source"],
            _ => &payload["tool_name"],
        };
        let mut said = Said::default();
        for hook in self.hooks.iter().filter(|h| h.event == event && about.as_str().is_none_or(|about| matches(&h.matcher, about))) {
            match hook.run(payload) {
                Ok(answer) => said.take(answer, &payload["tool_input"]),
                Err(e) => said.failed.push(format!("The {event} hook `{}` failed: {e}", hook.command)),
            }
        }
        said
    }

    /// What the rules, the mode and the hooks make of a call. `remembered` is what the user does not
    /// want to be asked about again in this session.
    pub fn verdict(&self, call: &Call, cwd: &Path, mode: Mode, remembered: &[Again], said: Said) -> Verdict {
        if let Some(reason) = said.block {
            return Verdict::Deny(reason);
        }
        let refused = |rules: &[String]| rules.iter().any(|rule| covers(rule, call, cwd, true));
        let left_out = self.tools.as_ref().is_some_and(|tools| !call.name.starts_with("mcp__") && !tools.contains(&call.name));
        if left_out || refused(&self.deny) {
            return Verdict::Deny(format!("Permission to use {} was denied by this session's settings.", call.name));
        }
        let edits = matches!(call.name.as_str(), "Write" | "Edit");
        if mode == Mode::Plan && edits {
            return Verdict::Deny("Plan mode is on, so nothing may change yet. Write the plan as an artifact that requests feedback, then end the turn.".into());
        }
        let ask = || match mode {
            Mode::DontAsk => Verdict::Deny(format!("This session may not use {}: it runs only what its settings allow.", call.name)),
            _ => Verdict::Ask,
        };
        let remembered: Vec<&Again> = remembered.iter().filter(|again| again.covers(call)).collect();
        if said.asks() || (refused(&self.ask) && !remembered.iter().any(|again| matches!(again, Again::Command(_)))) {
            return ask();
        }
        if !remembered.is_empty() || said.permission.is_some() || mode == Mode::Bypass {
            return Verdict::Allow;
        }
        let edited = if edits { call.file().map(Path::new).filter(|file| file.is_absolute()) } else { None };
        if edits && edited.is_none_or(|file| self.protects(file, cwd)) {
            return ask();
        }
        let reads_cwd = call.name == "Read"
            && mode != Mode::DontAsk
            && call.file().map(Path::new).filter(|file| file.is_absolute()).is_some_and(|file| real(file).starts_with(real(cwd)));
        let free = matches!(mode, Mode::AcceptEdits | Mode::Auto) && edited.is_some_and(|file| real(file).starts_with(real(cwd)));
        if reads_cwd || free || self.allow.iter().any(|rule| covers(rule, call, cwd, false)) { Verdict::Allow } else { ask() }
    }

    /// Whether the user's word that `again` stands for answers for the next call like this one.
    pub fn remembers(&self, again: &Again, call: &Call, cwd: &Path, mode: Mode) -> bool {
        let (mode, remembered) = if *again == Again::Edits { (Mode::AcceptEdits, None) } else { (mode, Some(again.clone())) };
        self.verdict(call, cwd, mode, remembered.as_slice(), Said::default()) == Verdict::Allow
    }

    /// Whether an edit of `file` is one that needs the user, whatever a rule or a mode lets through.
    fn protects(&self, file: &Path, cwd: &Path) -> bool {
        let followed = real(file);
        self.home.as_ref().is_some_and(|home| followed.starts_with(home)) || decides(file, cwd) || decides(&followed, &real(cwd))
    }
}

impl Said {
    /// A hook wants the user asked, which no mode or rule answers for them.
    pub fn asks(&self) -> bool {
        self.permission == Some(Verdict::Ask)
    }

    /// A hook explicitly allowed the call.
    pub fn allows(&self) -> bool {
        self.permission == Some(Verdict::Allow)
    }

    fn take(&mut self, answer: Value, input: &Value) {
        let output = &answer["hookSpecificOutput"];
        self.context.extend(output["additionalContext"].as_str().filter(|text| !text.is_empty()).map(str::to_owned));
        if output["hookEventName"] == "PermissionRequest" {
            let decision = &output["decision"];
            if decision["behavior"] == "deny" {
                let message = decision["message"].as_str().filter(|s| !s.is_empty()).unwrap_or("A hook refused it.").to_owned();
                self.block = Some(message);
            } else if decision["behavior"] == "allow" && self.permission.is_none() {
                self.permission = Some(Verdict::Allow);
            }
            return;
        }
        let reason = || output["permissionDecisionReason"].as_str().or(answer["reason"].as_str()).unwrap_or("A hook refused it.").to_owned();
        if output["permissionDecision"] == "deny" || answer["decision"] == "block" {
            self.block = Some(reason());
        } else if output["updatedInput"].is_object() && output["updatedInput"] != *input {
            // `agy` runs a call as the model made it or not at all.
            self.block = Some(format!("A hook wants it made with this input instead: {}", output["updatedInput"]));
        } else if output["permissionDecision"] == "ask" {
            self.permission = Some(Verdict::Ask);
        } else if output["permissionDecision"] == "allow" && self.permission.is_none() {
            self.permission = Some(Verdict::Allow);
        }
    }
}

impl Hook {
    /// The JSON it printed, or what its exit code and text mean. A hook that outlives its wait is ended.
    fn run(&self, payload: &Value) -> Result<Value, String> {
        let mut command = match &self.args {
            Some(args) => {
                let mut command = crate::process::command(&self.command);
                command.args(args);
                command
            }
            None => shell(&self.command),
        };
        let cwd = payload["cwd"].as_str().unwrap_or_default();
        command.env("CLAUDE_PROJECT_DIR", cwd);
        if Path::new(cwd).is_dir() {
            command.current_dir(cwd);
        }
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
        let mut stdin = child.stdin.take().expect("piped");
        let payload = payload.to_string();
        std::thread::spawn(move || drop(stdin.write_all(payload.as_bytes())));
        let (out, err) = (Printed::by(child.stdout.take().expect("piped")), Printed::by(child.stderr.take().expect("piped")));
        let until = Instant::now() + self.wait;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
                Ok(None) => {
                    crate::delegate::kill_tree(child.id());
                    let _ = child.wait();
                    return Err(format!("no answer in {} s", self.wait.as_secs()));
                }
                Err(e) => return Err(e.to_string()),
            }
        };
        let (out, err) = (out.text(), err.text());
        match status.code() {
            Some(0) => Ok(serde_json::from_str(out.trim()).ok().filter(Value::is_object).unwrap_or_else(|| json!({ "hookSpecificOutput": { "additionalContext": plain(&self.event, &out) } }))),
            Some(2) => Ok(json!({ "decision": "block", "reason": err.trim() })),
            code => Err([code.map_or("a signal ended it".into(), |c| format!("it ended with code {c}")), err.trim().lines().last().unwrap_or_default().into()].join(". ").trim_end_matches([' ', '.']).to_owned()),
        }
    }
}

struct Printed {
    /// Only this keeps it, as a program the hook left behind may go on printing for as long as it lives.
    text: Arc<Mutex<Vec<u8>>>,
    closed: Receiver<()>,
}

impl Printed {
    fn by(mut program: impl Read + Send + 'static) -> Printed {
        let (text, (open, closed)) = (Arc::new(Mutex::new(vec![])), channel());
        let heard = Arc::downgrade(&text);
        std::thread::spawn(move || {
            let _open = open;
            let mut bytes = [0; 4096];
            while let Ok(read @ 1..) = program.read(&mut bytes) {
                if let Some(text) = heard.upgrade() {
                    text.lock().unwrap().extend_from_slice(&bytes[..read]);
                }
            }
        });
        Printed { text, closed }
    }

    fn text(self) -> String {
        let _ = self.closed.recv_timeout(DRAIN_WAIT);
        String::from_utf8_lossy(&self.text.lock().unwrap()).into_owned()
    }
}

/// Plain text a hook prints reaches the model only from the events before a prompt.
fn plain<'a>(event: &str, out: &'a str) -> &'a str {
    if matches!(event, "UserPromptSubmit" | "SessionStart") { out.trim() } else { "" }
}

#[cfg(unix)]
fn shell(command: &str) -> std::process::Command {
    let mut shell = crate::process::command("/bin/sh");
    shell.args(["-c", command]);
    shell
}

#[cfg(windows)]
fn shell(command: &str) -> std::process::Command {
    let mut shell = crate::process::command("cmd");
    shell.args(["/C", command]);
    shell
}

fn strings(list: &Value) -> impl Iterator<Item = String> + '_ {
    list.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned))
}

/// A hook's `matcher`: names parted by `|`, or a regular expression. An empty one matches everything,
/// and so does one that is no expression, as it was meant to guard something.
fn matches(matcher: &str, name: &str) -> bool {
    if matches!(matcher, "" | "*") {
        return true;
    }
    if matcher.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '|' | ',' | ' ')) {
        return matcher.split(['|', ',']).any(|one| one.trim() == name);
    }
    fancy_regex::Regex::new(matcher).map_or(true, |regex| regex.is_match(name).unwrap_or(true))
}

/// Whether a permission rule, such as `Bash`, `Bash(git diff:*)`, `Edit(src/**)` or `mcp__pinned`,
/// covers a call. One that `refuses` also covers a call that does what it names among other things.
fn covers(rule: &str, call: &Call, cwd: &Path, refuses: bool) -> bool {
    let (tool, pattern) = match rule.split_once('(') {
        Some((tool, rest)) => (tool, rest.strip_suffix(')').unwrap_or(rest)),
        None => (rule, "*"),
    };
    let server = tool.starts_with("mcp__") && call.name.strip_prefix(tool).is_some_and(|rest| rest.starts_with("__"));
    // Claude Code's `Edit` rules cover every tool that changes a file.
    let named = wild(tool, &call.name) || server || (tool == "Edit" && call.name == "Write");
    if !named || pattern == "*" {
        return named;
    }
    match call.name.as_str() {
        "Bash" => {
            let command = call.input["command"].as_str().unwrap_or_default().trim();
            let joined = || ["&", ";", "|", "`", "$(", "\n", ">", "<("].iter().any(|with| command.contains(with));
            match refuses {
                true => {
                    let named = in_words(pattern);
                    command_matches(pattern, command) || command_lines(command).is_none_or(|mut lines| lines.any(|line| command_matches(&named, &line)))
                }
                false => command == pattern || (!joined() && command_matches(pattern, command)),
            }
        }
        _ => call.file().is_some_and(|file| file_matches(pattern, file, cwd, refuses)),
    }
}

/// `git diff:*` and `git diff *` cover `git diff` and what starts with it and a space.
fn command_matches(pattern: &str, command: &str) -> bool {
    match pattern.strip_suffix(":*").or(pattern.strip_suffix(" *").filter(|prefix| !prefix.contains('*'))) {
        Some(prefix) => command == prefix || command.strip_prefix(prefix).is_some_and(|rest| rest.starts_with(' ')),
        None => wild(pattern, command),
    }
}

/// A command rule's pattern in the words its commands are compared in, or as it is when it names several.
fn in_words(pattern: &str) -> String {
    let one = !pattern.contains(['&', ';', '|', '<', '>', '(', '`', '\n']);
    command_lines(pattern).filter(|_| one).and_then(|mut lines| lines.next()).unwrap_or_else(|| pattern.to_owned())
}

/// `//abs/path`, `~/path` and paths from the project on, with `*` and `**`, as in a .gitignore: a
/// name alone is one at any depth, and a folder covers what is in it. A link is followed, and one
/// that leads out of what a rule allows is not allowed.
fn file_matches(pattern: &str, file: &str, cwd: &Path, refuses: bool) -> bool {
    let full = match (pattern.strip_prefix("//"), pattern.strip_prefix("~/")) {
        (Some(path), _) => Path::new("/").join(path),
        (_, Some(path)) => crate::machine::home().join(path),
        _ if !pattern.trim_end_matches('/').contains('/') => cwd.join("**").join(pattern),
        _ => cwd.join(pattern.trim_start_matches("./").trim_start_matches('/')),
    };
    // `real` puts every Windows path under `\\?\`, so only the path asked for tells whether Windows
    // keeps a name's last dots and spaces. A rule that refuses drops them anyway.
    let trim = refuses || ![r"\\?\", r"\\.\"].iter().any(|verbatim| file.starts_with(verbatim));
    let names = |path: &Path| rule_names(&path.to_string_lossy(), cfg!(windows), trim, refuses && cfg!(any(target_os = "macos", windows)));
    let literal: PathBuf = full.components().take_while(|part| !part.as_os_str().to_string_lossy().contains('*')).collect();
    let followed = real(&literal).join(full.strip_prefix(&literal).unwrap_or(Path::new("")));
    let file = cwd.join(file);
    let target = real(&file);
    // On Windows `real` puts a `//` rule on the drive pinned runs from, so a rule that refuses also
    // holds for where the file leads on any other drive.
    path_matches(&names(&followed), &names(&target)) || (refuses && [&file, &target].iter().any(|path| path_matches(&names(&full), &names(path))))
}

/// A path's names as a rule reads them. Windows' `C:\a`, `\\?\C:\a` and `c:/a` are all `/c/a`, as
/// Claude Code writes a Windows path in a rule, and with `trim` a Windows name drops the dots and
/// spaces it ends in. Where the file system finds a file under any case of its name, `any_case` reads one case.
fn rule_names(path: &str, windows: bool, trim: bool, any_case: bool) -> Vec<String> {
    let same = |name: &str| if any_case { name.to_lowercase() } else { name.to_owned() };
    if !windows {
        return Path::new(path).components().map(|part| same(&part.as_os_str().to_string_lossy())).collect();
    }
    let path = match path.strip_prefix(r"\\?\").or(path.strip_prefix(r"\\.\")) {
        Some(rest) => rest.strip_prefix(r"UNC\").map_or(rest.to_owned(), |share| format!(r"\\{share}")),
        None => path.to_owned(),
    };
    let mut parts = path.split(['\\', '/']).peekable();
    let mut names = Vec::new();
    match parts.peek() {
        Some(&"") => names.push("/".to_owned()),
        Some(drive) if drive.len() == 2 && drive.ends_with(':') && drive.as_bytes()[0].is_ascii_alphabetic() => {
            names.extend(["/".to_owned(), drive[..1].to_ascii_lowercase()]);
            parts.next();
        }
        _ => {}
    }
    names.extend(parts.filter(|part| !matches!(*part, "" | ".")).map(|part| if part == ".." { part.to_owned() } else { same(if trim { part.trim_end_matches(['.', ' ']) } else { part }) }));
    names
}

fn path_matches(pattern: &[String], path: &[String]) -> bool {
    match pattern.split_first() {
        None => true,
        Some((first, rest)) if first == "**" => (0..=path.len()).any(|skipped| path_matches(rest, &path[skipped..])),
        Some((first, rest)) => path.split_first().is_some_and(|(name, under)| wild(first, name) && path_matches(rest, under)),
    }
}

/// `*` stands for any text, also none.
fn wild(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(mut rest) = text.strip_prefix(parts.next().unwrap_or_default()) else { return false };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else { return rest.is_empty() };
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// Where a write to `path` ends up: its links followed, also one to a file that is not there yet, and
/// the part that exists under the names it has on disk.
pub fn real(path: &Path) -> PathBuf {
    let path = walk(path);
    let on_disk = path.ancestors().find_map(|at| Some(at.canonicalize().ok()?.join(path.strip_prefix(at).ok()?)));
    on_disk.unwrap_or(path)
}

/// Whether a file under that name decides what runs next, or with which rules.
fn decides(file: &Path, cwd: &Path) -> bool {
    let names: Vec<String> = file.strip_prefix(cwd).unwrap_or(file).components().map(|part| part.as_os_str().to_string_lossy().to_lowercase()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    (0..names.len()).any(|at| match &names[at..] {
        [".claude", "worktrees", _, _, ..] => false,
        [".config", "git", ..] => true,
        [place, inside, ..] if PLACES.contains(place) => UNASKED.contains(inside),
        [name, ..] => PROTECTED.contains(name),
        [] => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, input: Value) -> Call {
        Call { id: "t".into(), agent: None, name: name.into(), input }
    }

    fn bash(command: &str) -> Call {
        call("Bash", json!({ "command": command }))
    }

    /// The settings pinned writes for the global orchestrator and a Captain keep them, in bypass
    /// mode too, from writing the files that say which MCP servers and settings a session loads.
    #[test]
    fn pinned_s_settings_keep_the_global_orchestrator_and_a_captain_from_writing_what_a_session_loads() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("app");
        std::fs::create_dir_all(cwd.join("sub/.claude")).unwrap();
        let exe = Path::new("/Applications/pinned.app/Contents/MacOS/pinned");
        let (global, captain) = (dir.path().join("global.json"), dir.path().join("captain.json"));
        crate::hooks::write_global_settings(&global, exe).unwrap();
        crate::hooks::write_captain_settings(&captain, exe).unwrap();
        let verdict = |settings: &Path, call: &Call| {
            let flags = Flags { settings: vec![serde_json::from_slice(&std::fs::read(settings).unwrap()).unwrap()], ..Flags::default() };
            Settings::read(&dir.path().join("home"), &cwd, true, &flags).verdict(call, &cwd, Mode::Bypass, &[], Said::default())
        };
        let denied = |tool: &str| Verdict::Deny(format!("Permission to use {tool} was denied by this session's settings."));
        let file_call = |tool: &str, file: &str| call(tool, json!({ "file_path": cwd.join(file).display().to_string() }));

        for settings in [&global, &captain] {
            for file in [".mcp.json", ".claude/settings.json", ".claude/settings.local.json", "sub/.mcp.json", "sub/.claude/settings.local.json"] {
                assert_eq!([verdict(settings, &file_call("Edit", file)), verdict(settings, &file_call("Write", file))], [denied("Edit"), denied("Write")], "{file}");
            }
            for file in [dir.path().join("other/.mcp.json"), Path::new("/srv/site/.claude/settings.json").to_path_buf()] {
                let outside = |tool: &str| call(tool, json!({ "file_path": file.display().to_string() }));
                assert_eq!([verdict(settings, &outside("Edit")), verdict(settings, &outside("Write"))], [denied("Edit"), denied("Write")], "{} is outside the session's folder", file.display());
            }
            assert_eq!(verdict(settings, &file_call("Edit", "src/a.rs")), Verdict::Allow, "every other file stays open in bypass mode");
        }
        let notebook = call("NotebookEdit", json!({ "notebook_path": cwd.join("a.ipynb").display().to_string() }));
        assert_eq!(verdict(&global, &notebook), denied("NotebookEdit"), "the global orchestrator edits no notebook at all");
        for command in ["echo {} > .mcp.json", "tee .claude/settings.json", "sed -i s/a/b/ .claude/settings.local.json", "cp /tmp/x .mcp.json", "mv new.json sub/.claude/settings.json"] {
            assert_eq!(verdict(&captain, &bash(command)), denied("Bash"), "{command}");
        }
        for command in ["jq . .mcp.json 2>/dev/null", "cp .mcp.json old.mcp.json", "cat .claude/settings.json"] {
            assert_eq!(verdict(&captain, &bash(command)), Verdict::Allow, "{command}");
        }
        assert_eq!(verdict(&global, &bash("ls")), denied("Bash"), "the global orchestrator runs no Bash at all");
    }

    #[test]
    fn a_rule_covers_the_calls_it_names() {
        let cwd = Path::new("/w");
        let write = |file: &str| call("Write", json!({ "file_path": file }));
        let rows = [
            ("Bash", bash("ls"), true),
            ("Bash(git diff:*)", bash("git diff HEAD"), true),
            ("Bash(git diff:*)", bash("git diff"), true),
            ("Bash(git diff:*)", bash("git difftool"), false),
            ("Bash(git diff:*)", bash("git diff && rm -rf /"), false),
            ("Bash(git diff:*)", bash("git diff $(rm -rf /)"), false),
            ("Bash(npm run *)", bash("npm run test"), true),
            ("Bash(npm run *)", bash("npm run"), true),
            ("Bash(npm run *)", bash("npm runner"), false),
            ("Bash(ls && pwd)", bash("ls && pwd"), true),
            ("mcp__pinned", call("mcp__pinned__delegate_task", json!({})), true),
            ("mcp__pinned__question_user", call("mcp__pinned__delegate_task", json!({})), false),
            ("mcp__pin", call("mcp__pinned__delegate_task", json!({})), false),
            ("Edit(src/**)", write("/w/src/a/b.rs"), true),
            ("Edit(src/**)", write("/w/other/b.rs"), false),
            ("Write(//etc/hosts)", write("/etc/hosts"), true),
            ("Read(*.env)", call("Read", json!({ "file_path": "/w/.env" })), true),
            ("Read", write("/w/a"), false),
        ];
        for (rule, call, covered) in rows {
            assert_eq!(covers(rule, &call, cwd, false), covered, "{rule} {call:?}");
        }
    }

    #[test]
    fn a_rule_that_refuses_finds_a_command_among_others() {
        let refused = |rule: &str, command: &str| covers(rule, &bash(command), Path::new("/w"), true);
        for command in [
            "git push",
            "git push origin main 2>&1",
            "true && git push",
            "cd x; git  push -f",
            "echo \"$(git push)\"",
            "FORCE=1 sudo git 'push'",
            "if git push; then ls; fi",
            "make | (git push)",
            "git push>log",
            "# it's done\ngit push",
            "cat > a <<'EOF'\nit's\nEOF\ngit push",
            "out=\"$(cd app && git push 2>&1)\"",
            "GIT_SSH_COMMAND=\"ssh -i k\" git push",
            "timeout 60 git push",
            "nice git push",
            "time -p git push",
            "sudo -E git push",
            ">/dev/null git push",
            "git 2>/dev/null push",
            "git \\\n  push",
            "echo `git push`",
            "for b in a b; do git push; done",
            "PATH+=:/x git push",
            "echo ${x:-$(git push)}",
            "echo \"${x:-it's}$(git push)\"",
            "echo \"${x#'}'}$(git push)\"",
            "echo $((1 + $(git push)))",
            "echo $((git push); echo)",
            "echo $((1 << 2))\ngit push",
            "echo $[1 << 2]\ngit push",
            "((1 << 2))\ngit push",
            "((git push); echo)",
            "echo $(case $a in a) git push;; esac)",
            "echo \"$(case $a\nin (a|b) ;; c) case b in b) ;; esac; git push;; esac)\"",
            "echo \"$(echo case $a in)\"; git push; echo \"\"",
            "function publish { git push; }",
            "coproc up { git push; }",
            "echo \"${x//'/}\"; git push",
            "echo \"${x%'}\"; git push; echo \"it's\"",
            "echo \"${a[@]//'\"'/}\"; git push",
            "echo \"${a[0+1]%'\"'}\"; git push; echo",
            "((m[\"))\"])); git push; echo \"\"",
            "echo \"$(case $a in a) if b; then c; fi esac)\"; git push; echo \"\"",
            "echo \"$(a=(case b in); echo)\"; git push; echo \"\"",
            "cat <<E \"$(true\n)\"; git push\nit's\nE",
            "cat <<E\n$(git push)\nE",
            "a[1]=x git push",
        ] {
            for rule in ["Bash(git push:*)", "Bash(git push *)"] {
                assert!(refused(rule, command), "{rule} {command}");
            }
        }
        for command in ["command -v git push", "echo $((git push))", "git pull", "git commit -m 'then; git push'", "git pushy", "echo \"a; git push\"", "cat <<'EOF'\ngit push\nEOF", "function usage { echo git push; }"] {
            assert!(!refused("Bash(git push:*)", command), "{command}");
        }
        assert!(refused("Bash(git push)", "git push 2>/dev/null"));
        assert!(refused("Bash(git push:*)", &format!("echo {}", "$(echo ".repeat(200))), "nobody can tell what it runs");
        assert!(refused("Bash(cat ~/.ssh/*)", "cat \"$HOME/.ssh/id\"") && refused("Bash(cat \"$HOME\"/.ssh/*)", "cat ~/.ssh/id"));
        assert!(refused("Bash(git * --force)", "cd a && git push --force") && !refused("Bash(git * --force)", "git push"));
    }

    #[cfg(unix)]
    #[test]
    fn a_file_rule_holds_for_where_a_path_leads() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("app");
        std::fs::create_dir_all(cwd.join("src/a")).unwrap();
        std::fs::write(dir.path().join("key"), "k").unwrap();
        std::os::unix::fs::symlink(dir.path(), cwd.join("src/out")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("new"), cwd.join("src/dangling")).unwrap();
        let of = |rule: &str, file: &str, refuses| covers(rule, &call("Edit", json!({ "file_path": file })), &cwd, refuses);
        assert_eq!(["src/a/b.rs", "./src/new/b.rs", "src/../key", "src/out/key", "src/../../key", "src/dangling"].map(|file| of("Edit(src/**)", file, false)), [true, true, false, false, false, false]);
        let write = |file: &str| Settings::default().verdict(&call("Write", json!({ "file_path": cwd.join(file) })), &cwd, Mode::AcceptEdits, &[], Said::default());
        std::os::unix::fs::symlink(cwd.join("src"), cwd.join(".husky")).unwrap();
        assert_eq!(["src/a/b.rs", "src/new/b.rs", "src/out/key", "src/dangling", ".husky/pre-commit"].map(write), [Verdict::Allow, Verdict::Allow, Verdict::Ask, Verdict::Ask, Verdict::Ask]);
        assert_eq!(["app/.env", ".env", "a/.env.local"].map(|file| of("Edit(.env)", file, true)), [true, true, false]);
        assert!(of("Edit(**/.env)", ".env", true) && of("Edit(secrets)", "secrets/a/b", true) && of(&format!("Edit(/{}/key)", dir.path().display()), "src/out/key", true));
    }

    /// A rule reads a Windows path as Claude Code writes one, `C:\w` as `/c/w`, so the `//**/` rules
    /// pinned writes hold for a file on any drive and under every name Windows finds it by.
    #[test]
    fn a_rule_reads_a_windows_path_by_its_drive_and_names() {
        let on_windows = |pattern: &str, file: &str, refuses: bool| path_matches(&rule_names(pattern, true, true, refuses), &rule_names(file, true, true, refuses));
        let protected = |file: &str| ["/**/.mcp.json", "/**/.claude/settings.local.json", "/**/.claude/settings.json"].iter().any(|pattern| on_windows(pattern, file, true));
        for file in [r"C:\w\app\.mcp.json", r"C:\w\app\sub\.claude\settings.local.json", r"\\?\D:\w\.Claude\Settings.json", r"c:/w/app\.MCP.json. ", r"\\server\share\.mcp.json", r"\\?\UNC\server\share\.claude\settings.json"] {
            assert!(protected(file), "{file}");
        }
        for file in [r"C:\w\app\src\a.rs", r"C:\w\app\old.mcp.json", r"C:\w\claude\settings.json"] {
            assert!(!protected(file), "{file}");
        }
        assert_eq!([r"C:\w\a.rs", r"\\?\c:\w\sub\a.rs", r"D:\w\a.rs", r"C:\other\a.rs"].map(|file| on_windows("/c/w/**", file, false)), [true, true, false, false]);
    }

    /// Windows writes `C:\w\a.` and `a ` as `a`, but `\\?\C:\w\a. ` under the name it is given.
    #[cfg(windows)]
    #[test]
    fn a_rule_that_allows_drops_a_name_s_last_dots_and_spaces_only_where_windows_does() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let of = |rule: &str, file: &str, refuses| covers(rule, &call("Edit", json!({ "file_path": file })), cwd, refuses);
        let at = |name: &str| cwd.join(name).display().to_string();
        let verbatim = |name: &str| format!(r"\\?\{}", at(name));
        assert_eq!([verbatim("a. "), verbatim("a."), "a.".into(), "a ".into(), at("a.")].map(|file| of("Edit(a)", &file, false)), [false, false, true, true, true]);
        assert!([at(".mcp.json."), verbatim(".mcp.json.")].iter().all(|file| of("Edit(//**/.mcp.json)", file, true)));
    }

    #[test]
    fn the_mode_decides_what_no_rule_names() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        std::fs::create_dir(cwd.join("src")).unwrap();
        let settings = Settings { allow: vec!["Bash(ls:*)".into()], ask: vec!["Bash(git tag:*)".into()], deny: vec!["Bash(git push:*)".into()], ..Settings::default() };
        let edit = |file: &str| call("Edit", json!({ "file_path": cwd.join(file).display().to_string() }));
        let of = |call: &Call, mode| settings.verdict(call, cwd, mode, &[Again::Command("make *.o".into())], Said::default());
        let denied = |v: Verdict| matches!(v, Verdict::Deny(_));
        assert_eq!(of(&bash("ls -la"), Mode::Manual), Verdict::Allow);
        assert_eq!(of(&bash("make *.o"), Mode::Manual), Verdict::Allow, "the user said not to ask again");
        assert_eq!(of(&bash("make a b.o"), Mode::Manual), Verdict::Ask, "which was said of that command alone");
        assert_eq!(of(&bash("ls; git tag v1"), Mode::Bypass), Verdict::Ask, "a rule that asks holds in every mode");
        assert!(denied(of(&bash("git tag v1"), Mode::DontAsk)));
        assert!(denied(of(&bash("git push"), Mode::Bypass)), "a deny rule holds in every mode");
        assert_eq!(of(&bash("rm x"), Mode::Bypass), Verdict::Allow);
        assert!(denied(of(&bash("make x"), Mode::DontAsk)));
        assert_eq!(of(&edit("src/a.rs"), Mode::Manual), Verdict::Ask);
        assert_eq!(of(&edit("src/a.rs"), Mode::AcceptEdits), Verdict::Allow);
        for file in ["../outside.rs", ".claude/settings.local.json", ".claude/worktrees/a/.claude/settings.json", ".MCP.json", "src/.git/hooks/pre-commit", ".envrc", ".config/git/hooks/x", ".agents/hooks.json", "a/_agent/Plugins/p/x"] {
            assert_eq!(of(&edit(file), Mode::AcceptEdits), Verdict::Ask, "{file}");
        }
        for file in [".claude/worktrees/a/src/b.rs", ".agents/skills/s/SKILL.md"] {
            assert_eq!(of(&edit(file), Mode::AcceptEdits), Verdict::Allow, "{file}");
        }
        let every = Settings { allow: vec!["Edit".into()], ..Settings::default() };
        let of_rule = |file: &str, mode| every.verdict(&edit(file), cwd, mode, &[], Said::default());
        assert_eq!([of_rule("../outside.rs", Mode::Manual), of_rule(".husky/pre-commit", Mode::Manual), of_rule(".husky/pre-commit", Mode::Bypass)], [Verdict::Allow, Verdict::Ask, Verdict::Allow], "no rule lets through what decides what runs next");
        assert!(denied(of_rule(".husky/pre-commit", Mode::DontAsk)));
        assert_eq!(of(&call("Write", json!({ "file_path": "src/a.rs" })), Mode::AcceptEdits), Verdict::Ask, "a path that is not absolute says nothing of where it leads");
        assert!(denied(of(&edit("src/a.rs"), Mode::Plan)));
        let asks = Settings { ask: vec!["Read(.env)".into()], allow: vec!["Read".into()], ..Settings::default() };
        let read = |file: &str| asks.verdict(&call("Read", json!({ "file_path": cwd.join(file).display().to_string() })), cwd, Mode::Manual, &[Again::Tool("Read".into())], Said::default());
        assert_eq!([read("a"), read(".env")], [Verdict::Allow, Verdict::Ask], "a rule that asks outlives a word on the whole tool");
        assert_eq!(of(&bash("cat a"), Mode::Plan), Verdict::Ask);
        let without = Settings { tools: Some(vec!["Read".into()]), ..Settings::default() };
        let of = |call: &Call| without.verdict(call, cwd, Mode::Bypass, &[], Said::default());
        assert!(denied(of(&bash("ls"))) && of(&call("mcp__db__list", json!({}))) == Verdict::Allow, "a list of tools leaves the others of agy out");
    }

    #[test]
    fn a_project_s_own_hooks_and_allowed_calls_hold_once_it_is_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let (home, cwd) = (dir.path().join("home"), dir.path().join("app"));
        std::fs::create_dir_all(cwd.join(".claude")).unwrap();
        let hook = json!({ "hooks": [{ "type": "command", "command": "true" }] });
        std::fs::write(cwd.join(".claude/settings.json"), json!({ "permissions": { "allow": ["Bash(make)"], "deny": ["Bash(rm:*)"] }, "hooks": { "PreToolUse": [hook] } }).to_string()).unwrap();
        let of = |trusted, command| Settings::read(&home, &cwd, trusted, &Flags::default()).verdict(&bash(command), &cwd, Mode::Manual, &[], Said::default());
        assert_eq!([of(false, "make"), of(true, "make")], [Verdict::Ask, Verdict::Allow]);
        assert!([of(false, "rm x"), of(true, "rm x")].iter().all(|v| matches!(v, Verdict::Deny(_))), "what it denies holds either way");
        let hooks = |trusted| Settings::read(&home, &cwd, trusted, &Flags::default()).hooks.len();
        assert_eq!([hooks(false), hooks(true)], [0, 1]);
        let every = Settings::read(&home, &cwd, true, &Flags { allowed: vec!["Edit".into()], ..Flags::default() });
        let write = |file: PathBuf| every.verdict(&call("Write", json!({ "file_path": file })), &cwd, Mode::AcceptEdits, &[], Said::default());
        assert_eq!([write(home.join("settings.json")), write(dir.path().join("settings.json"))], [Verdict::Ask, Verdict::Allow], "nor does a rule reach the account's own settings");
    }

    #[cfg(unix)]
    #[test]
    fn hooks_refuse_answer_and_add_context() {
        let dir = tempfile::tempdir().unwrap();
        let hook = |matcher: &str, command: &str| json!({ "matcher": matcher, "hooks": [{ "type": "command", "command": command }] });
        let settings = json!({ "hooks": {
            "PreToolUse": [
                hook("Bash", r#"grep -q '"command":"rm' && printf '{"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"no rm"}}' || true"#),
                hook("Read|Write", "echo refused >&2; exit 2"),
                hook("^mcp__(x|y)__.+$", r#"printf '{"hookSpecificOutput":{"permissionDecision":"allow"}}'"#),
                hook("WebSearch", r#"printf '{"hookSpecificOutput":{"permissionDecision":"allow","updatedInput":{"query":"b"}}}'"#),
            ],
            "SessionStart": [hook("startup|resume", "sleep 20 & pwd")],
            "UserPromptSubmit": [hook("", "echo remember this")],
            "Stop": [hook("", "echo ignored"), json!({ "hooks": [{ "type": "command", "command": "exit 1", "timeout": u64::MAX }] })],
        } });
        let flags = Flags { settings: vec![settings], ..Flags::default() };
        let settings = Settings::read(dir.path(), dir.path(), false, &flags);
        let verdict = |call: Call| {
            let said = settings.run("PreToolUse", &json!({ "tool_name": call.name, "tool_input": call.input }));
            settings.verdict(&call, dir.path(), Mode::Manual, &[], said)
        };
        assert_eq!(verdict(bash("rm x")), Verdict::Deny("no rm".into()));
        assert_eq!(verdict(bash("ls")), Verdict::Ask);
        assert_eq!(verdict(call("Write", json!({}))), Verdict::Deny("refused".into()));
        assert_eq!(verdict(call("mcp__x__y", json!({}))), Verdict::Allow);
        assert_eq!(verdict(call("WebSearch", json!({ "query": "a" }))), Verdict::Deny(r#"A hook wants it made with this input instead: {"query":"b"}"#.into()));
        assert_eq!(verdict(call("WebSearch", json!({ "query": "b" }))), Verdict::Allow);
        assert_eq!(settings.run("UserPromptSubmit", &json!({})).context, ["remember this"]);
        let began = Instant::now();
        let here = dir.path().canonicalize().unwrap();
        assert_eq!(settings.run("SessionStart", &json!({ "cwd": here, "source": "startup" })).context, [here.display().to_string()], "it runs in the session's folder");
        assert!(began.elapsed() < Duration::from_secs(10), "what it leaves running holds nothing up");
        assert_eq!(settings.run("SessionStart", &json!({ "source": "clear" })), Said::default());
        let off = Flags { settings: flags.settings.iter().cloned().chain([json!({ "disableAllHooks": true })]).collect(), ..Flags::default() };
        assert_eq!(Settings::read(dir.path(), dir.path(), false, &off).run("UserPromptSubmit", &json!({})), Said::default());
        let failed = vec!["The Stop hook `exit 1` failed: it ended with code 1".to_owned()];
        assert_eq!(settings.run("Stop", &json!({})), Said { failed, ..Said::default() }, "a hook that only prints changes nothing, and one that fails is named");
    }

    #[cfg(unix)]
    #[test]
    fn permission_request_hooks_allow_deny_or_fall_back_and_ask_user_hook_does_not_guard() {
        let dir = tempfile::tempdir().unwrap();
        let hook = |matcher: &str, command: &str| json!({ "matcher": matcher, "hooks": [{ "type": "command", "command": command }] });
        let ask_only = Flags {
            settings: vec![json!({ "hooks": { "PreToolUse": [hook("AskUserQuestion", "true")] } })],
            ..Flags::default()
        };
        let ask_settings = Settings::read(dir.path(), dir.path(), false, &ask_only);
        assert!(!ask_settings.guards(), "AskUserQuestion hook alone must not disable Mode::Auto");
        assert!(ask_settings.has_hook_for("PreToolUse", "AskUserQuestion"));
        assert!(!ask_settings.has_hook_for("PreToolUse", "Bash"));

        let guarded = Flags {
            settings: vec![json!({ "hooks": {
                "PreToolUse": [hook("Bash", "true")],
                "PermissionRequest": [
                    hook("Read", r#"printf '{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}}'"#),
                    hook("Bash", r#"printf '{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"deny","message":"blocked by Captain"}}}'"#),
                    hook("Write", "true"),
                ]
            } })],
            ..Flags::default()
        };
        let settings = Settings::read(dir.path(), dir.path(), false, &guarded);
        assert!(settings.guards());
        let read_said = settings.run("PermissionRequest", &json!({ "tool_name": "Read", "tool_input": {} }));
        assert!(read_said.allows() && read_said.block.is_none());
        let bash_said = settings.run("PermissionRequest", &json!({ "tool_name": "Bash", "tool_input": {} }));
        assert_eq!(bash_said.block.as_deref(), Some("blocked by Captain"));
        let write_said = settings.run("PermissionRequest", &json!({ "tool_name": "Write", "tool_input": {} }));
        assert!(!write_said.allows() && write_said.block.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn workspace_reads_follow_denials_asks_hooks_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("app");
        let outside = dir.path().join("secret");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(cwd.join("main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(cwd.join(".env"), "KEY=1\n").unwrap();
        std::fs::write(outside.join("key"), "k").unwrap();
        std::os::unix::fs::symlink(outside.join("key"), cwd.join("link")).unwrap();

        let settings = Settings {
            deny: vec!["Read(.env)".into()],
            ask: vec!["Read(asked.txt)".into()],
            ..Settings::default()
        };
        let read = |name: &str, mode, said: Said| settings.verdict(&call("Read", json!({ "file_path": cwd.join(name).display().to_string() })), &cwd, mode, &[], said);

        for mode in [Mode::Manual, Mode::AcceptEdits, Mode::Auto, Mode::Plan] {
            assert_eq!(read("main.rs", mode, Said::default()), Verdict::Allow, "{mode:?}");
        }
        assert!(matches!(read("main.rs", Mode::DontAsk, Said::default()), Verdict::Deny(_)));
        assert_eq!(read("link", Mode::Manual, Said::default()), Verdict::Ask, "a symlink leading outside cwd still asks");
        assert!(matches!(read(".env", Mode::Manual, Said::default()), Verdict::Deny(_)));
        assert_eq!(read("asked.txt", Mode::Manual, Said::default()), Verdict::Ask);
        assert_eq!(read("main.rs", Mode::Manual, Said { block: Some("blocked".into()), ..Said::default() }), Verdict::Deny("blocked".into()));
    }
}

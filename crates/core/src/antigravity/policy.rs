//! What may run: Claude Code's permission rules and hooks, read from the settings a session
//! starts with and applied to the calls `agy` asks about.

use super::flags::{Flags, Mode};
use super::tools::Call;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub struct Settings {
    hooks: Vec<Hook>,
    allow: Vec<String>,
    deny: Vec<String>,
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

impl Settings {
    /// The rules and hooks in the account's `settings.json`, the session's `--settings`, its tool
    /// flags and the project's own settings, of which only the denials hold in a folder the user
    /// has not `trusted`.
    pub fn read(home: &Path, cwd: &Path, trusted: bool, flags: &Flags) -> Settings {
        let json = |path: PathBuf| std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        let mut settings = Settings { allow: flags.allowed.clone(), deny: flags.disallowed.clone(), ..Settings::default() };
        let (project, denials): (Vec<Value>, Vec<Value>) = ["settings.json", "settings.local.json"].into_iter().filter_map(|name| json(cwd.join(".claude").join(name))).partition(|_| trusted);
        let values: Vec<Value> = json(home.join("settings.json")).into_iter().chain(project).chain(flags.read_settings()).collect();
        let hooks_run = !values.iter().any(|value| value["disableAllHooks"] == true);
        for value in values {
            if hooks_run {
                settings.add_hooks(&value["hooks"]);
            }
            settings.allow.extend(strings(&value["permissions"]["allow"]));
            settings.deny.extend(strings(&value["permissions"]["deny"]));
        }
        denials.iter().for_each(|value| settings.deny.extend(strings(&value["permissions"]["deny"])));
        settings
    }

    /// Whether a rule or a hook may refuse a call, so none may run unseen.
    pub fn guards(&self) -> bool {
        !self.deny.is_empty() || self.hooks.iter().any(|h| h.event == "PreToolUse")
    }

    /// Lets the files under `dirs` be read without asking.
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
                        wait: hook["timeout"].as_u64().map_or(HOOK_WAIT, Duration::from_secs),
                    });
                }
            }
        }
    }

    /// Runs the hooks of `event` that match `tool`, with `payload` on their stdin.
    pub fn run(&self, event: &str, tool: &str, payload: &Value) -> Said {
        let mut said = Said::default();
        for hook in self.hooks.iter().filter(|h| h.event == event && matches(&h.matcher, tool)) {
            match hook.run(payload) {
                Ok(answer) => said.take(answer),
                Err(e) => said.failed.push(format!("The {event} hook `{}` failed: {e}", hook.command)),
            }
        }
        said
    }

    /// What the rules, the mode and the hooks make of a call. `remembered` are the rules the user
    /// added in this session.
    pub fn verdict(&self, call: &Call, cwd: &Path, mode: Mode, remembered: &[String], said: Said) -> Verdict {
        if let Some(reason) = said.block {
            return Verdict::Deny(reason);
        }
        let any = |rules: &[String]| rules.iter().any(|rule| allows(rule, call, cwd));
        if any(&self.deny) {
            return Verdict::Deny(format!("Permission to use {} was denied by this session's settings.", call.name));
        }
        let edits = matches!(call.name.as_str(), "Write" | "Edit");
        if mode == Mode::Plan && edits {
            return Verdict::Deny("Plan mode is on, so nothing may change yet. Write the plan as an artifact that requests feedback, then end the turn.".into());
        }
        if let Some(permission) = said.permission {
            return permission;
        }
        if mode == Mode::Bypass || any(&self.allow) || any(remembered) {
            return Verdict::Allow;
        }
        if matches!(mode, Mode::AcceptEdits | Mode::Auto) && edits && call.file().is_some_and(|file| inside(Path::new(file), cwd)) {
            return Verdict::Allow;
        }
        match mode {
            Mode::DontAsk => Verdict::Deny(format!("This session may not use {}: it runs only what its settings allow.", call.name)),
            _ => Verdict::Ask,
        }
    }
}

impl Said {
    fn take(&mut self, answer: Value) {
        let output = &answer["hookSpecificOutput"];
        self.context.extend(output["additionalContext"].as_str().filter(|text| !text.is_empty()).map(str::to_owned));
        let reason = || output["permissionDecisionReason"].as_str().or(answer["reason"].as_str()).unwrap_or("A hook refused it.").to_owned();
        if output["permissionDecision"] == "deny" || answer["decision"] == "block" {
            self.block = Some(reason());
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
        command.env("CLAUDE_PROJECT_DIR", payload["cwd"].as_str().unwrap_or_default());
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
        let mut stdin = child.stdin.take().expect("piped");
        let payload = payload.to_string();
        std::thread::spawn(move || drop(stdin.write_all(payload.as_bytes())));
        let read = |mut from: Box<dyn std::io::Read + Send>| {
            std::thread::spawn(move || {
                let mut text = String::new();
                let _ = from.read_to_string(&mut text);
                text
            })
        };
        let (out, err) = (read(Box::new(child.stdout.take().expect("piped"))), read(Box::new(child.stderr.take().expect("piped"))));
        let until = Instant::now() + self.wait;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("no answer in {} s", self.wait.as_secs()));
                }
                Err(e) => return Err(e.to_string()),
            }
        };
        let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
        match status.code() {
            Some(0) => Ok(serde_json::from_str(out.trim()).ok().filter(Value::is_object).unwrap_or_else(|| json!({ "hookSpecificOutput": { "additionalContext": plain(&self.event, &out) } }))),
            Some(2) => Ok(json!({ "decision": "block", "reason": err.trim() })),
            code => Err([code.map_or("a signal ended it".into(), |c| format!("it ended with code {c}")), err.trim().lines().last().unwrap_or_default().into()].join(". ").trim_end_matches([' ', '.']).to_owned()),
        }
    }
}

/// Plain text a hook prints reaches the model only from the events that start a prompt.
fn plain<'a>(event: &str, out: &'a str) -> &'a str {
    if event == "UserPromptSubmit" { out.trim() } else { "" }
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

/// A hook's `matcher`: tool names or patterns with `.*`, parted by `|`. An empty one matches every tool.
fn matches(matcher: &str, tool: &str) -> bool {
    matches!(matcher, "" | "*") || matcher.split('|').any(|one| wild(&one.replace(".*", "*"), tool))
}

/// Whether a permission rule, such as `Bash`, `Bash(git diff:*)`, `Edit(src/**)` or `mcp__pinned`, covers a call.
fn allows(rule: &str, call: &Call, cwd: &Path) -> bool {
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
        "Bash" => command_matches(pattern, call.input["command"].as_str().unwrap_or_default()),
        _ => call.file().is_some_and(|file| file_matches(pattern, file, cwd)),
    }
}

/// `git diff:*` covers `git diff` and what starts with it and a space. A command that runs another
/// one beside it is covered only by a rule with the whole text.
fn command_matches(pattern: &str, command: &str) -> bool {
    let command = command.trim();
    if pattern == command {
        return true;
    }
    if ["&", ";", "|", "`", "$(", "\n", ">", "<("].iter().any(|joined| command.contains(joined)) {
        return false;
    }
    match pattern.strip_suffix(":*") {
        Some(prefix) => command == prefix || command.strip_prefix(prefix).is_some_and(|rest| rest.starts_with(' ')),
        None => wild(pattern, command),
    }
}

/// `//abs/path`, `~/path` and paths relative to the project, with `*` and `**`.
fn file_matches(pattern: &str, file: &str, cwd: &Path) -> bool {
    let full = match (pattern.strip_prefix("//"), pattern.strip_prefix("~/")) {
        (Some(path), _) => format!("/{path}"),
        (_, Some(path)) => crate::machine::home().join(path).display().to_string(),
        _ => cwd.join(pattern.trim_start_matches("./").trim_start_matches('/')).display().to_string(),
    };
    let file = cwd.join(file).display().to_string();
    wild(&full.replace("**", "*"), &file)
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

/// Whether `file` is under `dir`, with `..` and links followed as far as the path exists.
fn inside(file: &Path, dir: &Path) -> bool {
    let full = dir.join(file);
    if full.components().any(|part| part == std::path::Component::ParentDir) {
        return false;
    }
    let real = |path: &Path| path.ancestors().find_map(|a| Some(a.canonicalize().ok()?.join(path.strip_prefix(a).ok()?)));
    real(&full).zip(real(dir)).is_some_and(|(file, dir)| file.starts_with(dir))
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
            assert_eq!(allows(rule, &call, cwd), covered, "{rule} {call:?}");
        }
    }

    #[test]
    fn the_mode_decides_what_no_rule_names() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        std::fs::create_dir(cwd.join("src")).unwrap();
        let settings = Settings { allow: vec!["Bash(ls:*)".into()], deny: vec!["Bash(git push:*)".into()], ..Settings::default() };
        let edit = |file: &str| call("Edit", json!({ "file_path": cwd.join(file).display().to_string() }));
        let of = |call: &Call, mode| settings.verdict(call, cwd, mode, &["Bash(make)".into()], Said::default());
        let denied = |v: Verdict| matches!(v, Verdict::Deny(_));
        assert_eq!(of(&bash("ls -la"), Mode::Manual), Verdict::Allow);
        assert_eq!(of(&bash("make"), Mode::Manual), Verdict::Allow, "the user said not to ask again");
        assert_eq!(of(&bash("make x"), Mode::Manual), Verdict::Ask);
        assert!(denied(of(&bash("git push"), Mode::Bypass)), "a deny rule holds in every mode");
        assert_eq!(of(&bash("rm x"), Mode::Bypass), Verdict::Allow);
        assert!(denied(of(&bash("make x"), Mode::DontAsk)));
        assert_eq!(of(&edit("src/a.rs"), Mode::Manual), Verdict::Ask);
        assert_eq!(of(&edit("src/a.rs"), Mode::AcceptEdits), Verdict::Allow);
        assert_eq!(of(&edit("../outside.rs"), Mode::AcceptEdits), Verdict::Ask);
        assert!(denied(of(&edit("src/a.rs"), Mode::Plan)));
        assert_eq!(of(&bash("cat a"), Mode::Plan), Verdict::Ask);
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
                hook("mcp__.*", r#"printf '{"hookSpecificOutput":{"permissionDecision":"allow"}}'"#),
            ],
            "UserPromptSubmit": [hook("", "echo remember this")],
            "Stop": [hook("", "echo ignored"), hook("", "exit 1")],
        } });
        let flags = Flags { settings: vec![settings.to_string()], ..Flags::default() };
        let settings = Settings::read(dir.path(), dir.path(), false, &flags);
        let verdict = |call: Call| {
            let said = settings.run("PreToolUse", &call.name, &json!({ "tool_name": call.name, "tool_input": call.input }));
            settings.verdict(&call, dir.path(), Mode::Manual, &[], said)
        };
        assert_eq!(verdict(bash("rm x")), Verdict::Deny("no rm".into()));
        assert_eq!(verdict(bash("ls")), Verdict::Ask);
        assert_eq!(verdict(call("Write", json!({}))), Verdict::Deny("refused".into()));
        assert_eq!(verdict(call("mcp__x__y", json!({}))), Verdict::Allow);
        assert_eq!(settings.run("UserPromptSubmit", "", &json!({})).context, ["remember this"]);
        let off = Flags { settings: flags.settings.iter().cloned().chain([r#"{"disableAllHooks":true}"#.to_owned()]).collect(), ..Flags::default() };
        assert_eq!(Settings::read(dir.path(), dir.path(), false, &off).run("UserPromptSubmit", "", &json!({})), Said::default());
        let failed = vec!["The Stop hook `exit 1` failed: it ended with code 1".to_owned()];
        assert_eq!(settings.run("Stop", "", &json!({})), Said { failed, ..Said::default() }, "a hook that only prints changes nothing, and one that fails is named");
    }
}

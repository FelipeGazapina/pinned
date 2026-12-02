//! The command line pinned starts a Claude Code session with, read for an Antigravity one.

use serde_json::Value;
use std::path::PathBuf;

/// What a session does with a tool call it was not told about.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Manual,
    AcceptEdits,
    Auto,
    Plan,
    /// Refuses what it would have to ask for.
    DontAsk,
    Bypass,
}

impl Mode {
    fn parse(name: &str) -> Mode {
        match name {
            "acceptEdits" => Mode::AcceptEdits,
            "auto" => Mode::Auto,
            "plan" => Mode::Plan,
            "dontAsk" => Mode::DontAsk,
            "bypassPermissions" => Mode::Bypass,
            _ => Mode::Manual,
        }
    }

    /// Claude Code's name for it, in its flag, its hooks and its settings.
    pub fn name(self) -> &'static str {
        match self {
            Mode::Manual => "default",
            Mode::AcceptEdits => "acceptEdits",
            Mode::Auto => "auto",
            Mode::Plan => "plan",
            Mode::DontAsk => "dontAsk",
            Mode::Bypass => "bypassPermissions",
        }
    }
}

/// What a headless run prints.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Format {
    /// The answer.
    #[default]
    Text,
    /// One JSON object with the answer in it.
    Json,
    /// One JSON line per message, and that object last.
    Stream,
}

#[derive(Debug, Default, PartialEq)]
pub struct Flags {
    pub mcp: Vec<PathBuf>,
    /// The `--settings` values, each a file or inline JSON.
    pub settings: Vec<String>,
    pub plugins: Vec<PathBuf>,
    pub mode: Option<Mode>,
    /// Started with `--dangerously-skip-permissions`.
    pub bypass: bool,
    pub resume: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub name: Option<String>,
    pub allowed: Vec<String>,
    pub disallowed: Vec<String>,
    /// The only tools of `agy`'s own that may run. None leaves every one.
    pub tools: Option<Vec<String>>,
    /// The project's own MCP servers stay off.
    pub strict_mcp: bool,
    pub system: Vec<String>,
    pub worktree: Option<String>,
    pub prompt: Option<String>,
    pub print: bool,
    pub format: Format,
    /// The JSON schema the answer of a headless run fits.
    pub schema: Option<String>,
    /// The conversation is not kept.
    pub passing: bool,
}

/// The flags that take every value up to the next flag.
const LISTS: [&str; 4] = ["--mcp-config", "--allowedTools", "--disallowedTools", "--tools"];
/// The flags with no value.
const SWITCHES: [&str; 6] = ["--dangerously-skip-permissions", "-p", "--print", "--verbose", "--no-session-persistence", "--strict-mcp-config"];

impl Flags {
    pub fn parse(args: &[String]) -> Flags {
        let mut flags = Flags::default();
        let mut args = args.iter().peekable();
        while let Some(arg) = args.next() {
            let (name, inline) = match arg.split_once('=') {
                Some((name, value)) if name.starts_with("--") => (name, Some(value.to_owned())),
                _ => (arg.as_str(), None),
            };
            if !name.starts_with('-') {
                flags.prompt = Some(arg.clone());
                continue;
            }
            if LISTS.contains(&name) {
                let mut values: Vec<String> = inline.into_iter().collect();
                while let Some(value) = args.next_if(|a| !a.starts_with('-')) {
                    values.push(value.clone());
                }
                flags.list(name, values);
            } else if SWITCHES.contains(&name) {
                match name {
                    "--dangerously-skip-permissions" => flags.bypass = true,
                    "-p" | "--print" => flags.print = true,
                    "--no-session-persistence" => flags.passing = true,
                    "--strict-mcp-config" => flags.strict_mcp = true,
                    _ => {}
                }
            } else if let Some(value) = inline.or_else(|| args.next().cloned()) {
                flags.one(name, value);
            }
        }
        flags
    }

    fn list(&mut self, name: &str, values: Vec<String>) {
        match name {
            "--mcp-config" => self.mcp.extend(values.into_iter().map(PathBuf::from)),
            "--allowedTools" => self.allowed.extend(values.iter().flat_map(|v| rules(v))),
            "--disallowedTools" => self.disallowed.extend(values.iter().flat_map(|v| rules(v))),
            _ if values == ["default"] => {}
            _ => self.tools = Some(values.iter().flat_map(|v| rules(v)).collect()),
        }
    }

    fn one(&mut self, name: &str, value: String) {
        match name {
            "--settings" => self.settings.push(value),
            "--plugin-dir" => self.plugins.push(value.into()),
            "--permission-mode" => self.mode = Some(Mode::parse(&value)),
            "--resume" | "-r" => self.resume = Some(value),
            "--model" => self.model = Some(value),
            "--effort" => self.effort = Some(value),
            "--name" | "-n" => self.name = Some(value),
            "--append-system-prompt" => self.system.push(value),
            "--worktree" | "-w" => self.worktree = Some(value),
            "--output-format" => {
                self.format = match value.as_str() {
                    "json" => Format::Json,
                    "stream-json" => Format::Stream,
                    _ => Format::Text,
                }
            }
            "--json-schema" => self.schema = Some(value),
            _ => {}
        }
    }

    /// The `--settings`, each parsed; one that is neither JSON nor a readable file is left out.
    pub fn read_settings(&self) -> Vec<Value> {
        let read = |text: &String| {
            if text.trim_start().starts_with('{') {
                return serde_json::from_str(text).ok();
            }
            serde_json::from_slice(&std::fs::read(text).ok()?).ok()
        };
        self.settings.iter().filter_map(read).collect()
    }
}

/// The tool rules in `Bash(git diff:*),Read Edit`, split at the commas and spaces outside parentheses.
fn rules(text: &str) -> Vec<String> {
    let mut depth = 0;
    let split = text.split(|c: char| {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        depth == 0 && (c == ',' || c == ' ')
    });
    split.filter(|rule| !rule.is_empty()).map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Flags {
        Flags::parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn a_session_start_is_read_as_claude_code_reads_it() {
        let flags = parse(&[
            "--mcp-config", "/t/a.json", "/t/b.json", "--settings", "/t/s.json", "--plugin-dir", "/p1", "--plugin-dir", "/p2", "--dangerously-skip-permissions",
            "--permission-mode", "plan", "--model", "gemini-4-carbon", "--effort", "high", "--name", "Fix it", "--worktree=eng-7", "--append-system-prompt", "--be brief", "Do the thing",
        ]);
        assert_eq!(
            flags,
            Flags {
                mcp: vec!["/t/a.json".into(), "/t/b.json".into()],
                settings: vec!["/t/s.json".into()],
                plugins: vec!["/p1".into(), "/p2".into()],
                bypass: true,
                mode: Some(Mode::Plan),
                model: Some("gemini-4-carbon".into()),
                effort: Some("high".into()),
                name: Some("Fix it".into()),
                worktree: Some("eng-7".into()),
                system: vec!["--be brief".into()],
                prompt: Some("Do the thing".into()),
                ..Flags::default()
            }
        );
    }

    #[test]
    fn tool_lists_keep_a_rule_with_its_arguments_whole() {
        let flags = parse(&["--resume", "s1", "--allowedTools", "Bash(git diff:*, HEAD),Read", "Grep", "--disallowedTools", "Edit", "Write", "--permission-mode", "dontAsk"]);
        assert_eq!(flags.allowed, ["Bash(git diff:*, HEAD)", "Read", "Grep"]);
        assert_eq!(flags.disallowed, ["Edit", "Write"]);
        assert_eq!((flags.resume.as_deref(), flags.mode, flags.prompt), (Some("s1"), Some(Mode::DontAsk), None));
    }

    #[test]
    fn a_headless_run_names_its_output() {
        let flags = parse(&["-p", "Say hi", "--output-format", "stream-json", "--verbose"]);
        assert_eq!((flags.print, flags.format, flags.prompt.as_deref()), (true, Format::Stream, Some("Say hi")));
        let flags = parse(&["-p", "--no-session-persistence", "--model", "haiku", "--tools", "", "--output-format", "json", "--json-schema", "{}"]);
        assert_eq!((flags.passing, flags.format, flags.schema.as_deref(), flags.prompt), (true, Format::Json, Some("{}"), None));
        assert_eq!(flags.tools, Some(vec![]));
    }
}

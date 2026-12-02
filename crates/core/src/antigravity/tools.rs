//! The tools `agy`'s model calls, as the Claude Code tools the transcript, the permission rules
//! and the hooks know.

use crate::mcp::shell_quote;
use serde_json::{json, Map, Value};
use std::path::{Component, Path, PathBuf};

/// A tool call under Claude Code's name for it, with that tool's input.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub id: String,
    /// The subagent that made it.
    pub agent: Option<String>,
    pub name: String,
    pub input: Value,
}

#[derive(Debug, PartialEq)]
pub struct Outcome {
    pub text: String,
    pub error: bool,
}

/// The answer `agy` gives the model for a call nobody allowed, which ends its turn too.
const DENIED: &str = "permission check failed";

impl Call {
    /// The call in a `tool_call` update or in the `toolCall` of a permission request. `servers`
    /// are the session's MCP servers, whose tools `agy` names `mcp_<server>_<tool>`.
    pub fn of(update: &Value, servers: &[String]) -> Call {
        let id = update["toolCallId"].as_str().unwrap_or_default();
        let (agent, id) = match id.split_once(':') {
            Some((agent, id)) => (Some(agent.to_owned()), id),
            None => (None, id),
        };
        let raw = if update["rawInput"].is_object() { &update["rawInput"] } else { &update["args"] };
        let (name, mut input) = named(update["name"].as_str().unwrap_or("Tool"), raw, servers);
        if let Some(path) = input["file_path"].as_str() {
            input["file_path"] = json!(absolute(path, update["locations"][0]["path"].as_str()));
        }
        Call { id: id.to_owned(), agent, name, input }
    }

    /// The path a file tool names.
    pub fn file(&self) -> Option<&str> {
        self.input["file_path"].as_str()
    }
}

/// The file `agy` opens for `path`. One it reads as a `file://` address is in the `locations` of a
/// call it asks about, and a `..` takes back the name before it, also that of a link.
fn absolute(path: &str, location: Option<&str>) -> String {
    let named = |path: &str| Path::new(path).is_absolute().then(|| PathBuf::from(path));
    let address = || reqwest::Url::parse(path).ok()?.to_file_path().ok();
    let Some(file) = named(path).or_else(|| named(location?)).or_else(address) else { return path.to_owned() };
    let mut plain = PathBuf::new();
    for part in file.components() {
        match part {
            Component::ParentDir => drop(plain.pop()),
            part => plain.push(part),
        }
    }
    plain.into_os_string().into_string().unwrap_or_else(|_| path.to_owned())
}

/// `text` as one word of a command.
fn word(text: &str) -> String {
    let plain = !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+:@%,".contains(c));
    if plain { text.to_owned() } else { shell_quote(text) }
}

fn named(name: &str, raw: &Value, servers: &[String]) -> (String, Value) {
    let text = |key: &str| raw[key].as_str().unwrap_or_default();
    match name {
        "run_command" => {
            let mut input = json!({ "command": text("CommandLine"), "description": text("toolSummary") });
            if raw["IsDaemon"] == true {
                input["run_in_background"] = json!(true);
            }
            ("Bash".into(), input)
        }
        "run_workflow" => {
            let mut script = if raw["Script"].is_string() { format!("python3 -c {}", shell_quote(text("Script"))) } else { format!("python3 {}", word(text("ScriptPath"))) };
            if raw["Args"].as_object().is_some_and(|args| !args.is_empty()) {
                script = format!("{script} {}", shell_quote(&raw["Args"].to_string()));
            }
            if !text("Cwd").is_empty() {
                script = format!("cd {} && {script}", word(text("Cwd")));
            }
            ("Bash".into(), json!({ "command": script, "description": text("Description") }))
        }
        "read_file" => {
            let mut input = json!({ "file_path": text("Path") });
            if let Some(start) = raw["StartLine"].as_u64() {
                input["offset"] = json!(start);
                if let Some(end) = raw["EndLine"].as_u64() {
                    input["limit"] = json!((end + 1).saturating_sub(start));
                }
            }
            ("Read".into(), input)
        }
        "write_file" => {
            let mut input = json!({ "file_path": text("Path"), "content": text("Content") });
            if raw["Append"] == true {
                input["append"] = json!(true);
            }
            ("Write".into(), input)
        }
        "edit_file" => {
            let all = |key: &str| if items(&raw["Edits"]).next().is_some() { items(&raw["Edits"]).filter_map(|edit| edit[key].as_str()).collect::<Vec<_>>().join("\n") } else { text(key).to_owned() };
            ("Edit".into(), json!({ "file_path": text("Path"), "old_string": all("Target"), "new_string": all("Replacement") }))
        }
        "search_web" => ("WebSearch".into(), json!({ "query": text("query") })),
        "update_steps" => ("TodoWrite".into(), json!({ "todos": items(&raw["steps"]).map(todo).collect::<Vec<_>>() })),
        "ask_question" => ("AskUserQuestion".into(), json!({ "questions": items(&raw["questions"]).map(question).collect::<Vec<_>>() })),
        "invoke_subagent" => ("Agent".into(), json!({ "description": text("Role"), "prompt": text("Prompt"), "subagent_type": text("TypeName") })),
        _ => {
            // Claude Code and `agy` both write a server's name so in those of its tools.
            let of = |server: &String| {
                let server = server.replace(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-')), "_");
                Some((server.len(), format!("mcp__{server}__{}", name.strip_prefix(&format!("mcp_{server}_"))?)))
            };
            (servers.iter().filter_map(of).max().map_or_else(|| name.to_owned(), |(_, named)| named), without_summary(raw))
        }
    }
}

fn items(list: &Value) -> impl Iterator<Item = &Value> {
    list.as_array().into_iter().flatten()
}

fn todo(step: &Value) -> Value {
    let status = match step["status"].as_str().unwrap_or_default() {
        "done" | "completed" => "completed",
        "in_progress" => "in_progress",
        _ => "pending",
    };
    json!({ "content": step["title"], "status": status, "activeForm": step["title"] })
}

/// A question of `ask_question`, or of the form `agy` asks it with.
fn question(asked: &Value) -> Value {
    let text = asked["question"].as_str().unwrap_or_default();
    let options: Vec<Value> = items(&asked["options"]).filter_map(|o| Some(json!({ "label": o.as_str()?, "description": "" }))).collect();
    json!({ "question": text, "header": header(text), "multiSelect": asked["is_multi_select"] == true, "options": options })
}

/// A short name for a question's tab: its first words, up to 12 characters.
pub fn header(question: &str) -> String {
    let mut header = String::new();
    for word in question.split_whitespace() {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric());
        if header.chars().count() + word.chars().count() + 1 > 13 {
            break;
        }
        if !header.is_empty() && !word.is_empty() {
            header.push(' ');
        }
        header.push_str(word);
    }
    if header.is_empty() { "Question".into() } else { header }
}

/// What a finished call answered.
pub fn outcome(update: &Value, call: &Call) -> Outcome {
    let failed = update["status"] == "failed";
    let text = items(&update["content"]).filter_map(|c| c["content"]["text"].as_str()).collect::<Vec<_>>().join("\n").replace("\r\n", "\n");
    if failed {
        return Outcome { text: denial(&text).unwrap_or(text), error: true };
    }
    match call.name.as_str() {
        "Bash" => command_outcome(&text),
        "Write" | "Edit" if text.is_empty() => Outcome { text: format!("{} was saved.", call.file().unwrap_or("The file")), error: false },
        "TodoWrite" => Outcome { text: "The steps were saved.".into(), error: false },
        _ => Outcome { text, error: false },
    }
}

/// What `agy` says of a call that was not allowed, without the command it repeats.
fn denial(text: &str) -> Option<String> {
    text.starts_with(DENIED).then(|| "The tool call was not allowed, so it did not run.".to_owned())
}

/// `agy` puts when it ran, its exit code and a heading over a command's output.
fn command_outcome(text: &str) -> Outcome {
    let body = text.lines().skip_while(|l| l.starts_with("Created At:") || l.starts_with("Completed At:")).collect::<Vec<_>>().join("\n");
    let Some((code, rest)) = body.strip_prefix("Command exited with code ").and_then(|rest| rest.split_once('.')) else {
        return Outcome { text: body, error: false };
    };
    let output = rest.trim_start().strip_prefix("Command output:").unwrap_or(rest).trim_matches('\n').to_owned();
    match code {
        "0" => Outcome { text: output, error: false },
        _ => Outcome { text: format!("Exit code {code}\n{output}").trim_end().to_owned(), error: true },
    }
}

/// `agy` has every MCP call summed up in an argument of its own, which the server never sees.
fn without_summary(raw: &Value) -> Value {
    let mut input: Map<String, Value> = raw.as_object().cloned().unwrap_or_default();
    input.remove("toolSummary");
    Value::Object(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, raw: Value) -> Call {
        Call::of(&json!({ "toolCallId": "t1", "name": name, "rawInput": raw }), &["my".into(), "pinned".into(), "my_db".into(), "a.b".into(), "çé".into()])
    }

    #[test]
    fn a_call_reads_as_the_claude_code_tool_it_matches() {
        let rows = [
            (call("run_command", json!({ "CommandLine": "ls", "toolSummary": "List", "WaitMsBeforeAsync": 5 })), "Bash", json!({ "command": "ls", "description": "List" })),
            (call("run_command", json!({ "CommandLine": "npm run dev", "toolSummary": "Serve", "IsDaemon": true })), "Bash", json!({ "command": "npm run dev", "description": "Serve", "run_in_background": true })),
            (call("run_workflow", json!({ "Script": "print(1)", "Description": "Count" })), "Bash", json!({ "command": "python3 -c 'print(1)'", "description": "Count" })),
            (call("run_workflow", json!({ "ScriptPath": "/w/a.py", "Cwd": "/w/b" })), "Bash", json!({ "command": "cd /w/b && python3 /w/a.py", "description": "" })),
            (
                call("run_workflow", json!({ "ScriptPath": "/w/a b.py", "Cwd": "/w/it's", "Args": { "rm": "it's" } })),
                "Bash",
                json!({ "command": r#"cd '/w/it'\''s' && python3 '/w/a b.py' '{"rm":"it'\''s"}'"#, "description": "" }),
            ),
            (call("read_file", json!({ "Path": "/w/a.rs", "StartLine": 10, "EndLine": 19 })), "Read", json!({ "file_path": "/w/a.rs", "offset": 10, "limit": 10 })),
            (call("write_file", json!({ "Path": "/w/a.rs", "Content": "x" })), "Write", json!({ "file_path": "/w/a.rs", "content": "x" })),
            (call("write_file", json!({ "Path": "/w/a.rs", "Content": "x", "Append": true })), "Write", json!({ "file_path": "/w/a.rs", "content": "x", "append": true })),
            (call("edit_file", json!({ "Path": "/w/a.rs", "Target": "x", "Replacement": "y" })), "Edit", json!({ "file_path": "/w/a.rs", "old_string": "x", "new_string": "y" })),
            (
                call("edit_file", json!({ "Path": "/w/a.rs", "Edits": [{ "Target": "a", "Replacement": "b" }, { "Target": "c", "Replacement": "d" }] })),
                "Edit",
                json!({ "file_path": "/w/a.rs", "old_string": "a\nc", "new_string": "b\nd" }),
            ),
            (
                call("update_steps", json!({ "steps": [{ "title": "Read", "status": "done" }, { "title": "Fix", "status": "in_progress" }, { "title": "Ship", "status": "todo" }] })),
                "TodoWrite",
                json!({ "todos": [{ "content": "Read", "status": "completed", "activeForm": "Read" }, { "content": "Fix", "status": "in_progress", "activeForm": "Fix" }, { "content": "Ship", "status": "pending", "activeForm": "Ship" }] }),
            ),
            (call("invoke_subagent", json!({ "Role": "Reader", "Prompt": "Read it", "TypeName": "research" })), "Agent", json!({ "description": "Reader", "prompt": "Read it", "subagent_type": "research" })),
            (call("mcp_pinned_delegate_task", json!({ "task": "x", "toolSummary": "Delegate" })), "mcp__pinned__delegate_task", json!({ "task": "x" })),
            (call("mcp_my_db_run_query", json!({})), "mcp__my_db__run_query", json!({})),
            (call("mcp_a_b_hello", json!({})), "mcp__a_b__hello", json!({})),
            (call("mcp____hello", json!({})), "mcp______hello", json!({})),
            (call("manage_task", json!({ "Action": "list" })), "manage_task", json!({ "Action": "list" })),
        ];
        for (call, name, input) in rows {
            assert_eq!((call.name.as_str(), &call.input), (name, &input));
        }
    }

    #[test]
    fn a_file_is_named_by_where_it_is() {
        let of = |path: &str, location: Value| Call::of(&json!({ "name": "write_file", "rawInput": { "Path": path, "Content": "" }, "locations": [{ "path": location }] }), &[]).file().map(str::to_owned);
        assert_eq!(of("file:///w/.claude/a%20b", json!("/w/.claude/a b")).as_deref(), Some("/w/.claude/a b"));
        assert_eq!(of("file:///w/.claude/a%20b", json!("file:///w/.claude/a%20b")).as_deref(), Some("/w/.claude/a b"));
        assert_eq!(of("file://localhost/x", json!("/localhost/x")).as_deref(), Some("/localhost/x"));
        assert_eq!([of("/w/a%20b", json!("/w/a%20b")), of("a", Value::Null)].map(Option::unwrap), ["/w/a%20b", "a"]);
        assert_eq!([of("/w/link/../.env", Value::Null), of("file:///w/a/../../../b", Value::Null), of("../b", json!("/w/a/../b"))].map(Option::unwrap), ["/w/.env", "/b", "/w/b"]);
    }

    #[test]
    fn a_subagents_call_names_the_agent_that_made_it() {
        let call = Call::of(&json!({ "toolCallId": "7bf0:2d26", "name": "run_command", "args": { "CommandLine": "ls" } }), &[]);
        assert_eq!((call.agent.as_deref(), call.id.as_str(), &call.input["command"]), (Some("7bf0"), "2d26", &json!("ls")));
    }

    #[test]
    fn a_question_gets_a_short_header() {
        let asked = call("ask_question", json!({ "questions": [{ "question": "Which color should the button use?", "options": ["(Recommended) Blue", "Green"], "is_multi_select": true }] }));
        assert_eq!(
            asked.input["questions"][0],
            json!({ "question": "Which color should the button use?", "header": "Which color", "multiSelect": true, "options": [{ "label": "(Recommended) Blue", "description": "" }, { "label": "Green", "description": "" }] })
        );
        assert_eq!(header("Internationalization?"), "Question");
    }

    #[test]
    fn a_command_answers_its_output_alone_and_its_exit_code_when_it_failed() {
        let bash = call("run_command", json!({ "CommandLine": "ls" }));
        let done = |text: &str| outcome(&json!({ "status": "completed", "content": [{ "type": "content", "content": { "type": "text", "text": text } }] }), &bash);
        assert_eq!(done("Created At: 2026-12-02T08:54:56-03:00\nCompleted At: 2026-12-02T08:54:56-03:00\nCommand exited with code 0.\n\nCommand output:\nhi\r\nyou\r\n"), Outcome { text: "hi\nyou".into(), error: false });
        assert_eq!(done("Command exited with code 3.\n\nCommand output:\n1\r\n"), Outcome { text: "Exit code 3\n1".into(), error: true });
        assert_eq!(done("Task running in the background"), Outcome { text: "Task running in the background".into(), error: false });
        let refused = json!({ "status": "failed", "content": [{ "type": "content", "content": { "type": "text", "text": "permission check failed for command \"touch x\": user denied permission" } }] });
        assert_eq!(outcome(&refused, &bash), Outcome { text: "The tool call was not allowed, so it did not run.".into(), error: true });
    }
}

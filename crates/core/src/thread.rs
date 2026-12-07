use serde::Serialize;
use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const PREVIEW_CHARS: usize = 4000;
const PLAN_CHARS: usize = 40_000;
const SUMMARY_CHARS: usize = 300;
/// The biggest image, as base64, that a thread page carries inline.
const PICTURE_CHARS: usize = 2 << 20;
const READ_LIMIT: u64 = 8 << 20;
/// How far from its end `last_reply` reads first: the last reply is nearly always in the last lines.
const REPLY_LOOK: u64 = 256 << 10;
/// The line `fork` adds to a copy, naming the session it was copied from.
pub const FORK_LINE: &str = "pinned-fork";

#[derive(Serialize, Debug, PartialEq, Clone, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Item {
    /// What the user typed, or a slash command as `/name args`. `pictures` holds the `data:` URLs of
    /// the attached images small enough to send; `images` counts them all.
    User {
        id: String,
        at: String,
        text: String,
        images: u32,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        pictures: Vec<String>,
    },
    /// A prompt typed while claude worked, which it took into the turn in progress.
    Steer { id: String, at: String, text: String },
    /// Markdown the assistant wrote.
    Text { id: String, at: String, text: String },
    /// The assistant's reasoning before it answered or used a tool.
    Thinking { id: String, at: String, text: String },
    /// A request to the model that failed, such as `API Error: 529 Overloaded`.
    Error { id: String, at: String, text: String },
    /// `args` holds the input of a tool T3 Code shows as a generic call, such as Grep or an MCP tool,
    /// one `[key, value]` per field.
    Tool {
        id: String,
        at: String,
        name: String,
        summary: String,
        detail: String,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        args: Vec<(String, String)>,
    },
    /// The outcome of the `Tool` whose id is `tool`. `links` are a web search's results as `[title, url]`.
    Result {
        tool: String,
        at: String,
        error: bool,
        text: String,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        links: Vec<(String, String)>,
    },
    /// Claude compacted the conversation, from `before` tokens to `after` when it says.
    Compaction { id: String, at: String, before: Option<u64>, after: Option<u64> },
    /// The conversation goes on from a copy of the session `source`, which pinned forked.
    Fork { id: String, at: String, source: String },
    /// Output of a local command such as `/model`, which claude shows without a turn.
    Note { id: String, at: String, text: String },
    /// A pull request the session opened or worked on, linked at `at`.
    Pr { number: u64, url: String, repo: String, at: String },
    /// The model the session runs from here on, by its marketing name, such as `Haiku 5.5`.
    Model { name: String },
}

#[derive(Serialize, Debug, PartialEq, schemars::JsonSchema)]
pub struct Page {
    pub items: Vec<Item>,
    /// Where the next read starts.
    pub next: u64,
    /// The transcript was replaced, so these items start it over rather than follow the last read.
    pub reset: bool,
    /// How full the context window was after the last answer in these lines.
    pub context: Option<Context>,
    /// The git branch claude last worked on in these lines.
    pub branch: Option<String>,
    /// The task list claude last wrote with `TodoWrite` in these lines.
    pub todos: Option<Todos>,
}

/// A `TodoWrite` call, whose list replaces the one before it.
#[derive(Serialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Todos {
    pub at: String,
    pub steps: Vec<Todo>,
}

#[derive(Serialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Todo {
    pub step: String,
    /// `pending`, `in_progress` or `completed`, as claude writes it.
    pub status: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Context {
    pub tokens: u64,
    pub at: String,
}

#[cfg(test)]
pub static PROJECT_SCANS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

pub fn find(projects: &Path, session: &str) -> Option<PathBuf> {
    if session.is_empty() || !session.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    #[cfg(test)]
    PROJECT_SCANS.lock().unwrap().push(projects.to_path_buf());
    let name = format!("{session}.jsonl");
    std::fs::read_dir(projects).ok()?.flatten().map(|dir| dir.path().join(&name)).find(|path| path.is_file())
}

/// The transcript of the subagent the `Agent` tool call `tool` started, which Claude Code keeps beside
/// the session's own as `<session>/subagents/agent-<id>.jsonl`, named in the `.meta.json` next to it.
pub fn subagent(session_file: &Path, tool: &str) -> Option<PathBuf> {
    let dir = session_file.with_extension("").join("subagents");
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|meta| {
        meta.to_string_lossy().ends_with(".meta.json")
            && std::fs::read(meta).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).is_some_and(|m| m["toolUseId"] == tool)
    })
    .map(|meta| PathBuf::from(meta.to_string_lossy().replace(".meta.json", ".jsonl")))
    .filter(|file| file.is_file())
}

/// A subagent's whole conversation. Every line of its transcript is a sidechain, which a session's own
/// transcript shows nothing of.
pub fn read_subagent(file: &Path) -> std::io::Result<Vec<Item>> {
    let mut bytes = vec![];
    std::fs::File::open(file)?.take(READ_LIMIT).read_to_end(&mut bytes)?;
    Ok(bytes.split(|b| *b == b'\n').filter_map(|line| serde_json::from_slice::<Value>(line).ok()).flat_map(|mut v| {
        v["isSidechain"] = Value::Bool(false);
        items_of(&v)
    }).collect())
}

/// Where a copy of a transcript stops: before the line with this uuid, or after it.
pub enum Cut<'a> {
    Before(&'a str),
    Through(&'a str),
}

/// What `fork` copied.
pub struct Forked {
    /// The timestamp of the first line left out, empty when it took them all.
    pub until: String,
    /// The copy holds a message, so claude has a conversation to resume.
    pub said: bool,
}

/// Copies `file`'s lines up to `cut` into a sibling transcript for `session`, as `claude --fork-session`
/// would. Claude then resumes the copy as its own conversation, leaving the original whole. With a
/// `source`, the copy ends in a line naming the session it came from, which claude passes over.
pub fn fork(file: &Path, cut: Cut, session: &str, source: Option<&str>) -> Result<Forked, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("could not read the transcript: {e}"))?;
    let (uuid, keep) = match cut {
        Cut::Before(uuid) => (uuid, false),
        Cut::Through(uuid) => (uuid, true),
    };
    let lines: Vec<&str> = text.lines().collect();
    let parsed = |line: &str| serde_json::from_str::<Value>(line).ok();
    let at = lines.iter().position(|l| parsed(l).is_some_and(|v| v["uuid"] == uuid)).ok_or("that message is not in this conversation")?;
    let end = at + usize::from(keep);
    let timestamp = lines[end..].iter().find_map(|l| parsed(l).and_then(|v| v["timestamp"].as_str().map(str::to_owned))).unwrap_or_default();
    let mut copied: Vec<String> = lines[..end]
        .iter()
        .map(|line| match parsed(line) {
            Some(mut v) if v.get("sessionId").is_some() => {
                v["sessionId"] = Value::String(session.to_owned());
                v.to_string()
            }
            _ => line.to_string(),
        })
        .collect();
    if let Some(source) = source {
        let at = lines[..end].iter().rev().find_map(|l| parsed(l).and_then(|v| v["timestamp"].as_str().map(str::to_owned))).unwrap_or_default();
        copied.push(serde_json::json!({ "type": FORK_LINE, "sourceSession": source, "timestamp": at }).to_string());
    }
    let said = lines[..end].iter().filter_map(|l| parsed(l)).any(|v| matches!(v["type"].as_str(), Some("user" | "assistant")));
    let target = file.with_file_name(format!("{session}.jsonl"));
    std::fs::write(&target, copied.iter().map(|l| format!("{l}\n")).collect::<String>()).map_err(|e| format!("could not write the copy: {e}"))?;
    Ok(Forked { until: timestamp, said })
}

/// The items in the whole lines of `file` from byte `from` on.
pub fn read(file: &Path, from: u64) -> std::io::Result<Page> {
    let mut f = std::fs::File::open(file)?;
    let len = f.metadata()?.len();
    let replaced = from > len;
    let from = if replaced { 0 } else { from };
    f.seek(SeekFrom::Start(from))?;
    let (lines, whole, bytes) = whole_lines(&mut f)?;
    let mut items: Vec<Item> = lines.iter().flat_map(items_of).collect();
    let context = lines.iter().rev().find_map(context_of);
    let branch = lines.iter().rev().find_map(|l| l["gitBranch"].as_str().filter(|b| !b.is_empty()).map(str::to_owned));
    let todos = lines.iter().rev().find_map(todos_of);
    let mut next = from + whole as u64;
    if whole == 0 && bytes as u64 == READ_LIMIT {
        if let Some(rest) = rest_of_line(&mut f)? {
            next = from + READ_LIMIT + rest;
            items.push(Item::Note { id: format!("skipped:{from}"), at: String::new(), text: "An entry too large to show was left out.".into() });
        }
    }
    Ok(Page { items, next, reset: replaced, context, branch, todos })
}

/// How much a read from the end takes from the file at a time.
const BACK_CHUNK: u64 = 256 << 10;

/// The lines of a file before a place in it, newest first, read back from there a chunk at a time.
struct BackLines {
    f: std::fs::File,
    /// Where `held` starts in the file.
    pos: u64,
    /// The bytes from `pos` up to the lines given out, the newline before those left out.
    held: Vec<u8>,
    /// The line being read back is longer than `READ_LIMIT`, so none of it is kept.
    oversized: bool,
    finished: bool,
}

impl BackLines {
    fn new(file: &Path, end: u64) -> std::io::Result<Self> {
        Ok(BackLines { f: std::fs::File::open(file)?, pos: end, held: vec![], oversized: false, finished: false })
    }

    /// The line before the last one given out and where it starts, without its bytes when it is
    /// too long to keep; `None` past the file's start. The first is what follows the last newline,
    /// which is empty or a line still being written.
    fn line(&mut self) -> std::io::Result<Option<(u64, Option<Vec<u8>>)>> {
        if self.finished {
            return Ok(None);
        }
        loop {
            if !self.oversized {
                if let Some(i) = self.held.iter().rposition(|b| *b == b'\n') {
                    let line = self.held.split_off(i + 1);
                    self.held.pop();
                    // As a read from the start, which reads a page at a time, leaves it out.
                    let kept = line.len() as u64 + 1 <= READ_LIMIT;
                    return Ok(Some((self.pos + i as u64 + 1, kept.then_some(line))));
                }
            }
            if self.pos == 0 {
                self.finished = true;
                let line = std::mem::take(&mut self.held);
                return Ok(Some((0, (!self.oversized).then_some(line))));
            }
            let at = self.pos.saturating_sub(BACK_CHUNK);
            let mut chunk = vec![0; (self.pos - at) as usize];
            self.f.seek(SeekFrom::Start(at))?;
            self.f.read_exact(&mut chunk)?;
            self.pos = at;
            if self.oversized {
                if let Some(i) = chunk.iter().rposition(|b| *b == b'\n') {
                    self.oversized = false;
                    chunk.truncate(i);
                    self.held = chunk;
                    return Ok(Some((at + i as u64 + 1, None)));
                }
                continue;
            }
            chunk.append(&mut self.held);
            self.held = chunk;
            if self.held.len() as u64 > READ_LIMIT && !self.held.contains(&b'\n') {
                self.held.clear();
                self.oversized = true;
            }
        }
    }
}

/// A read from the end: the page and where its first line starts, which the read of the page
/// before it takes as `before`. 0: the page reaches the start of the conversation.
pub struct Back {
    pub page: Page,
    pub start: u64,
}

/// The whole lines just before byte `before` of `file`, or before its end, holding at least `limit`
/// items, read back from there so a long transcript is not read from its start. The page starts at
/// a prompt when it can, so it holds whole turns: it reaches back to the turn's prompt up to four
/// times `limit` items. `next` is where the lines read end, so a read from there goes on after them.
pub fn read_back(file: &Path, before: Option<u64>, limit: usize) -> std::io::Result<Back> {
    let len = std::fs::metadata(file)?.len();
    let replaced = before.is_some_and(|b| b > len);
    let end = before.filter(|_| !replaced).unwrap_or(len);
    let mut back = BackLines::new(file, end)?;
    // What follows the last newline is a line still being written.
    let next = back.line()?.map_or(end, |(at, _)| at);
    let mut lines: Vec<(Option<Value>, Vec<Item>)> = vec![];
    let (mut start, mut held) = (next, 0);
    while held < limit * 4 {
        let Some((at, bytes)) = back.line()? else { break };
        start = at;
        let (line, items) = match bytes {
            Some(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(line) if line["isSidechain"].as_bool() != Some(true) => {
                    let items = items_of(&line);
                    (Some(line), items)
                }
                _ => continue,
            },
            None => (None, vec![Item::Note { id: format!("skipped:{at}"), at: String::new(), text: "An entry too large to show was left out.".into() }]),
        };
        let opens = line.as_ref().is_some_and(opens_turn);
        held += items.len();
        lines.push((line, items));
        if held >= limit && opens {
            break;
        }
    }
    let newest = || lines.iter().filter_map(|(line, _)| line.as_ref());
    let context = newest().find_map(context_of);
    let branch = newest().find_map(|l| l["gitBranch"].as_str().filter(|b| !b.is_empty()).map(str::to_owned));
    let todos = newest().find_map(todos_of);
    let items = lines.iter().rev().flat_map(|(_, items)| items.iter().cloned()).collect();
    Ok(Back { page: Page { items, next, reset: replaced, context, branch, todos }, start })
}

/// The first prompt of the conversation in `file`, from its first lines.
pub fn opening(file: &Path) -> Option<String> {
    let mut f = std::fs::File::open(file).ok()?;
    let mut bytes = vec![];
    Read::take(&mut f, REPLY_LOOK * 4).read_to_end(&mut bytes).ok()?;
    bytes.split(|b| *b == b'\n').filter_map(|line| serde_json::from_slice::<Value>(line).ok()).filter(|v| v["isSidechain"].as_bool() != Some(true)).find_map(|line| {
        items_of(&line).into_iter().find_map(|item| match item {
            Item::User { text, .. } if !text.is_empty() => Some(text),
            _ => None,
        })
    })
}

/// The first line of the API or stream error a turn ended on, when `items` ends on that error, scrubbed of
/// keys, paths and e-mail addresses and at most `ERROR_CHARS` characters. None when the last item is anything else.
pub fn turn_error(items: &[Item]) -> Option<String> {
    let Some(Item::Error { text, .. }) = items.last() else { return None };
    let first = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or(STOPPED_ON_ERROR);
    let clean = crate::reports::scrub(first, &crate::reports::Context::default()).unwrap_or_else(|_| STOPPED_ON_ERROR.to_owned());
    Some(clip(&clean, ERROR_CHARS - 1))
}

/// The most characters of a turn's error line that a session shows, counting the cut-off mark.
const ERROR_CHARS: usize = 200;
/// What a session shows when its error line cannot be shown as it is.
const STOPPED_ON_ERROR: &str = "The turn stopped on an API error.";

/// The latest tool call among `items` that has no result yet, as its name and one-line summary:
/// what a session blocked on a permission prompt or a question waits on.
pub fn pending_tool(items: &[Item]) -> Option<(&str, &str)> {
    items.iter().rev().find_map(|item| match item {
        Item::Tool { id, name, summary, .. } if !items.iter().any(|later| matches!(later, Item::Result { tool, .. } if tool == id)) => Some((name.as_str(), summary.as_str())),
        _ => None,
    })
}

/// Where the last page of `file` starts, so a read from there holds its latest items however long
/// it grew. A read from 0 stops after `READ_LIMIT` bytes.
pub fn last_page(file: &Path) -> u64 {
    std::fs::metadata(file).map_or(0, |m| m.len().saturating_sub(READ_LIMIT))
}

/// The parsed whole lines from where `f` stands, `READ_LIMIT` bytes at most, side chains left out;
/// with the length of those whole lines and the bytes read.
fn whole_lines(f: &mut std::fs::File) -> std::io::Result<(Vec<Value>, usize, usize)> {
    let mut bytes = vec![];
    Read::take(&mut *f, READ_LIMIT).read_to_end(&mut bytes)?;
    let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    let lines = bytes[..whole].split(|b| *b == b'\n').filter_map(|line| serde_json::from_slice::<Value>(line).ok()).filter(|v| v["isSidechain"].as_bool() != Some(true)).collect();
    Ok((lines, whole, bytes.len()))
}

/// What the assistant said last in the latest turn, read from the end of `file`: its last text, or
/// else the message it sent another session. None when the latest turn said nothing yet, so a turn
/// never passes for the turn before.
pub fn last_reply(file: &Path) -> std::io::Result<Option<String>> {
    let mut f = std::fs::File::open(file)?;
    let len = f.metadata()?.len();
    for back in [REPLY_LOOK, READ_LIMIT] {
        let from = len.saturating_sub(back);
        f.seek(SeekFrom::Start(from))?;
        for line in whole_lines(&mut f)?.0.iter().rev() {
            if opens_turn(line) {
                return Ok(None);
            }
            if let Some(said) = said_in(line) {
                return Ok(Some(said));
            }
        }
        if from == 0 {
            break;
        }
    }
    Ok(None)
}

/// The last text the assistant wrote in `page`, a `Call::Thread` answer, when its turn ended on
/// that text. Thinking, notes, model changes and linked pull requests are passed over; any other
/// last item, a tool call or the user's prompt, means the turn ended without a reply.
pub fn reply_in_page(page: &Value) -> Option<String> {
    let items = page["items"].as_array()?;
    let last = items.iter().rev().find(|item| !matches!(item["kind"].as_str(), Some("thinking" | "note" | "model" | "pr")))?;
    let text = last["text"].as_str().filter(|text| last["kind"] == "text" && !text.trim().is_empty())?;
    Some(text.to_owned())
}

/// Whether a prompt is one Claude Code delivers on its own, not one the user typed: a background
/// task handing back, or a message from another session.
pub fn delivered(prompt: &str) -> bool {
    let prompt = prompt.trim_start();
    let prompt = prompt.strip_prefix("Another Claude session sent a message:").map_or(prompt, str::trim_start);
    prompt.starts_with("<task-notification>") || prompt.starts_with("<cross-session-message")
}

/// Whether the line is the prompt a turn opens on: one the user typed or queued, a message from
/// another session, a background task handing back. Claude Code marks each with `turnPosition`;
/// older transcripts lack the mark. A slash command such as the `/reload-skills` pinned types into
/// an idle session opens none.
fn opens_turn(line: &Value) -> bool {
    if line["type"] != "user" {
        return false;
    }
    if line["message"]["content"].as_str().is_some_and(delivered) {
        return true;
    }
    let items = items_of(line);
    let command = items.iter().any(|item| matches!(item, Item::User { text, .. } if is_command(text)));
    !command && (line.get("turnPosition").is_some() || items.iter().any(|item| matches!(item, Item::User { .. })))
}

/// The last text of an assistant line, else the message it sends another session.
fn said_in(line: &Value) -> Option<String> {
    if line["type"] != "assistant" || line["isApiErrorMessage"].as_bool() == Some(true) || line["isMeta"].as_bool() == Some(true) {
        return None;
    }
    let blocks = line["message"]["content"].as_array()?;
    let text = blocks.iter().rev().find_map(|b| b["text"].as_str().filter(|t| b["type"] == "text" && !t.trim().is_empty()));
    let sent = || blocks.iter().rev().find_map(|b| b["input"]["message"].as_str().filter(|_| b["type"] == "tool_use" && b["name"] == "SendMessage"));
    text.or_else(sent).map(str::to_owned)
}

/// Work a session runs in the background, which hands back to it when it ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Background {
    Shell,
    Agent,
}

/// What `pending_background` parses; the rest of a transcript, megabytes of it, is skipped unread.
const BACKGROUND_MARKS: [&[u8]; 4] = [b"\"backgroundTaskId\"", b"\"isAsync\":true", b"task-notification>", b"\"TaskStop\""];

/// The background shells and subagents the session started at or after `since` that have not
/// handed back. Claude Code resumes the session with a `<task-notification>` naming each one as it
/// ends, and `TaskStop` ends one with none. Work started before `since` died with an earlier process.
pub fn pending_background(file: &Path, since: Option<std::time::SystemTime>) -> std::io::Result<Vec<Background>> {
    use std::io::BufRead;
    let mut started: Vec<(String, Background)> = vec![];
    let mut ended = std::collections::HashSet::new();
    for line in std::io::BufReader::new(std::fs::File::open(file)?).split(b'\n') {
        let line = line?;
        if !BACKGROUND_MARKS.iter().any(|mark| line.windows(mark.len()).any(|w| w == *mark)) {
            continue;
        }
        let Ok(line) = serde_json::from_slice::<Value>(&line) else { continue };
        let current = || {
            let at = line["timestamp"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok());
            since.zip(at).is_none_or(|(since, at)| std::time::SystemTime::from(at) >= since)
        };
        let outcome = &line["toolUseResult"];
        match line["type"].as_str() {
            Some("user") if outcome["backgroundTaskId"].is_string() && current() => started.push((outcome["backgroundTaskId"].as_str().unwrap().to_owned(), Background::Shell)),
            Some("user") if outcome["isAsync"] == true && outcome["agentId"].is_string() && current() => started.push((outcome["agentId"].as_str().unwrap().to_owned(), Background::Agent)),
            Some("user") => ended.extend(handed_back(&result_text(&line["message"]["content"]))),
            Some("attachment") if line["attachment"]["type"] == "queued_command" => ended.extend(handed_back(line["attachment"]["prompt"].as_str().unwrap_or_default())),
            Some("assistant") => {
                let blocks = line["message"]["content"].as_array().into_iter().flatten();
                let stops = blocks.filter(|b| b["type"] == "tool_use" && b["name"] == "TaskStop");
                ended.extend(stops.filter_map(|b| b["input"]["task_id"].as_str().map(str::to_owned)));
            }
            _ => {}
        }
    }
    Ok(started.into_iter().filter(|(id, _)| !ended.contains(id)).map(|(_, kind)| kind).collect())
}

/// The task ids of the `<task-notification>`s in a message.
fn handed_back(text: &str) -> Vec<String> {
    text.split("<task-notification>").skip(1).filter_map(|notice| tag(notice, "task-id").map(str::to_owned)).collect()
}

/// A slash command as `spoken` writes one, `/name args`, unlike a prompt that starts with a path.
fn is_command(text: &str) -> bool {
    text.split_whitespace().next().is_some_and(|word| word.starts_with('/') && !word[1..].contains('/'))
}

/// The items in the last whole lines of `file`, read from as far back as `enough` needs: the window
/// grows from 256 KiB until `enough` holds, it reaches the start, or it is a page long. `read` from
/// the start stops a page in, so it never reaches the end of a longer transcript.
pub fn read_end(file: &Path, enough: impl Fn(&Page) -> bool) -> std::io::Result<Page> {
    let len = std::fs::metadata(file)?.len();
    let mut window = 1 << 18;
    loop {
        let from = match len.checked_sub(window + 1) {
            // Starts at the first line that begins inside the window.
            Some(before) => {
                let mut f = std::fs::File::open(file)?;
                f.seek(SeekFrom::Start(before))?;
                before + rest_of_line(&mut f)?.unwrap_or(len - before)
            }
            None => 0,
        };
        let page = read(file, from)?;
        if from == 0 || window >= READ_LIMIT || enough(&page) {
            return Ok(page);
        }
        window = (window * 4).min(READ_LIMIT);
    }
}

/// The list of the last `TodoWrite` call on an assistant line of the main conversation.
fn todos_of(line: &Value) -> Option<Todos> {
    if line["type"] != "assistant" {
        return None;
    }
    let call = line["message"]["content"].as_array()?.iter().rev().find(|b| b["type"] == "tool_use" && b["name"] == TODO_TOOL)?;
    let steps = call["input"]["todos"]
        .as_array()?
        .iter()
        .filter_map(|todo| {
            let step = todo["content"].as_str()?.trim();
            let status = todo["status"].as_str().filter(|s| ["pending", "in_progress", "completed"].contains(s))?;
            (!step.is_empty()).then(|| Todo { step: clip(step, SUMMARY_CHARS), status: status.to_owned() })
        })
        .collect();
    Some(Todos { at: line["timestamp"].as_str().unwrap_or_default().to_owned(), steps })
}

/// Claude's task list tool, which the composer shows instead of the thread.
const TODO_TOOL: &str = "TodoWrite";
/// A message of a transcript that holds a query, as T3 Code's thread search reports one.
#[derive(Serialize, Debug, PartialEq, Clone, schemars::JsonSchema)]
pub struct Found {
    /// `user` or `assistant`.
    pub source: &'static str,
    pub snippet: String,
}

/// The prompt that holds `query`, else the answer, the latest of each, with ASCII letters in either
/// case, as T3 Code's server searches messages.
pub fn search(file: &Path, query: &str) -> std::io::Result<Option<Found>> {
    let needle = query.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    if needle.is_empty() {
        return Ok(None);
    }
    let len = std::fs::metadata(file)?.len();
    let (mut user, mut assistant) = (None, None);
    let mut from = 0;
    loop {
        let page = read(file, from)?;
        for item in &page.items {
            let (slot, text) = match item {
                Item::User { text, .. } | Item::Steer { text, .. } => (&mut user, text),
                Item::Text { text, .. } => (&mut assistant, text),
                _ => continue,
            };
            if text.to_ascii_lowercase().contains(&needle) {
                *slot = Some(text.clone());
            }
        }
        if page.next <= from || page.next >= len {
            break;
        }
        from = page.next;
    }
    Ok(user.map(|text| ("user", text)).or(assistant.map(|text| ("assistant", text))).map(|(source, text)| Found { source, snippet: snippet(&text, query) }))
}

/// T3 Code's buildSearchSnippet: the message on one line, cut to about 240 characters around the match.
fn snippet(text: &str, query: &str) -> String {
    let text: Vec<char> = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    if text.len() <= 240 {
        return text.into_iter().collect();
    }
    let needle: Vec<char> = query.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase().chars().collect();
    let lower: Vec<char> = text.iter().map(|c| c.to_ascii_lowercase()).collect();
    let at = (0..=lower.len().saturating_sub(needle.len())).find(|&i| lower[i..].starts_with(&needle)).unwrap_or(0);
    let body = 236;
    let start = at.saturating_sub(72).min(text.len() - body);
    let end = (start + body).min(text.len());
    let cut: String = text[start..end].iter().collect();
    format!("{}{cut}{}", if start > 0 { "…" } else { "" }, if end < text.len() { "…" } else { "" })
}

/// What an answer's usage says the next request starts from: the prompt it read, cached or not, and what it wrote.
fn context_of(line: &Value) -> Option<Context> {
    let at = line["timestamp"].as_str().unwrap_or_default().to_owned();
    if line["isCompactSummary"].as_bool() == Some(true) {
        return Some(Context { tokens: 0, at });
    }
    let usage = &line["message"]["usage"];
    if line["type"] != "assistant" || line["isSidechain"].as_bool() == Some(true) || !usage.is_object() {
        return None;
    }
    let tokens = ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens", "output_tokens"].iter().filter_map(|k| usage[k].as_u64()).sum();
    Some(Context { tokens, at })
}

/// How many more bytes the current line runs through its newline, or none while it is still being written.
fn rest_of_line(f: &mut impl Read) -> std::io::Result<Option<u64>> {
    let mut chunk = vec![0; 1 << 16];
    let mut skipped = 0;
    loop {
        let n = f.read(&mut chunk)?;
        if n == 0 {
            return Ok(None);
        }
        if let Some(i) = chunk[..n].iter().position(|b| *b == b'\n') {
            return Ok(Some(skipped + i as u64 + 1));
        }
        skipped += n as u64;
    }
}

pub(crate) fn items_of(line: &Value) -> Vec<Item> {
    let str_of = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    if line["isMeta"].as_bool() == Some(true) {
        return vec![];
    }
    let id = str_of(&line["uuid"]);
    let at = str_of(&line["timestamp"]);
    match line["type"].as_str() {
        Some("pr-link") => match line["prNumber"].as_u64() {
            Some(number) => vec![Item::Pr { number, url: str_of(&line["prUrl"]), repo: str_of(&line["prRepository"]), at }],
            None => vec![],
        },
        Some("user") if line["isCompactSummary"].as_bool() == Some(true) => vec![],
        Some("system") if line["subtype"] == "compact_boundary" => {
            let tokens = |k: &str| line["compactMetadata"][k].as_u64().filter(|n| *n > 0);
            vec![Item::Compaction { id, at, before: tokens("preTokens"), after: tokens("postTokens") }]
        }
        Some(FORK_LINE) => vec![Item::Fork { id: format!("fork:{at}"), at, source: str_of(&line["sourceSession"]) }],
        Some("user") => user_items(&line["message"]["content"], &line["toolUseResult"], id, at),
        Some("attachment") if line["attachment"]["type"] == "queued_command" && line["attachment"]["origin"]["kind"] == "human" => {
            match spoken(line["attachment"]["prompt"].as_str().unwrap_or_default()) {
                Some(Spoken::Prompt(text)) => vec![Item::Steer { id, at, text }],
                _ => vec![],
            }
        }
        Some("attachment") if line["attachment"]["type"] == "model" => match line["attachment"]["identity"]["marketingName"].as_str() {
            Some(name) => vec![Item::Model { name: name.to_owned() }],
            None => vec![],
        },
        Some("assistant") if line["isApiErrorMessage"].as_bool() == Some(true) => {
            let text = line["message"]["content"].as_array().into_iter().flatten().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n");
            vec![Item::Error { id, at, text }]
        }
        Some("assistant") => {
            let blocks = line["message"]["content"].as_array().cloned().unwrap_or_default();
            blocks
                .iter()
                .enumerate()
                .filter_map(|(i, block)| {
                    let id = format!("{id}:{i}");
                    match block["type"].as_str()? {
                        "text" => {
                            let text = str_of(&block["text"]);
                            (!text.trim().is_empty()).then(|| Item::Text { id, at: at.clone(), text })
                        }
                        "thinking" => {
                            let text = str_of(&block["thinking"]);
                            (!text.trim().is_empty()).then(|| Item::Thinking { id, at: at.clone(), text })
                        }
                        "tool_use" if block["name"] == TODO_TOOL => None,
                        "tool_use" => {
                            let name = str_of(&block["name"]);
                            let (summary, detail, args) = describe_tool(&name, &block["input"]);
                            Some(Item::Tool { id: str_of(&block["id"]), at: at.clone(), name, summary, detail, args })
                        }
                        _ => None,
                    }
                })
                .collect()
        }
        _ => vec![],
    }
}

fn user_items(content: &Value, outcome: &Value, id: String, at: String) -> Vec<Item> {
    if let Some(text) = content.as_str() {
        return match spoken(text) {
            Some(Spoken::Prompt(text)) => vec![Item::User { id, at, text, images: 0, pictures: vec![] }],
            Some(Spoken::Note(text)) => vec![Item::Note { id, at, text }],
            None => vec![],
        };
    }
    let blocks = content.as_array().cloned().unwrap_or_default();
    let results: Vec<Item> = blocks
        .iter()
        .filter(|b| b["type"] == "tool_result")
        .map(|b| Item::Result {
            tool: b["tool_use_id"].as_str().unwrap_or_default().to_owned(),
            at: at.clone(),
            error: b["is_error"].as_bool() == Some(true),
            text: clip(&result_text(&b["content"]), PREVIEW_CHARS),
            links: links_of(outcome),
        })
        .collect();
    let text = blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n");
    let images: Vec<&Value> = blocks.iter().filter(|b| b["type"] == "image").collect();
    let pictures = images.iter().filter_map(|b| picture(&b["source"])).collect();
    let images = images.len() as u32;
    let said = match spoken(&text) {
        Some(Spoken::Prompt(text)) => Some(Item::User { id, at, text, images, pictures }),
        Some(Spoken::Note(text)) => Some(Item::Note { id, at, text }),
        None if images > 0 && results.is_empty() => Some(Item::User { id, at, text: String::new(), images, pictures }),
        None => None,
    };
    results.into_iter().chain(said).collect()
}

/// The pages a web search found, from the structured result Claude Code keeps beside its text.
fn links_of(outcome: &Value) -> Vec<(String, String)> {
    let found = outcome["results"].as_array().into_iter().flatten().flat_map(|r| r["content"].as_array().into_iter().flatten());
    found.filter_map(|c| Some((c["title"].as_str().unwrap_or_default().to_owned(), c["url"].as_str()?.to_owned()))).take(50).collect()
}

/// A `data:` URL for an image block's base64 source, when it is a picture a page can show and small enough.
fn picture(source: &Value) -> Option<String> {
    let kind = source["media_type"].as_str()?;
    let data = source["data"].as_str()?;
    let shown = ["image/png", "image/jpeg", "image/gif", "image/webp"].contains(&kind);
    let base64 = data.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
    (source["type"] == "base64" && shown && base64 && data.len() <= PICTURE_CHARS).then(|| format!("data:{kind};base64,{data}"))
}

enum Spoken {
    Prompt(String),
    Note(String),
}

/// Claude Code wraps the slash commands it runs and the messages it injects in tags, and so do the
/// apps around it: `<system-reminder>`, `<task-notification>` and more. A paste stays wrapped in
/// `<pasted_content>`, whose text is the user's.
fn spoken(text: &str) -> Option<Spoken> {
    let text = text.trim();
    if let Some(name) = tag(text, "command-name") {
        let args = tag(text, "command-args").unwrap_or_default();
        return Some(Spoken::Prompt(if args.is_empty() { name.to_owned() } else { format!("{name} {args}") }));
    }
    if let Some(out) = tag(text, "local-command-stdout") {
        return (!out.trim().is_empty()).then(|| Spoken::Note(out.trim().to_owned()));
    }
    if let Some(command) = tag(text, "bash-input") {
        return Some(Spoken::Prompt(format!("! {command}")));
    }
    if text.starts_with("[Request interrupted by user") {
        return Some(Spoken::Note("Interrupted.".into()));
    }
    let mut said = vec![];
    let mut rest = text;
    while let Some((name, inner, after)) = leading_element(rest) {
        if name == "pasted_content" {
            said.push(inner.trim());
        }
        rest = after.trim_start();
    }
    said.push(rest);
    let said = said.join("\n").trim().to_owned();
    (!said.is_empty()).then_some(Spoken::Prompt(said))
}

/// The tag name, inner text and remainder of the `<name …>…</name>` element `text` starts with.
fn leading_element(text: &str) -> Option<(&str, &str, &str)> {
    let name_len = text.strip_prefix('<')?.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))?;
    let name = &text[1..=name_len];
    let open_end = text.find('>')? + 1;
    let close = format!("</{name}>");
    let close_at = text[open_end..].find(&close)? + open_end;
    (!name.is_empty()).then(|| (name, &text[open_end..close_at], &text[close_at + close.len()..]))
}

fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let start = text.find(&format!("<{name}>"))? + name.len() + 2;
    let end = text[start..].find(&format!("</{name}>"))? + start;
    Some(text[start..end].trim())
}

fn result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// Tools T3 Code draws with their own rows. Any other shows its input as `key value` lines.
const OWN_ROWS: &[&str] = &["Bash", "Read", "Write", "Edit", "MultiEdit", "NotebookEdit", "WebFetch", "WebSearch", "Skill", "Agent", "Task", "ExitPlanMode", "AskUserQuestion"];
const ARGS_SHOWN: usize = 40;

/// A tool call's one-line summary, the detail its row expands to, and its input as `[key, value]` pairs.
fn describe_tool(name: &str, input: &Value) -> (String, String, Vec<(String, String)>) {
    let field = |k: &str| input[k].as_str().unwrap_or_default();
    let summary = match name {
        "Bash" => field("command").to_owned(),
        "Read" | "Write" | "Edit" | "MultiEdit" => field("file_path").to_owned(),
        "NotebookEdit" => field("notebook_path").to_owned(),
        "Grep" | "Glob" => field("pattern").to_owned(),
        "WebFetch" => field("url").to_owned(),
        "WebSearch" => field("query").to_owned(),
        "Agent" | "Task" => field("description").to_owned(),
        "Skill" => field("skill").to_owned(),
        "Artifact" => field("file_path").to_owned(),
        "AskUserQuestion" => input["questions"][0]["question"].as_str().unwrap_or_default().to_owned(),
        _ => String::new(),
    };
    let summary = if summary.is_empty() { first_string(input).unwrap_or_default() } else { summary };
    let detail = match name {
        "Bash" => field("command").to_owned(),
        "Skill" => field("args").to_owned(),
        "Agent" | "Task" => field("prompt").to_owned(),
        "Artifact" => field("description").to_owned(),
        "ExitPlanMode" => return (clip(summary.lines().next().unwrap_or_default(), SUMMARY_CHARS), clip(field("plan"), PLAN_CHARS), vec![]),
        _ => String::new(),
    };
    let args = match input.as_object() {
        Some(fields) if !OWN_ROWS.contains(&name) => fields
            .iter()
            .take(ARGS_SHOWN)
            .map(|(k, v)| (k.clone(), clip(&v.as_str().filter(|s| !s.is_empty()).map_or_else(|| v.to_string(), str::to_owned), PREVIEW_CHARS)))
            .collect(),
        _ => vec![],
    };
    (clip(summary.lines().next().unwrap_or_default(), SUMMARY_CHARS), clip(&detail, PREVIEW_CHARS), args)
}

fn first_string(input: &Value) -> Option<String> {
    input.as_object()?.values().find_map(|v| v.as_str()).map(str::to_owned)
}

pub(crate) fn clip(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reply_in_a_page_is_the_text_its_turn_ended_on() {
        let page = serde_json::json!({ "items": [
            { "kind": "user", "id": "u1", "at": "t", "text": "Investigate the outage", "images": 0 },
            { "kind": "text", "id": "a1", "at": "t", "text": "Looking." },
            { "kind": "tool", "id": "a2", "at": "t", "name": "Bash", "summary": "logs", "detail": "" },
            { "kind": "result", "tool": "a2", "at": "t", "error": false, "text": "500s since 09:12" },
            { "kind": "text", "id": "a3", "at": "t", "text": "Checkout is down for every user." },
            { "kind": "thinking", "id": "a4", "at": "t", "text": "done" },
            { "kind": "note", "id": "n1", "at": "t", "text": "Set model to Opus" },
            { "kind": "model", "name": "Opus 5.5" },
            { "kind": "pr", "number": 7, "url": "https://github.com/acme/app/pull/7", "repo": "acme/app", "at": "t" },
        ], "next": 0, "reset": false });
        assert_eq!(reply_in_page(&page), Some("Checkout is down for every user.".to_owned()));

        let on_a_tool = serde_json::json!({ "items": [
            { "kind": "text", "id": "a1", "at": "t", "text": "Looking." },
            { "kind": "tool", "id": "a2", "at": "t", "name": "Bash", "summary": "logs", "detail": "" },
        ] });
        assert_eq!(reply_in_page(&on_a_tool), None);
        let on_a_result = serde_json::json!({ "items": [
            { "kind": "text", "id": "a1", "at": "t", "text": "Looking." },
            { "kind": "tool", "id": "a2", "at": "t", "name": "Bash", "summary": "logs", "detail": "" },
            { "kind": "result", "tool": "a2", "at": "t", "error": false, "text": "500s since 09:12" },
            { "kind": "thinking", "id": "a3", "at": "t", "text": "hmm" },
        ] });
        assert_eq!(reply_in_page(&on_a_result), None, "thinking after a tool's result is no reply");
        let only_thinking = serde_json::json!({ "items": [
            { "kind": "text", "id": "a0", "at": "t", "text": "The turn before." },
            { "kind": "user", "id": "u1", "at": "t", "text": "And now?", "images": 0 },
            { "kind": "thinking", "id": "a1", "at": "t", "text": "hmm" },
        ] });
        assert_eq!(reply_in_page(&only_thinking), None, "the turn before is not this turn's reply");
        assert_eq!(reply_in_page(&serde_json::json!({ "items": [] })), None);
        assert_eq!(reply_in_page(&serde_json::json!({})), None);
    }

    /// Reads the transcript `PINNED_BENCH_TRANSCRIPT` names to its end, a page at a time as the
    /// app view does, and prints what the process holds before and after, as `footprint` reads it.
    #[test]
    #[ignore]
    fn reading_a_long_transcript_leaves_little_behind() {
        let file = std::path::PathBuf::from(std::env::var_os("PINNED_BENCH_TRANSCRIPT").expect("PINNED_BENCH_TRANSCRIPT names a transcript"));
        let held = || {
            let out = crate::process::command("footprint").args(["-f", "bytes", "--noCategories", &std::process::id().to_string()]).output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            let bytes: u64 = text.split("Footprint:").nth(1).and_then(|rest| rest.split_whitespace().next()).and_then(|n| n.parse().ok()).unwrap_or(0);
            bytes / (1 << 20)
        };
        let before = held();
        let (mut from, mut items, mut pages) = (0, 0, 0);
        loop {
            let page = read(&file, from).unwrap();
            items += page.items.len();
            pages += 1;
            if page.next == from {
                break;
            }
            from = page.next;
        }
        eprintln!("{pages} pages, {items} items; footprint {before} MB before, {} MB after", held());
    }
    use std::io::Write;

    #[test]
    fn the_pending_tool_is_the_last_call_with_no_result() {
        let call = |id: &str, name: &str, summary: &str| Item::Tool { id: id.into(), at: "t".into(), name: name.into(), summary: summary.into(), detail: String::new(), args: vec![] };
        let result = |tool: &str| Item::Result { tool: tool.into(), at: "t".into(), error: false, text: String::new(), links: vec![] };
        assert_eq!(pending_tool(&[call("a", "Bash", "ls"), result("a"), call("b", "Bash", "git push origin main")]), Some(("Bash", "git push origin main")));
        assert_eq!(pending_tool(&[call("a", "Bash", "ls"), result("a")]), None, "a call that ran is not pending");
        assert_eq!(pending_tool(&[]), None);
    }

    fn page(lines: &[&str]) -> Page {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        for line in lines {
            writeln!(file, "{line}").unwrap();
        }
        read(file.path(), 0).unwrap()
    }

    #[test]
    fn background_work_is_pending_until_its_notification_or_task_stop() {
        use serde_json::json;
        let pending = |lines: &[serde_json::Value], since: Option<&str>| {
            let mut file = tempfile::NamedTempFile::new().unwrap();
            for line in lines {
                writeln!(file, "{line}").unwrap();
            }
            let since = since.map(|t| std::time::SystemTime::from(chrono::DateTime::parse_from_rfc3339(t).unwrap()));
            pending_background(file.path(), since).unwrap()
        };
        let shell = |id: &str, at: &str| json!({ "type": "user", "timestamp": at, "message": { "content": [{ "type": "tool_result", "content": format!("Command running in background with ID: {id}.") }] }, "toolUseResult": { "stdout": "", "backgroundTaskId": id } });
        let agent = json!({ "type": "user", "timestamp": "2026-11-09T10:00:00Z", "message": { "content": [] }, "toolUseResult": { "isAsync": true, "status": "async_launched", "agentId": "a7" } });
        let notice = |id: &str| format!("<task-notification>\n<task-id>{id}</task-id>\n<status>completed</status>\n</task-notification>");
        let queued = |id: &str| json!({ "type": "attachment", "attachment": { "type": "queued_command", "prompt": notice(id), "commandMode": "task-notification" } });
        let enqueued = |id: &str| json!({ "type": "queue-operation", "operation": "enqueue", "content": notice(id) });
        let stop = |id: &str| json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "name": "TaskStop", "input": { "task_id": id } }] } });
        let typed = json!({ "type": "user", "message": { "content": notice("b2") } });

        let (b1, b2) = (shell("b1", "2026-11-09T10:00:00Z"), shell("b2", "2026-11-09T10:00:00Z"));
        assert_eq!(pending(&[b1.clone(), agent.clone()], None), [Background::Shell, Background::Agent]);
        assert_eq!(pending(&[b1.clone(), enqueued("b1")], None), [Background::Shell], "a notification still queued has not handed back");
        assert_eq!(pending(&[b1.clone(), b2.clone(), agent.clone(), queued("b1"), queued("a7")], None), [Background::Shell]);
        assert_eq!(pending(&[b1.clone(), b2.clone(), typed, stop("b1")], None), []);
        assert_eq!(pending(&[b1.clone(), shell("b3", "2026-11-09T11:00:00Z")], Some("2026-11-09T10:30:00Z")), [Background::Shell], "b1 died with the process before");
    }

    #[test]
    fn the_last_reply_is_the_latest_turns_text_read_from_the_end() {
        let reply = |lines: &[String]| {
            let mut file = tempfile::NamedTempFile::new().unwrap();
            for line in lines {
                writeln!(file, "{line}").unwrap();
            }
            last_reply(file.path()).unwrap()
        };
        let user = |text: &str| serde_json::json!({ "type": "user", "uuid": "u", "timestamp": "t", "message": { "content": text } }).to_string();
        let said = |text: &str| serde_json::json!({ "type": "assistant", "uuid": "a", "timestamp": "t", "message": { "content": [{ "type": "text", "text": text }] } }).to_string();
        let reload = user("<command-name>/reload-skills</command-name>\n<command-message>reload-skills</command-message>\n<command-args></command-args>");
        let output = |bytes: usize| serde_json::json!({ "type": "user", "uuid": "r", "timestamp": "t", "message": { "content": [{ "type": "tool_result", "tool_use_id": "t", "content": "x".repeat(bytes) }] } }).to_string();

        assert_eq!(reply(&[user("Ship it."), said("Shipped."), said("Want the release too?"), reload.clone()]), Some("Want the release too?".into()), "a slash command after the reply");
        let tool = serde_json::json!({ "type": "assistant", "uuid": "c", "timestamp": "t", "message": { "content": [{ "type": "tool_use", "id": "t", "name": "Bash", "input": { "command": "ls" } }] } }).to_string();
        let pr = serde_json::json!({ "type": "pr-link", "prNumber": 661, "prUrl": "https://github.com/acme/app/pull/661", "prRepository": "acme/app", "timestamp": "t" }).to_string();
        let ended = serde_json::json!({ "type": "system", "subtype": "stop_hook_summary" }).to_string();
        assert_eq!(reply(&[user("Ship it."), said("Shipped."), tool, output(10), pr, ended]), Some("Shipped.".into()), "tool, PR and hook lines after the reply");
        assert_eq!(reply(&[user("Ship it."), said("Shipped."), user("Now the docs.")]), None, "the latest turn wrote nothing yet");
        assert_eq!(reply(&[said("Shipped."), user("/Users/f/notes.md has the plan, read it")]), None, "a prompt that starts with a path");
        let long: Vec<String> = [said("Before the tools.")].into_iter().chain((0..5).map(|_| output(100 << 10))).collect();
        assert_eq!(reply(&long), Some("Before the tools.".into()), "a reply further back than the first look");
    }

    #[test]
    fn a_turn_another_session_or_a_background_task_opens_has_its_own_reply() {
        use serde_json::json;
        let reply = |lines: &[Value]| {
            let mut file = tempfile::NamedTempFile::new().unwrap();
            for line in lines {
                writeln!(file, "{line}").unwrap();
            }
            last_reply(file.path()).unwrap()
        };
        let said = |text: &str| json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": text }] } });
        let message = "<cross-session-message from=\"uds:/tmp/cc-socks/85194.sock\" from-name=\"Captain\">\nAnything running?\n</cross-session-message>";
        let peer = json!({ "type": "user", "isMeta": true, "turnPosition": { "promptIndex": 1, "turnIndex": 1 }, "origin": { "kind": "peer" }, "message": { "content": format!("Another Claude session sent a message:\n{message}") } });
        let older_peer = json!({ "type": "user", "isMeta": true, "message": { "content": format!("Another Claude session sent a message:\n{message}") } });
        let notified = json!({ "type": "user", "message": { "content": "<task-notification>\n<task-id>b1</task-id>\n<status>completed</status>\n</task-notification>" } });
        let answered = json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": "t1", "name": "SendMessage", "input": { "to": "uds:/tmp/cc-socks/85194.sock", "message": "Nothing I started is still running." } }] } });
        let sent = json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": "t1", "content": "Message sent." }] } });
        let earlier = said("Desktop sidebar matches. Comparing against the boards next.");

        assert_eq!(reply(&[earlier.clone(), peer.clone()]), None, "the message's turn wrote nothing yet");
        assert_eq!(reply(&[earlier.clone(), older_peer]), None, "a message without the turn mark");
        assert_eq!(reply(&[earlier.clone(), notified]), None, "a background task's turn wrote nothing yet");
        assert_eq!(reply(&[earlier.clone(), peer.clone(), answered.clone(), sent.clone()]), Some("Nothing I started is still running.".into()), "the message it sent is its reply");
        assert_eq!(reply(&[earlier, peer, answered, sent, said("Told the Captain.")]), Some("Told the Captain.".into()), "text after it wins");
    }

    #[test]
    fn search_finds_the_latest_prompt_before_an_answer_with_an_excerpt_around_the_match() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let long = format!("{} the Flaky Test fails on CI {}", "words ".repeat(30), "more ".repeat(30));
        for line in [
            r#"{"type":"user","uuid":"u1","timestamp":"t1","message":{"role":"user","content":"look at the flaky test"}}"#.to_owned(),
            r#"{"type":"assistant","uuid":"a1","timestamp":"t2","message":{"content":[{"type":"text","text":"The flaky test is fixed."}]}}"#.to_owned(),
            format!(r#"{{"type":"user","uuid":"u2","timestamp":"t3","message":{{"role":"user","content":"{long}"}}}}"#),
        ] {
            writeln!(file, "{line}").unwrap();
        }
        let found = search(file.path(), "flaky  TEST").unwrap().unwrap();
        assert_eq!(found.source, "user");
        assert!(found.snippet.starts_with('…') && found.snippet.ends_with('…'), "{}", found.snippet);
        assert!(found.snippet.contains("the Flaky Test fails on CI"), "{}", found.snippet);
        assert_eq!(found.snippet.chars().count(), 238);
        assert_eq!(search(file.path(), "is fixed").unwrap(), Some(Found { source: "assistant", snippet: "The flaky test is fixed.".into() }));
        assert_eq!(search(file.path(), "nowhere").unwrap(), None);
    }

    #[test]
    fn the_context_is_the_last_answers_prompt_and_output() {
        let read = page(&[
            r#"{"type":"assistant","uuid":"a1","timestamp":"t1","message":{"content":[],"usage":{"input_tokens":5,"cache_read_input_tokens":100,"output_tokens":7}}}"#,
            r#"{"type":"assistant","uuid":"a2","timestamp":"t2","message":{"content":[],"usage":{"input_tokens":3,"cache_creation_input_tokens":40,"cache_read_input_tokens":1200,"output_tokens":9}}}"#,
            r#"{"type":"assistant","uuid":"s","isSidechain":true,"timestamp":"t3","message":{"content":[],"usage":{"input_tokens":99999}}}"#,
            r#"{"type":"user","uuid":"u","timestamp":"t4","message":{"content":"next"}}"#,
        ]);
        assert_eq!(read.context, Some(Context { tokens: 1252, at: "t2".into() }));
        assert_eq!(page(&[r#"{"type":"user","uuid":"u","message":{"content":"hi"}}"#]).context, None);
        let compacted = page(&[
            r#"{"type":"assistant","uuid":"a1","timestamp":"t1","message":{"content":[],"usage":{"input_tokens":500000}}}"#,
            r#"{"type":"user","uuid":"c","timestamp":"t2","isCompactSummary":true,"message":{"content":"This session is being continued."}}"#,
        ]);
        assert_eq!(compacted.context, Some(Context { tokens: 0, at: "t2".into() }), "a compaction empties the window");
    }

    #[test]
    fn the_last_todo_list_leaves_the_items_for_the_page() {
        let read = page(&[
            r#"{"type":"user","uuid":"u1","timestamp":"t1","gitBranch":"main","message":{"content":"plan it"}}"#,
            r#"{"type":"assistant","uuid":"a1","timestamp":"t2","gitBranch":"main","message":{"content":[{"type":"tool_use","id":"w1","name":"TodoWrite","input":{"todos":[{"content":"Read the parser","status":"in_progress","activeForm":"Reading the parser"},{"content":"Fix it","status":"pending"}]}}]}}"#,
            r#"{"type":"user","uuid":"u2","timestamp":"t3","gitBranch":"feature","message":{"content":[{"type":"tool_result","tool_use_id":"w1","content":"Todos have been modified successfully."}]}}"#,
            r#"{"type":"assistant","uuid":"a2","timestamp":"t4","gitBranch":"feature","message":{"content":[{"type":"tool_use","id":"w2","name":"TodoWrite","input":{"todos":[{"content":"Read the parser","status":"completed"},{"content":"Fix it","status":"in_progress"},{"content":"  ","status":"pending"},{"content":"Odd","status":"later"}]}}]}}"#,
            r#"{"type":"assistant","uuid":"s1","isSidechain":true,"timestamp":"t5","gitBranch":"sub","message":{"content":[{"type":"tool_use","id":"w3","name":"TodoWrite","input":{"todos":[{"content":"A subagent's","status":"pending"}]}}]}}"#,
        ]);
        let step = |step: &str, status: &str| Todo { step: step.into(), status: status.into() };
        assert_eq!(read.todos, Some(Todos { at: "t4".into(), steps: vec![step("Read the parser", "completed"), step("Fix it", "in_progress")] }));
        assert_eq!(read.branch.as_deref(), Some("feature"));
        assert!(read.items.iter().all(|i| !matches!(i, Item::Tool { .. })), "a TodoWrite call showed in the thread: {:?}", read.items);
        assert_eq!(page(&[r#"{"type":"user","uuid":"u","message":{"content":"hi"}}"#]).todos, None);
    }

    #[test]
    fn a_turn_reads_as_prompt_tool_result_and_answer() {
        let items = page(&[
            r#"{"type":"user","uuid":"u1","timestamp":"2026-10-23T10:00:00Z","message":{"role":"user","content":"fix the bug"}}"#,
            r#"{"type":"assistant","uuid":"a1","timestamp":"2026-10-23T10:00:05Z","message":{"content":[{"type":"thinking","thinking":""},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo test","description":"Run the tests"}}]}}"#,
            r#"{"type":"user","uuid":"u2","timestamp":"2026-10-23T10:00:09Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok","is_error":false}]}}"#,
            r#"{"type":"assistant","uuid":"a2","timestamp":"2026-10-23T10:01:00Z","message":{"content":[{"type":"text","text":"Fixed."}]}}"#,
            r#"{"type":"pr-link","prNumber":7,"prUrl":"https://github.com/o/r/pull/7","prRepository":"o/r","timestamp":"2026-10-23T10:02:00Z"}"#,
            r#"{"type":"attachment","attachment":{"type":"model","identity":{"modelId":"claude-haiku-5-5","marketingName":"Haiku 5.5"}}}"#,
            r#"{"type":"attachment","attachment":{"type":"hook_success","content":"x"}}"#,
        ])
        .items;
        assert_eq!(
            items,
            vec![
                Item::User { id: "u1".into(), at: "2026-10-23T10:00:00Z".into(), text: "fix the bug".into(), images: 0, pictures: vec![] },
                Item::Tool { id: "t1".into(), at: "2026-10-23T10:00:05Z".into(), name: "Bash".into(), summary: "cargo test".into(), detail: "cargo test".into(), args: vec![] },
                Item::Result { tool: "t1".into(), at: "2026-10-23T10:00:09Z".into(), error: false, text: "ok".into(), links: vec![] },
                Item::Text { id: "a2:0".into(), at: "2026-10-23T10:01:00Z".into(), text: "Fixed.".into() },
                Item::Pr { number: 7, url: "https://github.com/o/r/pull/7".into(), repo: "o/r".into(), at: "2026-10-23T10:02:00Z".into() },
                Item::Model { name: "Haiku 5.5".into() },
            ]
        );
    }

    #[test]
    fn a_subagent_reads_from_the_transcript_its_meta_file_names() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("s1.jsonl");
        std::fs::write(&session, "").unwrap();
        let agents = dir.path().join("s1/subagents");
        std::fs::create_dir_all(&agents).unwrap();
        std::fs::write(agents.join("agent-a1.meta.json"), r#"{"agentType":"general-purpose","description":"Look around","toolUseId":"toolu_1"}"#).unwrap();
        std::fs::write(
            agents.join("agent-a1.jsonl"),
            [
                r#"{"type":"user","isSidechain":true,"agentId":"a1","uuid":"u","timestamp":"t","message":{"role":"user","content":"Find the bug"}}"#,
                r#"{"type":"assistant","isSidechain":true,"agentId":"a1","uuid":"a","timestamp":"t","message":{"content":[{"type":"text","text":"Found it."}]}}"#,
            ]
            .join("\n"),
        )
        .unwrap();
        let file = subagent(&session, "toolu_1").unwrap();
        assert_eq!(subagent(&session, "toolu_2"), None);
        assert_eq!(
            read_subagent(&file).unwrap(),
            vec![
                Item::User { id: "u".into(), at: "t".into(), text: "Find the bug".into(), images: 0, pictures: vec![] },
                Item::Text { id: "a:0".into(), at: "t".into(), text: "Found it.".into() },
            ]
        );
    }

    #[test]
    fn a_fork_copies_the_lines_before_or_through_a_message_under_the_new_session() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("old.jsonl");
        std::fs::write(&file, "{\"uuid\":\"a\",\"sessionId\":\"old\",\"timestamp\":\"t1\"}\nnot json\n{\"uuid\":\"b\",\"sessionId\":\"old\",\"timestamp\":\"t2\"}\n{\"uuid\":\"c\",\"sessionId\":\"old\"}\n").unwrap();
        let forked = fork(&file, Cut::Before("b"), "new", None).unwrap();
        assert_eq!((forked.until.as_str(), forked.said), ("t2", false));
        assert_eq!(std::fs::read_to_string(dir.path().join("new.jsonl")).unwrap(), "{\"uuid\":\"a\",\"sessionId\":\"new\",\"timestamp\":\"t1\"}\nnot json\n");
        assert_eq!(fork(&file, Cut::Through("b"), "new2", Some("old")).unwrap().until, "");
        let copy = std::fs::read_to_string(dir.path().join("new2.jsonl")).unwrap();
        assert_eq!(copy.lines().count(), 4);
        assert_eq!(read(&dir.path().join("new2.jsonl"), 0).unwrap().items, vec![Item::Fork { id: "fork:t2".into(), at: "t2".into(), source: "old".into() }]);
        assert!(fork(&file, Cut::Before("zzz"), "x", None).is_err());
        assert!(std::fs::read_to_string(&file).unwrap().contains("\"c\""));
    }

    #[test]
    fn a_prompt_queued_mid_turn_is_a_steer_and_automated_ones_are_hidden() {
        let items = page(&[
            r#"{"type":"attachment","uuid":"q1","timestamp":"t1","attachment":{"type":"queued_command","prompt":"use the other file","commandMode":"prompt","origin":{"kind":"human"},"humanTurn":true}}"#,
            r#"{"type":"attachment","uuid":"q2","timestamp":"t2","attachment":{"type":"queued_command","prompt":"<task-notification>\n<task-id>b1</task-id>\n</task-notification>","commandMode":"task-notification","origin":{"kind":"task-notification"}}}"#,
            r#"{"type":"attachment","uuid":"q3","timestamp":"t3","isMeta":true,"attachment":{"type":"queued_command","prompt":"[Subagent hand-back] done","commandMode":"prompt","origin":{"kind":"peer"}}}"#,
        ])
        .items;
        assert_eq!(items, vec![Item::Steer { id: "q1".into(), at: "t1".into(), text: "use the other file".into() }]);
    }

    #[test]
    fn injected_lines_are_hidden_and_commands_shown_by_name() {
        let items = page(&[
            r#"{"type":"user","uuid":"m","isMeta":true,"message":{"content":"<local-command-caveat>x</local-command-caveat>"}}"#,
            r#"{"type":"user","uuid":"c","message":{"content":"<command-message>goal</command-message>\n<command-name>/goal</command-name>\n<command-args>ship it</command-args>"}}"#,
            r#"{"type":"user","uuid":"o","message":{"content":"<local-command-stdout>Goal set: ship it</local-command-stdout>"}}"#,
            r#"{"type":"user","uuid":"n","message":{"content":"<task-notification>done</task-notification>"}}"#,
            r#"{"type":"user","uuid":"s","isSidechain":true,"message":{"content":"subagent prompt"}}"#,
            r#"{"type":"api-request-blob","message":{"role":"user","content":"huge"}}"#,
            r#"{"type":"user","uuid":"i","message":{"content":[{"type":"text","text":"look [Image #1]"},{"type":"image","source":{}}]}}"#,
        ])
        .items;
        assert_eq!(
            items,
            vec![
                Item::User { id: "c".into(), at: "".into(), text: "/goal ship it".into(), images: 0, pictures: vec![] },
                Item::Note { id: "o".into(), at: "".into(), text: "Goal set: ship it".into() },
                Item::User { id: "i".into(), at: "".into(), text: "look [Image #1]".into(), images: 1, pictures: vec![] },
            ]
        );
    }

    #[test]
    fn a_prompt_that_starts_with_markup_shows_and_injected_tags_do_not() {
        let items = page(&[
            r#"{"type":"user","uuid":"a","message":{"content":"<Button> doesn't re-render"}}"#,
            r#"{"type":"user","uuid":"b","message":{"content":"<system-reminder>be brief</system-reminder>\n<ci-monitor-event kind=\"x\">red</ci-monitor-event>"}}"#,
            r#"{"type":"user","uuid":"c","message":{"content":"<pasted_content id=\"1\">\nlog line\n</pasted_content>\nwhy does this fail?"}}"#,
            r#"{"type":"user","uuid":"d","message":{"content":"<bash-input>ls</bash-input>"}}"#,
            r#"{"type":"user","uuid":"e","message":{"content":[{"type":"text","text":"[Request interrupted by user for tool use]"}]}}"#,
            r#"{"type":"user","uuid":"f","isCompactSummary":true,"message":{"content":"This session is being continued from a previous conversation."}}"#,
            r#"{"type":"user","uuid":"g","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"denied"},{"type":"text","text":"use the other folder"}]}}"#,
        ])
        .items;
        assert_eq!(
            items,
            vec![
                Item::User { id: "a".into(), at: "".into(), text: "<Button> doesn't re-render".into(), images: 0, pictures: vec![] },
                Item::User { id: "c".into(), at: "".into(), text: "log line\nwhy does this fail?".into(), images: 0, pictures: vec![] },
                Item::User { id: "d".into(), at: "".into(), text: "! ls".into(), images: 0, pictures: vec![] },
                Item::Note { id: "e".into(), at: "".into(), text: "Interrupted.".into() },
                Item::Result { tool: "t1".into(), at: "".into(), error: false, text: "denied".into(), links: vec![] },
                Item::User { id: "g".into(), at: "".into(), text: "use the other folder".into(), images: 0, pictures: vec![] },
            ]
        );
    }

    #[test]
    fn thinking_errors_plans_questions_and_pictures_are_kept() {
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let items = page(&[
            &format!(r#"{{"type":"user","uuid":"u","timestamp":"t0","message":{{"role":"user","content":[{{"type":"text","text":"what is this?"}},{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{png}"}}}},{{"type":"image","source":{{"type":"base64","media_type":"image/svg+xml","data":"PHN2Zz4="}}}}]}}}}"#),
            r#"{"type":"assistant","uuid":"a","timestamp":"t1","message":{"content":[{"type":"thinking","thinking":"Found the page. I'll read it now.\n\n","signature":"CAQS"},{"type":"tool_use","id":"q1","name":"AskUserQuestion","input":{"questions":[{"question":"Which one should open the PR?","header":"PR","multiSelect":false,"options":[{"label":"This session","description":"x"},{"label":"The other session","description":"y"}]}]}}]}}"#,
            r#"{"type":"user","uuid":"r","timestamp":"t2","message":{"content":[{"tool_use_id":"q1","type":"tool_result","content":"Your questions have been answered: \"Which one should open the PR?\"=\"The other session\". You can now continue with these answers in mind."}]}}"#,
            r##"{"type":"assistant","uuid":"p","timestamp":"t3","message":{"content":[{"type":"tool_use","id":"p1","name":"ExitPlanMode","input":{"plan":"# Ship the fix\n\n1. Patch\n2. Test"}}]}}"##,
            r#"{"parentUuid":"p","isSidechain":false,"type":"assistant","uuid":"e","timestamp":"t4","isApiErrorMessage":true,"message":{"model":"<synthetic>","role":"assistant","content":[{"type":"text","text":"API Error: Your computer went to sleep mid-response. The response above may be incomplete."}]}}"#,
        ])
        .items;
        assert_eq!(
            items,
            vec![
                Item::User { id: "u".into(), at: "t0".into(), text: "what is this?".into(), images: 2, pictures: vec![format!("data:image/png;base64,{png}")] },
                Item::Thinking { id: "a:0".into(), at: "t1".into(), text: "Found the page. I'll read it now.\n\n".into() },
                Item::Tool { id: "q1".into(), at: "t1".into(), name: "AskUserQuestion".into(), summary: "Which one should open the PR?".into(), detail: "".into(), args: vec![] },
                Item::Result {
                    tool: "q1".into(),
                    at: "t2".into(),
                    error: false,
                    text: r#"Your questions have been answered: "Which one should open the PR?"="The other session". You can now continue with these answers in mind."#.into(),
                    links: vec![],
                },
                Item::Tool { id: "p1".into(), at: "t3".into(), name: "ExitPlanMode".into(), summary: "# Ship the fix".into(), detail: "# Ship the fix\n\n1. Patch\n2. Test".into(), args: vec![] },
                Item::Error { id: "e".into(), at: "t4".into(), text: "API Error: Your computer went to sleep mid-response. The response above may be incomplete.".into() },
            ]
        );
    }

    #[test]
    fn a_published_artifact_reads_as_its_file_and_description() {
        let items = page(&[
            r#"{"type":"assistant","uuid":"a","timestamp":"t1","message":{"content":[{"type":"tool_use","id":"x1","name":"Artifact","input":{"file_path":"/tmp/payouts.html","icon":"flow","description":"Follows an invoice to the bank."}}]}}"#,
            r#"{"type":"assistant","uuid":"b","timestamp":"t2","message":{"content":[{"type":"tool_use","id":"x2","name":"Artifact","input":{"action":"quickstart","intent":"other"}}]}}"#,
        ])
        .items;
        assert_eq!(
            items,
            vec![
                Item::Tool { id: "x1".into(), at: "t1".into(), name: "Artifact".into(), summary: "/tmp/payouts.html".into(), detail: "Follows an invoice to the bank.".into(), args: vec![("file_path".into(), "/tmp/payouts.html".into()), ("icon".into(), "flow".into()), ("description".into(), "Follows an invoice to the bank.".into())] },
                Item::Tool { id: "x2".into(), at: "t2".into(), name: "Artifact".into(), summary: "quickstart".into(), detail: "".into(), args: vec![("action".into(), "quickstart".into()), ("intent".into(), "other".into())] },
            ]
        );
    }

    #[test]
    fn generic_tools_keep_their_input_and_searches_their_links() {
        let items = page(&[
            r#"{"type":"assistant","uuid":"a","timestamp":"t","message":{"content":[{"type":"tool_use","id":"m1","name":"mcp__linear__create_issue","input":{"title":"Fix it","priority":2}},{"type":"tool_use","id":"e1","name":"Edit","input":{"file_path":"/w/a.rs","old_string":"x","new_string":"y"}},{"type":"tool_use","id":"s1","name":"Skill","input":{"skill":"deploy","args":"prod"}}]}}"#,
            r#"{"type":"user","uuid":"r","timestamp":"t2","toolUseResult":{"query":"rust","results":[{"tool_use_id":"x","content":[{"title":"Rust","url":"https://rust-lang.org"}]},"Some text"]},"message":{"content":[{"type":"tool_result","tool_use_id":"w1","content":"Web search results"}]}}"#,
        ])
        .items;
        assert_eq!(
            items,
            vec![
                Item::Tool { id: "m1".into(), at: "t".into(), name: "mcp__linear__create_issue".into(), summary: "Fix it".into(), detail: "".into(), args: vec![("title".into(), "Fix it".into()), ("priority".into(), "2".into())] },
                Item::Tool { id: "e1".into(), at: "t".into(), name: "Edit".into(), summary: "/w/a.rs".into(), detail: "".into(), args: vec![] },
                Item::Tool { id: "s1".into(), at: "t".into(), name: "Skill".into(), summary: "deploy".into(), detail: "prod".into(), args: vec![] },
                Item::Result { tool: "w1".into(), at: "t2".into(), error: false, text: "Web search results".into(), links: vec![("Rust".into(), "https://rust-lang.org".into())] },
            ]
        );
    }

    #[test]
    fn a_compaction_reads_as_its_token_counts() {
        let items = page(&[
            r#"{"type":"system","subtype":"compact_boundary","uuid":"c","timestamp":"t","content":"Conversation compacted","compactMetadata":{"trigger":"manual","preTokens":258550,"postTokens":25325}}"#,
            r#"{"type":"user","uuid":"s","timestamp":"t","isCompactSummary":true,"message":{"content":"This session is being continued."}}"#,
            r#"{"type":"system","subtype":"compact_boundary","uuid":"d","timestamp":"t2","compactMetadata":{"trigger":"auto","preTokens":1000}}"#,
        ])
        .items;
        assert_eq!(
            items,
            vec![
                Item::Compaction { id: "c".into(), at: "t".into(), before: Some(258550), after: Some(25325) },
                Item::Compaction { id: "d".into(), at: "t2".into(), before: Some(1000), after: None },
            ]
        );
    }

    #[test]
    fn new_fields_and_kinds_leave_the_old_shapes_alone() {
        let user = Item::User { id: "u".into(), at: "t".into(), text: "hi".into(), images: 0, pictures: vec![] };
        assert_eq!(serde_json::to_value(&user).unwrap(), serde_json::json!({ "kind": "user", "id": "u", "at": "t", "text": "hi", "images": 0 }));
        let thought = Item::Thinking { id: "a:0".into(), at: "t".into(), text: "hm".into() };
        assert_eq!(serde_json::to_value(&thought).unwrap(), serde_json::json!({ "kind": "thinking", "id": "a:0", "at": "t", "text": "hm" }));
    }

    #[test]
    fn a_session_id_that_is_not_a_plain_name_finds_nothing() {
        let projects = tempfile::tempdir().unwrap();
        let dir = projects.path().join("proj");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("ab-12.jsonl"), "").unwrap();
        std::fs::write(projects.path().join("outside.jsonl"), "").unwrap();
        assert_eq!(find(projects.path(), "ab-12"), Some(dir.join("ab-12.jsonl")));
        for session in ["../outside", "", "ab/../ab-12"] {
            assert_eq!(find(projects.path(), session), None, "{session:?}");
        }
    }

    #[test]
    fn a_line_past_the_read_limit_is_skipped_not_stuck_on() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let huge = format!(r#"{{"type":"user","uuid":"big","message":{{"content":"{}"}}}}"#, "x".repeat(READ_LIMIT as usize + 10));
        writeln!(file, "{huge}").unwrap();
        writeln!(file, r#"{{"type":"user","uuid":"after","message":{{"content":"after"}}}}"#).unwrap();
        let first = read(file.path(), 0).unwrap();
        assert_eq!(first.next, huge.len() as u64 + 1);
        assert!(matches!(first.items[..], [Item::Note { .. }]));
        assert_eq!(read(file.path(), first.next).unwrap().items, vec![Item::User { id: "after".into(), at: "".into(), text: "after".into(), images: 0, pictures: vec![] }]);

        let mut growing = tempfile::NamedTempFile::new().unwrap();
        write!(growing, "{}", &huge[..huge.len() - 2]).unwrap();
        assert_eq!(read(growing.path(), 0).unwrap(), Page { items: vec![], next: 0, reset: false, context: None, branch: None, todos: None }, "a line still being written waits");
    }

    #[test]
    fn the_end_of_a_transcript_longer_than_a_page_holds_its_true_last_reply() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let reply = |uuid: &str, text: &str| format!(r#"{{"type":"assistant","uuid":"{uuid}","timestamp":"t","message":{{"content":[{{"type":"text","text":"{text}"}}]}}}}"#);
        let filler = reply("old", &"x".repeat(1 << 20));
        for _ in 0..10 {
            writeln!(file, "{filler}").unwrap();
        }
        writeln!(file, r#"{{"type":"user","uuid":"ask","timestamp":"t","message":{{"content":"what is running?"}}}}"#).unwrap();
        writeln!(file, "{}", reply("last", "Two Slack threads.")).unwrap();
        assert!(std::fs::metadata(file.path()).unwrap().len() > READ_LIMIT);
        let last_text = |page: &Page| page.items.iter().rev().find_map(|i| if let Item::Text { text, .. } = i { Some(text.clone()) } else { None });
        assert_eq!(last_text(&read(file.path(), 0).unwrap()).map(|t| t.len()), Some(1 << 20), "a read from the start stops a page in, at an old reply");

        let texts = |page: Page| page.items.into_iter().map(|i| if let Item::User { text, .. } | Item::Text { text, .. } = i { text.chars().take(20).collect() } else { String::new() }).collect::<Vec<String>>();
        assert_eq!(texts(read_end(file.path(), |p| p.items.len() >= 2).unwrap()), ["what is running?", "Two Slack threads."], "the last 256 KiB hold both");
        let three = read_end(file.path(), |p| p.items.len() >= 3).unwrap();
        assert_eq!(texts(three), [&["x".repeat(20), "x".repeat(20), "x".repeat(20)][..], &["what is running?".into(), "Two Slack threads.".into()]].concat(), "4 MiB back, it starts at the first whole line");
        let all = read_end(file.path(), |_| false).unwrap();
        assert_eq!(all.items.len(), 9, "it grows no wider than a page");
    }

    /// A transcript of `turns` turns: each a prompt `p{n}`, a Bash call and its result, and a reply `r{n}`.
    fn turns_file(file: &mut impl Write, from: usize, turns: usize) {
        for n in from..from + turns {
            writeln!(file, r#"{{"type":"user","uuid":"p{n}","timestamp":"t","message":{{"content":"p{n}"}}}}"#).unwrap();
            writeln!(file, r#"{{"type":"assistant","uuid":"a{n}","timestamp":"t","message":{{"content":[{{"type":"tool_use","id":"tool{n}","name":"Bash","input":{{"command":"ls"}}}}]}}}}"#).unwrap();
            writeln!(file, r#"{{"type":"user","uuid":"o{n}","timestamp":"t","message":{{"content":[{{"type":"tool_result","tool_use_id":"tool{n}","content":"out{n}"}}]}}}}"#).unwrap();
            writeln!(file, r#"{{"type":"assistant","uuid":"r{n}","timestamp":"t","message":{{"content":[{{"type":"text","text":"r{n}"}}]}}}}"#).unwrap();
        }
    }

    /// Each item's id, a result's as `=tool`.
    fn ids(items: &[Item]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                Item::User { id, .. } | Item::Text { id, .. } | Item::Tool { id, .. } | Item::Note { id, .. } => id.clone(),
                Item::Result { tool, .. } => format!("={tool}"),
                other => format!("{other:?}"),
            })
            .collect()
    }

    /// Every page from the end back to the start, newest first, as the app asks for them.
    fn pages_back(file: &Path, limit: usize) -> Vec<Back> {
        let mut pages = vec![read_back(file, None, limit).unwrap()];
        while pages.last().unwrap().start > 0 {
            let before = pages.last().unwrap().start;
            let page = read_back(file, Some(before), limit).unwrap();
            assert!(page.start < before, "each page reaches further back");
            assert_eq!(page.page.next, before, "an older page ends where the newer one starts");
            pages.push(page);
        }
        pages
    }

    #[test]
    fn pages_read_back_hold_the_whole_conversation_in_order_once() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        turns_file(&mut file, 0, 50);
        let whole = read(file.path(), 0).unwrap();
        let len = std::fs::metadata(file.path()).unwrap().len();

        let pages = pages_back(file.path(), 10);
        let newest = &pages[0];
        assert_eq!(newest.page.next, len, "the newest page goes on from the end");
        assert_eq!(ids(&newest.page.items)[..4], ["p47", "tool47", "=tool47", "r47:0"], "it starts at a prompt, holding at least 10 items: three turns of four");
        assert_eq!(ids(&newest.page.items).last().unwrap(), "r49:0", "and ends with the latest reply");
        assert_eq!(pages.len(), 17, "50 turns, three a page: the last page holds two");
        assert_eq!(pages.last().unwrap().start, 0, "the last page reaches the start");
        assert_eq!(ids(&pages.last().unwrap().page.items)[0], "p0");

        let joined: Vec<Item> = pages.iter().rev().flat_map(|p| p.page.items.clone()).collect();
        assert_eq!(joined, whole.items, "the pages, oldest first, are the read from the start: no item twice, none missing");
        assert!(pages.iter().all(|p| ids(&p.page.items)[0].starts_with('p')), "every page starts at a prompt");
    }

    #[test]
    fn a_page_read_back_holds_the_newest_context_branch_and_tasks() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, r#"{{"type":"assistant","uuid":"old","timestamp":"t0","gitBranch":"old","message":{{"content":[{{"type":"text","text":"old"}}],"usage":{{"input_tokens":1}}}}}}"#).unwrap();
        turns_file(&mut file, 0, 3);
        writeln!(file, r#"{{"type":"assistant","uuid":"new","timestamp":"t1","gitBranch":"main","message":{{"content":[{{"type":"tool_use","id":"todo","name":"TodoWrite","input":{{"todos":[{{"content":"ship","status":"pending"}}]}}}}],"usage":{{"input_tokens":5,"cache_read_input_tokens":10}}}}}}"#).unwrap();
        let back = read_back(file.path(), None, 1).unwrap();
        assert_eq!(back.page.branch.as_deref(), Some("main"));
        assert_eq!(back.page.todos.map(|t| t.steps.len()), Some(1));
        assert_eq!(read(file.path(), 0).unwrap().context, back.page.context, "the latest context, as a read of the whole file finds it");
    }

    #[test]
    fn paging_back_while_the_transcript_grows_skips_and_repeats_nothing() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        turns_file(&mut file, 0, 20);
        let newest = read_back(file.path(), None, 8).unwrap();
        // New turns come while the older pages load: they follow `next`, and the older pages end at `start`.
        turns_file(&mut file, 20, 5);
        write!(file, r#"{{"type":"user","uuid":"half"#).unwrap();
        let after = read(file.path(), newest.page.next).unwrap();
        assert_eq!(ids(&after.items)[0], "p20");
        let mut held: Vec<Item> = newest.page.items.clone();
        held.extend(after.items);
        let mut before = newest.start;
        while before > 0 {
            let older = read_back(file.path(), Some(before), 8).unwrap();
            held.splice(0..0, older.page.items);
            before = older.start;
        }
        let mut whole = tempfile::NamedTempFile::new().unwrap();
        turns_file(&mut whole, 0, 25);
        assert_eq!(held, read(whole.path(), 0).unwrap().items);

        let tail = read_back(file.path(), None, 8).unwrap();
        assert_eq!(ids(&tail.page.items).last().unwrap(), "r24:0", "a line still being written waits");
        assert_eq!(tail.page.next, std::fs::metadata(file.path()).unwrap().len() - r#"{"type":"user","uuid":"half"#.len() as u64);
    }

    #[test]
    fn lines_longer_than_a_chunk_read_back_whole_and_one_past_a_page_is_left_out() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        turns_file(&mut file, 0, 2);
        let long = "y".repeat(BACK_CHUNK as usize * 3);
        writeln!(file, r#"{{"type":"assistant","uuid":"long","timestamp":"t","message":{{"content":[{{"type":"text","text":"{long}"}}]}}}}"#).unwrap();
        turns_file(&mut file, 2, 1);
        let all = read_back(file.path(), None, 1000).unwrap();
        assert_eq!(all.start, 0);
        assert_eq!(all.page.items, read(file.path(), 0).unwrap().items, "a line three chunks long reads back whole");

        let huge = "z".repeat(READ_LIMIT as usize + 10);
        writeln!(file, r#"{{"type":"assistant","uuid":"huge","timestamp":"t","message":{{"content":[{{"type":"text","text":"{huge}"}}]}}}}"#).unwrap();
        turns_file(&mut file, 3, 1);
        let pages = pages_back(file.path(), 1000);
        let items: Vec<Item> = pages.iter().rev().flat_map(|p| p.page.items.clone()).collect();
        let ids = ids(&items);
        let at = ids.iter().position(|id| id.starts_with("skipped:")).expect("the huge line is a note");
        assert_eq!((&ids[at - 1], &ids[at + 1]), (&"r2:0".to_owned(), &"p3".to_owned()), "in its place");
        assert_eq!(ids.iter().filter(|id| id.starts_with('p')).count(), 4);
    }

    #[test]
    fn reading_back_an_empty_or_replaced_transcript() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let empty = read_back(file.path(), None, 10).unwrap();
        assert_eq!((empty.page.items.len(), empty.page.next, empty.start), (0, 0, 0));
        let mut file = file;
        turns_file(&mut file, 0, 2);
        let len = std::fs::metadata(file.path()).unwrap().len();
        let replaced = read_back(file.path(), Some(len + 100), 10).unwrap();
        assert!(replaced.page.reset, "a page older than the file's end means the file was replaced");
        assert_eq!(replaced.page.next, len);
    }

    #[test]
    fn the_opening_prompt_is_read_from_the_start() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, r#"{{"type":"user","uuid":"meta","isMeta":true,"message":{{"content":"meta"}}}}"#).unwrap();
        turns_file(&mut file, 0, 3);
        assert_eq!(opening(file.path()).as_deref(), Some("p0"));
    }

    /// Times a read of the transcript `PINNED_BENCH_TRANSCRIPT` names from its start to its end, as
    /// the app read a thread, and its newest page read back.
    #[test]
    #[ignore]
    fn time_reading_a_long_transcript_forward_and_back() {
        let file = std::path::PathBuf::from(std::env::var_os("PINNED_BENCH_TRANSCRIPT").expect("PINNED_BENCH_TRANSCRIPT names a transcript"));
        let t = std::time::Instant::now();
        let (mut from, mut items) = (0, 0);
        loop {
            let page = read(&file, from).unwrap();
            items += page.items.len();
            if page.next == from {
                break;
            }
            from = page.next;
        }
        eprintln!("forward: {items} items in {:?}", t.elapsed());
        let t = std::time::Instant::now();
        let back = read_back(&file, None, 300).unwrap();
        eprintln!("back: {} items, start {} in {:?}", back.page.items.len(), back.start, t.elapsed());
    }

    #[test]
    fn reads_resume_after_the_last_whole_line() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let first = r#"{"type":"user","uuid":"u1","message":{"content":"one"}}"#;
        write!(file, "{first}\n{{\"type\":\"user\",\"uuid\":\"u2\",").unwrap();
        let page = read(file.path(), 0).unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.next, first.len() as u64 + 1);

        writeln!(file, r#""message":{{"content":"two"}}}}"#).unwrap();
        let rest = read(file.path(), page.next).unwrap();
        assert_eq!(rest.items, vec![Item::User { id: "u2".into(), at: "".into(), text: "two".into(), images: 0, pictures: vec![] }]);
        assert_eq!(read(file.path(), rest.next).unwrap().items, vec![]);
        let over = read(file.path(), 1 << 30).unwrap();
        assert_eq!((over.items.len(), over.reset), (2, true), "an offset past the end starts over");
        assert!(!rest.reset);
    }

    #[test]
    fn finds_the_transcript_in_any_project_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("-repo-a")).unwrap();
        std::fs::create_dir_all(dir.path().join("-repo-b")).unwrap();
        std::fs::write(dir.path().join("-repo-b/s1.jsonl"), "").unwrap();
        assert_eq!(find(dir.path(), "s1"), Some(dir.path().join("-repo-b/s1.jsonl")));
        assert_eq!(find(dir.path(), "s2"), None);
    }

    #[test]
    fn long_text_is_clipped_on_a_char_boundary() {
        assert_eq!(clip("ééé", 2), "éé…");
        assert_eq!(clip("ab", 2), "ab");
    }
}

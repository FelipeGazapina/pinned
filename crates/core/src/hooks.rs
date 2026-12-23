use crate::history;
use crate::ipc::{UnixListener, UnixStream};
use crate::process;
use crate::reminders;
use crate::thread;
use crate::agent::{
    AgentEvent, AgentStatus, Message, Stage, Subject, Usage, CONNECTOR_ENV, ISSUE_ENV, SLACK_CHANNEL_ENV, SLACK_THREAD_ENV, SOCK_ENV, TAB_ENV,
};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub const SUBCOMMAND: &str = "hook";
pub const STAGE_SUBCOMMAND: &str = "stage";
pub const SLACK_SUBCOMMAND: &str = "slack";
pub const LINEAR_SUBCOMMAND: &str = "linear";
pub const RUN_SUBCOMMAND: &str = "run";
pub const STATUSLINE_SUBCOMMAND: &str = "statusline";
pub const GUARD_SUBCOMMAND: &str = "guard";
pub const ESCALATE_SUBCOMMAND: &str = "escalate";
/// What sessions run as `BROWSER`: `pinned open-url <url>` opens the page on the device the user is on.
pub const OPEN_URL_SUBCOMMAND: &str = "open-url";
pub const ESCALATION_HOOK_TIMEOUT_SECS: u64 = 240;
pub(crate) const ESCALATION_SOCK_WAIT: Duration = Duration::from_secs(235);
/// The `timeout` of a worker's `PermissionRequest` hook, above Claude Code's 600 s default, which
/// would cut the hook off inside `escalation::HOLD`.
pub const PERMISSION_HOOK_TIMEOUT_SECS: u64 = 960;
/// How long a worker's permission hook waits on the machine: 30 s past `HOLD` (900 s), so the
/// machine's answer at the end of the hold still reaches it, and 30 s before Claude Code cancels
/// the hook at `PERMISSION_HOOK_TIMEOUT_SECS`, so no decision lands after Claude Code gave up.
const PERMISSION_SOCK_WAIT: Duration = Duration::from_secs(crate::escalation::HOLD.as_secs() + 30);
const _: () = assert!(
    crate::escalation::HOLD.as_secs() + 30 <= PERMISSION_SOCK_WAIT.as_secs() && PERMISSION_SOCK_WAIT.as_secs() + 30 <= PERMISSION_HOOK_TIMEOUT_SECS,
    "a decision must never land after the hook or Claude Code stopped waiting"
);
/// Claude Code's compaction hooks, each with the `hook` arg it runs and whether it marks the session compacting.
const COMPACTION: [(&str, &str, bool); 2] = [("PreCompact", "compacting", true), ("PostCompact", "compacted", false)];
/// The `hook` arg of the SessionStart hook Claude Code runs once `/clear` left the conversation.
const CLEARED: &str = "cleared";
/// The `hook` arg of the PostToolUse hook on Claude Code's Artifact tool.
const ARTIFACT: &str = "artifact";
/// What Claude Code's Artifact tool answers after a publish, before the page's file and address.
const PUBLISHED: &str = "Published ";
const ARTIFACT_PAGES: [&str; 2] = ["https://claude.ai/code/artifact/", "https://claude.ai/artifact/"];
/// The global orchestrator's own settings file, beside the one every other session loads.
pub const GLOBAL_SETTINGS: &str = "claude-settings-global.json";
/// A worker tab's own settings file, beside the shared one: its Bash calls go to the worker guard first.
pub const WORKER_SETTINGS: &str = "claude-settings-worker.json";
/// A Captain tab's own settings file, beside the shared one: open questions and permission prompts escalate to the global orchestrator.
pub const CAPTAIN_SETTINGS: &str = "claude-settings-captain.json";
/// The file tools the global orchestrator keeps, each held to its folders by the guard hook.
const GUARDED: &str = "Read|Write|Edit|MultiEdit|Grep|Glob|LS";

/// The files that say which MCP servers and settings a session loads, which a Captain and the
/// Global Orchestrator may not write.
const PROTECTED: [&str; 3] = [".mcp.json", ".claude/settings.local.json", ".claude/settings.json"];

/// Whether `path` is one of the `PROTECTED` files, in any folder. macOS and Windows find a file
/// under any case of its name, so there `.MCP.json` is `.mcp.json`, and Windows drops the dots
/// and spaces a name ends in, so there `.mcp.json. ` is `.mcp.json` too.
pub fn protected(path: &Path) -> bool {
    protected_on(path, cfg!(any(target_os = "macos", windows)), cfg!(windows))
}

fn protected_on(path: &Path, any_case: bool, trims_end: bool) -> bool {
    let name = |part: &std::ffi::OsStr| {
        let name = part.to_string_lossy();
        let name = if trims_end { name.trim_end_matches(['.', ' ']) } else { &name };
        if any_case { name.to_lowercase() } else { name.to_owned() }
    };
    let same = |a: &std::ffi::OsStr, b: &std::ffi::OsStr| if any_case || trims_end { name(a) == name(b) } else { a == b };
    PROTECTED.iter().any(|file| {
        let file: Vec<_> = Path::new(file).iter().collect();
        let tail: Vec<_> = path.iter().collect();
        tail.len() >= file.len() && tail[tail.len() - file.len()..].iter().zip(&file).all(|(a, b)| same(a, b))
    })
}

/// An Edit deny rule covers Write and NotebookEdit and holds in bypass mode too. `//**/` reaches
/// the file in any folder, not only under the session's own.
fn protected_edits() -> Vec<String> {
    PROTECTED.iter().map(|file| format!("Edit(//**/{file})")).collect()
}

/// Bash rules that end in the written file's own name, after a space or a folder, so a read that
/// redirects its errors (`jq . .mcp.json 2>/dev/null`) or copies the file to another name
/// (`cp .mcp.json old.mcp.json`) stays allowed.
fn protected_bash() -> Vec<String> {
    const WRITES: [(&str, &str); 5] = [("*> ", "*> */"), ("tee* ", "tee*/"), ("sed -i* ", "sed -i*/"), ("cp* ", "cp*/"), ("mv* ", "mv*/")];
    PROTECTED.iter().flat_map(|file| WRITES.iter().flat_map(move |(bare, nested)| [format!("Bash({bare}{file})"), format!("Bash({nested}{file})")])).collect()
}

/// What the harness answers to each socket line.
type Reply = Result<String, String>;

/// How long a prompt waits for the project memory the harness recalls for it. Past this the prompt
/// goes on without it.
const RECALL_WAIT: Duration = Duration::from_millis(300);

/// How long a Stop hook waits for the machine's reply. The turn ends without it when the hook
/// stops waiting first, and the queue it would have handed over stays queued.
const HAND_OVER_WAIT: Duration = Duration::from_secs(10);

/// Claude Code settings layered onto the harnessed session via `--settings`, so the user's
/// own ~/.claude/settings.json stays untouched. A worker tab loads the worker file and the global
/// orchestrator its own instead.
pub fn write_settings(path: &Path, exe: &Path) -> std::io::Result<()> {
    std::fs::write(path, serde_json::to_vec_pretty(&settings(exe))?)
}

/// The global orchestrator's settings: every session's, with no Bash or NotebookEdit at all (a
/// deny rule holds in bypass mode too), and its file tools sent first to the guard hook, which
/// the machine answers from the folders it may reach.
pub fn write_global_settings(path: &Path, exe: &Path) -> std::io::Result<()> {
    let mut settings = settings(exe);
    let mut deny = vec!["Bash".to_owned(), "NotebookEdit".to_owned()];
    deny.extend(protected_edits());
    settings["permissions"]["deny"] = serde_json::json!(deny);
    settings["hooks"]["PreToolUse"] = serde_json::json!([{ "matcher": GUARDED, "hooks": [subcommand(exe, &[GUARD_SUBCOMMAND])] }]);
    std::fs::write(path, serde_json::to_vec_pretty(&settings)?)
}

/// A worker tab's settings (`WORKER_SETTINGS`): every session's, with Bash guarded and permission /
/// question asks escalated to the Captain and Global Orchestrator.
pub fn write_worker_settings(path: &Path, exe: &Path) -> std::io::Result<()> {
    std::fs::write(path, serde_json::to_vec_pretty(&with_worker_guard(settings(exe), exe))?)
}

/// A Captain tab's settings (`CAPTAIN_SETTINGS`): every session's, with open questions and
/// permission prompts escalated to the Global Orchestrator, and the `PROTECTED` files kept out of its writes.
pub fn write_captain_settings(path: &Path, exe: &Path) -> std::io::Result<()> {
    let mut settings = with_captain_hooks(settings(exe), exe, ESCALATION_HOOK_TIMEOUT_SECS);
    let mut deny = protected_edits();
    deny.extend(protected_bash());
    settings["permissions"]["deny"] = serde_json::json!(deny);
    std::fs::write(path, serde_json::to_vec_pretty(&settings)?)
}

/// `settings` with question and permission escalation, the permission hook cut off after
/// `permission_timeout` seconds: a Captain's own permission is never held.
fn with_captain_hooks(mut settings: serde_json::Value, exe: &Path, permission_timeout: u64) -> serde_json::Value {
    let question = serde_json::json!({
        "matcher": "AskUserQuestion",
        "hooks": [subcommand_timeout(exe, &[ESCALATE_SUBCOMMAND, "question"], ESCALATION_HOOK_TIMEOUT_SECS)],
    });
    match settings["hooks"]["PreToolUse"].as_array_mut() {
        Some(entries) => entries.push(question),
        None => settings["hooks"]["PreToolUse"] = serde_json::json!([question]),
    }
    settings["hooks"]["PermissionRequest"] = serde_json::json!([{
        "hooks": [subcommand_timeout(exe, &[ESCALATE_SUBCOMMAND, "permission"], permission_timeout)],
    }]);
    settings
}

/// `settings` with the worker guard's Bash entry first (after team-guard in a team box), plus
/// question and permission escalation hooks.
fn with_worker_guard(mut settings: serde_json::Value, exe: &Path) -> serde_json::Value {
    let entry = serde_json::json!({
        "matcher": "Bash",
        "hooks": [subcommand_timeout(exe, &[crate::preauth::worker_guard::SUBCOMMAND], ESCALATION_HOOK_TIMEOUT_SECS)],
    });
    match settings["hooks"]["PreToolUse"].as_array_mut() {
        Some(entries) => entries.push(entry),
        None => settings["hooks"]["PreToolUse"] = serde_json::json!([entry]),
    }
    with_captain_hooks(settings, exe, PERMISSION_HOOK_TIMEOUT_SECS)
}

/// The inline `--settings` of a headless Claude worker: the worker guard on Bash and question
/// escalation, told that no prompt can show.
pub fn headless_worker_settings(exe: &Path) -> String {
    let guard = subcommand_timeout(exe, &[crate::preauth::worker_guard::SUBCOMMAND, crate::preauth::worker_guard::HEADLESS], ESCALATION_HOOK_TIMEOUT_SECS);
    let question = subcommand_timeout(exe, &[ESCALATE_SUBCOMMAND, "question"], ESCALATION_HOOK_TIMEOUT_SECS);
    serde_json::json!({
        "hooks": {
            "PreToolUse": [
                { "matcher": "Bash", "hooks": [guard] },
                { "matcher": "AskUserQuestion", "hooks": [question] }
            ]
        }
    })
    .to_string()
}

/// Every session's settings, plus, in a team's box, the hook that asks the team before a step the
/// never list holds.
fn settings(exe: &Path) -> serde_json::Value {
    settings_for(exe, crate::team_call::in_team_box())
}

pub(crate) fn settings_for(exe: &Path, team_box: bool) -> serde_json::Value {
    let mut hooks = serde_json::Map::new();
    for (_, arg, hook_event) in AgentStatus::ALL {
        hooks.insert(hook_event.into(), serde_json::json!([{ "hooks": [hook_command(exe, arg)] }]));
    }
    for (hook_event, arg, _) in COMPACTION {
        hooks.insert(hook_event.into(), serde_json::json!([{ "hooks": [hook_command(exe, arg)] }]));
    }
    hooks.insert("SessionStart".into(), serde_json::json!([{ "matcher": "clear", "hooks": [hook_command(exe, CLEARED)] }]));
    hooks.insert("PostToolUse".into(), serde_json::json!([{ "matcher": "Artifact", "hooks": [hook_command(exe, ARTIFACT)] }]));
    if team_box {
        hooks.insert("PreToolUse".into(), serde_json::json!([{ "hooks": [subcommand(exe, &[crate::preauth::team_hook::SUBCOMMAND])] }]));
    }
    // The machine that runs a session is often not the device the user is on, so a page the
    // session opens goes to pinned, which opens it there: Claude Code opens no artifact itself,
    // and other tools open pages through `BROWSER`.
    let mut env = serde_json::json!({ "CLAUDE_CODE_ARTIFACT_AUTO_OPEN": "0" });
    if let Some(browser) = browser_command(exe) {
        env["BROWSER"] = browser.into();
    }
    serde_json::json!({
        "hooks": hooks,
        "env": env,
        "statusLine": { "type": "command", "command": statusline_command(exe) },
        "permissions": { "allow": reminders::permissions() },
        // A session pinned starts with bypass would otherwise wait on Claude Code's warning, in a
        // tab no one may be watching. Without the bypass flag the warning never shows.
        "skipDangerousModePermissionPrompt": true,
    })
}

#[cfg(unix)]
fn subcommand(exe: &Path, args: &[&str]) -> serde_json::Value {
    serde_json::json!({ "type": "command", "command": format!("'{}' {}", exe.display(), args.join(" ")) })
}

#[cfg(windows)]
fn subcommand(exe: &Path, args: &[&str]) -> serde_json::Value {
    serde_json::json!({ "type": "command", "command": exe, "args": args })
}

fn subcommand_timeout(exe: &Path, args: &[&str], timeout_secs: u64) -> serde_json::Value {
    let mut entry = subcommand(exe, args);
    entry["timeout"] = serde_json::json!(timeout_secs);
    entry
}

/// Sends an escalation subject to the machine over `PINNED_SOCK` and waits up to `wait` for the
/// resolved `Outcome`. Returns `None` on any error or when not inside a pinned tab so the caller
/// falls back cleanly to the human prompt.
pub fn ask_escalation(subject: crate::escalation::Subject, wait: Duration) -> Option<crate::escalation::Outcome> {
    let sock = std::env::var(SOCK_ENV).ok().filter(|s| !s.is_empty())?;
    let tab = std::env::var(TAB_ENV).ok().filter(|t| !t.is_empty())?;
    let mut stream = UnixStream::connect(sock).ok()?;
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_read_timeout(Some(wait));
    let msg = Message::Escalate { tab, subject };
    writeln!(stream, "{}", serde_json::to_string(&msg).ok()?).ok()?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).ok()?;
    let json_text = serde_json::from_str::<Reply>(&reply).ok()?.ok()?;
    serde_json::from_str::<crate::escalation::Outcome>(&json_text).ok()
}

/// CLI entrypoint for `pinned escalate <permission|question>`.
pub fn escalate_cli(kind: Option<&str>) {
    if crate::team_call::in_team_box() {
        return;
    }
    let role = std::env::var(crate::agent::ROLE_ENV).ok();
    if !matches!(role.as_deref(), Some("worker" | "orchestrator")) {
        return;
    }
    let raw = hook_payload();
    let Ok(payload) = serde_json::from_str::<serde_json::Value>(&raw) else { return };
    let tool = payload["tool_name"].as_str().unwrap_or_default().to_owned();
    let input = payload["tool_input"].clone();
    let output = match kind {
        Some("permission") => {
            if tool == "AskUserQuestion" {
                return;
            }
            if role.as_deref() == Some("worker") && tool == "Bash" && crate::preauth::worker_guard::handles_bash(&raw) {
                return;
            }
            let detail = crate::escalation::summarize_tool(&tool, &input);
            // Only a worker's permission is held, so only a worker's hook waits past the ladder.
            let wait = if role.as_deref() == Some("worker") { PERMISSION_SOCK_WAIT } else { ESCALATION_SOCK_WAIT };
            ask_escalation(crate::escalation::Subject::ToolPermission { tool, input, detail }, wait)
                .and_then(|out| crate::escalation::render_permission_request(&out))
        }
        Some("question") if tool == "AskUserQuestion" => {
            let summary = crate::escalation::summarize_questions(&input);
            ask_escalation(crate::escalation::Subject::Question { questions: input, summary }, ESCALATION_SOCK_WAIT)
                .and_then(|out| crate::escalation::render_question(&out))
        }
        _ => None,
    };
    if let Some(output) = output {
        println!("{output}");
    }
}

/// Runs as the global orchestrator's PreToolUse hook: asks the machine whether the tool call
/// on stdin may run, and refuses it when the machine says no, can't be reached or doesn't answer.
pub fn guard() {
    let payload: serde_json::Value = serde_json::from_str(&hook_payload()).unwrap_or_default();
    let tool = payload["tool_name"].as_str().unwrap_or("").to_owned();
    let asked = match (std::env::var(SOCK_ENV), std::env::var(TAB_ENV)) {
        (Ok(sock), Ok(tab)) => ask_guard(&sock, &Message::Guard { tab, tool, input: payload["tool_input"].clone() }),
        _ => Err("pinned is not running".into()),
    };
    if let Some(output) = guard_output(asked) {
        println!("{output}");
    }
}

/// Nothing for a call the machine lets run, so Claude Code's own permissions decide; else a deny.
fn guard_output(asked: Reply) -> Option<String> {
    let reason = asked.err()?;
    Some(serde_json::json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": reason } }).to_string())
}

fn ask_guard(sock: &str, message: &Message) -> Reply {
    let mut stream = UnixStream::connect(sock).map_err(|e| format!("pinned is not running: {e}"))?;
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    writeln!(stream, "{}", serde_json::to_string(message).unwrap()).map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).map_err(|e| format!("pinned did not answer: {e}"))?;
    serde_json::from_str::<Reply>(&reply).map_err(|e| format!("pinned sent a bad answer: {e}"))?
}

/// Shell form, which every Claude Code version runs.
#[cfg(unix)]
fn hook_command(exe: &Path, arg: &str) -> serde_json::Value {
    serde_json::json!({ "type": "command", "command": format!("'{}' {SUBCOMMAND} {arg}", exe.display()) })
}

/// Exec form, with no shell: Windows runs a shell-form hook in Git Bash, or in PowerShell when
/// Git Bash is missing, and the two quote a path differently.
#[cfg(windows)]
fn hook_command(exe: &Path, arg: &str) -> serde_json::Value {
    serde_json::json!({ "type": "command", "command": exe, "args": [SUBCOMMAND, arg] })
}

/// `BROWSER`, which xdg-open splits on spaces without reading quotes, while Python's webbrowser
/// and gh read them: the path is quoted only when it has a space. None on Windows, whose tools
/// open pages without it.
#[cfg(unix)]
fn browser_command(exe: &Path) -> Option<String> {
    let exe = exe.display().to_string();
    Some(if exe.contains(char::is_whitespace) { format!("'{exe}' {OPEN_URL_SUBCOMMAND}") } else { format!("{exe} {OPEN_URL_SUBCOMMAND}") })
}

#[cfg(windows)]
fn browser_command(_exe: &Path) -> Option<String> {
    None
}

/// The address of the page Claude Code's Artifact tool says it published, from its PostToolUse
/// payload. None for any other answer of the tool, such as a read of its comments.
fn published_artifact(payload: &str) -> Option<String> {
    let payload: serde_json::Value = serde_json::from_str(payload).ok()?;
    let response = &payload["tool_response"];
    let text = response.as_str().map_or_else(|| response.to_string(), str::to_owned);
    let after = &text[text.find(PUBLISHED)? + PUBLISHED.len()..];
    let (start, page) = ARTIFACT_PAGES.iter().filter_map(|page| Some((after.find(page)?, page))).min()?;
    let id: String = after[start + page.len()..].chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
    (!id.is_empty()).then(|| format!("{page}{id}"))
}

/// Whether `url` only works on the machine that runs the session: a page on its own loopback,
/// such as a dev server, or a sign-in whose answer comes back to it, as `gh auth login --web`'s,
/// gcloud's and an MCP server's OAuth do through a `redirect_uri` on localhost.
pub fn on_host(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let host = if host.starts_with('[') { host.split_inclusive(']').next().unwrap_or(host) } else { host.split(':').next().unwrap_or(host) };
    let query = percent_decoded(&rest[end..]).to_ascii_lowercase();
    loopback(&host.to_ascii_lowercase()) || ["//localhost", "//127.", "//[::1]", "//0.0.0.0", ".localhost"].iter().any(|at| query.contains(at))
}

fn loopback(host: &str) -> bool {
    host == "localhost" || host.ends_with(".localhost") || host.starts_with("127.") || host == "[::1]" || host == "0.0.0.0"
}

/// `text` with its `%XX` escapes read, twice, since a `redirect_uri` inside a `state` is escaped twice.
fn percent_decoded(text: &str) -> String {
    let once = |text: &str| {
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
            match (bytes[i], hex) {
                (b'%', Some(byte)) => {
                    out.push(byte);
                    i += 3;
                }
                (byte, _) => {
                    out.push(byte);
                    i += 1;
                }
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    };
    once(&once(text))
}

/// `pinned open-url <url>`, what a session's tools run as `BROWSER`: asks pinned to open the page
/// on the device the user is on. A page only the host can reach (`on_host`) opens here, and so
/// does any page outside pinned or when pinned does not take it.
pub fn open_url(args: &[String]) -> Result<String, String> {
    let url = args.first().filter(|url| url.starts_with("https://") || url.starts_with("http://")).ok_or_else(|| format!("usage: pinned {OPEN_URL_SUBCOMMAND} <http(s) address>"))?;
    let tab = std::env::var(TAB_ENV).ok().filter(|tab| !tab.is_empty());
    if let Ok(sock) = std::env::var(SOCK_ENV).map_err(drop).and_then(|sock| if on_host(url) { Err(()) } else { Ok(sock) }) {
        let message = Message::OpenUrl { tab, url: url.clone(), once: false };
        if ask_guard(&sock, &message).is_ok() {
            return Ok(String::new());
        }
    }
    open_here(url)
}

fn open_here(url: &str) -> Result<String, String> {
    #[cfg(windows)]
    let opener = "explorer.exe";
    #[cfg(target_os = "linux")]
    let opener = "xdg-open";
    #[cfg(not(any(windows, target_os = "linux")))]
    let opener = "open";
    // xdg-open reads `BROWSER`, which names this command: without it, it opens a browser here.
    process::command(opener).arg(url).env_remove("BROWSER").status().map_err(|e| e.to_string())?;
    Ok(String::new())
}

/// A statusline has only shell form. Git Bash, which runs it on Windows, reads a backslash as an escape.
fn statusline_command(exe: &Path) -> String {
    let exe = exe.display().to_string();
    #[cfg(windows)]
    let exe = exe.replace('\\', "/");
    format!("'{exe}' {STATUSLINE_SUBCOMMAND}")
}

/// The compaction a hook arg reports: `Some(true)` for `compacting` (PreCompact), `Some(false)` for
/// `compacted` (PostCompact), and `None` for any other hook.
pub fn compaction_of(arg: Option<&str>) -> Option<bool> {
    COMPACTION.iter().find(|(_, name, _)| Some(*name) == arg).map(|(_, _, compacting)| *compacting)
}

/// Runs inside the hook process Claude Code spawns: read the hook payload from stdin and
/// forward it to the tab that owns this session, and print what Claude Code should add to a
/// prompt. Never fails loudly, so it can't disturb the agent.
pub fn forward(arg: Option<&str>) {
    if arg == Some(ARTIFACT) {
        let payload = hook_payload();
        if let (Ok(sock), Some(url)) = (std::env::var(SOCK_ENV), published_artifact(&payload)) {
            let tab = std::env::var(TAB_ENV).ok().filter(|tab| !tab.is_empty());
            tell(&sock, &Message::OpenUrl { tab, url, once: true });
        }
        return;
    }
    let compaction = compaction_of(arg);
    if compaction.is_some() || arg == Some(CLEARED) {
        // The mark needs nothing from the payload, but Claude Code writes it to stdin, so it is read.
        // Nothing is printed: Claude Code adds what a SessionStart hook prints to the conversation.
        let _ = hook_payload();
        if let (Ok(sock), Ok(tab)) = (std::env::var(SOCK_ENV), std::env::var(TAB_ENV)) {
            let message = match compaction {
                Some(compacting) => Message::Compacting { tab, compacting },
                None => Message::Cleared { tab },
            };
            tell(&sock, &message);
        }
        return;
    }
    if AgentStatus::ALL.iter().all(|(_, name, _)| Some(*name) != arg) {
        eprintln!("usage: pinned {SUBCOMMAND} <working|done|needs-input|failed>");
        return;
    }
    let payload = hook_payload();
    if let (Ok(sock), Some(event)) = (std::env::var(SOCK_ENV), event_from(arg, &payload)) {
        let hook: serde_json::Value = serde_json::from_str(&payload).unwrap_or_default();
        let notify = hook["type"].as_str() == Some("agent-turn-complete");
        let stop_active = hook["stop_hook_active"].as_bool().unwrap_or(false);
        if let Some(output) = feed(&sock, event, notify, stop_active) {
            println!("{output}");
        }
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    launch_notify(&user_notify_from_args(&args), &payload);
}

/// The command after `--` in pinned's notify argv, without the JSON payload Codex appends.
fn user_notify_from_args(args: &[String]) -> Vec<String> {
    let Some(after) = args.split(|arg| arg == "--").nth(1) else { return vec![] };
    let mut cmd = after.to_vec();
    if cmd.last().is_some_and(|arg| arg.trim_start().starts_with('{')) {
        cmd.pop();
    }
    cmd
}

fn launch_notify(cmd: &[String], payload: &str) {
    let Some((bin, rest)) = cmd.split_first() else { return };
    let mut argv: Vec<&str> = rest.iter().map(String::as_str).collect();
    if !payload.is_empty() {
        argv.push(payload);
    }
    let _ = process::command(bin).args(&argv).stdin(std::process::Stdio::null()).status();
}

/// Claude writes the payload on stdin. Codex appends it as the last argument.
pub(crate) fn hook_payload() -> String {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    if !input.trim().is_empty() {
        return input;
    }
    std::env::args().next_back().filter(|arg| arg.trim_start().starts_with('{')).unwrap_or_default()
}

/// `done` is Claude's Stop hook and Codex's `agent-turn-complete` notify. A turn Claude Code starts
/// to hand the session a finished background task carries that `<task-notification>` as its
/// prompt; it is no prompt of the user's, so it neither names the session nor starts a user turn.
/// A message from another session starts a turn the session answers, but names nothing either.
pub fn event_from(arg: Option<&str>, input: &str) -> Option<AgentEvent> {
    let status = AgentStatus::ALL.iter().find(|(_, a, _)| Some(*a) == arg).map(|(s, _, _)| *s)?;
    let hook: serde_json::Value = serde_json::from_str(input).unwrap_or_default();
    if let Some(kind) = hook["type"].as_str() {
        if kind != "agent-turn-complete" {
            return None;
        }
    }
    let field = |k: &str| hook[k].as_str().map(str::to_owned);
    let prompt = hook["prompt"].as_str().filter(|p| !p.trim_start().starts_with("<task-notification>"));
    Some(AgentEvent {
        status,
        cwd: field("cwd"),
        message: field("message").or_else(|| (status == AgentStatus::Failed).then(|| failure_text(&hook)).flatten()),
        tab: std::env::var(TAB_ENV).ok(),
        session: field("session_id").or_else(|| field("thread-id")).or_else(|| field("thread_id")),
        title: field("transcript_path")
            .and_then(|path| std::fs::File::open(path).ok())
            .and_then(|file| title_from_transcript(BufReader::new(file)))
            .or_else(|| prompt.filter(|p| !thread::delivered(p)).and_then(title_from_prompt)),
        resume_at: (status == AgentStatus::Failed)
            .then(|| field("transcript_path"))
            .flatten()
            .and_then(|path| std::fs::File::open(path).ok())
            .and_then(|file| limit_reset_from_transcript(BufReader::new(file))),
        prompt: (status == AgentStatus::Working).then(|| prompt.map(history::clip_prompt)).flatten(),
        // Taken here, in the hook Claude Code waits on, so the agent can't edit before the baseline exists.
        snapshot: matches!(status, AgentStatus::Working | AgentStatus::Done | AgentStatus::Failed)
            .then(|| field("cwd").and_then(|cwd| history::snapshot(Path::new(&cwd))))
            .flatten(),
        permission_mode: field("permission_mode"),
        hook_feedback: false,
        reply: (status == AgentStatus::Done).then(|| field("last_assistant_message").or_else(|| field("last-assistant-message"))).flatten().filter(|text| !text.trim().is_empty()),
    })
}

fn feed(sock: &str, mut event: AgentEvent, codex_notify: bool, stop_hook_active: bool) -> Option<String> {
    let prompt = event.status == AgentStatus::Working && event.prompt.is_some();
    let stop = event.status == AgentStatus::Done && !codex_notify && !stop_hook_active;
    if !prompt && !stop {
        tell(sock, &Message::Agent(event));
        return None;
    }
    event.hook_feedback = true;
    let mut stream = UnixStream::connect(sock).ok()?;
    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
    writeln!(stream, "{}", serde_json::to_string(&Message::Agent(event)).unwrap()).ok()?;
    let _ = stream.set_read_timeout(Some(if stop { HAND_OVER_WAIT } else { RECALL_WAIT }));
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).ok()?;
    let context = serde_json::from_str::<Reply>(&reply).ok()?.ok().filter(|context| !context.is_empty())?;
    let name = if stop { "Stop" } else { "UserPromptSubmit" };
    Some(serde_json::json!({ "hookSpecificOutput": { "hookEventName": name, "additionalContext": context } }).to_string())
}

#[cfg(test)]
fn deliver(sock: &str, event: AgentEvent) -> Option<String> {
    feed(sock, event, false, false)
}

/// Sends one message to the running harness without waiting for its answer.
fn tell(sock: &str, message: &Message) {
    if let Ok(mut stream) = UnixStream::connect(sock) {
        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
        let _ = writeln!(stream, "{}", serde_json::to_string(message).unwrap());
    }
}

/// Runs as the session's statusline: forwards the subscription usage Claude Code reports, asks
/// the machine to refresh a Go account's allowance without waiting for it, then prints the user's
/// own statusline, which the `--settings` entry would otherwise replace.
pub fn statusline() {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let sock = std::env::var(SOCK_ENV).ok();
    let account = std::env::var(crate::accounts::ACCOUNT_ENV).ok();
    let go = std::env::var(crate::opencode_go::KEY_ENV).is_ok_and(|key| !key.trim().is_empty());
    // A Go session's statusline input describes no Anthropic rate limits. Its allowance comes
    // from the machine's refresh, not from the figures Claude Code wrote for the gateway.
    if !go {
        if let (Some(usage), Some(sock)) = (usage_from_status(&input), sock.as_deref()) {
            tell(sock, &Message::Usage { usage, account: account.clone() });
        }
    }
    if let (Some(sock), Some(account), true) = (sock.as_deref(), account, go) {
        tell(sock, &Message::RefreshUsage { account });
    }
    let config_dir = std::env::var_os("CLAUDE_CONFIG_DIR").map_or_else(|| crate::machine::home().join(".claude"), PathBuf::from);
    if let Some(command) = user_statusline(&config_dir) {
        let _ = std::io::stdout().write_all(&run_statusline(&command, &input));
    }
}

/// The usage in the JSON Claude Code pipes to its statusline. It has none until the session's
/// first API response, and none at all without a Pro or Max subscription.
fn usage_from_status(input: &str) -> Option<Usage> {
    #[derive(serde::Deserialize)]
    struct Status {
        rate_limits: Option<Usage>,
    }
    serde_json::from_str::<Status>(input).ok()?.rate_limits.filter(|u| u.five_hour.is_some() || u.seven_day.is_some() || u.monthly.is_some())
}

/// The statusline command set in the user's own Claude Code settings.
fn user_statusline(config_dir: &Path) -> Option<String> {
    let settings: serde_json::Value = serde_json::from_slice(&std::fs::read(config_dir.join("settings.json")).ok()?).ok()?;
    settings["statusLine"]["command"].as_str().map(str::to_owned)
}

/// What `command` prints when given the statusline JSON, run the way Claude Code runs it.
fn run_statusline(command: &str, input: &str) -> Vec<u8> {
    let Some(shell) = statusline_shell() else { return vec![] };
    let Ok(mut child) = process::command(shell)
        .args(["-c", command])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
    else {
        return vec![];
    };
    // A command that never reads its input closes the pipe early, and still gets to print.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().map(|out| out.stdout).unwrap_or_default()
}

/// What a StopFailure hook says stopped the turn: the details, the API error Claude Code rendered
/// as the last message, and the error kind. A last message that is not an API error is the turn's
/// partial reply, which says nothing about why it stopped.
fn failure_text(hook: &serde_json::Value) -> Option<String> {
    let last = hook["last_assistant_message"].as_str().filter(|text| text.trim_start().starts_with("API Error"));
    let lines: Vec<&str> = [hook["error_details"].as_str(), last, hook["error"].as_str()].into_iter().flatten().map(str::trim).filter(|text| !text.is_empty()).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

#[cfg(unix)]
fn statusline_shell() -> Option<PathBuf> {
    Some("/bin/sh".into())
}

/// The Git Bash that runs pinned's statusline puts its own bash first on PATH. Searched here
/// because Windows would try System32 before PATH, and WSL's bash lives there.
#[cfg(windows)]
fn statusline_shell() -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join("bash.exe")).find(|p| p.is_file())
}

const LIMIT_ERROR: &[u8] = br#""apiError":"usage_limit_reached""#;
const API_ERROR: &[u8] = br#""isApiErrorMessage":true"#;

/// When the usage limit that stopped the session lifts, from the last error Claude Code wrote to
/// its transcript, unless that error was another, such as a monthly spend limit with no reset.
/// Only lines carrying an error are parsed.
fn limit_reset_from_transcript(transcript: impl BufRead) -> Option<u64> {
    let has = |line: &[u8], mark: &[u8]| line.windows(mark.len()).any(|w| w == mark);
    let last = transcript
        .split(b'\n')
        .map_while(Result::ok)
        .filter(|line| has(line, LIMIT_ERROR) || has(line, API_ERROR))
        .filter_map(|line| serde_json::from_slice::<serde_json::Value>(&line).ok())
        .last()?;
    last["apiErrorParams"]["rate_limit_info"]["resetsAt"].as_u64().filter(|_| last["apiError"] == "usage_limit_reached")
}

const AI_TITLE: &[u8] = br#""type":"ai-title""#;
const CUSTOM_TITLE: &[u8] = br#""type":"custom-title""#;
const PROMPT_TITLE_CHARS: usize = 60;

/// The session's title in its transcript: the last name given with `--name` or `/rename`, else the
/// last one Claude Code made up. Transcripts grow to many megabytes, so only lines that mention a
/// title are parsed.
fn title_from_transcript(transcript: impl BufRead) -> Option<String> {
    let (mut named, mut made) = (None, None);
    let has = |line: &[u8], mark: &[u8]| line.windows(mark.len()).any(|w| w == mark);
    for line in transcript.split(b'\n').map_while(Result::ok).filter(|line| has(line, AI_TITLE) || has(line, CUSTOM_TITLE)) {
        let Ok(line) = serde_json::from_slice::<serde_json::Value>(&line) else { continue };
        if let Some(title) = line["customTitle"].as_str() {
            named = Some(title.to_owned());
        } else if let Some(title) = line["aiTitle"].as_str() {
            made = Some(title.to_owned());
        }
    }
    named.or(made)
}

/// Stands in for the title until Claude Code names the session: the prompt's first line.
pub(crate) fn title_from_prompt(prompt: &str) -> Option<String> {
    let line = prompt.lines().map(str::trim).find(|l| !l.is_empty())?;
    if line.starts_with("[pinned]") {
        return None;
    }
    Some(match line.char_indices().nth(PROMPT_TITLE_CHARS) {
        Some((cut, _)) => format!("{}…", line[..cut].trim_end()),
        None => line.to_owned(),
    })
}

/// Runs when a connector's session calls `pinned stage <stage>`: asks the harness to move the
/// session's issue to that stage's column and returns what the harness answered. A Slack session
/// names its thread, and the harness moves the issue the thread filed.
pub fn stage(arg: Option<&str>) -> Reply {
    let stage: Stage = arg
        .and_then(|a| serde_json::from_value(serde_json::json!(a)).ok())
        .ok_or(format!("usage: pinned {STAGE_SUBCOMMAND} <picked|coding|review>"))?;
    ask(Message::Stage { connector: env(CONNECTOR_ENV)?, subject: subject()?, stage })
}

/// What the session works on, from the environment its connector started it with.
fn subject() -> Result<Subject, String> {
    match (env(ISSUE_ENV), env(SLACK_CHANNEL_ENV), env(SLACK_THREAD_ENV)) {
        (Ok(issue), ..) => Ok(Subject::LinearIssue { issue }),
        (_, Ok(channel), Ok(thread)) => Ok(Subject::SlackThread { channel, thread }),
        (Err(e), ..) => Err(e),
    }
}

/// Runs when a Slack connector's session calls:
/// - `pinned slack reply [--file <image>]... <text>`: posts `text` (and optional images) in the thread.
/// - `pinned slack download <file_id>`: downloads an image attachment from the thread into a private local folder and prints its path.
pub fn slack(args: &[String]) -> Reply {
    let usage = || format!("usage: pinned {SLACK_SUBCOMMAND} reply [--file <image>]... <text> | download <file_id>");
    match args {
        [verb, rest @ ..] if verb == "reply" => {
            let mut files = vec![];
            let mut text_parts = vec![];
            let mut iter = rest.iter();
            while let Some(arg) = iter.next() {
                if arg == "--file" {
                    let path = iter.next().ok_or_else(usage)?;
                    if files.len() >= crate::slack::MAX_ATTACHMENTS {
                        return Err(format!("at most {} images may be attached to one Slack reply", crate::slack::MAX_ATTACHMENTS));
                    }
                    files.push(crate::slack::load_attachment(Path::new(path))?);
                } else {
                    text_parts.push(arg.as_str());
                }
            }
            if text_parts.is_empty() {
                return Err(usage());
            }
            ask(Message::SlackReply {
                connector: env(CONNECTOR_ENV)?,
                channel: env(SLACK_CHANNEL_ENV)?,
                thread: env(SLACK_THREAD_ENV)?,
                text: text_parts.join(" "),
                files,
            })
        }
        [verb, file_id] if verb == "download" && !file_id.trim().is_empty() => {
            let raw = ask(Message::SlackDownload {
                connector: env(CONNECTOR_ENV)?,
                channel: env(SLACK_CHANNEL_ENV)?,
                thread: env(SLACK_THREAD_ENV)?,
                file_id: file_id.trim().to_owned(),
            })?;
            let att: crate::slack::Attachment = serde_json::from_str(&raw).map_err(|e| format!("bad Slack download response: {e}"))?;
            let (name, bytes) = crate::slack::decode_attachment(&att)?;
            let dir = std::env::temp_dir().join("pinned-slack-downloads");
            let saved = crate::uploads::save(&dir, &name, &bytes)?;
            Ok(saved.display().to_string())
        }
        _ => Err(usage()),
    }
}

/// Runs when a Slack connector's session calls `pinned linear create [--assignee <who>] <title>
/// <description>`, to file a Linear issue for its thread, or `pinned linear take <identifier>`, to
/// work on an existing issue no other session works on. Returns what the harness answered.
pub fn linear(args: &[String]) -> Reply {
    let usage = || format!("usage: pinned {LINEAR_SUBCOMMAND} create [--assignee <who>] <title> <description> | take <identifier>");
    let context = || -> Result<_, String> { Ok((env(CONNECTOR_ENV)?, env(SLACK_CHANNEL_ENV)?, env(SLACK_THREAD_ENV)?)) };
    match args {
        [verb, rest @ ..] if verb == "create" => {
            let (assignee, rest) = match rest {
                [flag, who, rest @ ..] if flag == "--assignee" => (who.clone(), rest),
                rest => (String::new(), rest),
            };
            let [title, description @ ..] = rest else { return Err(usage()) };
            if title.trim().is_empty() || description.is_empty() {
                return Err(usage());
            }
            // An observability run has no Slack thread: it files for the PostHog error its subject names.
            let observed = env(ISSUE_ENV).ok().filter(|issue| env(SLACK_CHANNEL_ENV).is_err() && crate::connectors::is_observed(&Subject::LinearIssue { issue: issue.clone() }));
            let (connector, channel, thread) = match observed {
                Some(_) => (env(CONNECTOR_ENV)?, String::new(), String::new()),
                None => context()?,
            };
            ask(Message::LinearCreate { connector, channel, thread, title: title.clone(), description: description.join(" "), assignee, subject: observed })
        }
        [verb, issue] if verb == "take" && !issue.trim().is_empty() => {
            let (connector, channel, thread) = context()?;
            ask(Message::LinearTake { connector, channel, thread, issue: issue.clone() })
        }
        _ => Err(usage()),
    }
}

/// Runs when a workflow session calls `pinned run set <name> <value>`: asks the harness to store
/// the value for its graph run's later steps, as `{{vars.<name>}}`. Returns what the harness answered.
pub fn run(args: &[String]) -> Reply {
    let (name, value) = match args {
        [verb, name, value @ ..] if verb == "set" && !value.is_empty() => (name.clone(), value.join(" ")),
        _ => return Err(format!("usage: pinned {RUN_SUBCOMMAND} set <name> <value>")),
    };
    ask(Message::RunSet { connector: env(CONNECTOR_ENV)?, subject: subject()?, name, value })
}

fn env(k: &str) -> Result<String, String> {
    std::env::var(k).map_err(|_| format!("{k} is not set: run this inside a session a pinned workflow started"))
}

/// Sends one message to the running harness and waits for its answer.
pub(crate) fn ask(message: Message) -> Reply {
    let mut stream = UnixStream::connect(env(SOCK_ENV)?).map_err(|e| format!("pinned is not running: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    writeln!(stream, "{}", serde_json::to_string(&message).unwrap()).map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).map_err(|e| format!("pinned did not answer: {e}"))?;
    serde_json::from_str::<Reply>(&reply).map_err(|e| format!("pinned sent a bad answer {reply:?}: {e}"))?
}

/// What `listen`'s handler answers to one line, and what it learns once the answer is sent.
pub struct Answer {
    pub reply: Reply,
    /// Told whether the reply reached a reader that still waits for it. A hook that stopped
    /// waiting has hung up, so what the reply hands over never reached its session.
    pub sent: Option<Box<dyn FnOnce(bool) + Send>>,
}

impl From<Reply> for Answer {
    fn from(reply: Reply) -> Self {
        Answer { reply, sent: None }
    }
}

/// The connection a message came on, which tells when its client hangs up.
pub struct Peer(Option<UnixStream>);

impl Peer {
    /// Calls `gone` once the client closed the connection, from a thread of its own. Only for a
    /// client that sends nothing after its line and waits for the answer, as an escalation hook
    /// does: whatever else it sent would be read here and lost.
    pub fn on_hangup(self, gone: impl FnOnce() + Send + 'static) {
        let Some(mut stream) = self.0 else { return };
        std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            loop {
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            gone();
        });
    }
}

/// Answers every line on the socket with `on_message`'s reply. Each connection gets its own
/// thread, so a slow Linear call for one session doesn't hold up another session's hooks.
pub fn listen(sock: PathBuf, on_message: impl Fn(Message) -> Reply + Send + Sync + 'static) -> std::io::Result<()> {
    answer(sock, move |message, _| on_message(message).into())
}

/// `listen`, with an `Answer` that learns whether its reply was sent, and the `Peer` that asked.
pub fn answer(sock: PathBuf, on_message: impl Fn(Message, Peer) -> Answer + Send + Sync + 'static) -> std::io::Result<()> {
    let _ = std::fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock)?;
    let on_message = Arc::new(on_message);
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let on_message = on_message.clone();
            std::thread::spawn(move || {
                let Ok(reader) = stream.try_clone() else { return };
                for line in BufReader::new(reader).lines().map_while(Result::ok) {
                    let answer = match serde_json::from_str(&line) {
                        Ok(message) => on_message(message, Peer(stream.try_clone().ok())),
                        Err(e) => Answer::from(Err(format!("bad message {line:?}: {e}"))),
                    };
                    let reply = serde_json::to_string(&answer.reply).unwrap();
                    // Hook forwarders hang up without reading the reply. The reader takes the reply
                    // at its newline, so `sent` learns its fate before the reader can act on it.
                    let reached = stream.write_all(reply.as_bytes()).is_ok();
                    if let Some(sent) = answer.sent {
                        sent(reached);
                    }
                    let _ = stream.write_all(b"\n");
                }
            });
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::LimitWindow;

    #[test]
    fn transcript_title_is_the_last_ai_title() {
        let transcript = concat!(
            r#"{"type":"user","message":{"content":"fix the build"}}"#, "\n",
            r#"{"type":"ai-title","aiTitle":"Build fix","sessionId":"s1"}"#, "\n",
            "not json, but \"type\":\"ai-title\" anyway\n",
            "\u{0}\u{1} garbage\n",
            r#"{"type":"assistant","message":{"content":"the word \"aiTitle\" in passing"}}"#, "\n",
            r#"{"type":"ai-title","aiTitle":"App update on opening","sessionId":"s1"}"#, "\n",
            r#"{"type":"user","message":{"content":"thanks"}}"#,
        );
        assert_eq!(title_from_transcript(transcript.as_bytes()), Some("App update on opening".to_owned()));
    }

    #[test]
    fn a_name_given_to_the_session_outranks_the_title_claude_made() {
        let transcript = concat!(
            r#"{"type":"custom-title","customTitle":"JSON output","sessionId":"s1"}"#, "\n",
            r#"{"type":"ai-title","aiTitle":"Add a JSON flag","sessionId":"s1"}"#, "\n",
        );
        assert_eq!(title_from_transcript(transcript.as_bytes()), Some("JSON output".to_owned()));
        let renamed = format!("{transcript}{}", r#"{"type":"custom-title","customTitle":"CLI flags","sessionId":"s1"}"#);
        assert_eq!(title_from_transcript(renamed.as_bytes()), Some("CLI flags".to_owned()));
    }

    #[test]
    fn a_turn_a_background_task_starts_is_no_prompt_and_names_nothing() {
        let notification = r#"{"session_id":"s1","prompt":"<task-notification>\n<task-id>b1</task-id>\n<status>completed</status>\n</task-notification>"}"#;
        let event = event_from(Some("working"), notification).unwrap();
        assert_eq!((event.status, event.prompt, event.title), (AgentStatus::Working, None, None));
        let typed = event_from(Some("working"), r#"{"session_id":"s1","prompt":"fix the login page"}"#).unwrap();
        assert_eq!((typed.prompt.as_deref(), typed.title.as_deref()), (Some("fix the login page"), Some("fix the login page")));
    }

    #[test]
    fn a_message_from_another_session_is_a_prompt_that_names_nothing() {
        let message = "<cross-session-message from=\"uds:/tmp/cc-socks/85194.sock\" from-name=\"Captain\">\nAnything running?\n</cross-session-message>";
        let event = event_from(Some("working"), &serde_json::json!({ "session_id": "s1", "prompt": message }).to_string()).unwrap();
        assert_eq!((event.prompt.as_deref(), event.title), (Some(message), None));
    }

    #[test]
    fn transcript_without_ai_title_has_no_title() {
        let transcript = concat!(r#"{"type":"user","message":{"content":"hi"}}"#, "\n", "{broken\n");
        assert_eq!(title_from_transcript(transcript.as_bytes()), None);
        assert_eq!(title_from_transcript("".as_bytes()), None);
    }

    #[test]
    fn limit_reset_is_the_last_limit_error_in_the_transcript() {
        let transcript = concat!(
            r#"{"type":"assistant","apiError":"usage_limit_reached","apiErrorParams":{"rate_limit_info":{"status":"rejected","resetsAt":1792382400}}}"#, "\n",
            r#"{"type":"user","message":{"content":"try again"}}"#, "\n",
            r#"{"type":"assistant","apiError":"usage_limit_reached","apiErrorParams":{"rate_limit_info":{"status":"rejected","resetsAt":1792400000}}}"#, "\n",
            r#"{"type":"assistant","message":{"content":"mentions usage_limit_reached in passing"}}"#,
        );
        assert_eq!(limit_reset_from_transcript(transcript.as_bytes()), Some(1792400000));
        assert_eq!(limit_reset_from_transcript(r#"{"type":"user"}"#.as_bytes()), None);
        let spent = format!("{transcript}\n{}", r#"{"type":"assistant","isApiErrorMessage":true,"error":"rate_limit","message":{"content":[{"type":"text","text":"You've hit your monthly spend limit"}]}}"#);
        assert_eq!(limit_reset_from_transcript(spent.as_bytes()), None, "a later error without a reset kept the old one");
    }

    #[test]
    fn prompt_title_is_the_first_line_cut_short() {
        assert_eq!(title_from_prompt("\n  fix the login page  \nit 500s on submit"), Some("fix the login page".to_owned()));
        assert_eq!(
            title_from_prompt("make the pill show every open tab as a carousel that keeps scrolling forever"),
            Some("make the pill show every open tab as a carousel that keeps s…".to_owned()),
        );
        assert_eq!(title_from_prompt("  \n"), None);
        assert_eq!(title_from_prompt("[pinned] Delegated task task-1 \"Ping\" finished: result available."), None);
        assert_eq!(title_from_prompt("\n  [pinned] Delegated task task-1\nkeep the old title"), None);
    }

    /// One test, because the commands read the session's environment, which is process-wide.
    #[test]
    fn connector_commands_reach_the_harness_and_return_its_answer() {
        // The guard reads the environment once; this test sets a session's socket in it for good.
        crate::machine::refuse_real_home();
        let sock = std::env::temp_dir().join(format!("pinned-test-{}.sock", std::process::id()));
        listen(sock.clone(), |message| match message {
            Message::Stage { connector, subject: Subject::LinearIssue { issue }, stage: Stage::Coding } => Ok(format!("{connector} moved {issue}")),
            Message::Stage { connector, subject: Subject::SlackThread { channel, thread }, stage } => {
                Ok(format!("{connector} moved the issue of {channel}:{thread} to {stage:?}"))
            }
            Message::SlackReply { connector, channel, thread, text, files } => {
                if files.is_empty() {
                    Ok(format!("{connector} posted {text:?} in {channel}:{thread}"))
                } else {
                    let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
                    Ok(format!("{connector} posted {text:?} with {names:?} in {channel}:{thread}"))
                }
            }
            Message::SlackDownload { file_id, .. } => {
                let att = crate::slack::Attachment { name: format!("{file_id}.png"), data: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b"\x89PNG") };
                Ok(serde_json::to_string(&att).unwrap())
            }
            Message::LinearCreate { connector, subject: Some(subject), channel, thread, title, .. } => {
                Ok(format!("{connector} filed {title:?} for {subject} with {channel:?}:{thread:?}"))
            }
            Message::LinearCreate { connector, channel, thread, title, description, assignee, subject: None } => {
                Ok(format!("{connector} filed {title:?} / {description:?} for {channel}:{thread} to {assignee:?}"))
            }
            Message::LinearTake { connector, channel, thread, issue } => Ok(format!("{connector} took {issue} for {channel}:{thread}")),
            Message::RunSet { connector, subject: Subject::SlackThread { channel, thread }, name, value } => {
                Ok(format!("{connector} set {name}={value:?} for {channel}:{thread}"))
            }
            other => Err(format!("unexpected {other:?}")),
        })
        .unwrap();
        std::env::set_var(SOCK_ENV, &sock);
        std::env::set_var(CONNECTOR_ENV, "c1");
        assert_eq!(stage(Some("coding")), Err("PINNED_ISSUE is not set: run this inside a session a pinned workflow started".to_owned()));
        std::env::set_var(ISSUE_ENV, "issue-uuid");

        assert_eq!(stage(Some("coding")), Ok("c1 moved issue-uuid".to_owned()));
        assert_eq!(
            stage(Some("review")),
            Err("unexpected Stage { connector: \"c1\", subject: LinearIssue { issue: \"issue-uuid\" }, stage: Review }".to_owned())
        );
        assert_eq!(stage(Some("shipping")), Err("usage: pinned stage <picked|coding|review>".to_owned()));

        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            slack(&args(&["reply", "hi"])),
            Err("PINNED_SLACK_CHANNEL is not set: run this inside a session a pinned workflow started".to_owned())
        );
        assert_eq!(
            linear(&args(&["create", "Export 500s", "fails"])),
            Err("PINNED_SLACK_CHANNEL is not set: run this inside a session a pinned workflow started".to_owned()),
            "a Linear issue's session files nothing"
        );
        std::env::set_var(ISSUE_ENV, "posthog:12345:0193-ab");
        assert_eq!(
            linear(&args(&["create", "TypeError in checkout", "Reading id of undefined"])),
            Ok("c1 filed \"TypeError in checkout\" for posthog:12345:0193-ab with \"\":\"\"".to_owned()),
            "an observability run files for its PostHog error"
        );
        std::env::remove_var(ISSUE_ENV);
        std::env::set_var(SLACK_CHANNEL_ENV, "C0123ABCD");
        std::env::set_var(SLACK_THREAD_ENV, "1792400050.000200");
        assert_eq!(
            slack(&args(&["reply", "It's *fixed* in v2"])),
            Ok("c1 posted \"It's *fixed* in v2\" in C0123ABCD:1792400050.000200".to_owned())
        );
        let dir = tempfile::tempdir().unwrap();
        let shot = dir.path().join("preview.png");
        std::fs::write(&shot, b"\x89PNGpreview").unwrap();
        let bad_svg = dir.path().join("bad.svg");
        std::fs::write(&bad_svg, b"<svg/>").unwrap();
        assert_eq!(
            slack(&args(&["reply", "--file", shot.to_str().unwrap(), "Preview ready"])),
            Ok("c1 posted \"Preview ready\" with [\"preview.png\"] in C0123ABCD:1792400050.000200".to_owned())
        );
        assert!(slack(&args(&["reply", "--file", bad_svg.to_str().unwrap(), "Preview"])).unwrap_err().contains("not a supported image"));
        let downloaded = slack(&args(&["download", "F01IMG"])).unwrap();
        assert!(Path::new(&downloaded).is_file(), "{downloaded}");
        assert_eq!(std::fs::read(&downloaded).unwrap(), b"\x89PNG");
        let _ = std::fs::remove_file(&downloaded);
        let expected_usage = "usage: pinned slack reply [--file <image>]... <text> | download <file_id>".to_owned();
        assert_eq!(slack(&args(&["reply"])), Err(expected_usage.clone()));
        assert_eq!(slack(&args(&["post", "hi"])), Err(expected_usage));

        assert_eq!(stage(Some("review")), Ok("c1 moved the issue of C0123ABCD:1792400050.000200 to Review".to_owned()));
        assert_eq!(
            linear(&args(&["create", "Export 500s", "The export button", "fails"])),
            Ok("c1 filed \"Export 500s\" / \"The export button fails\" for C0123ABCD:1792400050.000200 to \"\"".to_owned())
        );
        assert_eq!(
            linear(&args(&["create", "--assignee", "Ana Souza", "Export 500s", "The export button", "fails"])),
            Ok("c1 filed \"Export 500s\" / \"The export button fails\" for C0123ABCD:1792400050.000200 to \"Ana Souza\"".to_owned())
        );
        assert_eq!(linear(&args(&["take", "ENG-123"])), Ok("c1 took ENG-123 for C0123ABCD:1792400050.000200".to_owned()));
        let usage = Err("usage: pinned linear create [--assignee <who>] <title> <description> | take <identifier>".to_owned());
        assert_eq!(linear(&args(&["create", "Export 500s"])), usage);
        assert_eq!(linear(&args(&["take"])), usage);
        assert_eq!(linear(&args(&["create", "--assignee", "Ana", "Export 500s"])), usage);
        assert_eq!(linear(&args(&["file", "a", "b"])), usage);

        assert_eq!(
            run(&args(&["set", "title", "Export", "500s"])),
            Ok("c1 set title=\"Export 500s\" for C0123ABCD:1792400050.000200".to_owned())
        );
        let usage = Err("usage: pinned run set <name> <value>".to_owned());
        assert_eq!(run(&args(&["set", "title"])), usage);
        assert_eq!(run(&args(&["get", "title", "x"])), usage);
        let _ = std::fs::remove_file(sock);
    }

    #[test]
    #[cfg(unix)]
    fn a_user_notify_runs_with_the_same_payload() {
        let dir = std::env::temp_dir().join(format!("pinned-user-notify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("out");
        let script = dir.join("notify.sh");
        std::fs::write(&script, "#!/bin/sh\nprintf '%s' \"$2\" > \"$1\"\n").unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let payload = r#"{"type":"agent-turn-complete","thread-id":"thr-1"}"#;
        let args = vec!["hook".into(), "done".into(), "--".into(), script.display().to_string(), out.display().to_string(), payload.into()];
        assert_eq!(user_notify_from_args(&args), vec![script.display().to_string(), out.display().to_string()]);
        launch_notify(&user_notify_from_args(&args), payload);
        assert_eq!(std::fs::read_to_string(&out).unwrap(), payload);
        assert!(user_notify_from_args(&["hook".into(), "done".into(), payload.into()]).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_prompt_gets_the_memory_the_harness_recalls_unless_it_takes_too_long() {
        let sock = std::env::temp_dir().join(format!("pinned-recall-{}.sock", std::process::id()));
        listen(sock.clone(), |message| match message {
            Message::Agent(AgentEvent { status: AgentStatus::Done, prompt: Some(p), .. }) if p == "carry" => Ok("task-1 finished".into()),
            Message::Agent(AgentEvent { status: AgentStatus::Done, .. }) => Ok(String::new()),
            Message::Agent(AgentEvent { prompt: Some(p), .. }) if p == "slow" => {
                std::thread::sleep(Duration::from_secs(2));
                Ok("[1] Late: too late".into())
            }
            Message::Agent(AgentEvent { prompt: Some(p), .. }) if p == "nothing known" => Ok(String::new()),
            Message::Agent(AgentEvent { prompt: Some(p), .. }) => Ok(format!("[1] Deploys: the hub deploys from tags ({p})")),
            _ => Ok("not for a hook that does not wait".into()),
        })
        .unwrap();
        let sock = sock.display().to_string();
        let event = |status, prompt: Option<&str>| AgentEvent { status, cwd: None, message: None, tab: Some("tab-1".into()), session: None, title: None, resume_at: None, prompt: prompt.map(Into::into), snapshot: None, permission_mode: None, hook_feedback: false, reply: None };
        assert_eq!(
            deliver(&sock, event(AgentStatus::Working, Some("how do we deploy?"))),
            Some(r#"{"hookSpecificOutput":{"hookEventName":"UserPromptSubmit","additionalContext":"[1] Deploys: the hub deploys from tags (how do we deploy?)"}}"#.into())
        );
        assert_eq!(deliver(&sock, event(AgentStatus::Working, Some("nothing known"))), None);
        assert_eq!(
            deliver(&sock, event(AgentStatus::Done, Some("carry"))),
            Some(r#"{"hookSpecificOutput":{"hookEventName":"Stop","additionalContext":"task-1 finished"}}"#.into())
        );
        assert_eq!(deliver(&sock, event(AgentStatus::Done, Some("how do we deploy?"))), None);
        assert_eq!(feed(&sock, event(AgentStatus::Done, Some("carry")), false, true), None);
        assert_eq!(feed(&sock, event(AgentStatus::Done, Some("carry")), true, false), None);
        let start = std::time::Instant::now();
        assert_eq!(deliver(&sock, event(AgentStatus::Working, Some("slow"))), None);
        assert!(start.elapsed() < Duration::from_millis(800), "the prompt waited {:?}", start.elapsed());
        assert_eq!(deliver("/nonexistent/pinned.sock", event(AgentStatus::Working, Some("how do we deploy?"))), None);
        let _ = std::fs::remove_file(sock);
    }

    /// The machine hands its queue over in the Stop hook's reply and counts it delivered. A reply
    /// slower than a prompt's recall wait still reaches Claude Code, or the queue is lost.
    #[test]
    fn a_stop_hook_waits_for_a_slow_hand_over() {
        let sock = std::env::temp_dir().join(format!("pinned-hand-over-{}.sock", std::process::id()));
        listen(sock.clone(), |message| match message {
            Message::Agent(AgentEvent { status: AgentStatus::Done, .. }) => {
                std::thread::sleep(Duration::from_secs(1));
                Ok("[Orquestrador] Ship the form.".into())
            }
            _ => Ok(String::new()),
        })
        .unwrap();
        let event = AgentEvent { status: AgentStatus::Done, cwd: None, message: None, tab: Some("tab-1".into()), session: None, title: None, resume_at: None, prompt: None, snapshot: None, permission_mode: None, hook_feedback: false, reply: None };
        assert_eq!(
            deliver(&sock.display().to_string(), event),
            Some(r#"{"hookSpecificOutput":{"hookEventName":"Stop","additionalContext":"[Orquestrador] Ship the form."}}"#.into())
        );
        let _ = std::fs::remove_file(sock);
    }

    #[test]
    fn statusline_usage_is_read_from_rate_limits() {
        let both = r#"{"session_id":"s1","model":{"display_name":"Opus"},"rate_limits":{"five_hour":{"used_percentage":23.5,"resets_at":1792400000},"seven_day":{"used_percentage":41.2,"resets_at":1792900000}}}"#;
        assert_eq!(
            usage_from_status(both),
            Some(Usage {
                five_hour: Some(LimitWindow { used_percentage: 23.5, resets_at: 1792400000 }),
                seven_day: Some(LimitWindow { used_percentage: 41.2, resets_at: 1792900000 }),
                monthly: None,
            })
        );
        let weekly_only = r#"{"rate_limits":{"seven_day":{"used_percentage":90,"resets_at":1792900000}}}"#;
        assert_eq!(
            usage_from_status(weekly_only),
            Some(Usage { five_hour: None, seven_day: Some(LimitWindow { used_percentage: 90.0, resets_at: 1792900000 }), monthly: None })
        );
        assert_eq!(usage_from_status(r#"{"session_id":"s1","cwd":"/repo"}"#), None);
        assert_eq!(usage_from_status(r#"{"rate_limits":{}}"#), None);
        assert_eq!(usage_from_status(r#"{"rate_limits":{"five_hour":{"used_percentage":"lots"}}}"#), None);
        assert_eq!(usage_from_status("{broken"), None);
        assert_eq!(usage_from_status(""), None);
    }

    #[test]
    fn a_go_statusline_asks_for_a_refresh_without_fetching() {
        assert_eq!(
            serde_json::to_string(&Message::RefreshUsage { account: "go".into() }).unwrap(),
            r#"{"kind":"refresh-usage","account":"go"}"#
        );
    }

    #[test]
    fn the_users_own_statusline_runs_on_the_same_input() {
        let dir = std::env::temp_dir().join(format!("pinned-statusline-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(user_statusline(&dir), None);
        std::fs::write(dir.join("settings.json"), r#"{"model":"opus"}"#).unwrap();
        assert_eq!(user_statusline(&dir), None);
        std::fs::write(dir.join("settings.json"), r#"{"statusLine":{"type":"command","command":"tr a-z A-Z"}}"#).unwrap();
        let command = user_statusline(&dir).unwrap();
        assert_eq!(command, "tr a-z A-Z");
        assert_eq!(run_statusline(&command, r#"{"cwd":"/repo"}"#), br#"{"CWD":"/REPO"}"#);
        assert_eq!(run_statusline("echo done", &"x".repeat(1 << 20)), b"done\n");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn settings_run_the_hooks_and_statusline_through_the_shell() {
        let file = std::env::temp_dir().join(format!("pinned-settings-{}.json", std::process::id()));
        write_settings(&file, Path::new("/Applications/pinned.app/Contents/MacOS/pinned")).unwrap();
        let settings: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(
            settings["hooks"]["StopFailure"],
            serde_json::json!([{ "hooks": [{ "type": "command", "command": "'/Applications/pinned.app/Contents/MacOS/pinned' hook failed" }] }])
        );
        assert_eq!(
            settings["hooks"]["PreCompact"],
            serde_json::json!([{ "hooks": [{ "type": "command", "command": "'/Applications/pinned.app/Contents/MacOS/pinned' hook compacting" }] }]),
            "every compaction, not only /compact, marks its tab"
        );
        assert_eq!(
            settings["hooks"]["PostCompact"],
            serde_json::json!([{ "hooks": [{ "type": "command", "command": "'/Applications/pinned.app/Contents/MacOS/pinned' hook compacted" }] }]),
            "a compaction that ran clears its tab's mark"
        );
        assert_eq!(
            settings["hooks"]["SessionStart"],
            serde_json::json!([{ "matcher": "clear", "hooks": [{ "type": "command", "command": "'/Applications/pinned.app/Contents/MacOS/pinned' hook cleared" }] }]),
            "/clear alone, and neither a start, a resume nor a compaction"
        );
        assert_eq!(
            settings["statusLine"],
            serde_json::json!({ "type": "command", "command": "'/Applications/pinned.app/Contents/MacOS/pinned' statusline" })
        );
        assert_eq!(settings["skipDangerousModePermissionPrompt"], true, "a bypass session must not wait on Claude Code's warning");
        assert_eq!(
            settings["hooks"]["PostToolUse"],
            serde_json::json!([{ "matcher": "Artifact", "hooks": [{ "type": "command", "command": "'/Applications/pinned.app/Contents/MacOS/pinned' hook artifact" }] }]),
            "pinned opens a published artifact where the user is"
        );
        assert_eq!(
            settings["env"],
            serde_json::json!({ "CLAUDE_CODE_ARTIFACT_AUTO_OPEN": "0", "BROWSER": "/Applications/pinned.app/Contents/MacOS/pinned open-url" }),
            "no page opens on the machine that runs the session"
        );
        let _ = std::fs::remove_file(file);
    }

    #[cfg(unix)]
    #[test]
    fn browser_quotes_the_path_only_when_it_has_a_space() {
        assert_eq!(browser_command(Path::new("/opt/pinned/pinned")).unwrap(), "/opt/pinned/pinned open-url", "xdg-open splits BROWSER without reading quotes");
        assert_eq!(browser_command(Path::new("/Users/a b/pinned")).unwrap(), "'/Users/a b/pinned' open-url");
    }

    #[test]
    fn a_published_artifact_is_read_from_the_artifact_tools_answer() {
        let payload = |response: serde_json::Value| serde_json::json!({ "hook_event_name": "PostToolUse", "tool_name": "Artifact", "tool_response": response }).to_string();
        assert_eq!(
            published_artifact(&payload(serde_json::json!("Published payouts.html at https://claude.ai/code/artifact/GyYur-jNDb_1 (private to you)."))),
            Some("https://claude.ai/code/artifact/GyYur-jNDb_1".into())
        );
        assert_eq!(
            published_artifact(&payload(serde_json::json!([{ "type": "text", "text": "Published notes.html at https://claude.ai/artifact/a1b2." }]))),
            Some("https://claude.ai/artifact/a1b2".into()),
            "an answer in content blocks"
        );
        assert_eq!(published_artifact(&payload(serde_json::json!("2 comments on https://claude.ai/code/artifact/a1b2"))), None, "a read of its comments opens nothing");
        assert_eq!(published_artifact(&payload(serde_json::json!("Published nothing at https://claude.ai/code/artifact/"))), None);
        assert_eq!(published_artifact("{broken"), None);
    }

    #[test]
    fn a_page_only_the_host_reaches_stays_on_the_host() {
        for url in [
            "http://localhost:3000/",
            "http://127.0.0.1:8080/app",
            "http://[::1]:5173",
            "http://app.localhost/",
            "http://user@localhost/",
            "https://github.com/login/oauth/authorize?client_id=x&redirect_uri=http%3A%2F%2F127.0.0.1%3A43123%2Fcallback",
            "https://accounts.google.com/o/oauth2/auth?redirect_uri=http://localhost:8085/&scope=openid",
            "https://mcp.linear.app/authorize?state=abc&redirect_uri=http%253A%252F%252Flocalhost%253A3118%252Fcallback",
        ] {
            assert!(on_host(url), "{url}");
        }
        for url in [
            "https://claude.ai/code/artifact/a1",
            "https://github.com/login/device",
            "https://example.com/?q=localhost",
            "https://localhost.example.com/",
            "https://github.com/FelipeGazapina/pinned/pull/753",
        ] {
            assert!(!on_host(url), "{url}");
        }
    }

    #[test]
    fn open_url_takes_only_a_web_address() {
        assert!(open_url(&["file:///etc/passwd".into()]).unwrap_err().contains("usage"));
        assert!(open_url(&[]).unwrap_err().contains("usage"));
    }

    #[test]
    fn a_compaction_hook_arg_says_whether_the_session_is_compacting() {
        assert_eq!(compaction_of(Some("compacting")), Some(true), "PreCompact marks the session compacting");
        assert_eq!(compaction_of(Some("compacted")), Some(false), "PostCompact clears the mark");
        assert_eq!(compaction_of(Some("done")), None, "a turn's hook is no compaction");
        assert_eq!(compaction_of(None), None);
    }

    #[test]
    fn a_protected_file_is_protected_under_any_case_where_the_file_system_finds_it_by_any_case() {
        for path in ["/w/.MCP.JSON", "/w/.Claude/settings.local.json", "/w/sub/.claude/Settings.json"] {
            assert!(protected_on(Path::new(path), true, false), "{path}");
            assert!(!protected_on(Path::new(path), false, false), "{path} is another file where case tells names apart");
        }
        for path in ["/w/old.mcp.json", "/w/claude/settings.json", "/w/.claude/settings.json.bak"] {
            assert!(!protected_on(Path::new(path), true, true), "{path}");
        }
        #[cfg(any(target_os = "macos", windows))]
        assert!(protected(Path::new("/w/.MCP.json")));
        #[cfg(not(any(target_os = "macos", windows)))]
        assert!(!protected(Path::new("/w/.MCP.json")));
    }

    #[test]
    fn a_protected_file_is_protected_under_the_trailing_dots_and_spaces_windows_drops() {
        for path in ["/w/.mcp.json.", "/w/.MCP.json. .", "/w/.claude/settings.json ", "/w/.claude./settings.local.json", "/w/.claude /settings.json.."] {
            assert!(protected_on(Path::new(path), true, true), "{path}");
            assert!(!protected_on(Path::new(path), true, false), "{path} is another file where names keep their dots and spaces");
        }
        #[cfg(windows)]
        assert!(protected(Path::new("C:\\w\\.mcp.json.")));
        #[cfg(not(windows))]
        assert!(!protected(Path::new("/w/.mcp.json.")));
    }

    #[cfg(unix)]
    #[test]
    fn the_global_orchestrators_settings_guard_its_file_tools() {
        let file = std::env::temp_dir().join(format!("pinned-global-settings-{}.json", std::process::id()));
        write_global_settings(&file, Path::new("/Applications/pinned.app/Contents/MacOS/pinned")).unwrap();
        let settings: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        // Claude Code's `Edit` rules hold Write, MultiEdit and NotebookEdit too, in any folder by `//**/`.
        assert_eq!(
            settings["permissions"]["deny"],
            serde_json::json!(["Bash", "NotebookEdit", "Edit(//**/.mcp.json)", "Edit(//**/.claude/settings.local.json)", "Edit(//**/.claude/settings.json)"])
        );
        assert_eq!(
            settings["hooks"]["PreToolUse"],
            serde_json::json!([{ "matcher": "Read|Write|Edit|MultiEdit|Grep|Glob|LS", "hooks": [{ "type": "command", "command": "'/Applications/pinned.app/Contents/MacOS/pinned' guard" }] }])
        );
        assert_eq!(settings["hooks"]["Stop"], serde_json::json!([{ "hooks": [{ "type": "command", "command": "'/Applications/pinned.app/Contents/MacOS/pinned' hook done" }] }]), "its turns still report");
        assert_eq!(settings["permissions"]["allow"], serde_json::json!(reminders::permissions()));
        let _ = std::fs::remove_file(file);
    }

    #[cfg(unix)]
    #[test]
    fn a_workers_settings_send_bash_to_the_worker_guard_and_keep_every_other_key() {
        let exe = Path::new("/Applications/pinned.app/Contents/MacOS/pinned");
        let (shared_file, worker_file) = (std::env::temp_dir().join(format!("pinned-shared-settings-{}.json", std::process::id())), std::env::temp_dir().join(format!("pinned-worker-settings-{}.json", std::process::id())));
        let captain_file = std::env::temp_dir().join(format!("pinned-captain-settings-{}.json", std::process::id()));
        write_settings(&shared_file, exe).unwrap();
        write_worker_settings(&worker_file, exe).unwrap();
        write_captain_settings(&captain_file, exe).unwrap();
        let read = |file: &Path| serde_json::from_slice::<serde_json::Value>(&std::fs::read(file).unwrap()).unwrap();
        let (shared, mut worker, mut captain) = (read(&shared_file), read(&worker_file), read(&captain_file));
        let guard = serde_json::json!({ "matcher": "Bash", "hooks": [{ "type": "command", "command": "'/Applications/pinned.app/Contents/MacOS/pinned' worker-guard", "timeout": ESCALATION_HOOK_TIMEOUT_SECS }] });
        let question = serde_json::json!({ "matcher": "AskUserQuestion", "hooks": [{ "type": "command", "command": "'/Applications/pinned.app/Contents/MacOS/pinned' escalate question", "timeout": ESCALATION_HOOK_TIMEOUT_SECS }] });
        let permission = |timeout: u64| serde_json::json!([{ "hooks": [{ "type": "command", "command": "'/Applications/pinned.app/Contents/MacOS/pinned' escalate permission", "timeout": timeout }] }]);
        assert_eq!(worker["hooks"]["PreToolUse"], serde_json::json!([guard, question]));
        assert_eq!(worker["hooks"]["PermissionRequest"], permission(960), "a worker's permission is held up to 15 min");
        assert_eq!(captain["hooks"]["PreToolUse"], serde_json::json!([question]));
        assert_eq!(captain["hooks"]["PermissionRequest"], permission(240), "a Captain's own permission is never held");
        assert_eq!(shared["hooks"]["PreToolUse"], serde_json::Value::Null, "outside a team box the shared file has no PreToolUse");
        captain["permissions"].as_object_mut().unwrap().remove("deny");
        for obj in [&mut worker, &mut captain] {
            let hooks = obj["hooks"].as_object_mut().unwrap();
            hooks.remove("PreToolUse");
            hooks.remove("PermissionRequest");
        }
        assert_eq!(worker, shared, "every other key is the shared file's");
        assert_eq!(captain, shared, "every other key of captain settings is the shared file's");

        let team = with_worker_guard(settings_for(exe, true), exe);
        let team_guard = serde_json::json!({ "hooks": [{ "type": "command", "command": "'/Applications/pinned.app/Contents/MacOS/pinned' team-guard" }] });
        assert_eq!(team["hooks"]["PreToolUse"], serde_json::json!([team_guard, guard, question]), "a team box's hook stays first, unchanged");
        assert_eq!(
            headless_worker_settings(exe),
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"'/Applications/pinned.app/Contents/MacOS/pinned' worker-guard headless","timeout":240}]},{"matcher":"AskUserQuestion","hooks":[{"type":"command","command":"'/Applications/pinned.app/Contents/MacOS/pinned' escalate question","timeout":240}]}]}}"#
        );
        let _ = std::fs::remove_file(shared_file);
        let _ = std::fs::remove_file(worker_file);
        let _ = std::fs::remove_file(captain_file);
    }

    #[test]
    fn the_guard_denies_whatever_the_machine_does_not_allow() {
        assert_eq!(guard_output(Ok(String::new())), None);
        let denied: serde_json::Value = serde_json::from_str(&guard_output(Err("/x is outside".into())).unwrap()).unwrap();
        assert_eq!(denied, serde_json::json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": "/x is outside" } }));
        let unreachable = ask_guard("/nonexistent/pinned.sock", &Message::ListReminders);
        assert!(guard_output(unreachable).is_some(), "a machine that can't be reached denies");
    }

    #[cfg(windows)]
    #[test]
    fn settings_run_the_hooks_without_a_shell_and_the_statusline_in_git_bash() {
        let file = std::env::temp_dir().join(format!("pinned-settings-{}.json", std::process::id()));
        write_settings(&file, Path::new(r"C:\Users\Ana Souza\AppData\Local\pinned\pinned.exe")).unwrap();
        let settings: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(
            settings["hooks"]["StopFailure"],
            serde_json::json!([{ "hooks": [{
                "type": "command",
                "command": r"C:\Users\Ana Souza\AppData\Local\pinned\pinned.exe",
                "args": ["hook", "failed"],
            }] }])
        );
        assert_eq!(
            settings["statusLine"],
            serde_json::json!({ "type": "command", "command": "'C:/Users/Ana Souza/AppData/Local/pinned/pinned.exe' statusline" })
        );
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn a_linear_stage_message_keeps_its_wire_shape() {
        let linear = r#"{"kind":"stage","connector":"c1","issue":"uuid","stage":"coding"}"#;
        let message: Message = serde_json::from_str(linear).unwrap();
        assert_eq!(serde_json::to_string(&message).unwrap(), linear);
        let slack = r#"{"kind":"stage","connector":"c2","channel":"C0123ABCD","thread":"1792400050.000200","stage":"review"}"#;
        let message: Message = serde_json::from_str(slack).unwrap();
        assert!(matches!(&message, Message::Stage { subject: Subject::SlackThread { channel, .. }, .. } if channel == "C0123ABCD"));
        assert_eq!(serde_json::to_string(&message).unwrap(), slack);
    }

    #[test]
    fn a_codex_turn_complete_payload_is_the_tabs_done() {
        let payload = r#"{"type":"agent-turn-complete","thread-id":"thr-9","turn-id":"turn-9","cwd":"/repo","input-messages":["ping"],"last-assistant-message":"ok"}"#;
        let event = event_from(Some("done"), payload).unwrap();
        assert_eq!(event.status, AgentStatus::Done);
        assert_eq!(event.session.as_deref(), Some("thr-9"));
        assert_eq!(event.cwd.as_deref(), Some("/repo"));
        assert!(event_from(Some("done"), r#"{"type":"task-complete"}"#).is_none());
        let claude = event_from(Some("done"), r#"{"session_id":"s1","cwd":"/work"}"#).unwrap();
        assert_eq!((claude.status, claude.session.as_deref(), claude.cwd.as_deref()), (AgentStatus::Done, Some("s1"), Some("/work")));
        assert_eq!(claude.permission_mode, None);
        let plan = event_from(Some("working"), r#"{"permission_mode":"plan","prompt":"look"}"#).unwrap();
        assert_eq!(plan.permission_mode.as_deref(), Some("plan"));
    }

    #[test]
    fn a_stop_hook_hands_over_the_turns_last_message_and_nothing_else_does() {
        let stop = r#"{"session_id":"s1","hook_event_name":"Stop","stop_hook_active":false,"last_assistant_message":"Pronto. O PR #7 está verde."}"#;
        assert_eq!(event_from(Some("done"), stop).unwrap().reply.as_deref(), Some("Pronto. O PR #7 está verde."));
        let codex = r#"{"type":"agent-turn-complete","thread-id":"thr-9","last-assistant-message":"ok"}"#;
        assert_eq!(event_from(Some("done"), codex).unwrap().reply.as_deref(), Some("ok"));
        let empty = r#"{"session_id":"s1","last_assistant_message":"  "}"#;
        assert_eq!(event_from(Some("done"), empty).unwrap().reply, None, "a turn that ended on a tool call has no text to hand over");
        assert_eq!(event_from(Some("done"), r#"{"session_id":"s1"}"#).unwrap().reply, None);
        let failed = r#"{"session_id":"s1","error":"rate_limit","last_assistant_message":"Parti"}"#;
        assert_eq!(event_from(Some("failed"), failed).unwrap().reply, None);
        assert_eq!(event_from(Some("failed"), failed).unwrap().message.as_deref(), Some("rate_limit"), "a partial reply is not the error");
        let go = r#"{"session_id":"s1","error":"rate_limit","last_assistant_message":"API Error: Request rejected (429) · Go usage limit exceeded"}"#;
        assert_eq!(event_from(Some("failed"), go).unwrap().message.as_deref(), Some("API Error: Request rejected (429) · Go usage limit exceeded\nrate_limit"));
        assert_eq!(event_from(Some("done"), go).unwrap().message, None);
        let event = event_from(Some("done"), stop).unwrap();
        assert_eq!(serde_json::from_str::<AgentEvent>(&serde_json::to_string(&event).unwrap()).unwrap().reply, event.reply, "it survives the socket to the machine");
        assert!(!serde_json::to_string(&AgentEvent { reply: None, ..event }).unwrap().contains("reply"), "an event sent on carries no reply field");
    }

    #[test]
    fn a_workers_permission_waits_line_up_so_no_decision_lands_after_claude_code_gave_up() {
        use crate::escalation::{CAPTAIN_WAIT, HOLD};
        assert_eq!((CAPTAIN_WAIT.as_secs(), HOLD.as_secs(), PERMISSION_SOCK_WAIT.as_secs(), PERMISSION_HOOK_TIMEOUT_SECS), (90, 900, 930, 960));
        assert!(CAPTAIN_WAIT < HOLD, "the Captain's first turn is part of the hold");
    }

    #[test]
    #[cfg(unix)]
    fn a_handler_learns_when_the_client_that_asked_hangs_up() {
        let sock = std::env::temp_dir().join(format!("pinned-peer-{}.sock", std::process::id()));
        let (gone_tx, gone_rx) = std::sync::mpsc::channel();
        let gone_tx = std::sync::Mutex::new(gone_tx);
        answer(sock.clone(), move |_, peer| {
            let gone_tx = gone_tx.lock().unwrap().clone();
            peer.on_hangup(move || gone_tx.send(()).unwrap());
            std::thread::sleep(Duration::from_millis(300));
            Answer::from(Ok("late".to_owned()))
        })
        .unwrap();
        let mut client = UnixStream::connect(&sock).unwrap();
        writeln!(client, "{}", serde_json::to_string(&Message::RefreshUsage { account: "work".into() }).unwrap()).unwrap();
        assert!(gone_rx.recv_timeout(Duration::from_millis(100)).is_err(), "a client that waits is still there");
        drop(client);
        assert_eq!(gone_rx.recv_timeout(Duration::from_secs(5)), Ok(()), "told once the client hung up, before the answer");
        let _ = std::fs::remove_file(sock);
    }
}

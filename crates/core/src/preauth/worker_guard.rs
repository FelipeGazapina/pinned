//! `pinned worker-guard`: Claude Code's PreToolUse hook on every Bash call of a worker (#538). A
//! worker tab (`PINNED_ROLE=worker`) loads it from `hooks::WORKER_SETTINGS`, and a headless Claude
//! delegated task from an inline `--settings` that runs it as `worker-guard headless`. Owner
//! threads, Captains, the global Orchestrator and reviewers don't run it. It reads the command
//! against a fixed pattern list, with no model, hub or network call.
//!
//! Three classes are held, checked in this order:
//! 1. a delete outside the worktree, as the never list finds it (the session's scratch folder,
//!    `<claude tmp>/<slug>/<session_id>`, counts as inside);
//! 2. a force-push, as the never list finds it, a branch delete by push included;
//! 3. dropping a database: `dropdb`, or a SQL client named in a command whose text drops a
//!    database, a schema or a table, or truncates one.
//!
//! The rest of the never list (push to main, deploy, release, secrets ...) runs as before.
//!
//! Some deletes the never list finds are not held (see `free`): an `rmdir` of a path it reads,
//! which removes an empty folder alone, and an `rm` of an entry that is there now strictly under
//! Claude's own temp folder (`/tmp/claude-<uid>`) or a `$TMPDIR` only the user may write, with no
//! link on the way. It judges each target the never list reads, so a line the guard can't read
//! whole, with a heredoc or `$(...)`, gets it too, as long as the line can't hide another delete
//! beside it (see `reads_freed`). A target behind a variable or a glob, a link that leads
//! elsewhere, anything only the owner may delete, or another program, is still held.
//!
//! Every held command goes up the escalation ladder through the node's socket, as a worker's
//! permission request does: a `GuardedCommand` with the whole command, the class and the paths the
//! never list reads, first to the Captain that started the worker, then to the Global
//! Orchestrator, with an escalation id either answers with `decide_permission`. Its `decider`, the
//! lowest tier that may allow it, is:
//! - the owner when it reaches keys and tokens, `.env` files, `~/.colima`, a Claude home (memories
//!   and transcripts), a local database, the home, the root or a personal folder in the home, or
//!   when the line force-pushes, drops a database or names a credential. In a box the home, the
//!   root and the folders above keys and tokens count too. No tier may allow it: the Captain and a
//!   Global Orchestrator in Full access may only deny it or pass it on, and the ladder ends with
//!   the owner;
//! - none for any other delete on a line that is not clear: one the guard can't read whole
//!   without knowing much shell (see `clear`), or whose deletes the never list reads apart from
//!   how the line names them (see `read_alike`), since the never list may then miss what it
//!   deletes (`]] --force`, `"2026">/dev/null`, a zsh glob). The Captain only reviews it, denies
//!   it or passes it on, and only a Global Orchestrator in Full access may allow it;
//! - the Captain, on a clear line, when every target is a literal path strictly under `/tmp` or
//!   `$TMPDIR`, or any literal path in a box (`PINNED_BOX=1`), and the line hits nothing else on
//!   the list;
//! - the Global Orchestrator for any other delete on a clear line. The Captain sees it and passes
//!   it on or denies it.
//!
//! Nothing is allowed without someone deciding.
//!
//! When no one above the worker decides (no node, a team's box, or the Global Orchestrator
//! escalates, lacks Full access or does not answer), a worker that can show Claude Code's
//! permission prompt gets it (`ask`), and Needs you lists the worker as waiting on an approval. A
//! headless worker (`claude -p`), or a session whose mode is `dontAsk`, missing or unknown, has the
//! command refused (`deny`), with a reason that tells it to report the step as needing the owner.
//!
//! Manual check, Claude Code 2.1.331: a `--settings` with a Bash PreToolUse hook that always
//! printed `ask`, asked to run `echo hi`. Launch 1, default mode with the allow rule
//! `Bash(echo:*)`: the prompt showed. Launch 2, `--dangerously-skip-permissions` (the payload's
//! mode is `bypassPermissions`): the prompt showed. Launch 3, `--permission-mode auto`: the prompt
//! showed. So `bypassPermissions` and `auto` ask too.

use super::never::{hits, path_comps, secret, template, walk, Ask, AskCtx, NeverHit, NeverItem, Remover, Target, CREDENTIALS, ENV_FILE, KEYWORDS, KEY_FILES, SSH_KEYS};
use super::team_hook::repo_top;
use crate::escalation::{render_guarded_command, Decider, Outcome, Subject};
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};

pub const SUBCOMMAND: &str = "worker-guard";
/// The argument a headless worker's hook runs with: no prompt can show there.
pub const HEADLESS: &str = "headless";

const DROP_DATABASE: &str = "drop a database";
/// The modes whose session shows the prompt a hook's `ask` asks for, by the manual check above.
const PROMPTING: [&str; 5] = ["default", "acceptEdits", "plan", "bypassPermissions", "auto"];
/// The longest command a deny reason repeats whole.
const SHOWN_CHARS: usize = 300;
const SQL_CLIENTS: [&str; 14] =
    ["psql", "pgcli", "mysql", "mariadb", "mycli", "sqlite3", "sqlite", "litecli", "duckdb", "sqlcmd", "clickhouse", "clickhouse-client", "cockroach", "usql"];
/// Folders under the home that hold keys and tokens, a Claude or Codex home's login among them:
/// only the owner may delete them or a folder above them, in a box too.
const KEYS: [&str; 10] = [".ssh", ".aws", ".gnupg", ".kube", ".docker", ".config/gh", ".config/gcloud", ".config/pinned", ".claude", ".codex"];
/// Folders under the home that only the owner may delete out of a box.
const PERSONAL: [&str; 9] = [".colima", "Desktop", "Documents", "Downloads", "Pictures", "Movies", "Music", "Library", "Public"];
/// Besides the credentials themselves, names a glob may not reach: the folders credentials sit
/// in, a Claude or Codex home, and colima.
const KEPT_NAMES: [&str; 7] = [".config", "application support", ".claude", ".codex", ".docker", "proc", ".colima"];
/// The start of a folder name a local database server keeps its data in.
const DATABASE_DIRS: [&str; 5] = ["postgres", "pgdata", "mysql", "mongodb", "redis"];
const DATABASE_FILES: [&str; 4] = [".db", ".sqlite", ".sqlite3", ".duckdb"];

/// The programs that delete on a clear line.
const DELETES: [&str; 2] = ["rm", "rmdir"];
/// The programs a clear line may run up to its last delete: none of them makes a link, runs code
/// it is handed, or moves the shell.
const INERT: [&str; 14] = ["rm", "rmdir", "mkdir", "touch", "ls", "cat", "head", "tail", "wc", "grep", "echo", "pwd", "true", "sleep"];
/// The programs a clear line may run after its last delete too. They may run code of their own,
/// which is no worse than on a line of its own.
const AFTER_DELETES: [&str; 5] = ["git", "cargo", "npm", "pnpm", "yarn"];
/// The only `git` subcommands a clear line runs: none of them deletes.
const GIT: [&str; 8] = ["status", "diff", "log", "show", "add", "commit", "push", "fetch"];

/// What the hook knows besides the payload.
#[derive(Debug, Clone, Default)]
struct GuardEnv {
    /// The session runs as `claude -p`, where no prompt can show.
    headless: bool,
    /// `CLAUDE_PROJECT_DIR`: where the session started, which a `cd` does not move.
    project_dir: Option<PathBuf>,
    home: PathBuf,
    /// `CLAUDE_CONFIG_DIR`, when absolute: the session's own Claude home.
    claude_home: Option<PathBuf>,
    /// Where Claude Code keeps each session's scratchpad.
    claude_tmp: PathBuf,
    /// The folders whose entries are scratch: `/tmp` and `$TMPDIR`.
    tmp: Vec<PathBuf>,
    /// The temp folders only the user may write: Claude's own and `$TMPDIR`, when they are.
    own_tmp: Vec<PathBuf>,
    /// The session runs in a box (`PINNED_BOX=1`), where nothing is the owner's but its keys.
    in_box: bool,
    /// The session runs in a team's box, which has no Captain to ask.
    team_box: bool,
}

impl GuardEnv {
    fn from_process(headless: bool) -> GuardEnv {
        let tmpdir = std::env::var_os("TMPDIR").map(PathBuf::from).filter(|p| p.is_absolute());
        let claude_tmp = crate::machine::claude_tmp();
        GuardEnv {
            headless,
            project_dir: std::env::var("CLAUDE_PROJECT_DIR").ok().filter(|v| !v.is_empty()).map(PathBuf::from),
            home: crate::machine::home(),
            claude_home: std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).filter(|p| p.is_absolute()),
            own_tmp: [Some(claude_tmp.clone()), tmpdir.clone()].into_iter().flatten().filter(|dir| owned(dir)).collect(),
            claude_tmp,
            tmp: [PathBuf::from("/tmp")].into_iter().chain(tmpdir).collect(),
            in_box: std::env::var(crate::agent::BOX_ENV).ok().as_deref() == Some("1"),
            team_box: crate::team_call::in_team_box(),
        }
    }
}

/// Whether `dir` is a folder of the user's that no one else may write in.
#[cfg(unix)]
fn owned(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(dir).is_ok_and(|m| m.is_dir() && m.uid() == unsafe { libc::getuid() } && m.mode() & 0o022 == 0)
}

#[cfg(not(unix))]
fn owned(_: &Path) -> bool {
    false
}

/// A held command: what goes up the ladder, and what the hook says when no one above decides.
struct Hold {
    escalation: Subject,
    /// The owner's prompt, or a refusal where no prompt can show.
    fallback: String,
}

/// Runs inside the hook process.
pub fn run(first: Option<&str>) {
    let payload = crate::hooks::hook_payload();
    let env = GuardEnv::from_process(first == Some(HEADLESS));
    if let Some(output) = respond(&payload, &env, crate::hooks::ask_escalation) {
        println!("{output}");
    }
}

/// The hook's stdout for one PreToolUse payload: `None` for any call but a Bash command in one of
/// the three classes, else the decision `escalate` brings back, or the fallback when it brings none.
fn respond(payload: &str, env: &GuardEnv, escalate: impl FnOnce(Subject) -> Option<Outcome>) -> Option<String> {
    let hold = hold(payload, env)?;
    let decided = Some(hold.escalation).filter(|_| !env.team_box).and_then(escalate).and_then(|out| render_guarded_command(&out));
    Some(decided.unwrap_or(hold.fallback))
}

/// Whether `payload` is a Bash call that `worker-guard` intercepts on its own `PreToolUse` pass.
pub fn handles_bash(payload: &str) -> bool {
    hold(payload, &GuardEnv::from_process(false)).is_some()
}

fn hold(payload: &str, env: &GuardEnv) -> Option<Hold> {
    let hook: Value = serde_json::from_str(payload).ok()?;
    if hook["tool_name"] != "Bash" {
        return None;
    }
    let command = hook["tool_input"]["command"].as_str()?;
    let cwd = PathBuf::from(hook["cwd"].as_str()?);
    let start = env.project_dir.clone().unwrap_or_else(|| cwd.clone());
    let worktree = repo_top(&start).unwrap_or_else(|| start.clone());
    let worktree = std::fs::canonicalize(&worktree).unwrap_or(worktree);
    // A session id is one plain name; anything else would point the scratch folder elsewhere.
    let session = hook["session_id"].as_str().filter(|id| Path::new(id).components().eq([Component::Normal(id.as_ref())]));
    let scratch = session.map(|id| env.claude_tmp.join(crate::machine::claude_slug(&start)).join(id));
    let ctx = AskCtx { worktree: &worktree, scratch: scratch.as_deref(), home: &env.home, claude_home: env.claude_home.as_deref(), cwd: &cwd, default_branch: "main", current_branch: None };
    let (mut freed, mut found): (Vec<NeverHit>, Vec<NeverHit>) = hits(&ctx, &Ask::Bash { command }).into_iter().partition(|hit| free(hit, env));
    let (work, scratch) = (walk(&worktree), scratch.as_deref().map(walk));
    let inside = |p: &Path| p.starts_with(&work) || scratch.as_ref().is_some_and(|s| p.starts_with(s));
    if !freed.is_empty() && !reads_freed(command, &found, &freed, &cwd, &inside, env) {
        found.append(&mut freed);
    }
    let is = |item: NeverItem| found.iter().any(|hit| hit.item == item);
    let drops = drops_database(command);
    let label = if is(NeverItem::DeleteOutside) {
        NeverItem::DeleteOutside.label()
    } else if is(NeverItem::ForcePush) {
        NeverItem::ForcePush.label()
    } else if drops {
        DROP_DATABASE
    } else {
        return None;
    };
    let decider = if is(NeverItem::ForcePush) || is(NeverItem::Secrets) || drops || owners_delete(command, &found, &cwd, &inside, env) {
        Some(Decider::Owner)
    } else {
        delete_decider(command, &found, &freed, &cwd, &inside, env)
    };
    let escalation = Subject::GuardedCommand { command: command.to_owned(), label: label.to_owned(), paths: delete_paths(&found), decider };
    let prompts = !env.headless && hook["permission_mode"].as_str().is_some_and(|mode| PROMPTING.contains(&mode));
    Some(Hold { escalation, fallback: fallback_output(command, label, prompts) })
}

/// Whether the guard lets a delete the never list finds run: an `rmdir` of a path it reads, which
/// removes an empty folder alone, or an `rm` of an entry that is there now, no link at its name,
/// strictly under one of `own_tmp` once every link on the way is followed. Only a path of safe
/// characters, which no shell reads as a glob or a zsh qualifier, and never one only the owner may
/// delete.
fn free(hit: &NeverHit, env: &GuardEnv) -> bool {
    let Some(Target::Path { path, entry, by, .. }) = &hit.target else { return false };
    let plain = |p: &Path| p.to_str().is_some_and(|s| s.bytes().all(safe));
    if hit.item != NeverItem::DeleteOutside || !plain(path) || !plain(entry) || owners_alone(path, env) || owners_alone(entry, env) {
        return false;
    }
    let own = || {
        let at = path_comps(entry);
        tmp_roots(&env.own_tmp, env).iter().any(|root| at.len() > root.len() && at.starts_with(root))
    };
    match by {
        Remover::Rmdir => true,
        Remover::Rm => path == entry && std::fs::symlink_metadata(entry).is_ok() && own(),
        Remover::Other => false,
    }
}

/// What joins a command of a clear line to the one before it.
#[derive(Clone, Copy, PartialEq)]
enum Join {
    /// The line's start, a `;` or a new line.
    List,
    And,
    Or,
    Pipe,
}

/// A command of a clear line: what joins it to the one before, its words as written, and whether
/// it redirects its output.
struct Simple<'a> {
    join: Join,
    words: Vec<&'a str>,
    redirects: bool,
}

/// The commands of `line` when it is clear: the guard reads it whole, so a delete on it may go up
/// to an agent. It is a few simple commands joined by ` && `, ` || `, `;`, `|` or a new line, of
/// programs that make no link before its last delete, whose words hold safe characters alone,
/// plain or in quotes, and none a keyword, with an output redirection to a literal file or a copy
/// of stdout or stderr. Its `cd`, to an absolute path, either stops the line by `|| exit` when it
/// fails, or is followed by `&&` alone.
fn clear(line: &str) -> Option<Vec<Simple<'_>>> {
    let cmds = simples(line)?;
    // What runs up to the last delete, its pipeline included, runs before it or beside it.
    let last = cmds.iter().rposition(|c| DELETES.contains(&c.words[0]));
    let inert_to = last.map(|k| k + cmds[k + 1..].iter().take_while(|c| c.join == Join::Pipe).count());
    let clear = cmds.iter().enumerate().all(|(k, c)| match c.words[0] {
        "cd" => cd_stops(&cmds, k),
        "exit" => exits_after_cd(&cmds, k),
        prog if INERT.contains(&prog) => true,
        _ if inert_to.is_some_and(|end| k <= end) => false,
        "git" => c.words.get(1).is_some_and(|sub| GIT.contains(sub)),
        prog => AFTER_DELETES.contains(&prog),
    });
    clear.then_some(cmds)
}

/// What a delete on a clear line names: a path, or the folder of a glob in its last part and its
/// pattern, lowercase. Both absolute, with their links not followed yet.
enum Named {
    Path(PathBuf),
    Glob(PathBuf, String),
}

impl Named {
    /// Whether the never list read this name as `target`.
    fn is(&self, target: &Target) -> bool {
        match (self, target) {
            (Named::Path(path), Target::Path { path: read, .. }) => walk(path) == *read,
            (Named::Glob(dir, pattern), Target::Glob { dir: read, pattern: read_pattern }) => walk(dir) == walk(read) && pattern == read_pattern,
            _ => false,
        }
    }

    /// The path, or the glob's folder, every link followed.
    fn place(&self) -> PathBuf {
        match self {
            Named::Path(path) | Named::Glob(path, _) => walk(path),
        }
    }

    /// What `rm` removes: the path with its folder's links followed and its last name's not, or
    /// the glob's folder.
    fn entry(&self) -> PathBuf {
        match self {
            Named::Path(path) => path.parent().zip(path.file_name()).map_or_else(|| walk(path), |(dir, name)| walk(dir).join(name)),
            Named::Glob(dir, _) => walk(dir),
        }
    }
}

/// What the `rm` and `rmdir` of a clear line name: each word after the flags, unquoted, its `~`
/// the home, from the folder of the `cd` before it, else from `cwd`. `None` when a word that starts
/// with `-` follows an operand: the BSD `rm` of macOS stops reading flags at the first operand, so
/// it deletes that word, and the never list reads it as a flag.
fn named(cmds: &[Simple], cwd: &Path, home: &Path) -> Option<Vec<Named>> {
    let mut dir = cwd.to_owned();
    let mut out = vec![];
    for c in cmds {
        if c.words[0] == "cd" {
            dir = PathBuf::from(c.words[1]);
        }
        if !DELETES.contains(&c.words[0]) {
            continue;
        }
        let (mut operands, mut seen) = (false, false);
        for word in &c.words[1..] {
            let text = word.replace(['\'', '"'], "");
            if !operands && text.starts_with('-') && seen {
                return None;
            }
            if !operands && text == "--" {
                operands = true;
                continue;
            }
            if !operands && text.starts_with('-') && text.len() > 1 {
                continue;
            }
            seen = true;
            let text = match text.strip_prefix('~') {
                Some(rest) => format!("{}{rest}", home.display()),
                None => text,
            };
            out.push(match text.find(['*', '?', '[']) {
                None => Named::Path(dir.join(&text)),
                Some(at) => {
                    let folder = text[..at].rfind('/').map_or_else(|| dir.clone(), |slash| dir.join(&text[..=slash]));
                    Named::Glob(folder, text.rsplit('/').next().unwrap_or(&text).to_ascii_lowercase())
                }
            });
        }
    }
    Some(out)
}

/// Whether the `cd` at `k` goes where its one word says or stops the line: an absolute path with
/// no `..`, no earlier `||` in its list that may skip it, and after it `|| exit` or `&&` alone to
/// the end of the line.
fn cd_stops(cmds: &[Simple], k: usize) -> bool {
    let c = &cmds[k];
    let [_, dir] = c.words[..] else { return false };
    let list = cmds[..=k].iter().rposition(|c| c.join == Join::List).unwrap_or(0);
    let plain = dir.starts_with('/') && dir.bytes().all(safe) && !dir.split('/').any(|part| part == "..");
    let stops = match cmds.get(k + 1) {
        None => true,
        Some(next) if next.join == Join::Or => next.words[0] == "exit",
        Some(next) if next.join == Join::And => cmds[k + 1..].iter().all(|c| matches!(c.join, Join::And | Join::Pipe)),
        Some(_) => false,
    };
    plain && !c.redirects && matches!(c.join, Join::List | Join::And) && !cmds[list + 1..=k].iter().any(|c| c.join == Join::Or) && stops
}

/// Whether the `exit` at `k` is a plain `exit` or `exit N` right after a `cd ... ||`, which ends
/// the line when the `cd` fails.
fn exits_after_cd(cmds: &[Simple], k: usize) -> bool {
    let c = &cmds[k];
    let status = match c.words[..] {
        [_] => true,
        [_, code] => code.bytes().all(|b| b.is_ascii_digit()),
        _ => false,
    };
    let after_cd = k > 0 && c.join == Join::Or && cmds[k - 1].words[0] == "cd";
    status && after_cd && !c.redirects && cmds.get(k + 1).is_none_or(|next| matches!(next.join, Join::List | Join::And))
}

/// The commands of `line`, when its every word and joint is one a clear line may hold.
fn simples(line: &str) -> Option<Vec<Simple<'_>>> {
    let b = line.as_bytes();
    let fresh = |join| Simple { join, words: vec![], redirects: false };
    let mut out = vec![];
    let mut cur = fresh(Join::List);
    let mut i = 0;
    while i < b.len() {
        let (join, width) = match (b[i], b.get(i + 1)) {
            (b' ', _) => {
                i += 1;
                continue;
            }
            (b'\n', _) if cur.words.is_empty() && cur.join == Join::List && !cur.redirects => {
                i += 1;
                continue;
            }
            (b'\n' | b';', _) => (Join::List, 1),
            (b'&', Some(b'&')) => (Join::And, 2),
            (b'|', Some(b'|')) => (Join::Or, 2),
            (b'|', _) => (Join::Pipe, 1),
            (b'>', _) => {
                i = redirect(line, i, &mut cur)?;
                continue;
            }
            _ => {
                let end = word_end(b, i)?;
                let word = &line[i..end];
                if b.get(end) == Some(&b'>') {
                    // The never list may read a word stuck to `>` as the file it redirects, quoted
                    // or not, so only stdout and stderr, unquoted, may be one.
                    matches!(word, "1" | "2").then_some(())?;
                    i = redirect(line, end, &mut cur)?;
                    continue;
                }
                (plain_word(word) && !keyword(word)).then_some(())?;
                cur.words.push(word);
                i = end;
                continue;
            }
        };
        if cur.words.is_empty() {
            return None;
        }
        out.push(std::mem::replace(&mut cur, fresh(join)));
        i += width;
    }
    if !cur.words.is_empty() {
        out.push(cur);
    } else if cur.join != Join::List || cur.redirects {
        return None;
    }
    Some(out)
}

/// A letter, a digit, or `_-./,:=+@`: no shell reads anything into it.
fn safe(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"_-./,:=+@".contains(&c)
}

/// Where the word at `i` ends, when each of its characters is safe, a glob, a `~` or a quote of
/// safe characters and spaces.
fn word_end(b: &[u8], i: usize) -> Option<usize> {
    let mut j = i;
    while let Some(&c) = b.get(j) {
        match c {
            b' ' | b'\n' | b';' | b'&' | b'|' | b'>' => break,
            b'\'' | b'"' => {
                let close = j + 1 + b[j + 1..].iter().position(|&q| q == c)?;
                b[j + 1..close].iter().all(|&q| q == b' ' || safe(q)).then_some(())?;
                j = close + 1;
            }
            _ if safe(c) || b"*?[]~".contains(&c) => j += 1,
            _ => return None,
        }
    }
    (j > i).then_some(j)
}

/// Whether a word reads as written: a `~` only as the home it starts with, no zsh `=command`, and
/// a glob only in its last part.
fn plain_word(word: &str) -> bool {
    let tilde = match word.find('~') {
        None => true,
        Some(at) => at == 0 && word.rfind('~') == Some(0) && (word.len() == 1 || word.as_bytes()[1] == b'/'),
    };
    let glob = word.find(['*', '?', '[', ']']).is_none_or(|at| !word[at..].contains('/'));
    tilde && glob && !word.starts_with('=')
}

/// Whether the never list may read `word`, quoted or not, as a keyword: `]]` ends a command there.
fn keyword(word: &str) -> bool {
    let text = word.replace(['\'', '"'], "");
    text == "]]" || KEYWORDS.contains(&text.as_str())
}

/// Where an output redirection at the `>` at `i` ends: `>` or `>>` to a word of safe characters,
/// or `>&1` and `>&2`.
fn redirect(line: &str, i: usize, cur: &mut Simple) -> Option<usize> {
    let b = line.as_bytes();
    cur.redirects = true;
    let mut j = i + 1;
    let append = b.get(j) == Some(&b'>');
    j += usize::from(append);
    if b.get(j) == Some(&b'&') {
        let copies = !append && matches!(b.get(j + 1), Some(b'1' | b'2'));
        let ends = b.get(j + 2).is_none_or(|c| b" \n;&|".contains(c));
        return (copies && ends).then_some(j + 2);
    }
    while b.get(j) == Some(&b' ') {
        j += 1;
    }
    let end = word_end(b, j)?;
    (line[j..end].bytes().all(safe) && b.get(end) != Some(&b'>')).then_some(end)
}

/// Whether a delete the guard holds in `found`, or one a clear line names outside, reaches what
/// only the owner may delete: a target that is the owner's alone, a link outside that points
/// inside, or a glob that may name one. `rm` removes a link itself, and `rm -r link/` may remove
/// what it points at, so both count.
fn owners_delete(command: &str, found: &[NeverHit], cwd: &Path, inside: &impl Fn(&Path) -> bool, env: &GuardEnv) -> bool {
    let owners = |path: &Path, entry: &Path| owners_alone(path, env) || owners_alone(entry, env) || (inside(path) && !inside(entry));
    let held = found.iter().filter(|hit| hit.item == NeverItem::DeleteOutside).filter_map(|hit| hit.target.as_ref()).any(|target| match target {
        Target::Path { path, entry, .. } => owners(path, entry),
        Target::Glob { dir, pattern } => owners_alone(dir, env) || may_name_kept(pattern),
    });
    let named = clear(command).and_then(|cmds| named(&cmds, cwd, &env.home)).unwrap_or_default();
    held || named.iter().filter(|name| !(inside(&name.place()) && inside(&name.entry()))).any(|name| match name {
        Named::Path(_) => owners(&name.place(), &name.entry()),
        Named::Glob(_, pattern) => owners_alone(&name.place(), env) || may_name_kept(pattern),
    })
}

/// The lowest tier that may allow the deletes the guard holds in `found`, none of them the
/// owner's. `None` when the line is not clear, the scan can't read a target or reads the deletes
/// apart from the line: the never list may then miss what the line deletes, so the Captain may
/// not allow it on the guard's reading. The Captain when every target is a literal path strictly
/// under scratch or in a box, and the line hits nothing else on the list. Else the Global
/// Orchestrator.
fn delete_decider(command: &str, found: &[NeverHit], freed: &[NeverHit], cwd: &Path, inside: &impl Fn(&Path) -> bool, env: &GuardEnv) -> Option<Decider> {
    let roots = tmp_roots(&env.tmp, env);
    let targets: Vec<&Target> = found.iter().filter(|hit| hit.item == NeverItem::DeleteOutside).map(|hit| hit.target.as_ref()).collect::<Option<_>>()?;
    let freed: Vec<&Target> = freed.iter().filter_map(|hit| hit.target.as_ref()).collect();
    let named = named(&clear(command)?, cwd, &env.home)?;
    if !read_alike(&named, &targets, &freed, inside) {
        return None;
    }
    let scratch = |at: &PathBuf| {
        let comps = path_comps(at);
        roots.iter().any(|root| comps.len() > root.len() && comps.starts_with(root))
    };
    let captain = targets.len() == found.len()
        && targets.iter().all(|target| match target {
            Target::Path { path, entry, literal, .. } => *literal && (env.in_box || (scratch(entry) && scratch(path))),
            Target::Glob { .. } => false,
        });
    Some(if captain { Decider::Captain } else { Decider::Orchestrator })
}

/// The programs whose name, as a word of a line the guard can't read whole, may delete.
const DELETE_WORDS: [&str; 5] = ["rm", "rmdir", "unlink", "shred", "-delete"];

/// Whether the guard reads the line of the deletes it frees as the scan does, so that none of
/// them hides another delete or a force-push. On a clear line, the scan and the line read the
/// deletes alike. On any other, which the guard can't read whole:
/// - no word is `]]`, where the never list ends a command and bash does not;
/// - each freed target is a literal path that a piece of the line, cut at every `;`, `&`, `|`,
///   new line, parenthesis and backtick, names as a clear `rm` or `rmdir` of freed targets alone;
/// - the line holds no other word that names a delete program, so the scan saw every delete.
fn reads_freed(command: &str, found: &[NeverHit], freed: &[NeverHit], cwd: &Path, inside: &impl Fn(&Path) -> bool, env: &GuardEnv) -> bool {
    let freed: Vec<&Target> = freed.iter().filter_map(|hit| hit.target.as_ref()).collect();
    if let Some(cmds) = clear(command) {
        let held: Vec<&Target> = found.iter().filter(|hit| hit.item == NeverItem::DeleteOutside).filter_map(|hit| hit.target.as_ref()).collect();
        return named(&cmds, cwd, &env.home).is_some_and(|named| read_alike(&named, &held, &freed, inside));
    }
    if command.contains("]]") || !freed.iter().all(|target| matches!(target, Target::Path { literal: true, .. })) {
        return false;
    }
    let pieces: Vec<Vec<Named>> = command
        .split([';', '&', '|', '\n', '(', ')', '`'])
        .filter_map(|piece| {
            let cmds = simples(piece)?;
            let [cmd] = &cmds[..] else { return None };
            DELETES.contains(&cmd.words[0]).then(|| named(&cmds, cwd, &env.home)).flatten()
        })
        .filter(|names| names.iter().all(|name| freed.iter().any(|target| name.is(target))))
        .collect();
    let words = command.split(|c: char| !(c.is_ascii_alphanumeric() || "_-.".contains(c))).filter(|word| DELETE_WORDS.contains(word)).count();
    freed.iter().all(|target| pieces.iter().flatten().any(|name| name.is(target))) && words == pieces.len()
}

/// Whether the scan and a clear line read its deletes alike: each target the scan holds is one the
/// line names, and each name is a target the scan holds or frees, or `inside` holds it.
fn read_alike(named: &[Named], held: &[&Target], freed: &[&Target], inside: &impl Fn(&Path) -> bool) -> bool {
    held.iter().all(|target| named.iter().any(|name| name.is(target))) && named.iter().all(|name| (inside(&name.place()) && inside(&name.entry())) || held.iter().chain(freed).any(|target| name.is(target)))
}

/// What the held deletes of `found` remove, as the scan reads them: each entry and where it
/// points, and each glob.
fn delete_paths(found: &[NeverHit]) -> Vec<String> {
    let mut paths: Vec<String> = found
        .iter()
        .filter(|hit| hit.item == NeverItem::DeleteOutside)
        .filter_map(|hit| hit.target.as_ref())
        .flat_map(|target| match target {
            Target::Path { path, entry, .. } => vec![entry.display().to_string(), path.display().to_string()],
            Target::Glob { dir, pattern } => vec![dir.join(pattern).display().to_string()],
        })
        .collect();
    paths.dedup();
    paths
}

/// `dirs` as components, every link followed, but neither the root nor the home or a folder above it.
fn tmp_roots(dirs: &[PathBuf], env: &GuardEnv) -> Vec<Vec<String>> {
    let home = path_comps(&walk(&env.home));
    dirs.iter().map(|root| path_comps(&walk(root))).filter(|root| !root.is_empty() && !home.starts_with(root)).collect()
}

/// Whether only the owner may delete `path`. In a box, where the rest is the box's, the home, the
/// folders above it, and the folders that hold keys and tokens and the folders above them are
/// still the owner's.
fn owners_alone(path: &Path, env: &GuardEnv) -> bool {
    let comps = path_comps(path);
    let env_file = comps.last().is_some_and(|last| last.starts_with(ENV_FILE) && !template(last));
    if secret(&comps).is_some() || env_file || path_comps(&walk(&env.home)).starts_with(&comps) {
        return true;
    }
    let personal = PERSONAL.iter().filter(|_| !env.in_box);
    let kept = KEYS.iter().chain(personal).map(|rel| env.home.join(rel)).chain(env.claude_home.clone());
    // Deleting a folder deletes what is in it, so a kept folder's parents are kept too.
    if kept.map(|root| path_comps(&walk(&root))).any(|root| comps.starts_with(&root) || root.starts_with(&comps)) {
        return true;
    }
    if env.in_box {
        return false;
    }
    let scratch = tmp_roots(&env.tmp, env).iter().any(|root| comps.starts_with(root));
    let database = comps.iter().any(|c| !template(c) && DATABASE_DIRS.iter().any(|dir| c.starts_with(dir))) || comps.last().is_some_and(|last| DATABASE_FILES.iter().any(|ext| last.ends_with(ext)));
    comps.iter().any(|c| c == ".colima") || (database && !scratch)
}

/// Whether a name the glob `pattern` matches could be one only the owner may delete. What stands
/// from its first glob to its last may be anything, so a doubt counts as a match. A pattern whose
/// tail is a template's ending, as `*.example`, matches only templates, which hold no env file or
/// database; an ssh key stays one with such an ending, as `secret` reads it.
fn may_name_kept(pattern: &str) -> bool {
    let head = &pattern[..pattern.find(['*', '?', '[']).unwrap_or(pattern.len())];
    let tail = &pattern[pattern.rfind(['*', '?', ']']).map_or(pattern.len(), |at| at + 1)..];
    let starts = |name: &str| head.starts_with(name) || name.starts_with(head);
    let ends = |name: &str| tail.ends_with(name) || name.ends_with(tail);
    CREDENTIALS.iter().chain(&KEPT_NAMES).any(|name| starts(name) && ends(name))
        || SSH_KEYS.iter().any(|name| starts(name))
        || (!template(tail) && DATABASE_DIRS.iter().chain([&ENV_FILE]).any(|name| starts(name)))
        || KEY_FILES.iter().chain(&DATABASE_FILES).any(|name| ends(name))
}

fn fallback_output(command: &str, label: &str, prompts: bool) -> String {
    let (decision, reason) = if prompts {
        ("ask", format!("pinned holds this command for the owner ({label})."))
    } else {
        let reason = format!(
            "pinned held this command for the owner ({label}): {}\nOnly the owner may approve it. Do not try to do this step another way. Report this step as needing the owner, then go on with the rest of your task.",
            shown(command)
        );
        ("deny", reason)
    };
    json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": decision, "permissionDecisionReason": reason } }).to_string()
}

/// `command` as written, cut to its first `SHOWN_CHARS` characters with `…` when it is longer.
fn shown(command: &str) -> String {
    match command.char_indices().nth(SHOWN_CHARS) {
        Some((cut, _)) => format!("{}…", &command[..cut]),
        None => command.to_owned(),
    }
}

/// Whether `command` drops a database: `dropdb`, or a SQL client beside a SQL drop or truncate
/// anywhere in its text, so a pipe, a heredoc, `docker exec` or a nested shell counts too.
fn drops_database(command: &str) -> bool {
    let words: Vec<&str> = command
        .split(|c: char| c.is_whitespace() || "'\"`;|&()<>".contains(c))
        .map(|piece| piece.rsplit('/').next().unwrap_or(piece))
        .collect();
    words.contains(&"dropdb") || (words.iter().any(|word| SQL_CLIENTS.contains(word)) && drops_sql(command))
}

/// Whether `text`, in any case, holds `DROP DATABASE`, `DROP SCHEMA` or `DROP TABLE`, or a
/// `TRUNCATE` followed by something other than a flag (the shell's `truncate -s 0 file` is none).
fn drops_sql(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let text = lower.as_str();
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    // What follows each whole word `name` that whitespace follows, that whitespace cut.
    let after = |name: &'static str| {
        text.match_indices(name).filter_map(move |(at, _)| {
            let rest = &text[at + name.len()..];
            let next = rest.trim_start();
            (!text[..at].ends_with(word) && next.len() < rest.len()).then_some(next)
        })
    };
    after("drop").any(|next| ["database", "schema", "table"].iter().any(|kind| next.strip_prefix(kind).is_some_and(|tail| !tail.starts_with(word))))
        || after("truncate").any(|next| next.chars().next().is_some_and(|c| c != '-'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::escalation::{authority, validate_decision, ApplyResult, Authority, Decision, EscalationStore, TierWait};
    use std::time::Duration;

    const REPORT: &str = "Only the owner may approve it. Do not try to do this step another way. Report this step as needing the owner, then go on with the rest of your task.";
    const DELETE: &str = "delete outside the worktree";
    const OWNER_PROMPT: &str = "pinned holds this command for the owner (delete outside the worktree).";

    #[cfg_attr(not(unix), allow(dead_code))]
    struct Fx {
        _tmp: tempfile::TempDir,
        work: PathBuf,
        home: PathBuf,
        elsewhere: PathBuf,
        /// Claude's own temp folder, which holds the session's scratch folder.
        claude_tmp: PathBuf,
        /// The session's scratch folder, under the Claude temp root.
        scratch: PathBuf,
        /// The stand-in for `$TMPDIR`.
        tmpdir: PathBuf,
        env: GuardEnv,
    }

    /// A worktree holding `.git`, a home, a folder outside both, session `s1`'s scratch folder
    /// under Claude's own temp folder, and a `$TMPDIR`, which is the only scratch root: the
    /// fixture itself sits under `/tmp`.
    fn fx(headless: bool) -> Fx {
        let tmp = tempfile::tempdir().unwrap();
        let base = dunce::canonicalize(tmp.path()).unwrap();
        let (work, home, elsewhere, claude_tmp, tmpdir) = (base.join("work"), base.join("home"), base.join("elsewhere"), base.join("claude-tmp"), base.join("T"));
        let scratch = claude_tmp.join(crate::machine::claude_slug(&work)).join("s1");
        for dir in [work.join(".git"), home.join(".ssh"), elsewhere.clone(), scratch.clone(), tmpdir.clone()] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let env = GuardEnv { headless, project_dir: Some(work.clone()), home: home.clone(), claude_tmp: claude_tmp.clone(), tmp: vec![tmpdir.clone()], own_tmp: vec![claude_tmp.clone()], ..GuardEnv::default() };
        Fx { _tmp: tmp, work, home, elsewhere, claude_tmp, scratch, tmpdir, env }
    }

    /// The fixture's env with `/tmp` as the scratch root and a home outside it.
    fn real_tmp(f: &Fx) -> GuardEnv {
        GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() }
    }

    /// `s` with each `{name}` a path of the fixture.
    #[cfg(unix)]
    fn sub(f: &Fx, s: &str) -> String {
        let show = |p: &Path| p.display().to_string();
        s.replace("{work}", &show(&f.work))
            .replace("{home}", &show(&f.home))
            .replace("{elsewhere}", &show(&f.elsewhere))
            .replace("{scratch}", &show(&f.scratch))
            .replace("{claude}", &show(&f.claude_tmp))
            .replace("{tmpdir}", &show(&f.tmpdir))
    }

    fn bash(f: &Fx, command: &str, mode: Option<&str>) -> String {
        let mut payload = json!({ "session_id": "s1", "tool_name": "Bash", "tool_input": { "command": command }, "cwd": f.work });
        if let Some(mode) = mode {
            payload["permission_mode"] = json!(mode);
        }
        payload.to_string()
    }

    /// The hook's output when the escalation brings no decision back, as with no node to ask.
    fn decide(payload: &str, env: &GuardEnv) -> Option<String> {
        respond(payload, env, |_| None)
    }

    /// What the hook sends up for `command` in default mode, and its output when the one asked
    /// answers `answer`.
    fn escalated(f: &Fx, env: &GuardEnv, command: &str, answer: Outcome) -> (Option<Subject>, Option<(String, String)>) {
        let mut sent = None;
        let out = respond(&bash(f, command, Some("default")), env, |subject| {
            sent = Some(subject);
            Some(answer)
        });
        (sent, held(out))
    }

    fn sent(command: &str, paths: &[&Path], decider: Decider) -> Subject {
        Subject::GuardedCommand { command: command.into(), label: DELETE.into(), paths: paths.iter().map(|p| p.display().to_string()).collect(), decider: Some(decider) }
    }

    /// Who decides a command.
    #[derive(Debug, PartialEq)]
    enum Route {
        /// The guard lets it run.
        Free,
        /// It goes up and only the owner may allow it.
        Owner,
        /// It goes up with no decider: the Captain may only review it, and only a Global
        /// Orchestrator in Full access, or the owner, may allow it.
        Unread,
        Up(Decider),
    }

    /// Who decides `command` run in the worktree in default mode.
    fn route(f: &Fx, env: &GuardEnv, command: &str) -> Route {
        let mut sent = None;
        let out = respond(&bash(f, command, Some("default")), env, |subject| {
            sent = Some(subject);
            None
        });
        match (held(out), sent) {
            (None, None) => Route::Free,
            (Some(_), Some(Subject::GuardedCommand { decider: Some(Decider::Owner), .. })) => Route::Owner,
            (Some(_), Some(Subject::GuardedCommand { decider: None, .. })) => Route::Unread,
            (Some(_), Some(Subject::GuardedCommand { decider: Some(decider), .. })) => Route::Up(decider),
            (out, subject) => panic!("{command} gave {out:?} and went up as {subject:?}"),
        }
    }

    /// The decision and reason of a hook's output.
    fn held(out: Option<String>) -> Option<(String, String)> {
        let out: Value = serde_json::from_str(&out?).unwrap();
        let specific = &out["hookSpecificOutput"];
        assert_eq!(specific["hookEventName"], "PreToolUse");
        Some((specific["permissionDecision"].as_str().unwrap().to_owned(), specific["permissionDecisionReason"].as_str().unwrap().to_owned()))
    }

    #[test]
    #[cfg(unix)]
    fn a_workers_delete_under_tmp_goes_to_the_captain_and_not_to_the_owner() {
        let f = fx(false);
        // The fixture's home sits under `/tmp`, which takes `/tmp` from the scratch roots.
        let real_tmp = real_tmp(&f);
        let pgdata = dunce::canonicalize("/tmp").unwrap().join("pgdata");
        let allowed = Outcome::Allow { by: Decider::Captain, note: None };
        let (subject, out) = escalated(&f, &real_tmp, "rm -rf /tmp/pgdata", allowed.clone());
        assert_eq!(subject, Some(sent("rm -rf /tmp/pgdata", &[&pgdata], Decider::Captain)));
        assert_eq!(authority(Decider::Captain, false, false, &subject.unwrap()), Authority::MayGrant);
        assert_eq!(out, Some(("allow".into(), "Approved by Captain.".into())));

        let command = sub(&f, "rm -rf {tmpdir}/x {tmpdir}/y");
        let (subject, out) = escalated(&f, &f.env, &command, Outcome::Deny { by: Decider::Captain, reason: "keep y".into() });
        assert_eq!(subject, Some(sent(&command, &[&f.tmpdir.join("x"), &f.tmpdir.join("y")], Decider::Captain)));
        assert_eq!(out, Some(("deny".into(), "Denied by Captain: keep y".into())));

        let (_, out) = escalated(&f, &real_tmp, "rm -rf /tmp/pgdata", Outcome::AskHuman { reason: "escalated by Global Orchestrator".into() });
        assert_eq!(out, Some(("ask".into(), OWNER_PROMPT.into())), "the owner sees it only when the ladder ends with them");
    }

    /// The two commands that held workers in full access for an hour on pinned 0.19.2: each ends
    /// by removing the load lock between workers, a folder in Claude's own temp folder, on a line
    /// the guard can't read whole.
    #[test]
    #[cfg(unix)]
    fn a_full_access_worker_removes_the_load_lock_in_claudes_temp_folder_unasked() {
        let f = fx(false);
        let env = GuardEnv { home: PathBuf::from("/Users/felipe"), own_tmp: vec![PathBuf::from("/private/tmp/claude-501")], ..f.env.clone() };
        let probe = "S=/private/tmp/claude-501/-Users-felipe-pinned/abc/scratchpad; D=$(mktemp -d $S/probe.XXXX); cat > $D/probe.mjs <<'EOF'\nconsole.log(await fetch('http://localhost:3000'))\nEOF\nuntil mkdir /private/tmp/claude-501/heavy.lock 2>/dev/null; do sleep 30; done; set -a; . /Users/felipe/pinned-videos/x.env; set +a; node $D/probe.mjs; rmdir /private/tmp/claude-501/heavy.lock";
        let ffmpeg = "cd /Users/felipe/pinned-videos/booking-credits && ffmpeg -y -i take.mov -vf scale=1080:-2 out.mp4 && rmdir /private/tmp/claude-501/heavy.lock";
        for command in [probe, ffmpeg] {
            let out = respond(&bash(&f, command, Some("bypassPermissions")), &env, |subject| panic!("{command} went up as {subject:?}"));
            assert_eq!(out, None, "{command}");
        }
    }

    /// The never list ends a command at `]]` and takes digits stuck to a `>` for a file descriptor,
    /// so a line may hide a delete or a force-push beside a delete the guard frees.
    #[test]
    #[cfg(unix)]
    fn a_freed_delete_on_a_line_that_may_hide_another_keeps_the_line_held() {
        let f = fx(false);
        std::fs::create_dir_all(f.claude_tmp.join("x")).unwrap();
        let mut unasked = vec![];
        for command in [
            "rm -rf {claude}/x ]] ~",
            "rm -rf {claude}/x ]] --force",
            "rm -rf {claude}/x ]] {elsewhere}",
            "rmdir {claude}/x ]] {elsewhere}",
            "rm -rf {claude}/x && git push origin feat -o ]] --force main",
            "D=$(mktemp -d); rm -rf {claude}/x ]] ~",
            "D=$(mktemp -d); cd {home} && rm -rf {claude}/x \"2026\">/dev/null",
            "D=$(mktemp -d); rmdir {claude}/x; =rm -rf ~",
        ] {
            let command = sub(&f, command);
            let mut up = None;
            let out = respond(&bash(&f, &command, Some("bypassPermissions")), &f.env, |subject| {
                up = Some(subject);
                None
            });
            if out.is_none() || up.is_none() {
                unasked.push(command);
            }
        }
        assert_eq!(unasked, Vec::<String>::new(), "these ran unasked");
        let felipe = GuardEnv { home: PathBuf::from("/Users/felipe"), ..f.env.clone() };
        assert!(decide(&bash(&f, "rm -rf /Users/felipe/outra-pasta", Some("bypassPermissions")), &felipe).is_some());
    }

    /// The owner's list stays the owner's: a Captain or a Global Orchestrator in Full access may
    /// deny it or pass it on with its escalation id, and none may allow it.
    #[test]
    #[cfg(unix)]
    fn a_line_on_the_owners_list_goes_up_with_an_id_and_only_the_owner_may_allow_it() {
        let f = fx(false);
        std::fs::create_dir_all(f.home.join(".ssh")).unwrap();
        let store = EscalationStore::with_waits(Duration::from_millis(30), Duration::from_millis(30));
        let tab = |tier| if tier == Decider::Captain { "captain" } else { "orchestrator" };
        let decide = |tier, id: &str, decision| store.apply_decision(id, tier, tab(tier), true, false, decision);
        let allow = || Decision::Allow { note: None };
        for (command, label) in [
            ("git push --force origin feat", "force-push"),
            ("psql -c 'DROP DATABASE app'", DROP_DATABASE),
            ("rm -f {elsewhere}/.env", DELETE),
            ("rm -rf {home}/.ssh", DELETE),
            ("rm -rf {home}", DELETE),
        ] {
            let command = sub(&f, command);
            let owner = ("ask".to_owned(), format!("pinned holds this command for the owner ({label})."));
            let (out, _) = ladder(&f, &f.env, &command, &store, |tier, id| {
                assert!(decide(tier, id, allow()).is_err(), "{tier:?} allowed {command}");
                assert!(decide(tier, id, Decision::Escalate { reason: None }).is_ok(), "{tier:?} could not pass on {command}");
            });
            assert_eq!(out, Some(owner), "{command}: the ladder ends with the owner");

            let (out, _) = ladder(&f, &f.env, &command, &store, |tier, id| {
                if tier == Decider::Captain {
                    assert!(decide(tier, id, Decision::Escalate { reason: None }).is_ok());
                } else {
                    assert!(decide(tier, id, Decision::Deny { reason: "no".into() }).is_ok(), "{command}");
                }
            });
            assert_eq!(out, Some(("deny".into(), "Denied by Global Orchestrator: no".into())), "{command}");
        }

        let felipe = GuardEnv { home: PathBuf::from("/Users/felipe"), ..f.env.clone() };
        let hidden = "cat > notes.md <<'EOF'\n$(date)\nEOF\nrm -rf /Users/felipe/outra-pasta";
        let (out, _) = ladder(&f, &felipe, hidden, &store, |tier, id| {
            if tier == Decider::Captain {
                assert!(decide(tier, id, allow()).is_err());
                assert!(decide(tier, id, Decision::Escalate { reason: None }).is_ok());
            } else {
                assert!(decide(tier, id, allow()).is_ok(), "a Global Orchestrator in Full access allows a delete on a line the guard can't read");
            }
        });
        assert_eq!(out, Some(("allow".into(), "Approved by Global Orchestrator.".into())));
    }

    #[test]
    #[cfg(unix)]
    fn an_rm_in_a_temp_folder_only_the_user_writes_runs_and_one_that_may_lead_out_of_it_goes_up() {
        let f = fx(false);
        for dir in [f.claude_tmp.join("old-probe"), f.tmpdir.join("x")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(f.claude_tmp.join(".env"), "TOKEN=x").unwrap();
        std::os::unix::fs::symlink(&f.home, f.claude_tmp.join("home-link")).unwrap();
        let own_tmpdir = GuardEnv { own_tmp: vec![f.claude_tmp.clone(), f.tmpdir.clone()], ..f.env.clone() };
        for (env, command, want) in [
            (&f.env, "rm -rf {claude}/old-probe", Route::Free),
            (&f.env, "D=$(mktemp -d); cat > $D/x <<'EOF'\nhi\nEOF\nrm -rf {claude}/old-probe", Route::Free),
            (&f.env, "D=$(mktemp -d); rmdir {elsewhere}/empty {home}/projetos/empty", Route::Free),
            (&own_tmpdir, "rm -rf {tmpdir}/x", Route::Free),
            // A `$TMPDIR` others may write is scratch, not the user's own.
            (&f.env, "rm -rf {tmpdir}/x", Route::Up(Decider::Captain)),
            // Not there now, so the line may make it a link first.
            (&f.env, "rm -rf {claude}/new-probe", Route::Up(Decider::Orchestrator)),
            (&f.env, "ln -s ~ {claude}/l && rm -rf {claude}/l/projetos", Route::Unread),
            // The folder itself, a link, a secret, a word the guard can't read, another program.
            (&f.env, "rm -rf {claude}", Route::Up(Decider::Orchestrator)),
            (&f.env, "rm -rf {claude}/home-link/projetos", Route::Up(Decider::Orchestrator)),
            (&f.env, "rm -f {claude}/home-link", Route::Owner),
            (&f.env, "rm -f {claude}/.env", Route::Owner),
            (&f.env, "rm -rf {claude}/$NAME", Route::Unread),
            (&f.env, "rm -f {claude}/build-*.log", Route::Up(Decider::Orchestrator)),
            (&f.env, "rmdir {claude}/$NAME", Route::Unread),
            (&f.env, "find {claude}/old-probe -delete", Route::Unread),
            (&f.env, "rmdir {home}/Documents/x", Route::Owner),
            // Out of the temp folder, as before.
            (&f.env, "rm -rf {elsewhere}/x", Route::Up(Decider::Orchestrator)),
        ] {
            let command = sub(&f, command);
            assert_eq!(route(&f, env, &command), want, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_delete_outside_the_temp_folders_goes_up_from_the_captain_and_its_answer_is_the_hooks() {
        let f = fx(false);
        let felipe = GuardEnv { home: PathBuf::from("/Users/felipe"), ..f.env.clone() };
        let command = "rm -rf /Users/felipe/outra-pasta";
        let answers = [
            (Outcome::Allow { by: Decider::Orchestrator, note: None }, ("allow", "Approved by Global Orchestrator.")),
            (Outcome::Deny { by: Decider::Captain, reason: "it is the owner's".into() }, ("deny", "Denied by Captain: it is the owner's")),
            (Outcome::AskHuman { reason: "escalated by Global Orchestrator".into() }, ("ask", OWNER_PROMPT)),
        ];
        for (answer, (decision, reason)) in answers {
            let mut up = None;
            let out = respond(&bash(&f, command, Some("bypassPermissions")), &felipe, |subject| {
                up = Some(subject);
                Some(answer)
            });
            assert_eq!(held(out), Some((decision.into(), reason.into())));
            let subject = up.unwrap();
            assert_eq!(subject, sent(command, &[Path::new("/Users/felipe/outra-pasta")], Decider::Orchestrator));
            assert_eq!(authority(Decider::Captain, true, false, &subject), Authority::MayReviewOrEscalate);
            assert_eq!(authority(Decider::Orchestrator, false, false, &subject), Authority::MayGrant);
        }
        let hidden = "cat > notes.md <<'EOF'\n$(date)\nEOF\nrm -rf /Users/felipe/outra-pasta";
        assert_eq!(route(&f, &felipe, hidden), Route::Unread, "on a line it can't read whole");
    }

    #[test]
    #[cfg(unix)]
    fn an_unreadable_line_that_reaches_the_owners_list_goes_up_but_no_tier_may_allow_it() {
        let f = fx(false);
        let key = f.home.join(".ssh/id_ed25519");
        for (command, label, paths) in [
            ("D=$(mktemp -d); bash <<'EOF'\nrm ~/.ssh/id_ed25519\nEOF", DELETE, vec![key.display().to_string()]),
            ("D=$(git rev-parse HEAD); git push --force origin feat", "force-push", vec![]),
            ("psql \"$DATABASE_URL\" <<'SQL'\nDROP TABLE users;\nSQL", DROP_DATABASE, vec![]),
        ] {
            let mut sent = None;
            let out = respond(&bash(&f, command, Some("bypassPermissions")), &f.env, |subject| {
                sent = Some(subject);
                None
            });
            assert_eq!(held(out), Some(("ask".into(), format!("pinned holds this command for the owner ({label})."))), "{command}");
            let subject = sent.unwrap();
            assert_eq!(subject, Subject::GuardedCommand { command: command.into(), label: label.into(), paths, decider: Some(Decider::Owner) }, "{command}");
            assert_eq!(authority(Decider::Orchestrator, false, false, &subject), Authority::MustSkip, "{command}");
            for tier in [Decider::Captain, Decider::Orchestrator] {
                assert_eq!(authority(tier, true, false, &subject), Authority::MayReviewOrEscalate, "{command}");
                assert!(validate_decision(tier, true, false, &subject, &Decision::Allow { note: None }).is_err(), "{command}");
                assert!(validate_decision(tier, true, false, &subject, &Decision::Escalate { reason: None }).is_ok(), "{command}");
            }
        }
    }

    /// The hook's decision for `command` in full access, when its escalation opens on `store` as
    /// the node opens it, and each tier, the Captain then the Global Orchestrator, gets the id to
    /// answer through `answer` before it waits; and the id.
    fn ladder(f: &Fx, env: &GuardEnv, command: &str, store: &EscalationStore, mut answer: impl FnMut(Decider, &str)) -> (Option<(String, String)>, String) {
        let mut opened = String::new();
        let out = respond(&bash(f, command, Some("bypassPermissions")), env, |subject| {
            let (id, _open) = store.open_local("worker", subject, Decider::Captain, Some("captain".into()));
            assert!(store.has_pending_for_tab("worker"), "the worker's task waits on the decision");
            opened = id.clone();
            for (tier, tab) in [(Decider::Captain, "captain"), (Decider::Orchestrator, "orchestrator")] {
                store.set_waiting(&id, tier, Some(tab.into()));
                answer(tier, &id);
                if let TierWait::Resolved(out) = store.wait_tier(&id, tier) {
                    return Some(out);
                }
            }
            None
        });
        assert!(!store.has_pending_for_tab("worker"), "the escalation closes with the hook");
        assert!(opened.starts_with("esc-"), "{command} opened no escalation");
        (held(out), opened)
    }

    #[test]
    #[cfg(unix)]
    fn a_held_command_gets_an_escalation_id_the_captain_or_the_orchestrator_answers() {
        let f = fx(false);
        let store = EscalationStore::with_waits(Duration::from_millis(30), Duration::from_millis(30));
        let tab = |tier| if tier == Decider::Captain { "captain" } else { "orchestrator" };
        let decide = |tier, id: &str, full, decision| store.apply_decision(id, tier, tab(tier), full, false, decision);

        let (out, id) = ladder(&f, &f.env, &sub(&f, "rm -rf {tmpdir}/x"), &store, |tier, id| {
            assert_eq!(tier, Decider::Captain, "the Captain decides it");
            assert_eq!(decide(tier, id, false, Decision::Allow { note: None }), Ok(ApplyResult::Local("Approved by Captain.".into())));
        });
        assert!(id.starts_with("esc-"), "{id}");
        assert_eq!(out, Some(("allow".into(), "Approved by Captain.".into())));

        let felipe = GuardEnv { home: PathBuf::from("/Users/felipe"), ..f.env.clone() };
        let (out, _) = ladder(&f, &felipe, "rm -rf /Users/felipe/outra-pasta", &store, |tier, id| {
            if tier == Decider::Captain {
                assert!(decide(tier, id, true, Decision::Allow { note: None }).unwrap_err().contains("escalate"));
                assert_eq!(decide(tier, id, true, Decision::Escalate { reason: Some("not mine to say".into()) }), Ok(ApplyResult::Local("Escalated to Global Orchestrator.".into())));
            } else {
                assert!(decide(tier, id, false, Decision::Deny { reason: "keep it".into() }).is_ok());
            }
        });
        assert_eq!(out, Some(("deny".into(), "Denied by Global Orchestrator: keep it".into())));

        let (out, _) = ladder(&f, &f.env, "git push --force origin feat", &store, |tier, id| {
            assert!(decide(tier, id, false, Decision::Allow { note: None }).is_err(), "{tier:?} without Full access");
            assert!(decide(tier, id, false, Decision::Escalate { reason: None }).is_ok());
        });
        assert_eq!(out, Some(("ask".into(), "pinned holds this command for the owner (force-push).".into())), "the owner decides last");

        let (out, _) = ladder(&f, &f.env, "git push --force origin feat", &store, |_, _| {});
        assert_eq!(out, Some(("ask".into(), "pinned holds this command for the owner (force-push).".into())), "when no one answers");
    }

    #[test]
    #[cfg(unix)]
    fn a_clear_line_frees_the_worktree_and_sends_a_delete_under_scratch_up() {
        let f = fx(false);
        let real_tmp = real_tmp(&f);
        for (command, want) in [
            ("cargo build 2>&1 | tail -3; rm -rf target", Route::Free),
            ("rm -rf target && cargo test home", Route::Free),
            ("rm -rf target && echo \"=== Running tests ===\"", Route::Free),
            ("cd {work} || exit 1; rm -rf build", Route::Free),
            ("cd {elsewhere} || exit 1; cd {work} || exit 1; rm -rf build", Route::Free),
            ("rm -f /tmp/out.log && cargo test home", Route::Up(Decider::Captain)),
            ("rm -rf /tmp/x/build /tmp/y 2>&1 | tail -3", Route::Up(Decider::Captain)),
            ("rm -f /tmp/x/out.log >/dev/null && git commit -m \"clean up\"", Route::Up(Decider::Captain)),
            ("ls /tmp/x | grep old && rm -rf /tmp/x/old\nnpm test -- --grep=home", Route::Up(Decider::Captain)),
            ("rm -rf /tmp/x/out && cargo build 2>&1 | tail -3", Route::Up(Decider::Captain)),
            ("cd /tmp/x || exit 1; rm -rf build", Route::Up(Decider::Orchestrator)),
            ("cd /tmp/x || exit; rm -rf build", Route::Up(Decider::Orchestrator)),
            ("cd /tmp/x || exit 1 && rm -rf build", Route::Up(Decider::Orchestrator)),
            ("cd /tmp/x && rm -rf build && ls", Route::Up(Decider::Orchestrator)),
            ("mkdir -p /tmp/x && cd /tmp/x || exit 1\nrm -rf build", Route::Up(Decider::Orchestrator)),
            ("rm -rf /tmp/x > /tmp/log.txt", Route::Up(Decider::Orchestrator)),
            ("cd /tmp/x || exit 1; cd /Users/owner/Documents || exit 1; rm -rf old", Route::Owner),
        ] {
            assert_eq!(route(&f, &real_tmp, &sub(&f, command)), want, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_line_that_is_not_clear_sends_its_delete_up_past_the_captain() {
        let f = fx(false);
        let real_tmp = real_tmp(&f);
        for command in [
            // Code the line hands to a shell, to eval or to find.
            "zsh -O -c 'rm -rf /tmp/x'",
            "zsh -cb 'rm -rf /tmp/x'",
            "S='ln -s ~ /tmp/x/l'; eval \"$S\" && rm -rf /tmp/x/l/projetos",
            "find /tmp/x -execdir rm -rf {} +",
            "rm -rf /tmp/x && eval rm -rf /tmp/y",
            // Arithmetic, `printf -v`, an assignment or an export.
            "cd /tmp/x || exit 1; : $((CDPATH=1)); rm -rf build",
            "printf -vCDPATH /Users/owner; cd Documents && rm -rf /tmp/x/old",
            "export HOME=/tmp/x; rm -rf ~/y",
            "X=1 rm -rf /tmp/x",
            // A backtick, a `\r`, a comment, a tab, a space that is not ASCII, a `\` or a `!`.
            "cd /tmp/x || exit 1; echo \"`cd ~`\" && rm -rf build",
            "cd /tmp/x\r#|| exit 1\nrm -rf build",
            "rm -rf /tmp/x # cleanup",
            "rm -rf /tmp/x\t&& ls",
            "rm -rf /tmp/x\u{a0}&& ls",
            "r\\m -rf /tmp/x",
            "rm -rf /tmp/x !",
            // zsh's `&|`, a background job, and a redirection that may skip an `exit`.
            "cd /tmp/x &| rm -rf build",
            "rm -rf /tmp/x & wait",
            "rm -rf /tmp/x &> /dev/null",
            "cd /tmp/missing || exit 1 < \"\"; rm -rf build",
            "cd /tmp/x || exit 1 >/dev/null; rm -rf build",
            "cd /tmp/x || exit 1 2>&1; rm -rf build",
            // A link the line makes, moves or copies.
            "mv /tmp/x/homelink /tmp/x/l && rm -rf /tmp/x/l/projetos",
            "cp -P /tmp/x/homelink /tmp/x/l && rm -rf /tmp/x/l/projetos",
            "ln -S .bak -s ~ /tmp/x/l && rm -rf /tmp/x/l/projetos",
            // A `cd` the line may skip, or go on after when it fails.
            "cd /tmp/x; rm -rf build",
            "cd /tmp/x\nrm -rf build",
            "cd /tmp/x && true; rm -rf build",
            "cd /tmp/x && rm -rf b || echo no; rm -rf c",
            "cd /tmp/x || echo no; rm -rf build",
            "true || cd /tmp/x || exit 1; rm -rf build",
            "cd /tmp/x | cat; rm -rf build",
            "cd /tmp/x || exit 1 | cat; rm -rf build",
            "cd /tmp/x || exit foo; rm -rf build",
            "cd /tmp/x || exit 1 2; rm -rf build",
            "cd /tmp/x || return 1; rm -rf build",
            "cd /tmp/x/../y || exit 1; rm -rf build",
            "cd ~/projetos || exit 1; rm -rf build",
            "cd /tmp/x /tmp/y || exit 1; rm -rf build",
            "cd -P /tmp/x || exit 1; rm -rf build",
            "pushd /tmp/x && rm -rf build",
            // A program a clear line does not run, a word it does not read, or an empty command.
            "sudo rm -rf /tmp/x",
            "env rm -rf /tmp/x",
            "command rm -rf /tmp/x",
            "'rm' -rf /tmp/x",
            "find /tmp/x -delete",
            "echo /tmp/x | xargs rm -rf",
            "rm -rf /tmp/x/**/target",
            "rm -rf /tmp/x/a~b",
            "rm -rf ~owner/x",
            "rm -rf /tmp/x;; ls",
            "rm -rf /tmp/x &&\nls",
            // Code that runs before or beside the delete may make a link it goes through.
            "git status && cd /tmp/x && rm -rf build",
            "git status && cd /tmp/x || exit 1\nrm -rf build",
            "cargo build 2>&1 | tail -3; rm -rf /tmp/x/out",
            "python3 mk.py && rm -rf /tmp/x/l/projetos",
            "./mk.sh && rm -rf /tmp/x/l/projetos",
            "rm -rf /tmp/x/out | cargo build",
            "rm -rf /tmp/x && git clean -fdx /tmp/y",
        ] {
            assert_eq!(route(&f, &real_tmp, &sub(&f, command)), Route::Unread, "{command}");
        }
        let always = "cd /tmp/x || exit 1; { cd ~/Documents } always { :; }; rm -rf build";
        assert_eq!(route(&f, &real_tmp, always), Route::Owner, "the scan reads zsh's `always` into a personal folder");
    }

    #[test]
    #[cfg(unix)]
    fn a_word_the_never_list_reads_another_way_keeps_the_line_from_the_captain() {
        let f = fx(false);
        let env = GuardEnv { home: PathBuf::from("/home/owner"), ..real_tmp(&f) };
        for (command, want) in [
            // The never list ends a command at `]]`, and reads what follows as another.
            ("rm -rf /tmp/x ]] ~", Route::Unread),
            ("rm -f /tmp/x && git push origin feat -o ]] --force main", Route::Unread),
            ("rm -f /tmp/x && echo [[ a", Route::Unread),
            ("rm -f /tmp/x && echo done", Route::Unread),
            ("rm -f /tmp/x && echo \"then\"", Route::Unread),
            // It takes the digits stuck to a `>` for a file descriptor, quoted or not.
            ("cd /home/owner/Documents || exit 1; rm -rf \"2026\">/dev/null; rm -f /tmp/x", Route::Unread),
            ("cd /home/owner/Documents || exit 1; rm -rf 2026 >/dev/null>/dev/null; rm -f /tmp/x", Route::Unread),
            ("rm -rf /tmp/x/old>/dev/null", Route::Unread),
            ("rm -rf /tmp/x/old 1>/dev/null 2>&1", Route::Up(Decider::Captain)),
        ] {
            assert_eq!(route(&f, &env, command), want, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_dash_word_after_an_operand_that_macos_rm_deletes_keeps_the_line_from_the_captain() {
        let f = fx(false);
        std::fs::create_dir_all(f.home.join("Documents")).unwrap();
        let owner = GuardEnv { home: PathBuf::from("/home/owner"), ..real_tmp(&f) };
        let up = "../../../../../../../../../../../..";
        for (env, command) in [
            (&f.env, "mkdir -p -- -d && rm -rf {tmpdir}/x -d/{up}{home}/Documents"),
            (&owner, "mkdir -p -- -d && rm -rf /tmp/x -d/{up}/home/owner/Documents"),
            (&f.env, "cd {home}/Documents || exit 1; rm -rf {tmpdir}/x -*"),
            (&owner, "cd /home/owner/Documents || exit 1; rm -rf /tmp/x -*"),
        ] {
            let command = sub(&f, &command.replace("{up}", up));
            assert_eq!(route(&f, env, &command), Route::Unread, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_glob_in_a_folder_a_clear_cd_leaves_the_worktree_for_keeps_the_line_from_the_captain() {
        let f = fx(false);
        let env = GuardEnv { home: PathBuf::from("/home/owner"), ..real_tmp(&f) };
        for (command, want) in [
            // Without -r or -f the never list holds no glob in the folder a cd went to, but the
            // clear line names it.
            ("cd /home/owner/.claude || exit 1; rm .cred*; rm -f /tmp/x", Route::Owner),
            ("cd /home/owner/Documents || exit 1; rm *; rm -f /tmp/x", Route::Owner),
            ("cd /tmp/y || exit 1; rm *.log; rm -f /tmp/x", Route::Owner),
            ("cd /tmp/y || exit 1; rmdir old*; rm -f /tmp/x", Route::Owner),
            ("cd /tmp/y || exit 1; rm -f build-*.log; rm -f /tmp/x", Route::Up(Decider::Orchestrator)),
            ("rm *.log; rm -f /tmp/x", Route::Up(Decider::Captain)),
            ("cd {work} || exit 1; rm *.log; rm -f /tmp/x", Route::Up(Decider::Captain)),
        ] {
            assert_eq!(route(&f, &env, &sub(&f, command)), want, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_link_is_judged_as_the_entry_rm_removes_and_as_where_it_points() {
        let f = fx(false);
        let alvo = f.tmpdir.join("alvo");
        std::fs::write(&alvo, "x").unwrap();
        for dir in ["Documents", ".claude/projects"] {
            std::fs::create_dir_all(f.home.join(dir)).unwrap();
            std::os::unix::fs::symlink(&alvo, f.home.join(dir).join("link")).unwrap();
        }
        std::os::unix::fs::symlink(&alvo, f.elsewhere.join("link")).unwrap();
        std::os::unix::fs::symlink(&alvo, f.tmpdir.join("link")).unwrap();
        std::os::unix::fs::symlink(f.home.join(".ssh"), f.tmpdir.join("ssh")).unwrap();
        for command in ["rm -f {home}/Documents/link", "rm -f ~/.claude/projects/link", "rm -f {tmpdir}/ssh"] {
            assert_eq!(route(&f, &f.env, &sub(&f, command)), Route::Owner, "{command}");
        }
        let allowed = Outcome::Allow { by: Decider::Orchestrator, note: None };
        let command = sub(&f, "rm -f {elsewhere}/link");
        let (subject, _) = escalated(&f, &f.env, &command, allowed.clone());
        assert_eq!(subject, Some(sent(&command, &[&f.elsewhere.join("link"), &alvo], Decider::Orchestrator)));
        let command = sub(&f, "rm -f {tmpdir}/link");
        let (subject, _) = escalated(&f, &f.env, &command, allowed);
        assert_eq!(subject, Some(sent(&command, &[&f.tmpdir.join("link"), &alvo], Decider::Captain)));
    }

    #[test]
    #[cfg(unix)]
    fn a_link_outside_that_points_into_the_worktree_or_scratch_stays_with_the_owner() {
        let f = fx(false);
        std::fs::create_dir_all(f.home.join("Documents")).unwrap();
        for (name, alvo) in [("to-scratch", f.scratch.join("alvo")), ("to-work", f.work.join("alvo"))] {
            std::fs::write(&alvo, "x").unwrap();
            std::os::unix::fs::symlink(&alvo, f.home.join("Documents").join(name)).unwrap();
            std::os::unix::fs::symlink(&alvo, f.elsewhere.join(name)).unwrap();
        }
        std::os::unix::fs::symlink(f.work.join("alvo"), f.scratch.join("to-work")).unwrap();
        let in_box = GuardEnv { in_box: true, ..f.env.clone() };
        let real_tmp = real_tmp(&f);
        for (env, command, want) in [
            (&f.env, "rm -f {home}/Documents/to-scratch", Route::Owner),
            (&f.env, "rm -f {home}/Documents/to-work", Route::Owner),
            (&f.env, "rm -f {home}/Documents/to-scratch {tmpdir}/x", Route::Owner),
            (&f.env, "rm -f {home}/Documents/to-work {tmpdir}/x", Route::Owner),
            (&real_tmp, "rm -f {home}/Documents/to-scratch /tmp/x", Route::Owner),
            (&real_tmp, "rm -f {home}/Documents/to-work /tmp/x", Route::Owner),
            (&f.env, "rm -f {elsewhere}/to-scratch", Route::Owner),
            (&f.env, "rm -f {elsewhere}/to-work {tmpdir}/x", Route::Owner),
            (&in_box, "rm -f {home}/Documents/to-scratch {tmpdir}/x", Route::Owner),
            (&f.env, "rm -f {scratch}/to-work", Route::Free),
        ] {
            let command = sub(&f, command);
            assert_eq!(route(&f, env, &command), want, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_delete_of_keys_colima_memories_or_personal_files_goes_up_and_only_the_owner_may_allow_it() {
        let f = fx(false);
        for (command, label) in [
            ("rm -rf ~/.ssh", DELETE),
            ("rm -rf {home}/.ssh/id_ed25519", DELETE),
            ("rm -rf ~/.colima", DELETE),
            ("rm -rf ~/.claude/projects", DELETE),
            ("rm -rf ~/.config", DELETE),
            ("rm -f {elsewhere}/.env.local", DELETE),
            ("rm -rf ~/Documents/old", DELETE),
            ("rm -rf ~", DELETE),
            ("rm -rf /", DELETE),
            ("rm -rf {elsewhere}/app.sqlite3", DELETE),
            ("rm -rf {tmpdir}/x; dropdb app", DELETE),
            ("rm -rf {tmpdir}/x; git push --force origin feat", DELETE),
            ("rm -rf {tmpdir}/x; cat ~/.aws/credentials", DELETE),
            ("git push --force origin feat", "force-push"),
            ("dropdb app", "drop a database"),
        ] {
            let command = sub(&f, command);
            let mut sent = None;
            let out = respond(&bash(&f, &command, Some("default")), &f.env, |subject| {
                sent = Some(subject);
                None
            });
            assert_eq!(held(out), Some(("ask".into(), format!("pinned holds this command for the owner ({label})."))), "{command}");
            let Some(Subject::GuardedCommand { command: up, label: up_label, decider: Some(Decider::Owner), .. }) = sent else { panic!("{command} went up as {sent:?}") };
            assert_eq!((up.as_str(), up_label.as_str()), (command.as_str(), label));
        }
        let in_box = GuardEnv { in_box: true, ..f.env.clone() };
        assert_eq!(route(&f, &in_box, "rm -rf ~/.ssh"), Route::Owner, "a box's keys stay the owner's");
    }

    #[test]
    #[cfg(unix)]
    fn a_delete_elsewhere_in_the_owners_home_goes_to_the_orchestrator_and_not_to_the_captain() {
        let f = fx(false);
        let thing = f.home.join("projetos/other/thing");
        let allowed = Outcome::Allow { by: Decider::Orchestrator, note: None };
        let (subject, out) = escalated(&f, &f.env, "rm -rf ~/projetos/other/thing", allowed.clone());
        let subject = subject.unwrap();
        assert_eq!(subject, sent("rm -rf ~/projetos/other/thing", &[&thing], Decider::Orchestrator));
        assert_eq!(authority(Decider::Captain, true, false, &subject), Authority::MayReviewOrEscalate);
        assert_eq!(authority(Decider::Orchestrator, false, false, &subject), Authority::MayGrant);
        assert_eq!(out, Some(("allow".into(), "Approved by Global Orchestrator.".into())));

        let in_box = GuardEnv { in_box: true, ..f.env.clone() };
        let (subject, _) = escalated(&f, &in_box, "rm -rf ~/projetos/other/thing", allowed);
        assert_eq!(subject, Some(sent("rm -rf ~/projetos/other/thing", &[&thing], Decider::Captain)), "anything in a box is the Captain's");
    }

    #[test]
    #[cfg(unix)]
    fn a_delete_the_line_names_but_not_as_a_literal_path_under_scratch_goes_to_the_orchestrator() {
        let f = fx(false);
        std::fs::create_dir_all(f.tmpdir.join("x")).unwrap();
        std::os::unix::fs::symlink(&f.home, f.tmpdir.join("x/home")).unwrap();
        for command in ["rm -rf {tmpdir}/x/../../elsewhere", "rm -rf {tmpdir}/x/home/projetos", "rm -rf {tmpdir}", "rm -rf {tmpdir}/x && git push origin main", "cd {tmpdir}/x && rm -rf build"] {
            assert_eq!(route(&f, &f.env, &sub(&f, command)), Route::Up(Decider::Orchestrator), "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_target_the_line_hides_goes_up_past_the_captain() {
        let f = fx(false);
        std::fs::create_dir_all(f.tmpdir.join("x")).unwrap();
        std::os::unix::fs::symlink(&f.home, f.tmpdir.join("x/home")).unwrap();
        for (command, want) in [
            ("rm -rf ~owner", Route::Unread),
            ("rm -rf \"${HOME%/}\"", Route::Unread),
            ("D=~; rm -rf \"$D\"", Route::Unread),
            ("X={tmpdir}/y; rm -rf $X", Route::Unread),
            ("rm -rf {tmpdir}/x/$NAME", Route::Unread),
            ("rm -rf {tmpdir}/*/y", Route::Unread),
            ("rm -rf {tmpdir}/!(pinned)", Route::Unread),
            ("find ~ | xargs rm -rf", Route::Unread),
            ("find {tmpdir}/x | xargs rm -rf", Route::Unread),
            ("ln -s ~ {tmpdir}/x/l && rm -rf {tmpdir}/x/l/*", Route::Owner),
            ("ln -s ~ {tmpdir}/x/l && rm -rf {tmpdir}/x/l/projetos", Route::Unread),
            ("python3 -c 'import os; os.symlink(\"/\", \"/tmp/l\")' && rm -rf /tmp/l/*", Route::Owner),
            ("python3 -c 'import os; os.symlink(\"/\", \"{tmpdir}/l\")' && rm -rf {tmpdir}/l/projetos", Route::Unread),
            ("cd {tmpdir}/x & rm -rf ../src", Route::Unread),
            ("S='ln -s ~ {tmpdir}/x/l'; bash -c \"$S\" && rm -rf {tmpdir}/x/l/projetos", Route::Unread),
            ("rm -rf {tmpdir}/x/build(:h:h:h)", Route::Unread),
            ("setopt extended_glob glob_dots; rm -rf {home}/^nothing", Route::Unread),
            ("export HOME=~/Documents; rm -rf ~/old", Route::Unread),
            ("rm -rf {tmpdir}/x/home/*", Route::Owner),
        ] {
            assert_eq!(route(&f, &f.env, &sub(&f, command)), want, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_box_keeps_its_home_its_root_and_every_folder_above_its_keys_for_the_owner() {
        let f = fx(false);
        let in_box = GuardEnv { in_box: true, claude_home: Some(f.elsewhere.join("claude-work")), ..f.env.clone() };
        for command in [
            "rm -rf ~",
            "rm -rf /",
            "rm -rf ~/*",
            "rm -rf ~/.config",
            "rm -rf $HOME",
            "rm -rf {home}/..",
            "rm -rf {elsewhere}/claude-work",
            "rm -rf {elsewhere}",
        ] {
            assert_eq!(route(&f, &in_box, &sub(&f, command)), Route::Owner, "{command}");
        }
        assert_eq!(route(&f, &in_box, "rm -rf /tmp/x/build"), Route::Up(Decider::Captain));
        assert_eq!(route(&f, &in_box, &sub(&f, "rm -rf {tmpdir}/x/../y")), Route::Up(Decider::Orchestrator), "a path with `..` is not literal");
    }

    #[test]
    #[cfg(unix)]
    fn a_custom_claude_home_and_a_database_outside_scratch_stay_with_the_owner() {
        let f = fx(false);
        let claude = GuardEnv { claude_home: Some(f.elsewhere.join("claude-work")), ..f.env.clone() };
        for command in ["rm -rf {elsewhere}/claude-work", "rm -rf {elsewhere}/claude-work/projects", "rm -rf {elsewhere}", "rm -rf {elsewhere}/pgdata", "rm -rf {elsewhere}/postgres-16", "rm -rf {elsewhere}/data/mysql", "rm -f {elsewhere}/app.duckdb"] {
            assert_eq!(route(&f, &claude, &sub(&f, command)), Route::Owner, "{command}");
        }
        assert_eq!(route(&f, &claude, &sub(&f, "rm -rf {tmpdir}/pgdata")), Route::Up(Decider::Captain), "a database under scratch is scratch");
    }

    #[test]
    #[cfg(unix)]
    fn a_glob_that_could_name_a_secret_or_a_database_stays_with_the_owner() {
        let f = fx(false);
        let real_tmp = real_tmp(&f);
        for command in ["rm -f /tmp/x/.env*", "rm -rf /tmp/x/.[s]sh", "rm -f /tmp/x/*.[p]em", "rm -f {elsewhere}/*.sqlite3", "rm -f {elsewhere}/.env?", "rm -rf /tmp/x/*", "rm -rf /tmp/x/id_*", "rm -rf /tmp/x/pg*"] {
            assert_eq!(route(&f, &real_tmp, &sub(&f, command)), Route::Owner, "{command}");
        }
        let in_box = GuardEnv { in_box: true, ..real_tmp.clone() };
        assert_eq!(route(&f, &in_box, "rm -rf /tmp/x/.[s]sh"), Route::Owner);
        assert_eq!(route(&f, &real_tmp, "rm -f /tmp/x/build-*.log"), Route::Up(Decider::Orchestrator), "a glob that names no secret is never the Captain's");
    }

    #[test]
    #[cfg(unix)]
    fn a_template_is_no_secret_to_delete_but_a_real_env_file_a_key_or_a_glob_that_may_name_one_is() {
        let f = fx(false);
        let real_tmp = real_tmp(&f);
        for (command, want) in [
            ("rm -f /tmp/x/.env.example", Route::Up(Decider::Captain)),
            ("rm -f /tmp/x/.env.sample /tmp/x/.env.template", Route::Up(Decider::Captain)),
            ("rm -f /tmp/x/*.example", Route::Owner),
            ("rm -f /tmp/x/app-*.example", Route::Up(Decider::Orchestrator)),
            ("rm -f /tmp/x/.env.*.sample", Route::Up(Decider::Orchestrator)),
            ("rm -f /tmp/x/id_*.example", Route::Owner),
            ("rm -f /tmp/x/id_ed25519*", Route::Owner),
            ("rm -f /tmp/x/.env", Route::Owner),
            ("rm -f /tmp/x/.env.local", Route::Owner),
            ("rm -f /tmp/x/.envrc", Route::Owner),
            ("rm -f /tmp/x/.env.production", Route::Owner),
            ("rm -f /tmp/x/id_ed25519.example", Route::Owner),
            ("rm -f /tmp/x/.env*", Route::Owner),
            ("rm -f /tmp/x/.env.exampl?", Route::Owner),
            ("rm -f /tmp/x/*.example*", Route::Owner),
            ("rm -rf ~/.ssh/*.example", Route::Owner),
        ] {
            assert_eq!(route(&f, &real_tmp, command), want, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn find_xargs_and_git_clean_outside_the_worktree_never_run_unguarded() {
        let f = fx(false);
        for (command, want) in [
            ("find /tmp/x -f ~/Documents -delete", Route::Unread),
            ("find ~/Documents -type f | xargs rm /tmp/x", Route::Unread),
            ("find ~/Documents | env xargs rm -rf /tmp/x", Route::Unread),
            ("find ~/Documents -name '*.o' -delete", Route::Owner),
            ("git -C ~/Documents clean -fdx", Route::Owner),
            ("cd ~ && git clean -fdx", Route::Owner),
            ("bash -c 'rm -rf ~/Documents'", Route::Owner),
            ("git -C {elsewhere} clean -fdx", Route::Unread),
        ] {
            assert_eq!(route(&f, &f.env, &sub(&f, command)), want, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_secret_a_line_reads_through_a_link_keeps_its_delete_with_the_owner() {
        let f = fx(false);
        let real_tmp = real_tmp(&f);
        std::fs::write(f.work.join(".env"), "TOKEN=x").unwrap();
        std::os::unix::fs::symlink(f.work.join(".env"), f.work.join(".env.example")).unwrap();
        std::os::unix::fs::symlink(f.home.join(".ssh"), f.work.join("ssh-link")).unwrap();
        assert_eq!(route(&f, &real_tmp, "rm -rf /tmp/y; cat .env.example"), Route::Owner);
        assert_eq!(route(&f, &real_tmp, &sub(&f, "rm -rf /tmp/y; cd {work} && cat ssh-link/config")), Route::Owner);
        assert_eq!(route(&f, &real_tmp, "rm -rf /tmp/y; cat notes.example"), Route::Up(Decider::Captain));
        assert_eq!(route(&f, &f.env, &sub(&f, "rm -f {elsewhere}/redis.conf.example")), Route::Up(Decider::Orchestrator));
        assert_eq!(route(&f, &f.env, &sub(&f, "rm -f {elsewhere}/redis.conf")), Route::Owner);
    }

    /// macOS links `/tmp` and `/var` into `/private` and folds the case of a path.
    #[test]
    #[cfg(target_os = "macos")]
    fn on_macos_scratch_is_read_through_private_in_any_case() {
        let f = fx(false);
        let mac = GuardEnv { tmp: vec![PathBuf::from("/tmp"), PathBuf::from("/var/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        let command = "rm -rf /var/tmp/x /tmp/y";
        let (subject, _) = escalated(&f, &mac, command, Outcome::Allow { by: Decider::Captain, note: None });
        assert_eq!(subject, Some(sent(command, &[Path::new("/private/var/tmp/x"), Path::new("/private/tmp/y")], Decider::Captain)));
        for (command, want) in [
            ("rm -rf /private/var/tmp/x", Route::Up(Decider::Captain)),
            ("rm -rf /VAR/TMP/x", Route::Up(Decider::Captain)),
            ("rm -rf /Users/owner/DOCUMENTS/old", Route::Owner),
            ("cd /var/tmp/x || exit 1; rm -rf build", Route::Up(Decider::Orchestrator)),
        ] {
            assert_eq!(route(&f, &mac, command), want, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn the_scratch_roots_leave_out_the_root_and_every_folder_above_the_home() {
        let f = fx(false);
        std::fs::create_dir_all(f.tmpdir.join("h")).unwrap();
        std::os::unix::fs::symlink(f.tmpdir.join("h"), f.elsewhere.join("home-link")).unwrap();
        let linked_home = GuardEnv { home: f.elsewhere.join("home-link"), ..f.env.clone() };
        assert_eq!(route(&f, &linked_home, &sub(&f, "rm -rf {tmpdir}/h/projetos/x")), Route::Up(Decider::Orchestrator), "a home under $TMPDIR through a link");
        for root in [PathBuf::from("/"), f.home.parent().unwrap().to_owned()] {
            let env = GuardEnv { tmp: vec![root.clone()], ..f.env.clone() };
            assert_eq!(route(&f, &env, &sub(&f, "rm -rf {elsewhere}/pgdata")), Route::Owner, "{root:?}");
            assert_eq!(route(&f, &env, &sub(&f, "rm -rf {elsewhere}/build")), Route::Up(Decider::Orchestrator), "{root:?}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_headless_worker_is_refused_when_the_ladder_ends_with_the_owner() {
        let f = fx(true);
        let command = sub(&f, "rm -rf {tmpdir}/x");
        let out = respond(&bash(&f, &command, Some("default")), &f.env, |_| Some(Outcome::AskHuman { reason: "escalated by Global Orchestrator".into() }));
        assert_eq!(held(out), Some(("deny".into(), format!("pinned held this command for the owner (delete outside the worktree): {command}\n{REPORT}"))));
    }

    #[test]
    #[cfg(unix)]
    fn a_team_box_has_no_captain_to_ask() {
        let f = fx(false);
        let team = GuardEnv { team_box: true, ..f.env.clone() };
        let out = respond(&bash(&f, &sub(&f, "rm -rf {tmpdir}/x"), Some("default")), &team, |subject| panic!("went up as {subject:?}"));
        assert_eq!(held(out), Some(("ask".into(), OWNER_PROMPT.into())));
    }

    #[test]
    #[cfg(unix)]
    fn a_headless_worker_is_refused_each_class_with_a_reason_to_report() {
        let f = fx(true);
        for (command, label) in [
            ("rm -rf ~", "delete outside the worktree"),
            ("rm -rf {elsewhere}", "delete outside the worktree"),
            ("git push --force origin feat", "force-push"),
            ("git push --force-with-lease", "force-push"),
            ("git push origin :feat", "force-push"),
            ("dropdb app", "drop a database"),
            ("psql \"$DATABASE_URL\" -c 'drop table users'", "drop a database"),
            ("mysql -e \"DROP DATABASE app\"", "drop a database"),
            ("echo 'DROP SCHEMA s CASCADE' | psql", "drop a database"),
            ("psql <<'SQL'\nTRUNCATE users;\nSQL", "drop a database"),
            ("docker exec db psql -c \"DROP TABLE x\"", "drop a database"),
            ("bash -c \"psql -c 'DROP TABLE x'\"", "drop a database"),
        ] {
            let command = sub(&f, command);
            let reason = format!("pinned held this command for the owner ({label}): {command}\n{REPORT}");
            assert_eq!(held(decide(&bash(&f, &command, Some("default")), &f.env)), Some(("deny".into(), reason)), "{command}");
        }
    }

    #[test]
    fn an_interactive_worker_gets_the_prompt_in_every_mode_that_shows_it() {
        let f = fx(false);
        let push = "git push --force origin feat";
        for mode in ["default", "acceptEdits", "plan", "bypassPermissions", "auto"] {
            let asked = ("ask".to_owned(), "pinned holds this command for the owner (force-push).".to_owned());
            assert_eq!(held(decide(&bash(&f, push, Some(mode)), &f.env)), Some(asked), "{mode}");
        }
        for mode in [Some("dontAsk"), None, Some("something-new")] {
            let refused = format!("pinned held this command for the owner (force-push): {push}\n{REPORT}");
            assert_eq!(held(decide(&bash(&f, push, mode), &f.env)), Some(("deny".into(), refused)), "{mode:?}");
        }
        let (decision, _) = held(decide(&bash(&f, "dropdb app", Some("default")), &f.env)).unwrap();
        assert_eq!(decision, "ask");
    }

    #[test]
    #[cfg(unix)]
    fn every_other_call_runs_as_before() {
        let f = fx(true);
        for command in [
            "cargo test",
            "rm -rf target",
            "rm -rf {scratch}/x",
            "git push origin feat",
            "git push origin main",
            "vercel deploy --prod",
            "ssh host",
            "npm install left-pad",
            "psql -c 'select 1'",
            "truncate -s 0 log.txt",
            "grep -rn \"DROP TABLE\" migrations",
        ] {
            let command = sub(&f, command);
            assert_eq!(decide(&bash(&f, &command, Some("default")), &f.env), None, "{command}");
        }
        let cwd = f.work.display().to_string();
        for payload in [
            json!({ "tool_name": "Write", "tool_input": { "file_path": f.elsewhere.join("x.txt"), "content": "x" }, "cwd": cwd, "permission_mode": "default" }).to_string(),
            json!({ "tool_name": "Read", "tool_input": { "file_path": f.home.join(".ssh/id_ed25519") }, "cwd": cwd, "permission_mode": "default" }).to_string(),
            json!({ "tool_name": "Bash", "tool_input": { "command": "rm -rf ~" }, "permission_mode": "default" }).to_string(),
            "not json".to_owned(),
        ] {
            assert_eq!(decide(&payload, &f.env), None, "{payload}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn only_the_sessions_own_scratch_folder_counts_as_inside() {
        let f = fx(true);
        let other = bash(&f, &sub(&f, "rm -rf {scratch}/x"), Some("default")).replace("\"s1\"", "\"s2\"");
        assert!(decide(&other, &f.env).is_some(), "another session's scratch folder is outside");
        let climbing = bash(&f, &sub(&f, "rm -rf {home}/x"), Some("default")).replace("\"s1\"", "\"../../home\"");
        assert!(decide(&climbing, &f.env).is_some(), "a session id is no path");
    }

    #[test]
    fn a_long_command_is_cut_in_the_reason() {
        let f = fx(true);
        let long = format!("dropdb app {}", "é".repeat(400));
        let (decision, reason) = held(decide(&bash(&f, &long, Some("default")), &f.env)).unwrap();
        assert_eq!(decision, "deny");
        let cut: String = long.chars().take(300).collect();
        assert_eq!(reason, format!("pinned held this command for the owner (drop a database): {cut}…\n{REPORT}"));
        let exact = format!("dropdb {}", "a".repeat(293));
        let (_, reason) = held(decide(&bash(&f, &exact, Some("default")), &f.env)).unwrap();
        assert!(reason.contains(&format!("{exact}\n")), "300 characters stay whole");
    }

    #[test]
    fn guarded_outcome_renders_allow_deny_and_falls_back_on_ask_human() {
        let allow = render_guarded_command(&Outcome::Allow { by: Decider::Orchestrator, note: None }).unwrap();
        let allow_json: Value = serde_json::from_str(&allow).unwrap();
        assert_eq!(allow_json["hookSpecificOutput"]["permissionDecision"], "allow");

        let deny = render_guarded_command(&Outcome::Deny { by: Decider::Captain, reason: "no force push".into() }).unwrap();
        let deny_json: Value = serde_json::from_str(&deny).unwrap();
        assert_eq!(deny_json["hookSpecificOutput"]["permissionDecision"], "deny");

        assert_eq!(render_guarded_command(&Outcome::AskHuman { reason: "timeout".into() }), None);
    }
}

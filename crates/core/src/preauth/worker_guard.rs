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
//! A held command goes up the escalation ladder through the node's socket, as a worker's
//! permission request does, unless only the owner may approve it. Who decides:
//! - the owner alone: a force-push, a dropped database, a line that names a credential, and a
//!   delete that reaches keys and tokens, `.env` files, `~/.colima`, a Claude home (memories and
//!   transcripts), a local database, the home, the root or a personal folder in the home. So does
//!   a delete whose target the line hides: behind a variable, a glob before its last part or one
//!   that could name any of these, a pipe, or a link or code that runs earlier on the line. In a
//!   box the home, the root and the folders above keys and tokens stay the owner's too;
//! - the Captain: a delete whose every target is a literal path strictly under `/tmp` or `$TMPDIR`,
//!   or any literal path in a box (`PINNED_BOX=1`), on a line that hits nothing else on the list;
//! - the Global Orchestrator: any other delete. The Captain sees it and passes it on or denies it.
//!
//! The escalation carries the class and the paths. Nothing is allowed without someone deciding.
//!
//! When no one above the worker decides (the owner alone, no node, a team's box, or the Global
//! Orchestrator escalates or does not answer), a worker that can show Claude Code's permission
//! prompt gets it (`ask`), and Needs you lists it as an approval. A headless worker (`claude -p`),
//! or a session whose mode is `dontAsk`, missing or unknown, has the command refused (`deny`), with
//! a reason that tells it to report the step as needing the owner.
//!
//! Manual check, Claude Code 2.1.331: a `--settings` with a Bash PreToolUse hook that always
//! printed `ask`, asked to run `echo hi`. Launch 1, default mode with the allow rule
//! `Bash(echo:*)`: the prompt showed. Launch 2, `--dangerously-skip-permissions` (the payload's
//! mode is `bypassPermissions`): the prompt showed. Launch 3, `--permission-mode auto`: the prompt
//! showed. So `bypassPermissions` and `auto` ask too.

use super::never::{hits, path_comps, secret, template, walk, Ask, AskCtx, NeverHit, NeverItem, Target, CREDENTIALS, ENV_FILE, KEY_FILES, SSH_KEYS};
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
/// What under the home only the owner may delete, with the class an owner's prompt names.
const OWNERS_ALONE: [(&str, &str); 19] = [
    (".ssh", "credentials"),
    (".aws", "credentials"),
    (".gnupg", "credentials"),
    (".kube", "credentials"),
    (".docker", "credentials"),
    (".config/gh", "credentials"),
    (".config/gcloud", "credentials"),
    (".config/pinned", "pinned's config"),
    (".colima", "colima"),
    (".claude", "memories and transcripts"),
    (".codex", "memories and transcripts"),
    ("Desktop", "personal files"),
    ("Documents", "personal files"),
    ("Downloads", "personal files"),
    ("Pictures", "personal files"),
    ("Movies", "personal files"),
    ("Music", "personal files"),
    ("Library", "personal files"),
    ("Public", "personal files"),
];
/// The classes of `OWNERS_ALONE` that stay the owner's in a box: they hold keys and tokens, a Claude
/// or Codex home's login among them.
const IN_A_BOX: [&str; 3] = ["credentials", "memories and transcripts", "pinned's config"];
/// Besides the credentials themselves, names a glob may not reach: the folders credentials sit
/// in, a Claude or Codex home, and colima.
const KEPT_NAMES: [&str; 7] = [".config", "application support", ".claude", ".codex", ".docker", "proc", ".colima"];
/// The start of a folder name a local database server keeps its data in.
const DATABASE_DIRS: [&str; 5] = ["postgres", "pgdata", "mysql", "mongodb", "redis"];
const DATABASE_FILES: [&str; 4] = [".db", ".sqlite", ".sqlite3", ".duckdb"];

/// What the hook knows besides the payload.
#[derive(Debug, Clone, Default)]
pub struct GuardEnv {
    /// The session runs as `claude -p`, where no prompt can show.
    pub headless: bool,
    /// `CLAUDE_PROJECT_DIR`: where the session started, which a `cd` does not move.
    pub project_dir: Option<PathBuf>,
    pub home: PathBuf,
    /// `CLAUDE_CONFIG_DIR`, when absolute: the session's own Claude home.
    pub claude_home: Option<PathBuf>,
    /// Where Claude Code keeps each session's scratchpad.
    pub claude_tmp: PathBuf,
    /// The folders whose entries are scratch: `/tmp` and `$TMPDIR`.
    pub tmp: Vec<PathBuf>,
    /// The session runs in a box (`PINNED_BOX=1`), where nothing is the owner's but its keys.
    pub in_box: bool,
    /// The session runs in a team's box, which has no Captain to ask.
    pub team_box: bool,
}

impl GuardEnv {
    fn from_process(headless: bool) -> GuardEnv {
        let tmpdir = std::env::var_os("TMPDIR").map(PathBuf::from).filter(|p| p.is_absolute());
        GuardEnv {
            headless,
            project_dir: std::env::var("CLAUDE_PROJECT_DIR").ok().filter(|v| !v.is_empty()).map(PathBuf::from),
            home: crate::machine::home(),
            claude_home: std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).filter(|p| p.is_absolute()),
            claude_tmp: crate::machine::claude_tmp(),
            tmp: [PathBuf::from("/tmp")].into_iter().chain(tmpdir).collect(),
            in_box: std::env::var(crate::agent::BOX_ENV).ok().as_deref() == Some("1"),
            team_box: crate::team_call::in_team_box(),
        }
    }
}

/// A held command: who above the worker may decide it, and what the hook says when no one does.
struct Hold {
    /// What goes up to the Captain or the Global Orchestrator; `None` when only the owner may
    /// approve it.
    escalation: Option<Subject>,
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
pub fn respond(payload: &str, env: &GuardEnv, escalate: impl FnOnce(Subject) -> Option<Outcome>) -> Option<String> {
    let hold = hold(payload, env)?;
    let decided = hold.escalation.filter(|_| !env.team_box).and_then(escalate).and_then(|out| render_guarded_command(&out));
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
    let found = hits(&ctx, &Ask::Bash { command });
    let is = |item: NeverItem| found.iter().any(|hit| hit.item == item);
    let drops = drops_database(command);
    let (label, escalation) = if is(NeverItem::DeleteOutside) {
        let owners = is(NeverItem::ForcePush) || is(NeverItem::Secrets) || drops;
        (NeverItem::DeleteOutside.label(), if owners { None } else { delete_route(command, &found, env) })
    } else if is(NeverItem::ForcePush) {
        (NeverItem::ForcePush.label(), None)
    } else if drops {
        (DROP_DATABASE, None)
    } else {
        return None;
    };
    let prompts = !env.headless && hook["permission_mode"].as_str().is_some_and(|mode| PROMPTING.contains(&mode));
    Some(Hold { escalation, fallback: fallback_output(command, label, prompts) })
}

/// A delete the owner need not see: the escalation that names the lowest tier that may allow it.
/// `None` when a target is the owner's alone, or the line hides it.
fn delete_route(command: &str, found: &[NeverHit], env: &GuardEnv) -> Option<Subject> {
    // The scan reads no brace expansion, extended glob, zsh `^` glob or `(:h)` qualifier in a target.
    if command.contains(['{', '}', '(', ')', '^']) {
        return None;
    }
    let roots = scratch_roots(env);
    let deletes: Vec<&NeverHit> = found.iter().filter(|hit| hit.item == NeverItem::DeleteOutside).collect();
    let mut captain = deletes.len() == found.len();
    let mut paths = vec![];
    for hit in &deletes {
        match hit.target.as_ref()? {
            Target::Path { path, literal } => {
                if owners_alone(path, env).is_some() {
                    return None;
                }
                let comps = path_comps(path);
                let scratch = roots.iter().any(|root| comps.len() > root.len() && comps.starts_with(root));
                captain &= *literal && (env.in_box || scratch);
                paths.push(path.display().to_string());
            }
            Target::Glob { dir, pattern } => {
                if owners_alone(dir, env).is_some() || may_name_kept(pattern) {
                    return None;
                }
                captain = false;
                paths.push(dir.join(pattern).display().to_string());
            }
        }
    }
    paths.dedup();
    Some(Subject::GuardedCommand {
        command: command.to_owned(),
        label: NeverItem::DeleteOutside.label().to_owned(),
        paths,
        decider: Some(if captain { Decider::Captain } else { Decider::Orchestrator }),
    })
}

/// `/tmp` and `$TMPDIR`, as components, but neither the root nor the home or a folder above it.
fn scratch_roots(env: &GuardEnv) -> Vec<Vec<String>> {
    let home = path_comps(&walk(&env.home));
    env.tmp.iter().map(|root| path_comps(&walk(root))).filter(|root| !root.is_empty() && !home.starts_with(root)).collect()
}

/// Why only the owner may delete `path`, if so. In a box, where the rest is the box's, the home,
/// the folders above it, and the folders that hold keys and tokens and the folders above them are
/// still the owner's.
fn owners_alone(path: &Path, env: &GuardEnv) -> Option<&'static str> {
    let comps = path_comps(path);
    if let Some(what) = secret(&comps) {
        return Some(what);
    }
    if path_comps(&walk(&env.home)).starts_with(&comps) {
        return Some("the home");
    }
    let claude = env.claude_home.clone().map(|home| (home, "memories and transcripts"));
    let kept = OWNERS_ALONE.iter().map(|(rel, what)| (env.home.join(rel), *what)).chain(claude).filter(|(_, what)| !env.in_box || IN_A_BOX.contains(what));
    // Deleting a folder deletes what is in it, so a kept folder's parents are kept too.
    for (root, what) in kept {
        let root = path_comps(&walk(&root));
        if comps.starts_with(&root) || root.starts_with(&comps) {
            return Some(what);
        }
    }
    if env.in_box {
        return None;
    }
    if comps.iter().any(|c| c == ".colima") {
        return Some("colima");
    }
    let scratch = scratch_roots(env).iter().any(|root| comps.starts_with(root));
    let database = comps.iter().any(|c| !template(c) && DATABASE_DIRS.iter().any(|dir| c.starts_with(dir))) || comps.last().is_some_and(|last| DATABASE_FILES.iter().any(|ext| last.ends_with(ext)));
    (database && !scratch).then_some("a local database")
}

/// Whether a name the glob `pattern` matches could be one only the owner may delete. What stands
/// from its first glob to its last may be anything, so a doubt counts as a match. A pattern whose
/// tail is a template's ending, as `*.example`, matches only templates, which hold no secret.
fn may_name_kept(pattern: &str) -> bool {
    let head = &pattern[..pattern.find(['*', '?', '[']).unwrap_or(pattern.len())];
    let tail = &pattern[pattern.rfind(['*', '?', ']']).map_or(pattern.len(), |at| at + 1)..];
    let starts = |name: &str| head.starts_with(name) || name.starts_with(head);
    let ends = |name: &str| tail.ends_with(name) || name.ends_with(tail);
    CREDENTIALS.iter().chain(&KEPT_NAMES).any(|name| starts(name) && ends(name))
        || (!template(tail) && SSH_KEYS.iter().chain(&DATABASE_DIRS).chain([&ENV_FILE]).any(|name| starts(name)))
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
    use crate::escalation::{authority, Authority};

    const REPORT: &str = "Only the owner may approve it. Do not try to do this step another way. Report this step as needing the owner, then go on with the rest of your task.";
    const DELETE: &str = "delete outside the worktree";
    const OWNER_PROMPT: &str = "pinned holds this command for the owner (delete outside the worktree).";

    #[cfg_attr(not(unix), allow(dead_code))]
    struct Fx {
        _tmp: tempfile::TempDir,
        work: PathBuf,
        home: PathBuf,
        elsewhere: PathBuf,
        /// The session's scratch folder, under the Claude temp root.
        scratch: PathBuf,
        /// The stand-in for `$TMPDIR`.
        tmpdir: PathBuf,
        env: GuardEnv,
    }

    /// A worktree holding `.git`, a home, a folder outside both, session `s1`'s scratch folder, and
    /// a `$TMPDIR`, which is the only scratch root: the fixture itself sits under `/tmp`.
    fn fx(headless: bool) -> Fx {
        let tmp = tempfile::tempdir().unwrap();
        let base = dunce::canonicalize(tmp.path()).unwrap();
        let (work, home, elsewhere, claude_tmp, tmpdir) = (base.join("work"), base.join("home"), base.join("elsewhere"), base.join("claude-tmp"), base.join("T"));
        let scratch = claude_tmp.join(crate::machine::claude_slug(&work)).join("s1");
        for dir in [work.join(".git"), home.join(".ssh"), elsewhere.clone(), scratch.clone(), tmpdir.clone()] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let env = GuardEnv { headless, project_dir: Some(work.clone()), home: home.clone(), claude_tmp, tmp: vec![tmpdir.clone()], ..GuardEnv::default() };
        Fx { _tmp: tmp, work, home, elsewhere, scratch, tmpdir, env }
    }

    /// `s` with each `{name}` a path of the fixture.
    #[cfg(unix)]
    fn sub(f: &Fx, s: &str) -> String {
        let show = |p: &Path| p.display().to_string();
        s.replace("{work}", &show(&f.work))
            .replace("{home}", &show(&f.home))
            .replace("{elsewhere}", &show(&f.elsewhere))
            .replace("{scratch}", &show(&f.scratch))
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
        Owner,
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
            (None, _) => Route::Free,
            (Some(_), None) => Route::Owner,
            (Some(_), Some(Subject::GuardedCommand { decider: Some(decider), .. })) => Route::Up(decider),
            (Some(_), Some(subject)) => panic!("{command} went up as {subject:?}"),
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
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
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

    #[test]
    #[cfg(unix)]
    fn a_delete_of_keys_colima_memories_or_personal_files_stays_with_the_owner() {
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
            let out = respond(&bash(&f, &command, Some("default")), &f.env, |subject| panic!("{command} went up as {subject:?}"));
            assert_eq!(held(out), Some(("ask".into(), format!("pinned holds this command for the owner ({label})."))), "{command}");
        }
        let in_box = GuardEnv { in_box: true, ..f.env.clone() };
        let out = respond(&bash(&f, "rm -rf ~/.ssh", Some("default")), &in_box, |subject| panic!("went up as {subject:?}"));
        assert_eq!(held(out), Some(("ask".into(), OWNER_PROMPT.into())), "a box's keys stay the owner's");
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
        for command in [
            "rm -rf {tmpdir}/x/../../elsewhere",
            "rm -rf {tmpdir}/x/home/projetos",
            "rm -rf {tmpdir}",
            "rm -rf {tmpdir}/x && git push origin main",
            "git status && cd {tmpdir}/x && rm -rf build",
        ] {
            assert_eq!(route(&f, &f.env, &sub(&f, command)), Route::Up(Decider::Orchestrator), "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_target_the_line_hides_stays_with_the_owner() {
        let f = fx(false);
        std::fs::create_dir_all(f.tmpdir.join("x")).unwrap();
        for command in [
            "rm -rf ~owner",
            "rm -rf \"${HOME%/}\"",
            "D=~; rm -rf \"$D\"",
            "X={tmpdir}/y; rm -rf $X",
            "rm -rf {tmpdir}/x/$NAME",
            "rm -rf {tmpdir}/*/y",
            "rm -rf {tmpdir}/!(pinned)",
            "find ~ | xargs rm -rf",
            "find {tmpdir}/x | xargs rm -rf",
            "ln -s ~ {tmpdir}/x/l && rm -rf {tmpdir}/x/l/*",
            "ln -s ~ {tmpdir}/x/l && rm -rf {tmpdir}/x/l/projetos",
            "python3 -c 'import os; os.symlink(\"/\", \"/tmp/l\")' && rm -rf /tmp/l/*",
            "python3 -c 'import os; os.symlink(\"/\", \"{tmpdir}/l\")' && rm -rf {tmpdir}/l/projetos",
            "cd {tmpdir}/x & rm -rf ../src",
            "S='ln -s ~ {tmpdir}/x/l'; bash -c \"$S\" && rm -rf {tmpdir}/x/l/projetos",
            "rm -rf {tmpdir}/x/build(:h:h:h)",
            "setopt extended_glob glob_dots; rm -rf {home}/^nothing",
            "export HOME=~/Documents; rm -rf ~/old",
        ] {
            assert_eq!(route(&f, &f.env, &sub(&f, command)), Route::Owner, "{command}");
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
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        for command in [
            "rm -f /tmp/x/.env*",
            "rm -rf /tmp/x/.[s]sh",
            "rm -f /tmp/x/*.[p]em",
            "rm -f {elsewhere}/*.sqlite3",
            "rm -f {elsewhere}/.env?",
            "cd {elsewhere} && rm .envrc*",
            "rm -rf /tmp/x/*",
            "rm -rf /tmp/x/id_*",
            "rm -rf /tmp/x/pg*",
        ] {
            assert_eq!(route(&f, &real_tmp, &sub(&f, command)), Route::Owner, "{command}");
        }
        let in_box = GuardEnv { in_box: true, ..real_tmp.clone() };
        assert_eq!(route(&f, &in_box, "rm -rf /tmp/x/.[s]sh"), Route::Owner);
        assert_eq!(route(&f, &real_tmp, "rm -f /tmp/x/build-*.log"), Route::Up(Decider::Orchestrator), "a glob that names no secret is never the Captain's");
    }

    #[test]
    #[cfg(unix)]
    fn a_template_is_no_secret_to_delete_but_a_real_env_file_or_a_glob_that_may_name_one_is() {
        let f = fx(false);
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        for (command, want) in [
            ("rm -f /tmp/x/.env.example", Route::Up(Decider::Captain)),
            ("rm -f /tmp/x/.env.sample /tmp/x/.env.template", Route::Up(Decider::Captain)),
            ("rm -f /tmp/x/id_ed25519.example", Route::Up(Decider::Captain)),
            ("rm -f /tmp/x/*.example", Route::Up(Decider::Orchestrator)),
            ("rm -f /tmp/x/.env.*.sample", Route::Up(Decider::Orchestrator)),
            ("rm -f /tmp/x/.env", Route::Owner),
            ("rm -f /tmp/x/.env.local", Route::Owner),
            ("rm -f /tmp/x/.envrc", Route::Owner),
            ("rm -f /tmp/x/.env.production", Route::Owner),
            ("rm -f /tmp/x/.env*", Route::Owner),
            ("rm -f /tmp/x/.env.exampl?", Route::Owner),
            ("rm -f /tmp/x/*.example*", Route::Owner),
            ("rm -f /tmp/x/id_*.example", Route::Up(Decider::Orchestrator)),
            ("rm -rf ~/.ssh/*.example", Route::Owner),
        ] {
            assert_eq!(route(&f, &real_tmp, command), want, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn find_xargs_and_git_clean_outside_the_worktree_never_run_unguarded() {
        let f = fx(false);
        for command in [
            "find /tmp/x -f ~/Documents -delete",
            "find -L ~/Documents -delete",
            "find -H ~/Documents -delete",
            "find -P ~/Documents -delete",
            "find ~/Documents -type f | xargs rm /tmp/x",
            "find ~/Documents | env xargs rm -rf /tmp/x",
            "find ~/Documents -type f | xargs rm",
            "git -C ~/Documents clean -fdx",
            "git -C{home}/Documents clean -fdx",
            "git --work-tree={home}/Documents clean -fdx",
            "git --work-tree {home}/Documents clean -fdx",
            "cd ~ && git clean -fdx",
            "GIT_WORK_TREE=$HOME/Documents git clean -fdx",
            "find -- ~/Documents -delete",
            "find ~/Documents -exec env rm -rf {} +",
            "=rm -rf ~/Documents",
            "bash -c -e 'rm -rf ~/Documents'",
            "bash -c -- 'rm -rf ~/Documents'",
        ] {
            assert_eq!(route(&f, &f.env, &sub(&f, command)), Route::Owner, "{command}");
        }
        assert_eq!(route(&f, &f.env, &sub(&f, "git -C {elsewhere} clean -fdx")), Route::Up(Decider::Orchestrator));
        assert_eq!(route(&f, &f.env, &sub(&f, "find -L {tmpdir}/x -delete")), Route::Up(Decider::Captain));
    }

    #[test]
    #[cfg(unix)]
    fn a_cd_that_may_not_have_run_leaves_the_folder_unknown() {
        let f = fx(false);
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        for command in [
            "cd ~/Documents && cd /tmp | rm -rf old",
            "cd ~/Documents; false && cd /tmp; rm -rf old",
            "cd ~/Documents; true || cd /tmp && rm -rf old",
            "cd ~/Documents; cd /tmp & rm -rf old",
            "cd ~/Documents; cd /tmp/$X && rm -rf old",
        ] {
            assert_eq!(route(&f, &real_tmp, command), Route::Owner, "{command}");
        }
        assert_eq!(route(&f, &real_tmp, "cd /tmp && rm -rf old"), Route::Up(Decider::Orchestrator));
    }

    #[test]
    #[cfg(unix)]
    fn a_cd_the_line_stops_on_when_it_fails_moves_the_folder() {
        let f = fx(false);
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        for (command, want) in [
            ("cd /tmp/x || exit; rm -rf build", Route::Up(Decider::Orchestrator)),
            ("cd /tmp/x || exit 1; rm -rf build", Route::Up(Decider::Orchestrator)),
            ("cd /tmp/x || exit 1 && rm -rf build", Route::Up(Decider::Orchestrator)),
            ("cd /tmp/x && rm -rf build", Route::Up(Decider::Orchestrator)),
            ("git status && cd /tmp/x || exit 1\nrm -rf build", Route::Up(Decider::Orchestrator)),
            ("cd /tmp/x || exit 1; cd /Users/owner/Documents || exit 1; rm -rf old", Route::Owner),
            ("cd {elsewhere} || exit 1; cd {work} || exit 1; rm -rf build", Route::Free),
            ("cd {elsewhere} && cd {work} || exit; rm -rf build", Route::Free),
            ("cd {work} && rm -rf build", Route::Free),
            ("cd {work} || exit; rm -rf build", Route::Free),
            ("cd {work} || exit 1; rm -rf build", Route::Free),
        ] {
            assert_eq!(route(&f, &real_tmp, &sub(&f, command)), want, "{command}");
        }
        for command in [
            // When the `cd` fails the `rm` runs where the shell was, which the guard can't vouch for.
            "cd /tmp/x; rm -rf build",
            "cd /tmp/x\nrm -rf build",
            "cd {work}; rm -rf build",
            "cd {work}\nrm -rf build",
            "pushd {work}; rm -rf build",
            "cd /tmp/x || exit 1 && cd /tmp/y; rm -rf build",
            "cd {elsewhere} || exit 1; cd {work}; rm -rf build",
            "(cd {work}; rm -rf build)",
            "cd /tmp/x || true; rm -rf build",
            "cd /tmp/x || echo no; rm -rf build",
            "cd /tmp/x || exit 1 | cat; rm -rf build",
            "cd /tmp/x | cat; rm -rf build",
            "cd /tmp/x & rm -rf build",
            "cd /tmp/x || exit 1 & rm -rf build",
            "cd /tmp/$X || exit 1; rm -rf build",
            "cd /tmp/x* || exit 1; rm -rf build",
            // Bash's `return` outside a function fails and the line goes on.
            "git status && cd /tmp/x || return 1; rm -rf build",
            "cd /tmp/x || return; rm -rf build",
            "cd /tmp/x || return 2; rm -rf build",
            "cd {work} || return 1\nrm -rf build",
        ] {
            assert_eq!(route(&f, &real_tmp, &sub(&f, command)), Route::Owner, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_wrapped_cd_leaves_the_folder_unknown() {
        let f = fx(false);
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        // `command cd` in zsh and `env cd` anywhere run `/usr/bin/cd`, which moves no one.
        for command in [
            "builtin cd ~/Documents || exit; rm -rf old",
            "command cd ~/Documents && rm -rf old",
            "env cd ~/Documents && rm -rf old",
            "nohup cd ~/Documents && rm -rf old",
            "cd ~/Documents || exit 1; command cd {work} && rm -rf old",
            "cd ~/Documents || exit 1; builtin cd {work} || exit 1; rm -rf old",
        ] {
            assert_eq!(route(&f, &real_tmp, &sub(&f, command)), Route::Owner, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn outside_a_simple_line_a_relative_delete_has_no_folder() {
        let f = fx(false);
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        for command in [
            // A substitution, a subshell, a group, a body, a pipe or a `&`.
            "cd {work}; (rm -rf build)",
            "cd {work}; echo $(rm -rf build)",
            "cd {work}; echo `rm -rf build`",
            "cd {work} && (rm -rf build)",
            "cd {work} || exit 1; (rm -rf build)",
            "cd {work} || exit 1; echo $(rm -rf build)",
            "cd {work} || exit 1; for i in 1 2; do rm -rf build; done",
            "cd {work} || exit 1; f() { rm -rf build; }; f",
            "cd {work} || exit 1; if true; then rm -rf build; fi",
            "cd ~/Documents || exit 1; cd {work} & (rm -rf old)",
            "cd ~/Documents || exit 1; cd {work}/missing || (true) && rm -rf old",
            "cd ~/Documents || exit 1; cd {work}/missing || (exit 1); rm -rf old",
            "cd ~/Documents || exit 1; cd {work} || exit 1 & echo $(rm -rf old)",
            "cd ~/Documents || exit 1; cd {work} || exit 1 && echo $(true) & rm -rf old",
            "cd ~/Documents || exit 1; true || { :; cd {work} || exit 1; }; rm -rf old",
            "cd ~/Documents || exit 1; { :; cd {work} || exit 1; } & rm -rf old",
            "{ :; cd {work} || exit 1; } | cat; rm -rf old",
            "cd ~/Documents || exit 1; echo $(ca\\\nse x in x) cd {work} || exit 1 ;; esac); rm -rf old",
            "cd ~/Documents || exit 1; echo $(case x { x) cd {work} || exit 1 ;; }); rm -rf old",
            // A descriptor or a here-document skips the `exit`.
            "cd ~/Documents || exit 1; cd {work}/missing || exit 1 >&9; rm -rf old",
            "cd ~/Documents || exit 1; cd {work}/missing || exit 1 <<EOF; rm -rf old",
            // zsh's `chdir`, `auto_cd` and aliases move the shell too.
            "chdir ~/Documents && rm -rf old",
            "cd /tmp/x || exit 1; chdir ~/Documents; rm -rf old",
            "setopt auto_cd; ~/Documents && rm -rf old",
            "setopt auto_cd; ~/Documents && bash -c 'rm -rf old'",
            "alias go='cd ~/Documents'\ngo && rm -rf old",
            "~/Documents && rm -rf old",
            "echo cd; $_ ~/Documents && rm -rf old",
            "echo cd; builtin $_ ~/Documents && rm -rf old",
            "echo cd; command c? ~/Documents && rm -rf old",
            "trap 'cd ~/Documents' DEBUG; rm -rf old",
            "builtin trap 'cd ~/Documents' DEBUG; rm -rf old",
            // zsh reads `=w` as the path the command hash table holds for `w`.
            "hash w=~/Documents; cd =w || exit 1; rm -rf old",
            // A `'` in a comment opens no quote, and `\'` in `$'...'` ends none.
            "cd ~/Documents || exit 1 # it's\ncd {work} || exit 1 & rm -rf old\n# '",
            "$'\\''; cd ~/Documents || exit 1; cd {work} || exit 1 & rm -rf old",
            // Bash finds the end of `$'\c\'` before it reads `\c`, so `\'` ends no string; dash has
            // no `$'...'`, so its `'\c\'` ends there.
            "echo $'\\c\\' ; ' ; rm -rf ~/Documents",
            "echo $'\\c\\' ; rm -rf ~/Documents # '",
            // A `\ ` before a `#` makes it no comment, so the `'` opens a quote, as the lexer reads it.
            "cd ~/Documents || exit 1; echo \\ #'\n' && (cd {work} || exit 1) && rm -rf old",
            "cd ~/Documents || exit 1; echo \\;#'\n' && (cd {work} || exit 1) && rm -rf old",
            "cd ~/Documents || exit 1; echo \\\u{00a0}#'\n' && (cd {work} || exit 1) && rm -rf old",
        ] {
            assert_eq!(route(&f, &real_tmp, &sub(&f, command)), Route::Owner, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_line_that_sets_home_cdpath_or_a_git_folder_in_any_spelling_stays_with_the_owner() {
        let f = fx(false);
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        for command in [
            "export H\\OME=~/.ssh; rm -rf ~/authorized_keys",
            // A target that names no key: only the moved home can make it the owner's.
            "export H\\OME=~/Documents; rm -rf ~/old",
            "export H\\OME=~/Documents/x; rm -rf ~/../work",
            "export 'HO''ME'=~/Documents; rm -rf ~/old",
            "export CD\\PATH=/Users/owner; cd Documents || exit 1; rm -rf old",
            "export GIT_WORK_\\TREE=/Users/owner/Documents; git clean -fdx",
            "export HOME=~/Documents; rm -rf ~/projetos/repo",
            "export HOME=~/Documents/x; rm -rf ~/../work",
            "read -r home <<< x; rm -rf ~/old",
            ": ${CDPATH:=/Users/owner}; cd Documents || exit 1; rm -rf old",
        ] {
            assert_eq!(route(&f, &real_tmp, command), Route::Owner, "{command}");
        }
        assert_eq!(route(&f, &real_tmp, "rm -rf ~/projetos/repo"), Route::Up(Decider::Orchestrator));
    }

    #[test]
    #[cfg(unix)]
    fn the_script_of_a_shell_is_the_word_its_options_leave() {
        let f = fx(false);
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        for (command, want) in [
            ("fish -c '-x; rm -rf ~/Documents'", Route::Owner),
            ("fish -C 'rm -rf ~/Documents'", Route::Owner),
            ("bash -co errexit 'rm -rf ~/Documents'", Route::Owner),
            ("bash -c -eo pipefail 'rm -rf ~/Documents'", Route::Owner),
            ("sh -c'rm -rf ~/Documents'", Route::Owner),
            // A `-c` with no word left to be its script, or an option no one can read.
            ("bash -c -o", Route::Owner),
            ("bash -x1 -c 'cargo test'", Route::Owner),
            ("fish --comm 'cargo test'", Route::Owner),
            ("bash -co errexit 'rm -rf /tmp/x'", Route::Up(Decider::Captain)),
            ("bash -euo pipefail -c 'rm -rf /tmp/x'", Route::Up(Decider::Captain)),
            ("fish -ic 'rm -rf /tmp/x'", Route::Up(Decider::Captain)),
            ("bash -lc 'cargo test'", Route::Free),
        ] {
            assert_eq!(route(&f, &real_tmp, command), want, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_link_with_one_operand_is_made_in_the_folder_the_shell_is_in() {
        let f = fx(false);
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        for command in ["ln -s ~/Documents && rm -rf Documents/old", "cd /tmp/x && ln -s ~/Documents && rm -rf /tmp/x/Documents/old", "ln -s ~/Documents/ && rm -rf Documents/old"] {
            assert_eq!(route(&f, &real_tmp, command), Route::Owner, "{command}");
        }
        assert_eq!(route(&f, &real_tmp, "ln -s ~/Documents && rm -rf build"), Route::Free);
    }

    #[test]
    #[cfg(unix)]
    fn bsd_find_reads_f_in_a_group_or_stuck_to_its_point() {
        let f = fx(false);
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        for (command, want) in [
            ("find -Lf ~/Documents -delete", Route::Owner),
            ("find -f~/Documents -delete", Route::Owner),
            ("find -files0-from /tmp/list -delete", Route::Owner),
            ("find -Lf /tmp/x -delete", Route::Up(Decider::Captain)),
            ("find -f/tmp/x -delete", Route::Up(Decider::Captain)),
            ("find -L -f /tmp/x -name '*.o' -delete", Route::Up(Decider::Captain)),
            ("find -L . -name '*.o' -delete", Route::Free),
            ("find -delete", Route::Free),
        ] {
            assert_eq!(route(&f, &real_tmp, command), want, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_line_that_cannot_move_the_shell_keeps_the_folder_it_starts_in() {
        let f = fx(false);
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        for (command, want) in [
            ("rm -rf target && cargo test 2>&1 | tail -20", Route::Free),
            ("cargo build 2>&1 | tail -3; rm -rf target", Route::Free),
            ("cargo build |& tee log &> /dev/null <&0 >&2; rm -rf target", Route::Free),
            ("for d in a b; do rm -rf target/$d; done", Route::Free),
            ("cd ~/Documents | cat; rm -rf old", Route::Owner),
            ("echo .(e:'cd ~/Documents':); rm -rf target", Route::Owner),
            ("cd ~/Documents || exit 1; cd {work} || exit 1; rm -rf x | cat", Route::Owner),
            ("cargo build & rm -rf target", Route::Owner),
            ("cat <<EOF\nx\nEOF\nrm -rf target", Route::Owner),
            ("echo $(true); rm -rf target", Route::Owner),
        ] {
            assert_eq!(route(&f, &real_tmp, &sub(&f, command)), want, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn return_does_not_stop_a_top_level_shell() {
        let f = fx(false);
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        for command in ["cd ~/Documents || exit 1; cd {work}/missing || return 1; rm -rf old", "cd /tmp/missing || return 1; rm -rf build"] {
            assert_eq!(route(&f, &real_tmp, &sub(&f, command)), Route::Owner, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_cd_after_a_bang_or_in_a_coproc_moves_the_shell_where_no_one_can_say() {
        let f = fx(false);
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        // `!` turns a failed `cd` into a success, and `coproc` runs it in a subshell.
        for command in [
            "cd ~/Documents || exit 1; ! cd {work}/missing && rm -rf old",
            "! cd {work}/missing || exit 1; rm -rf old",
            "cd ~/Documents || exit 1; coproc cd {work} && rm -rf old",
        ] {
            assert_eq!(route(&f, &real_tmp, &sub(&f, command)), Route::Owner, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn an_exit_with_a_redirection_may_not_stop_the_line() {
        let f = fx(false);
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        // A redirection that fails skips the `exit`.
        for command in [
            "cd ~/Documents || exit 1; cd {work}/missing || exit 1 </nonexistent; rm -rf old",
            "cd ~/Documents || exit 1; cd {work}/missing || exit 1 <&9; rm -rf old",
            "cd ~/Documents || exit 1; cd {work}/missing || exit 1 >/nonexistent/x; rm -rf old",
        ] {
            assert_eq!(route(&f, &real_tmp, &sub(&f, command)), Route::Owner, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn only_a_plain_cd_the_shell_runs_once_moves_the_folder() {
        let f = fx(false);
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        // A link from outside into the worktree: the shell reads `w/..` as Documents, a path walk as the worktree.
        std::fs::create_dir_all(f.home.join("Documents")).unwrap();
        std::fs::create_dir_all(f.work.join("crates")).unwrap();
        std::os::unix::fs::symlink(f.work.join("crates"), f.home.join("Documents/w")).unwrap();
        for (command, want) in [
            ("cd -P {work} || exit 1; rm -rf build", Route::Free),
            ("cd -- {work} || exit 1; rm -rf build", Route::Free),
            ("cd {elsewhere} || exit 1 && cd {work} && rm -rf build", Route::Free),
            ("git commit -m 'fix (x)' && rm -rf build", Route::Free),
        ] {
            assert_eq!(route(&f, &real_tmp, &sub(&f, command)), want, "{command}");
        }
        for command in [
            // A body may run never, more than once, or later.
            "cd ~/Documents || exit 1; if false; then\ncd {work} || exit 1\nfi\nrm -rf old",
            "cd ~/Documents || exit 1; while false; do\ncd {work} || exit 1\ndone\nrm -rf old",
            "cd {work} || exit 1; for i in 1 2; do rm -rf old; cd ~/Documents || exit 1; done",
            "cd {work} || exit 1; f() {\nrm -rf old\n}\ncd ~/Documents || exit 1\nf",
            "cd ~/Documents || exit 1; f() {\ncd {work} || exit 1\n}\nrm -rf old",
            "cd ~/Documents || exit 1; coproc {\ncd {work} || exit 1\n}\nrm -rf old",
            // A function, an alias or a builtin turned off may stand for `cd` or `exit`.
            "cd ~/Documents || exit 1; cd() ( : ); cd {work} || exit 1; rm -rf old",
            "cd ~/Documents || exit 1; exit() ( : ); cd {work}/missing || exit 1; rm -rf old",
            "cd ~/Documents || exit 1; alias exit=:\ncd {work}/missing || exit 1; rm -rf old",
            "cd ~/Documents || exit 1; enable -n cd; cd {work} || exit 1; rm -rf old",
            // Code the shell runs itself may move it.
            "cd {work} || exit 1; eval cd ~/Documents; rm -rf old",
            "cd {work} || exit 1; source ./x.sh; rm -rf old",
            // `CDPATH` sends a relative `cd` elsewhere, and the shell reads `..` after a link.
            "export CDPATH=~; cd Documents || exit 1; rm -rf old",
            "cd {home}/Documents/w/.. || exit 1; rm -rf old",
            "cd {home}/Documents/w || exit 1; cd .. || exit 1; rm -rf old",
            // Only one folder, and none from the folder stack.
            "cd {work} {elsewhere} || exit 1; rm -rf build",
            "cd +1 || exit 1; rm -rf build",
            "pushd || exit 1; rm -rf build",
            "cd {work} || exit 1; popd || exit 1; rm -rf build",
            "cd {work} || exit 1; cd || exit 1; rm -rf build",
            "{ cd {work} || exit 1; }; rm -rf build",
            "X=1 cd {work} || exit 1; rm -rf build",
        ] {
            assert_eq!(route(&f, &real_tmp, &sub(&f, command)), Route::Owner, "{command}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_template_read_where_the_folder_is_unknown_may_be_a_link_to_the_secret() {
        let f = fx(false);
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        std::fs::write(f.work.join(".env"), "TOKEN=x").unwrap();
        std::os::unix::fs::symlink(f.work.join(".env"), f.work.join(".env.example")).unwrap();
        assert_eq!(route(&f, &real_tmp, "rm -rf /tmp/y; cd .; cat .env.example"), Route::Owner);
        assert_eq!(route(&f, &real_tmp, "rm -rf /tmp/y; cat .env.example"), Route::Owner);
        assert_eq!(route(&f, &real_tmp, "rm -rf /tmp/y; cd .; cat notes.example"), Route::Up(Decider::Captain));
        std::os::unix::fs::symlink(f.home.join(".ssh"), f.work.join("ssh-link")).unwrap();
        assert_eq!(route(&f, &real_tmp, &sub(&f, "rm -rf /tmp/y; cd {work}; cat ssh-link/config")), Route::Owner);
    }

    #[test]
    #[cfg(unix)]
    fn each_branch_the_last_round_changed_has_a_row() {
        let f = fx(false);
        let real_tmp = GuardEnv { tmp: vec![PathBuf::from("/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        assert_eq!(route(&f, &f.env, &sub(&f, "rm -f {elsewhere}/redis.conf.example")), Route::Up(Decider::Orchestrator));
        assert_eq!(route(&f, &f.env, &sub(&f, "rm -f {elsewhere}/redis.conf")), Route::Owner);
        for (command, want) in [
            ("cd {elsewhere} || exit 1 && cd {work} && rm -rf build", Route::Free),
            ("cd /tmp/x || exit foo; rm -rf build", Route::Owner),
            ("cd /tmp/x || exit 1 2; rm -rf build", Route::Owner),
        ] {
            assert_eq!(route(&f, &real_tmp, &sub(&f, command)), want, "{command}");
        }
    }

    /// macOS links `/tmp` and `/var` into `/private` and folds the case of a path.
    #[test]
    #[cfg(target_os = "macos")]
    fn on_macos_scratch_is_read_through_private_in_any_case_and_bsd_find_f_is_read() {
        let f = fx(false);
        let mac = GuardEnv { tmp: vec![PathBuf::from("/tmp"), PathBuf::from("/var/tmp")], home: PathBuf::from("/Users/owner"), ..f.env.clone() };
        let command = "rm -rf /var/tmp/x /tmp/y";
        let (subject, _) = escalated(&f, &mac, command, Outcome::Allow { by: Decider::Captain, note: None });
        assert_eq!(subject, Some(sent(command, &[Path::new("/private/var/tmp/x"), Path::new("/private/tmp/y")], Decider::Captain)));
        for (command, want) in [
            ("rm -rf /private/var/tmp/x", Route::Up(Decider::Captain)),
            ("rm -rf /VAR/TMP/x", Route::Up(Decider::Captain)),
            ("find -f /var/tmp/x -delete", Route::Up(Decider::Captain)),
            ("find -f /var/tmp/x -f /Users/owner/Documents -delete", Route::Owner),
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

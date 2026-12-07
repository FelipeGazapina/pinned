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
//!   transcripts), a local database, the home itself or a personal folder in it;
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

use super::never::{hits, path_comps, secret, walk, Ask, AskCtx, NeverHit, NeverItem};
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
/// The start of a folder name a local database server keeps its data in.
const DATABASE_DIRS: [&str; 5] = ["postgres", "pgdata", "mysql", "mongodb", "redis"];
const DATABASE_FILES: [&str; 4] = [".db", ".sqlite", ".sqlite3", ".duckdb"];
/// Bash's extended globs: the lexer reads none of them as a glob.
const EXTGLOBS: [&str; 5] = ["!(", "@(", "+(", "?(", "*("];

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
#[derive(Debug, PartialEq)]
pub struct Hold {
    /// What goes up to the Captain or the Global Orchestrator; `None` when only the owner may
    /// approve it.
    pub escalation: Option<Subject>,
    /// The owner's prompt, or a refusal where no prompt can show.
    pub fallback: String,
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
/// `None` when a target is the owner's alone.
fn delete_route(command: &str, found: &[NeverHit], env: &GuardEnv) -> Option<Subject> {
    let deletes: Vec<&NeverHit> = found.iter().filter(|hit| hit.item == NeverItem::DeleteOutside).collect();
    if deletes.iter().filter_map(|hit| hit.target.as_deref()).any(|path| owners_alone(path, env).is_some()) {
        return None;
    }
    let tmp: Vec<Vec<String>> = env.tmp.iter().map(|root| path_comps(&walk(root))).filter(|root| !root.is_empty() && !path_comps(&env.home).starts_with(root)).collect();
    let scratch = |path: &Path| {
        let path = path_comps(path);
        tmp.iter().any(|root| path.len() > root.len() && path.starts_with(root))
    };
    let captain = deletes.len() == found.len()
        && !EXTGLOBS.iter().any(|glob| command.contains(glob))
        && deletes.iter().all(|hit| hit.literal && hit.target.as_deref().is_some_and(|path| env.in_box || scratch(path)));
    let mut paths: Vec<String> = deletes.iter().map(|hit| hit.target.as_ref().map_or_else(|| hit.why.clone(), |path| path.display().to_string())).collect();
    paths.dedup();
    Some(Subject::GuardedCommand {
        command: command.to_owned(),
        label: NeverItem::DeleteOutside.label().to_owned(),
        paths,
        decider: Some(if captain { Decider::Captain } else { Decider::Orchestrator }),
    })
}

/// Why only the owner may delete `path`, if so. In a box only its keys and tokens are.
fn owners_alone(path: &Path, env: &GuardEnv) -> Option<&'static str> {
    let comps = path_comps(path);
    if let Some(what) = secret(&comps) {
        return Some(what);
    }
    if env.in_box {
        return None;
    }
    if path_comps(&walk(&env.home)).starts_with(&comps) {
        return Some("personal files");
    }
    let kept = OWNERS_ALONE.iter().map(|(rel, what)| (env.home.join(rel), *what)).chain(env.claude_home.clone().map(|home| (home, "memories and transcripts")));
    // Deleting a folder deletes what is in it, so a kept folder's parents are kept too.
    for (root, what) in kept {
        let root = path_comps(&walk(&root));
        if comps.starts_with(&root) || root.starts_with(&comps) {
            return Some(what);
        }
    }
    if comps.iter().any(|c| c == ".colima") {
        return Some("colima");
    }
    let scratch = env.tmp.iter().any(|root| comps.starts_with(&path_comps(&walk(root))));
    let database = comps.iter().any(|c| DATABASE_DIRS.iter().any(|dir| c.starts_with(dir))) || comps.last().is_some_and(|last| DATABASE_FILES.iter().any(|ext| last.ends_with(ext)));
    (database && !scratch).then_some("a local database")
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

        let command = sub(&f, "rm -rf {tmpdir}/x/* {tmpdir}/y");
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
    fn a_line_the_guard_cannot_read_for_sure_goes_to_the_orchestrator() {
        let f = fx(false);
        std::fs::create_dir_all(f.tmpdir.join("x")).unwrap();
        std::os::unix::fs::symlink(&f.home, f.tmpdir.join("x/home")).unwrap();
        for command in [
            "cd {tmpdir}/x & rm -rf ../src",
            "rm -rf {tmpdir}/x/../../elsewhere",
            "rm -rf {tmpdir}/!(pinned)",
            "rm -rf {tmpdir}/*/y",
            "X={tmpdir}/y; rm -rf $X",
            "ln -s ~ {tmpdir}/x/l && rm -rf {tmpdir}/x/l/*",
            "rm -rf {tmpdir}/x/home/projetos",
            "rm -rf {tmpdir}",
            "find {tmpdir}/x | xargs rm -rf",
            "rm -rf {tmpdir}/x && git push origin main",
        ] {
            let command = sub(&f, command);
            let (subject, _) = escalated(&f, &f.env, &command, Outcome::AskHuman { reason: String::new() });
            let Some(Subject::GuardedCommand { decider, .. }) = subject else { panic!("{command} did not go up: {subject:?}") };
            assert_eq!(decider, Some(Decider::Orchestrator), "{command}");
        }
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

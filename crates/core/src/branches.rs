use crate::history;
use crate::workspace::{run, Failure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A folder's branches and where its own stands, for the composer's branch picker and Git action.
#[derive(Serialize, Debug, PartialEq, schemars::JsonSchema)]
pub struct Branches {
    /// Local branches, then remote ones with no local branch of that name, newest commit first.
    pub refs: Vec<Ref>,
    /// The working tree has changes, staged or not.
    pub dirty: bool,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// The remote's default branch, such as `main`.
    pub default: Option<String>,
    /// The repository has an `origin` to push to.
    pub remote: bool,
    /// HEAD is on no branch.
    pub detached: bool,
    /// Commits on HEAD that the remote's default branch lacks.
    pub ahead_of_default: Option<u32>,
    /// The changed files, relative to the repository's top, as git status lists them.
    pub changed: Vec<String>,
}

#[derive(Serialize, Debug, PartialEq, schemars::JsonSchema)]
pub struct Ref {
    /// `fix-it`, or `origin/fix-it` for a remote one.
    pub name: String,
    pub current: bool,
    pub remote: bool,
    /// Checked out in another worktree, so git refuses to switch to it here.
    pub worktree: bool,
}

pub fn of(cwd: &Path, path: Option<&str>) -> Result<Branches, String> {
    let git = |args: &[&str]| run(cwd, path, "git", args).map_err(said);
    let count = |args: &[&str]| git(args).ok().and_then(|n| n.trim().parse::<u32>().ok());
    let (listed, status, default, remote) = std::thread::scope(|scope| {
        let listed = scope.spawn(|| git(&["for-each-ref", "--sort=-committerdate", "--format=%(HEAD)%00%(refname)%00%(worktreepath)", "refs/heads", "refs/remotes"]));
        let status = scope.spawn(|| git(&["status", "--porcelain=v2", "--branch", "-z", "-uall"]));
        let default = scope.spawn(|| git(&["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"]).ok().and_then(|r| r.trim().split_once('/').map(|(_, b)| b.to_owned())));
        let remote = git(&["remote", "get-url", "origin"]).is_ok();
        (listed.join().unwrap(), status.join().unwrap(), default.join().unwrap(), remote)
    });
    let (listed, status) = (listed?, status?);
    let mut refs: Vec<Ref> = vec![];
    for line in listed.lines() {
        let mut parts = line.split('\0');
        let (Some(head), Some(name), worktree) = (parts.next(), parts.next(), parts.next().unwrap_or("")) else { continue };
        let current = head == "*";
        if let Some(local) = name.strip_prefix("refs/heads/") {
            refs.push(Ref { name: local.into(), current, remote: false, worktree: !current && !worktree.is_empty() });
        } else if let Some(remote) = name.strip_prefix("refs/remotes/").filter(|r| !r.ends_with("/HEAD")) {
            refs.push(Ref { name: remote.into(), current: false, remote: true, worktree: false });
        }
    }
    let locals: Vec<String> = refs.iter().filter(|r| !r.remote).map(|r| r.name.clone()).collect();
    refs.retain(|r| !r.remote || !r.name.split_once('/').is_some_and(|(_, n)| locals.iter().any(|l| l == n)));
    refs.sort_by_key(|r| (!r.current, r.remote));

    let mut out = Branches { refs, dirty: false, upstream: None, ahead: 0, behind: 0, default, remote, detached: false, ahead_of_default: None, changed: vec![] };
    let mut untracked = vec![];
    let mut records = status.split('\0').filter(|r| !r.is_empty());
    while let Some(record) = records.next() {
        if record == "# branch.head (detached)" {
            out.detached = true;
        }
        // A branch with no commit yet has no ref to list.
        if let Some(head) = record.strip_prefix("# branch.head ").filter(|h| *h != "(detached)" && !out.refs.iter().any(|r| r.current)) {
            out.refs.insert(0, Ref { name: head.into(), current: true, remote: false, worktree: false });
        } else if let Some(upstream) = record.strip_prefix("# branch.upstream ") {
            out.upstream = Some(upstream.into());
        } else if let Some(ab) = record.strip_prefix("# branch.ab ") {
            let mut counts = ab.split(' ').map(|n| n.trim_start_matches(['+', '-']).parse().unwrap_or(0));
            (out.ahead, out.behind) = (counts.next().unwrap_or(0), counts.next().unwrap_or(0));
        } else if !record.starts_with('#') {
            out.dirty = true;
            // The path follows a fixed count of fields; a rename or copy is followed by its old path.
            match record.split_once(' ') {
                Some(("1", rest)) => out.changed.extend(rest.splitn(8, ' ').nth(7).map(str::to_owned)),
                Some(("2", rest)) => {
                    out.changed.extend(rest.splitn(9, ' ').nth(8).map(str::to_owned));
                    records.next();
                }
                Some(("u", rest)) => out.changed.extend(rest.splitn(10, ' ').nth(9).map(str::to_owned)),
                Some(("?", path)) => untracked.push(path.to_owned()),
                _ => {}
            }
        }
    }
    // Porcelain v2 lists unmerged files after the other changes; git's own order is by path.
    out.changed.sort_unstable();
    out.changed.extend(untracked);
    std::thread::scope(|scope| {
        // A branch with no upstream is ahead by the commits no remote branch has.
        let ahead = out.upstream.is_none().then(|| scope.spawn(|| count(&["rev-list", "--count", "HEAD", "--not", "--remotes"]).unwrap_or(0)));
        let ahead_of_default = out.default.as_ref().and_then(|d| count(&["rev-list", "--count", &format!("origin/{d}..HEAD")]));
        if let Some(ahead) = ahead {
            out.ahead = ahead.join().unwrap();
        }
        out.ahead_of_default = ahead_of_default;
    });
    Ok(out)
}

/// Switches `cwd` to the local branch `branch`, made from the remote one of that name if there is
/// one, or a new branch at HEAD when `create`. With `from`, `branch` is made or reset to start at
/// that ref instead, fetched first when it is a remote one, as a new worktree picks its base.
pub fn checkout(cwd: &Path, branch: &str, create: bool, from: Option<&str>, path: Option<&str>) -> Result<(), String> {
    if branch.starts_with('-') || run(cwd, path, "git", &["check-ref-format", "--branch", branch]).is_err() {
        return Err(format!("{branch:?} is not a branch name"));
    }
    if let Some(from) = from {
        if from.starts_with('-') {
            return Err(format!("{from:?} is not a ref"));
        }
        if let Some((remote, name)) = from.split_once('/').filter(|(remote, _)| *remote == "origin") {
            run(cwd, path, "git", &["fetch", "-q", remote, name]).map_err(said)?;
        }
        return run(cwd, path, "git", &["switch", "-q", "-C", branch, from]).map(|_| ()).map_err(said);
    }
    let args: &[&str] = if create { &["switch", "-c", branch] } else { &["switch", branch] };
    run(cwd, path, "git", args).map(|_| ()).map_err(said)
}

/// A new worktree of the repository holding `cwd`, on a new branch `pinned/<token>` from what `cwd`
/// has checked out, in the `.claude/worktrees` folder claude's own --worktree uses, which git is
/// told to leave out of the repository's status.
pub fn new_worktree(cwd: &Path, path: Option<&str>) -> Result<PathBuf, String> {
    let token = token();
    add_worktree(cwd, path, &format!("pinned-{token}"), &format!("pinned/{token}"))
}

/// A new worktree of the repository holding `cwd` in the folder `new_worktree` uses, with the
/// commit `commit` checked out on no branch. A commit the repository lacks is fetched from
/// `origin` first, as GitHub serves the head of any pull request by its commit.
pub fn detached_worktree(cwd: &Path, commit: &str, path: Option<&str>) -> Result<PathBuf, String> {
    if commit.len() < 7 || !commit.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("{commit:?} is not a commit"));
    }
    let git = |args: &[&str]| run(cwd, path, "git", args).map(|out| out.trim().to_owned()).map_err(said);
    if git(&["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_err() {
        git(&["fetch", "-q", "origin", commit])?;
    }
    let dir = worktrees_of(cwd, path)?.join(format!("pinned-{}", token()));
    git(&["worktree", "add", "-q", "--detach", &dir.display().to_string(), commit])?;
    Ok(dir)
}

fn token() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
    format!("{:08x}", (nanos as u64 ^ (u64::from(std::process::id()) << 20)) as u32)
}

/// The worktree `name` in that folder, made as claude's own `--worktree` makes it when there is none,
/// on the branch of an earlier one whose folder is gone.
pub fn named_worktree(cwd: &Path, name: &str) -> Result<PathBuf, String> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) || name.starts_with(['-', '.']) {
        return Err(format!("{name:?} is not a worktree name"));
    }
    add_worktree(cwd, None, name, &format!("worktree-{name}"))
}

fn add_worktree(cwd: &Path, path: Option<&str>, name: &str, branch: &str) -> Result<PathBuf, String> {
    let git = |args: &[&str]| run(cwd, path, "git", args).map(|out| out.trim().to_owned()).map_err(said);
    let dir = worktrees_of(cwd, path)?.join(name);
    if dir.join(".git").is_file() {
        return Ok(dir);
    }
    let at = dir.display().to_string();
    if git(&["show-ref", "--verify", "-q", &format!("refs/heads/{branch}")]).is_err() {
        git(&["worktree", "add", "-q", "-b", branch, &at, "HEAD"])?;
    } else {
        // The folder was removed by hand: git holds the branch for it until it is pruned.
        git(&["worktree", "prune"])?;
        git(&["worktree", "add", "-q", &at, branch])?;
    }
    Ok(dir)
}

/// The `.claude/worktrees` folder of the repository holding `cwd`, which git is told to leave out
/// of the repository's status.
fn worktrees_of(cwd: &Path, path: Option<&str>) -> Result<PathBuf, String> {
    let git = |args: &[&str]| run(cwd, path, "git", args).map(|out| out.trim().to_owned()).map_err(said);
    let root = history::project_of(Path::new(&git(&["rev-parse", "--show-toplevel"])?));
    let exclude = cwd.join(git(&["rev-parse", "--git-common-dir"])?).join("info/exclude");
    let listed = std::fs::read_to_string(&exclude).unwrap_or_default();
    if !listed.lines().any(|l| l.trim() == "/.claude/worktrees/") {
        let _ = std::fs::create_dir_all(exclude.parent().unwrap_or(cwd));
        let _ = std::fs::write(&exclude, format!("{listed}{}/.claude/worktrees/\n", if listed.is_empty() || listed.ends_with('\n') { "" } else { "\n" }));
    }
    Ok(root.join(".claude/worktrees"))
}

/// Build folders that recreate themselves from source and lockfiles, removed before a completed
/// task's worktree is deleted so large caches never linger on disk.
const BUILD_DIRS: &[&str] = &[
    "target",
    "node_modules",
    ".next",
    ".turbo",
    ".venv",
    "dist",
    "build",
    ".nuxt",
    ".svelte-kit",
    "__pycache__",
];

/// Classification of a git worktree managed by pinned under `<repo>/.claude/worktrees/`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorktreeKind {
    /// Temporary worktree created by `new_worktree` or `detached_worktree` (`pinned-*`).
    PinnedTask,
    /// Worktree created by a workflow connector session (`is_run_name`).
    WorkflowRun,
}

/// Outcome of attempting to clean up a workflow worktree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanupOutcome {
    Removed,
    AlreadyGone,
    Preserved(crate::auto_archive::Keeps),
    Refused,
}

/// Whether `name` is one a workflow run gives its worktree: `slack-*`, `gh-*`, `posthog-*`, or
/// `schedule-` and its time in unix seconds, which a person's own `schedule-page` has not.
fn is_run_name(name: &str) -> bool {
    ["slack-", "gh-", "posthog-"].iter().any(|prefix| name.starts_with(prefix)) || name.strip_prefix("schedule-").is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
}

/// Classifies `dir` when it sits under `<repo>/.claude/worktrees/` with a pinned-managed prefix.
/// Main checkouts and user-named worktrees return None.
pub fn worktree_kind(dir: &Path) -> Option<WorktreeKind> {
    let name = dir.file_name().and_then(|n| n.to_str())?;
    let parent = dir.parent()?;
    if !parent.ends_with(".claude/worktrees") || history::project_of(dir) == dir {
        return None;
    }
    if name.starts_with("pinned-") {
        Some(WorktreeKind::PinnedTask)
    } else if is_run_name(name) {
        Some(WorktreeKind::WorkflowRun)
    } else {
        None
    }
}

/// Whether `dir` is a temporary worktree `new_worktree` or `detached_worktree` made under
/// `<repo>/.claude/worktrees/pinned-*`. Main checkouts and user-named worktrees return false.
pub fn is_pinned_worktree(dir: &Path) -> bool {
    worktree_kind(dir) == Some(WorktreeKind::PinnedTask)
}

/// Whether `dir` is a workflow run's worktree under `<repo>/.claude/worktrees/`.
pub fn is_workflow_worktree(dir: &Path) -> bool {
    worktree_kind(dir) == Some(WorktreeKind::WorkflowRun)
}

fn remove_build_dirs(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        if !kind.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name == ".git" {
            continue;
        }
        let path = entry.path();
        if BUILD_DIRS.contains(&name) {
            let _ = std::fs::remove_dir_all(&path);
        } else {
            remove_build_dirs(&path);
        }
    }
}

/// Removes a worktree `new_worktree` or `detached_worktree` made, and its branch, while nothing
/// was done in them: git keeps a worktree with changes and a branch with commits of its own.
pub fn drop_worktree(dir: &Path, path: Option<&str>) {
    let branch = run(dir, path, "git", &["symbolic-ref", "--short", "-q", "HEAD"]).map(|b| b.trim().to_owned()).unwrap_or_default();
    let root = history::project_of(dir);
    if run(&root, path, "git", &["worktree", "remove", &dir.display().to_string()]).is_ok() && branch.starts_with("pinned/") {
        let _ = run(&root, path, "git", &["branch", "-d", &branch]);
    }
}

/// Deletes a completed task's temporary pinned worktree (`<repo>/.claude/worktrees/pinned-*`),
/// its regenerable build folders (`target`, `node_modules`, `dist`, `build`, ...), and its
/// `pinned/*` branch. Refuses anything that is not a pinned worktree. Returns true when removed.
pub fn cleanup_worktree(dir: &Path, path: Option<&str>) -> bool {
    if !is_pinned_worktree(dir) || !dir.exists() {
        return false;
    }
    let branch = run(dir, path, "git", &["symbolic-ref", "--short", "-q", "HEAD"]).map(|b| b.trim().to_owned()).unwrap_or_default();
    let root = history::project_of(dir);
    remove_build_dirs(dir);
    let removed = run(&root, path, "git", &["worktree", "remove", "--force", &dir.display().to_string()]).is_ok()
        || (std::fs::remove_dir_all(dir).is_ok() && {
            let _ = run(&root, path, "git", &["worktree", "prune"]);
            true
        });
    if removed && branch.starts_with("pinned/") {
        let _ = run(&root, path, "git", &["branch", "-D", &branch]);
    }
    removed
}

/// Deletes a workflow session's managed worktree (`is_run_name`), its regenerable
/// build folders (`BUILD_DIRS`), and its temporary branch. When `force` is false, preserves any
/// worktree with uncommitted changes or unpushed commits (`auto_archive::unpushed`). Refuses main
/// checkouts and user-named worktrees. Idempotent when the folder is already gone.
pub fn cleanup_workflow_worktree(dir: &Path, path: Option<&str>, force: bool) -> CleanupOutcome {
    if !is_workflow_worktree(dir) {
        return CleanupOutcome::Refused;
    }
    let root = history::project_of(dir);
    if !dir.exists() {
        let _ = run(&root, path, "git", &["worktree", "prune"]);
        return CleanupOutcome::AlreadyGone;
    }
    if !force {
        if let Some(keeps) = crate::auto_archive::unpushed(dir, path) {
            return CleanupOutcome::Preserved(keeps);
        }
    }
    let branch = run(dir, path, "git", &["symbolic-ref", "--short", "-q", "HEAD"]).map(|b| b.trim().to_owned()).unwrap_or_default();
    remove_build_dirs(dir);
    let removed = run(&root, path, "git", &["worktree", "remove", "--force", &dir.display().to_string()]).is_ok()
        || (std::fs::remove_dir_all(dir).is_ok() && {
            let _ = run(&root, path, "git", &["worktree", "prune"]);
            true
        });
    let safe_branch = branch.strip_prefix("worktree-").is_some_and(is_run_name) || branch.starts_with("pinned/");
    if removed && safe_branch {
        let _ = run(&root, path, "git", &["branch", "-D", &branch]);
    }
    if removed { CleanupOutcome::Removed } else { CleanupOutcome::Preserved(crate::auto_archive::Keeps::Unknown) }
}

/// One step of the header's Git action, which the page runs in order to show where it is.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum GitStep {
    /// A commit message for `files`, or every change, written by a headless claude.
    Message {
        #[serde(default)]
        files: Vec<String>,
    },
    /// Commits `files`, or every change, with `message`.
    Commit {
        message: String,
        #[serde(default)]
        files: Vec<String>,
    },
    /// Pushes the branch, setting its upstream on `origin` the first time.
    Push,
    /// Opens a pull request of the branch with gh, titled and described from its commits.
    CreatePr,
    /// Fast-forwards the branch to its upstream.
    Pull,
    /// Makes the folder a git repository.
    Init,
    /// Creates `name` on GitHub with gh, as `origin`, and pushes to it.
    Publish { name: String, public: bool },
}

/// Runs `step` in `cwd`: what it answers is the commit message, the pull request's URL, or `null`.
/// `headless` writes a commit message.
pub fn run_step(cwd: &Path, step: &GitStep, headless: &crate::machine::Headless, path: Option<&str>) -> Result<Option<String>, String> {
    let git = |args: &[&str]| run(cwd, path, "git", args).map_err(said);
    let stage = |files: &[String]| -> Result<(), String> {
        if files.iter().any(|f| f.starts_with('-')) {
            return Err("a file name can't start with -".into());
        }
        let mut args = vec!["add", "-A", "--"];
        args.extend(files.iter().map(String::as_str));
        git(&args).map(|_| ())
    };
    match step {
        GitStep::Message { files } => {
            stage(files)?;
            let stat = git(&["diff", "--cached", "--stat"])?;
            let mut diff = git(&["diff", "--cached"])?;
            diff.truncate((0..=diff.len().min(20_000)).rev().find(|i| diff.is_char_boundary(*i)).unwrap_or(0));
            let ask = format!("Write the git commit message for the change below. Answer with the message alone: an imperative subject of at most 72 characters, then a blank line and a short body only if it helps.\n\n{stat}\n{diff}");
            let written = headless.command(cwd, path, &["--model", "haiku", &ask]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).filter(|m| !m.is_empty());
            let count = stat.lines().count().saturating_sub(1).max(1);
            Ok(Some(written.unwrap_or_else(|| format!("Update {count} file{}", if count == 1 { "" } else { "s" }))))
        }
        GitStep::Commit { message, files } => {
            stage(files)?;
            let mut args = vec!["commit", "-q", "-m", message.as_str()];
            if !files.is_empty() {
                args.push("--");
                args.extend(files.iter().map(String::as_str));
            }
            git(&args).map(|_| None)
        }
        GitStep::Push => git(&["push", "-q", "-u", "origin", "HEAD"]).map(|_| None),
        GitStep::CreatePr => run(cwd, path, "gh", &["pr", "create", "--fill"]).map(|out| out.lines().rev().find(|l| l.starts_with("https://")).map(str::to_owned)).map_err(said),
        GitStep::Pull => git(&["pull", "-q", "--ff-only"]).map(|_| None),
        GitStep::Init => git(&["init", "-q"]).map(|_| None),
        GitStep::Publish { name, public } => {
            if name.starts_with('-') || name.is_empty() {
                return Err(format!("{name:?} is not a repository name"));
            }
            run(cwd, path, "gh", &["repo", "create", name, if *public { "--public" } else { "--private" }, "--source", ".", "--remote", "origin", "--push"]).map(|_| None).map_err(said)
        }
    }
}

fn said(e: Failure) -> String {
    match e {
        Failure::Missing => "git isn't installed on this machine".into(),
        Failure::Said(said) => said.strip_prefix("fatal: ").unwrap_or(&said).to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;

    fn git(dir: &Path, args: &[&str]) {
        let ok = crate::process::command("git").args(["-c", "user.email=a@b", "-c", "user.name=a"]).args(args).current_dir(dir).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap().success();
        assert!(ok, "git {args:?}");
    }

    #[test]
    fn a_repository_with_no_commit_lists_its_branch() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "trunk"]);
        std::fs::write(dir.path().join("a.txt"), "x").unwrap();
        let b = of(dir.path(), None).unwrap();
        assert_eq!((b.refs, b.dirty), (vec![Ref { name: "trunk".into(), current: true, remote: false, worktree: false }], true));
    }

    #[test]
    fn lists_branches_with_the_current_first_and_switches_between_them() {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin");
        let repo = dir.path().join("repo");
        std::fs::create_dir(&origin).unwrap();
        git(&origin, &["init", "-q", "-b", "main"]);
        git(&origin, &["commit", "-q", "--allow-empty", "-m", "first"]);
        git(&origin, &["branch", "shared"]);
        git(&origin, &["branch", "only-remote"]);
        git(dir.path(), &["clone", "-q", origin.to_str().unwrap(), "repo"]);
        git(&repo, &["branch", "shared", "origin/shared"]);
        git(&repo, &["switch", "-q", "-c", "feature"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "second"]);
        std::fs::write(repo.join("new.txt"), "x").unwrap();
        git(&repo, &["worktree", "add", "-q", dir.path().join("wt").to_str().unwrap(), "shared"]);

        let b = of(&repo, None).unwrap();
        let names: Vec<_> = b.refs.iter().map(|r| (r.name.as_str(), r.current, r.remote, r.worktree)).collect();
        assert_eq!(names[0], ("feature", true, false, false));
        assert!(names.contains(&("shared", false, false, true)), "{names:?}");
        assert!(names.contains(&("origin/only-remote", false, true, false)), "{names:?}");
        assert!(!names.iter().any(|n| n.0 == "origin/shared" || n.0 == "origin/main"), "a remote with a local twin: {names:?}");
        assert_eq!((b.dirty, b.upstream.as_deref(), b.default.as_deref()), (true, None, Some("main")));

        checkout(&repo, "main", false, None, None).unwrap();
        assert_eq!(of(&repo, None).unwrap().refs[0].name, "main");
        checkout(&repo, "only-remote", false, None, None).unwrap();
        let b = of(&repo, None).unwrap();
        assert_eq!((b.refs[0].name.as_str(), b.upstream.as_deref()), ("only-remote", Some("origin/only-remote")));
        checkout(&repo, "brand-new", true, None, None).unwrap();
        assert_eq!(of(&repo, None).unwrap().refs[0].name, "brand-new");
        assert!(checkout(&repo, "shared", false, None, None).unwrap_err().contains("already"), "a branch another worktree has");
        for bad in ["--orphan", "a..b", ""] {
            assert!(checkout(&repo, bad, false, None, None).unwrap_err().contains("not a branch name"), "{bad:?}");
        }
    }

    /// A clone one commit ahead of and one behind its upstream, halfway through merging it with a
    /// conflict, with a modified file, a rename and untracked files, one of them in a new folder.
    fn diverged_with_changes(dir: &Path) -> PathBuf {
        let origin = dir.join("origin");
        let repo = dir.join("repo");
        std::fs::create_dir(&origin).unwrap();
        git(&origin, &["init", "-q", "-b", "main"]);
        for file in ["a.txt", "b.txt", "b-both.txt"] {
            std::fs::write(origin.join(file), file).unwrap();
        }
        git(&origin, &["add", "."]);
        git(&origin, &["commit", "-q", "-m", "first"]);
        git(dir, &["clone", "-q", origin.to_str().unwrap(), "repo"]);
        std::fs::write(origin.join("b-both.txt"), "theirs").unwrap();
        git(&origin, &["commit", "-q", "-am", "theirs"]);
        std::fs::write(repo.join("b-both.txt"), "mine").unwrap();
        git(&repo, &["commit", "-q", "-am", "mine"]);
        git(&repo, &["fetch", "-q"]);
        let merged = crate::process::command("git").args(["-c", "user.email=a@b", "-c", "user.name=a", "merge", "-q", "origin/main"]).current_dir(&repo).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
        assert!(!merged.success(), "the merge conflicts");
        std::fs::write(repo.join("a.txt"), "changed").unwrap();
        git(&repo, &["mv", "b.txt", "c.txt"]);
        std::fs::create_dir(repo.join("new")).unwrap();
        std::fs::write(repo.join("new/x.txt"), "x").unwrap();
        std::fs::write(repo.join("notes one.txt"), "n").unwrap();
        repo
    }

    #[test]
    fn a_diverged_repository_lists_its_changes_and_where_it_stands() {
        let dir = tempfile::tempdir().unwrap();
        let b = of(&diverged_with_changes(dir.path()), None).unwrap();
        assert_eq!(b.changed, ["a.txt", "b-both.txt", "c.txt", "new/x.txt", "notes one.txt"]);
        assert_eq!((b.ahead, b.behind, b.dirty), (1, 1, true));
        assert_eq!((b.upstream.as_deref(), b.default.as_deref(), b.ahead_of_default, b.remote), (Some("origin/main"), Some("main"), Some(1), true));
    }

    #[test]
    #[cfg(unix)]
    fn a_slow_git_is_asked_in_parallel() {
        let dir = tempfile::tempdir().unwrap();
        let repo = diverged_with_changes(dir.path());
        let real = std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join("git")).find(|g| g.is_file())).unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(bin.join("git"), format!("#!/bin/sh\nsleep 1\nexec '{}' \"$@\"\n", real.display())).unwrap();
        std::fs::set_permissions(bin.join("git"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let path = format!("{}:/usr/bin:/bin", bin.display());

        let started = std::time::Instant::now();
        let b = of(&repo, Some(&path)).unwrap();
        let took = started.elapsed();
        assert_eq!((b.changed.len(), b.ahead, b.behind), (5, 1, 1));
        assert!(took < std::time::Duration::from_secs(4), "six git runs of a second each took {took:?}");
    }

    #[test]
    fn a_detached_worktree_holds_the_commit_asked_for_and_goes_when_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
        let head = |d: &Path| run(d, None, "git", &["rev-parse", "HEAD"]).ok().unwrap().trim().to_owned();
        let first = head(&repo);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "second"]);

        let tree = std::fs::canonicalize(detached_worktree(&repo, &first, None).unwrap()).unwrap();
        assert_eq!(tree.parent().unwrap(), std::fs::canonicalize(&repo).unwrap().join(".claude/worktrees"));
        assert_eq!(head(&tree), first, "the commit asked for, not what the checkout has");
        assert!(of(&tree, None).unwrap().detached);
        assert!(!of(&repo, None).unwrap().dirty, "the worktree folder stays out of the repository's status");
        for bad in ["--upload-pack=x", "HEAD", "9f2c", ""] {
            assert!(detached_worktree(&repo, bad, None).unwrap_err().contains("is not a commit"), "{bad:?}");
        }
        assert!(detached_worktree(&repo, "0123456789abcdef0123456789abcdef01234567", None).is_err(), "a commit neither here nor on an origin");
        drop_worktree(&tree, None);
        assert!(!tree.exists());
    }

    #[test]
    fn a_new_worktree_branches_off_the_checkout_out_of_the_repositorys_status_and_goes_when_unused() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
        git(&repo, &["switch", "-q", "-c", "feature"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "second"]);

        let tree = new_worktree(&repo, None).unwrap();
        let tree = std::fs::canonicalize(&tree).unwrap();
        assert_eq!(tree.parent().unwrap(), std::fs::canonicalize(&repo).unwrap().join(".claude/worktrees"));
        let branch = of(&tree, None).unwrap().refs[0].name.clone();
        assert!(branch.starts_with("pinned/"), "{branch}");
        let head = |d: &Path| run(d, None, "git", &["rev-parse", "HEAD"]).ok().unwrap();
        assert_eq!(head(&tree), head(&repo), "it starts from what the checkout has");
        assert!(!of(&repo, None).unwrap().dirty, "the worktree folder shows in the repository's status");
        let again = new_worktree(&tree, None).unwrap();
        assert_eq!(std::fs::canonicalize(again.parent().unwrap()).unwrap(), tree.parent().unwrap(), "a worktree's worktree goes beside it");

        checkout(&tree, &branch, true, Some("main"), None).unwrap();
        assert_eq!((of(&tree, None).unwrap().refs[0].name.clone(), head(&tree)), (branch.clone(), run(&repo, None, "git", &["rev-parse", "main"]).ok().unwrap()), "a base resets the branch");

        drop_worktree(&tree, None);
        assert!(!tree.exists());
        assert!(!of(&repo, None).unwrap().refs.iter().any(|r| r.name == branch), "the unused branch stays");
        std::fs::write(again.join("work.txt"), "x").unwrap();
        drop_worktree(&again, None);
        assert!(again.join("work.txt").exists(), "a worktree with changes went");
    }

    #[test]
    fn cleanup_worktree_removes_dirty_pinned_worktrees_builds_and_branch_and_refuses_others() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);

        let tree = new_worktree(&repo, None).unwrap();
        let branch = of(&tree, None).unwrap().refs[0].name.clone();
        assert!(is_pinned_worktree(&tree));
        std::fs::create_dir_all(tree.join("target/debug")).unwrap();
        std::fs::write(tree.join("target/debug/app"), "bin").unwrap();
        std::fs::create_dir_all(tree.join("web/node_modules/pkg")).unwrap();
        std::fs::write(tree.join("web/node_modules/pkg/index.js"), "x").unwrap();
        std::fs::write(tree.join("dirty.txt"), "change").unwrap();
        git(&tree, &["add", "dirty.txt"]);
        git(&tree, &["commit", "-q", "-m", "work"]);
        std::fs::write(tree.join("untracked.txt"), "temp").unwrap();

        assert!(cleanup_worktree(&tree, None));
        assert!(!tree.exists(), "worktree and builds are deleted");
        assert!(!of(&repo, None).unwrap().refs.iter().any(|r| r.name == branch), "pinned/* branch is deleted");

        let named = named_worktree(&repo, "eng-7").unwrap();
        assert!(!is_pinned_worktree(&named));
        assert!(!cleanup_worktree(&named, None), "user-named worktree is untouched");
        assert!(named.exists());
        assert!(!is_pinned_worktree(&repo));
        assert!(!cleanup_worktree(&repo, None), "main checkout is untouched");
        assert!(repo.exists());
    }

    #[test]
    fn cleanup_workflow_worktree_removes_clean_pushed_preserves_dirty_or_ahead_and_forces_on_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let remote = dir.path().join("remote.git");
        git(dir.path(), &["init", "-q", "--bare", remote.to_str().unwrap()]);
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "user.name", "Test"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
        git(&repo, &["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&repo, &["push", "-q", "-u", "origin", "main"]);

        // Clean pushed workflow worktree with build dirs is removed.
        let wt = named_worktree(&repo, "slack-1792400050-000200").unwrap();
        assert!(is_workflow_worktree(&wt));
        git(&wt, &["push", "-q", "-u", "origin", "worktree-slack-1792400050-000200"]);
        std::fs::create_dir_all(wt.join("node_modules/pkg")).unwrap();
        std::fs::write(wt.join("node_modules/pkg/a.js"), "x").unwrap();
        std::fs::create_dir_all(wt.join(".next/cache")).unwrap();
        std::fs::write(wt.join(".next/cache/b"), "y").unwrap();
        // Dirty worktree is preserved when force=false (even with build dirs untracked? add .gitignore for build dirs).
        std::fs::write(wt.join(".gitignore"), "node_modules/\n.next/\n").unwrap();
        git(&wt, &["add", ".gitignore"]);
        git(&wt, &["commit", "-q", "-m", "ignore builds"]);
        assert_eq!(cleanup_workflow_worktree(&wt, None, false), CleanupOutcome::Preserved(crate::auto_archive::Keeps::Ahead));
        assert!(wt.exists(), "unpushed commits are preserved");

        git(&wt, &["push", "-q"]);
        assert_eq!(cleanup_workflow_worktree(&wt, None, false), CleanupOutcome::Removed);
        assert!(!wt.exists(), "clean pushed workflow worktree and builds are deleted");
        assert!(!of(&repo, None).unwrap().refs.iter().any(|r| r.name == "worktree-slack-1792400050-000200"));
        assert_eq!(cleanup_workflow_worktree(&wt, None, false), CleanupOutcome::AlreadyGone, "idempotent rerun");

        // Dirty worktree is preserved with force=false and removed with force=true (explicit cancel).
        let wt2 = named_worktree(&repo, "slack-1792400099-000100").unwrap();
        std::fs::write(wt2.join("wip.txt"), "uncommitted").unwrap();
        assert_eq!(cleanup_workflow_worktree(&wt2, None, false), CleanupOutcome::Preserved(crate::auto_archive::Keeps::Dirty));
        assert!(wt2.exists());
        assert_eq!(cleanup_workflow_worktree(&wt2, None, true), CleanupOutcome::Removed);
        assert!(!wt2.exists());

        // Each kind of run's worktree goes, with the branch claude named after it.
        for name in ["gh-12-a1b2c3", "posthog-0199a2b3", "schedule-1794830400-a1b2c3"] {
            let wt = named_worktree(&repo, name).unwrap();
            git(&wt, &["push", "-q", "-u", "origin", &format!("worktree-{name}")]);
            assert_eq!(cleanup_workflow_worktree(&wt, None, false), CleanupOutcome::Removed, "{name}");
            assert!(!wt.exists(), "{name}");
            assert!(!of(&repo, None).unwrap().refs.iter().any(|r| r.name == format!("worktree-{name}")), "{name}");
        }
        let own = named_worktree(&repo, "schedule-page").unwrap();
        assert_eq!(cleanup_workflow_worktree(&own, None, true), CleanupOutcome::Refused, "a person's own worktree about schedules");
        assert!(own.exists());

        // Main checkout and user-named worktrees are always refused.
        let manual = named_worktree(&repo, "meu-experimento").unwrap();
        assert_eq!(cleanup_workflow_worktree(&manual, None, true), CleanupOutcome::Refused);
        assert!(manual.exists());
        assert_eq!(cleanup_workflow_worktree(&repo, None, true), CleanupOutcome::Refused);
        assert!(repo.exists());
    }

    #[test]
    fn a_named_worktree_whose_folder_was_removed_comes_back_on_its_branch() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);

        let tree = named_worktree(&repo, "eng-7").unwrap();
        std::fs::write(tree.join("work.txt"), "kept").unwrap();
        git(&tree, &["add", "."]);
        git(&tree, &["commit", "-q", "-m", "work"]);
        std::fs::remove_dir_all(&tree).unwrap();

        assert_eq!(named_worktree(&repo, "eng-7"), Ok(tree.clone()));
        assert_eq!(std::fs::read_to_string(tree.join("work.txt")).unwrap(), "kept");
        assert_eq!(of(&tree, None).unwrap().refs[0].name, "worktree-eng-7");
    }

    #[test]
    #[cfg(unix)]
    fn git_steps_commit_chosen_files_with_a_written_message_and_push() {
        let dir = tempfile::tempdir().unwrap();
        let remote = dir.path().join("remote.git");
        git(dir.path(), &["init", "-q", "--bare", "-b", "main", remote.to_str().unwrap()]);
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let writes = |cli: &Path| crate::machine::Headless { cli: cli.to_owned().into(), env: vec![], strip: &[] };
        let nothing = writes(Path::new("/bin/false"));
        run_step(&repo, &GitStep::Init, &nothing, None).unwrap();
        git(&repo, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        git(&repo, &["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
        std::fs::write(repo.join("a.txt"), "a").unwrap();
        std::fs::write(repo.join("b.txt"), "b").unwrap();
        assert_eq!(of(&repo, None).unwrap().changed, ["a.txt", "b.txt"]);

        let claude = dir.path().join("claude");
        std::fs::write(&claude, "#!/bin/sh\necho 'Add the a file'\n").unwrap();
        std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let claude = writes(&claude);
        let files = vec!["a.txt".to_owned()];
        let message = run_step(&repo, &GitStep::Message { files: files.clone() }, &claude, None).unwrap().unwrap();
        assert_eq!(message, "Add the a file");
        assert_eq!(run_step(&repo, &GitStep::Message { files: vec![] }, &nothing, None).unwrap().unwrap(), "Update 2 files", "with no claude");
        git(&repo, &["reset", "-q"]);
        run_step(&repo, &GitStep::Commit { message, files }, &claude, None).unwrap();
        let b = of(&repo, None).unwrap();
        assert_eq!((b.changed, b.remote, b.detached), (vec!["b.txt".to_owned()], true, false), "b stayed out of the commit");
        run_step(&repo, &GitStep::Push, &claude, None).unwrap();
        let b = of(&repo, None).unwrap();
        assert_eq!((b.upstream.as_deref(), b.ahead), (Some("origin/main"), 0));
        assert!(run_step(&repo, &GitStep::Commit { message: "x".into(), files: vec!["--all".into()] }, &claude, None).is_err());
    }
}

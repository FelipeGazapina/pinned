//! Claude sessions still in progress when pinned quits, so the next launch resumes them.

use crate::accounts::{self, AccountId};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Debug, PartialEq, schemars::JsonSchema)]
pub struct Saved {
    pub cwd: PathBuf,
    /// Claude Code's session id, passed back as `claude --resume`.
    pub session: String,
    pub env: Vec<(String, String)>,
    /// The tab skips every permission check, and a resume must keep skipping them.
    #[serde(default)]
    pub bypass: bool,
    /// A turn was running (or stopped by an error) when pinned quit, so it has work left.
    #[serde(default)]
    pub interrupted: bool,
    /// Unix time a usage limit that stopped the turn lifts.
    #[serde(default)]
    pub resume_at: Option<u64>,
    /// The session waits for a prompt even once that limit lifts.
    #[serde(default)]
    pub held: bool,
    /// The session's transcript is in this account's home, so it resumes only there.
    #[serde(default = "accounts::default_account")]
    pub account: AccountId,
    /// The model picked for this conversation alone, passed as `claude --model`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Claude's permission mode from the last hook that reported one. `plan` is read-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    /// The turn died on an API error while the machine slept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut_by_sleep: Option<crate::wire::CutBySleep>,
    /// The session of the tab that started this one, which nests it there again on restore.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawned_by: Option<String>,
    /// An agent's act opened the tab: the session of the tab that did, which it is the tab of
    /// again on restore, or empty for one on another machine or gone. Such a tab is never one
    /// the user opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_by: Option<String>,
    /// The tab is a read-only worker, which resumes with the same tools refused.
    #[serde(default)]
    pub read_only: bool,
}

/// What the harness types to a session that has work left.
pub const CONTINUE_PROMPT: &str = "Continue from where you left off.";

impl Saved {
    /// The `claude` arguments that reopen this session, and the usage limit still to wait for.
    /// An interrupted one picks its work back up at once, unless a limit still blocks it or it was
    /// held at one.
    pub fn reopen(&self, now: u64, provider: crate::accounts::Provider) -> (Vec<String>, Option<u64>) {
        let mut args = crate::delegate::resume_args(provider, &self.session);
        // A read-only worker resumes with the same tools refused as when it started.
        if self.read_only && provider.spec().harness {
            args.extend(crate::delegate::claude_read_only_args());
        }
        let waiting = self.resume_at.filter(|&at| self.interrupted && at > now);
        if self.interrupted && waiting.is_none() && !(self.held && self.resume_at.is_some()) {
            args.push(CONTINUE_PROMPT.to_owned());
        }
        (args, waiting)
    }
}

pub fn load(file: &Path) -> Vec<Saved> {
    std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Writes the sessions file, returning what failed. The bytes go to a sibling file first and
/// only replace the last save on success, so a failed write (a full disk, a lost drive) keeps
/// the previous save instead of leaving a truncated file that restores nothing.
pub fn save(file: &Path, saved: &[Saved]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let bytes = serde_json::to_vec_pretty(saved).expect("sessions serialize");
    let tmp = file.with_extension("json.tmp");
    if let Err(e) = std::fs::write(&tmp, &bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, file)
}

/// The worktree a `claude --worktree` session in `folder` works in, given a cwd its hooks
/// reported. Resuming there keeps the session's edits off the main checkout.
pub fn worktree(folder: &Path, reported: &Path) -> Option<PathBuf> {
    let worktrees = folder.join(".claude/worktrees");
    let name = reported.strip_prefix(&worktrees).ok()?.components().next()?;
    Some(worktrees.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_is_found_from_any_folder_inside_it() {
        let repo = Path::new("/repo");
        assert_eq!(worktree(repo, Path::new("/repo/.claude/worktrees/eng-7/src/ui")), Some(PathBuf::from("/repo/.claude/worktrees/eng-7")));
        assert_eq!(worktree(repo, Path::new("/repo/src")), None);
        assert_eq!(worktree(repo, Path::new("/repo/.claude/worktrees")), None);
    }

    #[test]
    fn interrupted_sessions_continue_once_no_limit_blocks_them() {
        let saved = |interrupted, resume_at| Saved { cwd: "/repo".into(), session: "s1".into(), env: vec![], bypass: false, interrupted, resume_at, held: false, account: "claude".into(), model: None, permission_mode: None, cut_by_sleep: None, spawned_by: None, opened_by: None, read_only: false };
        let resumed = vec!["--resume".to_owned(), "s1".to_owned()];
        let continued = [resumed.clone(), vec![CONTINUE_PROMPT.to_owned()]].concat();
        let claude = crate::accounts::Provider::Claude;
        assert_eq!(saved(false, None).reopen(100, claude), (resumed.clone(), None));
        assert_eq!(saved(true, None).reopen(100, claude), (continued.clone(), None));
        assert_eq!(saved(true, Some(100)).reopen(100, claude), (continued, None));
        assert_eq!(saved(true, Some(101)).reopen(100, claude), (resumed.clone(), Some(101)));
        let held = Saved { held: true, ..saved(true, Some(100)) };
        assert_eq!(held.reopen(100, claude), (resumed, None), "a session held at its limit waits for a prompt");
        let codex = crate::accounts::Provider::Codex;
        assert_eq!(saved(false, None).reopen(100, codex), (vec!["resume".to_owned(), "s1".to_owned()], None));
        assert_eq!(saved(true, None).reopen(100, codex), (vec!["resume".to_owned(), "s1".to_owned(), CONTINUE_PROMPT.to_owned()], None));
    }

    #[test]
    fn a_read_only_session_reopens_with_its_tools_still_refused() {
        let saved = Saved { cwd: "/repo".into(), session: "s1".into(), env: vec![], bypass: false, interrupted: true, resume_at: None, held: false, account: "claude".into(), model: None, permission_mode: Some("dontAsk".into()), cut_by_sleep: None, spawned_by: None, opened_by: None, read_only: true };
        let expect = [vec!["--resume".to_owned(), "s1".to_owned()], crate::delegate::claude_read_only_args(), vec![CONTINUE_PROMPT.to_owned()]].concat();
        assert_eq!(saved.reopen(100, crate::accounts::Provider::Claude), (expect, None), "the prompt follows the mode, so no tool list takes it in");
        let codex = saved.reopen(100, crate::accounts::Provider::Codex).0;
        assert_eq!(codex, ["resume", "s1", CONTINUE_PROMPT], "Codex has no such flags");
    }

    #[test]
    fn a_session_saved_without_read_only_loads_as_not_read_only() {
        let old = r#"[{ "cwd": "/repo", "session": "s1", "env": [], "permission_mode": "dontAsk" }]"#;
        let loaded: Vec<Saved> = serde_json::from_str(old).unwrap();
        assert!(!loaded[0].read_only);
        assert_eq!(loaded[0].reopen(100, crate::accounts::Provider::Claude), (vec!["--resume".to_owned(), "s1".to_owned()], None));
    }

    #[test]
    #[cfg(unix)]
    fn a_failed_save_keeps_the_previous_sessions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pinned-sessions-atomic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sessions.json");
        let kept = |session: &str| Saved { cwd: "/repo".into(), session: session.into(), env: vec![], bypass: false, interrupted: true, resume_at: None, held: false, account: "claude".into(), model: None, permission_mode: None, cut_by_sleep: None, spawned_by: None, opened_by: None, read_only: false };
        save(&file, &[kept("s1")]).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        assert!(save(&file, &[kept("s2")]).is_err(), "a read-only drive fails the write");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(load(&file), vec![kept("s1")], "the failed write kept the last good save");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saved_sessions_survive_a_round_trip() {
        let file = std::env::temp_dir().join(format!("pinned-sessions-test-{}.json", std::process::id()));
        let saved = vec![Saved {
            cwd: "/repo".into(),
            session: "23ec76b4-2867-49e2-b564-22c6c9e7b090".into(),
            env: vec![("PINNED_ISSUE".into(), "uuid".into())],
            bypass: true,
            interrupted: true,
            cut_by_sleep: Some(crate::wire::CutBySleep { slept_at: 1792400000, woke_at: 1792420000 }),
            resume_at: Some(1792382400),
            held: true,
            account: "work".into(),
            model: Some("claude-opus-4-8".into()),
            permission_mode: Some("plan".into()),
            spawned_by: Some("4f0e2b8a-parent".into()),
            opened_by: Some("9a1c3d5e-opener".into()),
            read_only: true,
        }];
        save(&file, &saved).unwrap();
        assert_eq!(load(&file), saved);
        assert!(!file.with_extension("json.tmp").exists(), "no sibling file is left behind");
        let _ = std::fs::remove_file(file);
        assert_eq!(load(Path::new("/nonexistent/sessions.json")), vec![]);
    }
}

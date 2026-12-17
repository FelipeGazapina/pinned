//! Claude Code's first-run screens: the theme picker, the login picker, the folder-trust prompt,
//! the bypass-permissions warning and the project MCP approval dialog. Each one holds a session in
//! "starting" until someone answers it, and a session no one watches never gets answered.
//!
//! Pinned prevents them by seeding the launching account's config before the session starts, and
//! falls back to reading the session's screen when one shows anyway.

use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The theme a seeded config gets when it names none. It is the picker's own default.
const THEME: &str = "dark";

/// Marks onboarding done, with a theme when none is set, and `trust` as a trusted folder, in the
/// account config at `file`. Every other key is kept. Writes nothing when all of it is already
/// there, so the file a running claude rewrites is touched only when something is missing.
pub fn seed(file: &Path, trust: Option<&Path>) -> Result<(), String> {
    let mut value = match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes).map_err(|e| format!("could not read {}: {e}", file.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Object(Default::default()),
        Err(e) => return Err(format!("could not read {}: {e}", file.display())),
    };
    let object = value.as_object_mut().ok_or_else(|| format!("{} is not a JSON object", file.display()))?;
    let mut changed = false;
    if object.get("hasCompletedOnboarding") != Some(&Value::Bool(true)) {
        object.insert("hasCompletedOnboarding".into(), Value::Bool(true));
        changed = true;
    }
    if !object.get("theme").is_some_and(Value::is_string) {
        object.insert("theme".into(), Value::String(THEME.into()));
        changed = true;
    }
    if let Some(folder) = trust {
        let projects = object.entry("projects").or_insert_with(|| Value::Object(Default::default()));
        let projects = projects.as_object_mut().ok_or_else(|| format!("{} has a projects entry that is not an object", file.display()))?;
        let entry = projects.entry(key(folder)).or_insert_with(|| Value::Object(Default::default()));
        let entry = entry.as_object_mut().ok_or_else(|| format!("{} has a project entry that is not an object", file.display()))?;
        if entry.get("hasTrustDialogAccepted") != Some(&Value::Bool(true)) {
            entry.insert("hasTrustDialogAccepted".into(), Value::Bool(true));
            changed = true;
        }
    }
    if !changed {
        return Ok(());
    }
    let bytes = serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?;
    crate::fsx::replace(file, &bytes, None, None)
}

/// Whether the user trusted `folder`, or one it is in, in the account config at `file`.
pub fn trusted(file: &Path, folder: &Path) -> bool {
    let config = config(file);
    real(folder).ancestors().filter_map(Path::to_str).any(|dir| config["projects"][dir]["hasTrustDialogAccepted"] == true)
}

/// Whether the user trusted `folder` itself in the account config at `file`.
pub fn trusted_itself(file: &Path, folder: &Path) -> bool {
    config(file)["projects"][key(folder)]["hasTrustDialogAccepted"] == true
}

fn config(file: &Path) -> Value {
    std::fs::read(file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// The folder as claude names it in its `projects` map: the path its own working directory
/// resolves to.
fn key(folder: &Path) -> String {
    real(folder).display().to_string()
}

fn real(folder: &Path) -> PathBuf {
    dunce::canonicalize(folder).unwrap_or_else(|_| folder.to_owned())
}

/// The folders pinned cloned or made, the only ones it marks trusted for a session. A folder the
/// user opened by hand stays the user's call.
pub struct Made {
    file: Option<PathBuf>,
    folders: Mutex<BTreeSet<PathBuf>>,
}

impl Made {
    /// The folders kept in `file`, minus those gone since.
    pub fn load(file: Option<PathBuf>) -> Made {
        let folders: BTreeSet<PathBuf> = file
            .as_ref()
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|bytes| serde_json::from_slice::<Vec<PathBuf>>(&bytes).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|folder| folder.is_dir())
            .map(|folder| real(&folder))
            .collect();
        Made { file, folders: Mutex::new(folders) }
    }

    pub fn add(&self, folder: &Path) {
        let mut folders = self.folders.lock().unwrap();
        if !folders.insert(real(folder)) {
            return;
        }
        let Some(file) = &self.file else { return };
        let bytes = serde_json::to_vec_pretty(&*folders).unwrap_or_default();
        if let Err(e) = crate::fsx::replace(file, &bytes, None, None) {
            eprintln!("pinned: the folders pinned made did not save: {e}");
        }
    }

    /// Whether `folder` is one pinned made, or inside one.
    pub fn covers(&self, folder: &Path) -> bool {
        let canon = real(folder);
        self.folders.lock().unwrap().iter().any(|made| canon.starts_with(made) || folder.starts_with(made))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Theme,
    Login,
    Trust,
    Bypass,
    McpApproval,
    DocsServer,
}

/// Words only each screen shows, as `flat` spells them, in Claude Code 2.1. The keys `answer`
/// types follow that version's menus, where "No, exit" comes first.
const SCREENS: [(Screen, &[&str]); 7] = [
    (Screen::Theme, &["choosethetextstylethatlooksbestwithyourterminal"]),
    (Screen::Login, &["selectloginmethod"]),
    (Screen::Trust, &["yesitrustthisfolder"]),
    (Screen::Bypass, &["bypasspermissionsmode", "yesiaccept"]),
    // One new server, then several: the two titles.
    (Screen::McpApproval, &["mcpserverfoundinthisproject"]),
    (Screen::McpApproval, &["mcpserversfoundinthisproject"]),
    // The docs-server approval dialog, which pinned never answers: failing fast
    // beats waiting out the 10-minute starting limit on a prompt that needs
    // the person. Both wordings contain this prefix.
    (Screen::DocsServer, &["usethedocsserver"]),
];

/// What follows every first-run screen once it is answered: the banner of the session's own screen,
/// "Claude Code v2.1.322", and what an Antigravity session shows until its own.
const STARTED: [&str; 2] = ["claudecodev", "startingantigravity"];

/// The first-run screen the session shows now: of those its output drew, the one drawn last, unless
/// the session's own screen came after it.
pub fn showing(screen: &str) -> Option<Screen> {
    let flat = flat(screen);
    let (at, kind) = SCREENS
        .iter()
        .filter_map(|(kind, words)| {
            let at = words.iter().map(|word| flat.rfind(word)).collect::<Option<Vec<_>>>()?;
            Some((at.into_iter().max()?, *kind))
        })
        .max_by_key(|(at, _)| *at)?;
    (STARTED.iter().filter_map(|words| flat.rfind(words)).max() < Some(at)).then_some(kind)
}

/// The keys that answer `screen` of an `agent`, typed one at a time, or why the start can't go on
/// without the user. Trust is answered only for a folder pinned made, and the bypass warning only for a
/// session pinned started with bypass.
pub fn answer(screen: Screen, agent: &str, folder: &Path, made: bool, bypass: bool) -> Result<&'static [&'static str], String> {
    const DOWN_ENTER: &[&str] = &["\u{1b}[B", "\r"];
    match screen {
        Screen::Theme => Ok(&["\r"]),
        Screen::Trust if made => Ok(DOWN_ENTER),
        Screen::Bypass if bypass => Ok(DOWN_ENTER),
        Screen::Trust => Err(format!("{agent} is waiting on its folder-trust prompt in {}; open the session to answer it", folder.display())),
        Screen::Bypass => Err("Claude Code is waiting on its bypass-permissions warning; open the session to answer it".into()),
        Screen::Login => Err("Claude Code is not signed in for this account; sign in under Settings > Accounts, then start the session again".into()),
        Screen::McpApproval => Err(format!("{agent} is waiting for approval of this project's MCP servers in {}; open the session to answer it", folder.display())),
        Screen::DocsServer => Err("Claude Code is waiting for approval of this folder's docs server in [folder]; open the session to answer it".into()),
    }
}

/// The keys that accept `screen` once an escalation decided to allow it, or `None` when the
/// screen layout cannot be accepted safely by a fixed key sequence.
pub fn accept_keys(screen: Screen, raw_screen: &str) -> Option<&'static [&'static str]> {
    const DOWN_ENTER: &[&str] = &["\u{1b}[B", "\r"];
    match screen {
        Screen::Trust => Some(DOWN_ENTER),
        Screen::DocsServer => Some(&["\r"]),
        Screen::McpApproval => {
            let f = flat(raw_screen);
            let single = f.contains("mcpserverfoundinthisproject") && !f.contains("mcpserversfoundinthisproject");
            (single || f.contains("useinthisproject")).then_some(&["\r"][..])
        }
        Screen::Theme | Screen::Bypass | Screen::Login => None,
    }
}

/// The screen's letters and digits, lowercased, with terminal commands removed. Claude's TUI
/// places each word with a cursor command, so a sentence is not contiguous in the pty bytes.
pub fn flat(screen: &str) -> String {
    let mut flat = String::new();
    let mut chars = screen.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if next.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if next == '\u{7}' || next == '\u{1b}' {
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        if c.is_ascii_alphanumeric() {
            flat.push(c.to_ascii_lowercase());
        }
    }
    flat
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pinned-first-run-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_whose_name_is_no_text_is_not_trusted_for_one_that_reads_alike() {
        use std::os::unix::ffi::OsStrExt;
        let dir = temp("no-text");
        let file = dir.join("config.json");
        std::fs::write(&file, "{\"projects\":{\"/w/\u{fffd}\":{\"hasTrustDialogAccepted\":true}}}").unwrap();
        assert_eq!([&b"/w/\xff"[..], "/w/\u{fffd}/in".as_bytes()].map(|path| trusted(&file, Path::new(std::ffi::OsStr::from_bytes(path)))), [false, true]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn seeding_keeps_every_other_key_and_trusts_only_the_folder_named() {
        let dir = temp("seed");
        let file = dir.join(".claude.json");
        let (made, other) = (dir.join("made"), dir.join("other"));
        std::fs::create_dir_all(&made).unwrap();
        std::fs::write(&file, r#"{"numStartups":7,"projects":{"/elsewhere":{"hasTrustDialogAccepted":false,"allowedTools":["Bash"]}}}"#).unwrap();
        seed(&file, Some(&made)).unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(value["numStartups"], 7);
        assert_eq!(value["hasCompletedOnboarding"], true);
        assert_eq!(value["theme"], "dark");
        assert_eq!(value["projects"][key(&made)]["hasTrustDialogAccepted"], true);
        assert_eq!(value["projects"]["/elsewhere"], serde_json::json!({"hasTrustDialogAccepted": false, "allowedTools": ["Bash"]}));
        assert!(value["projects"].get(key(&other)).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_antigravity_session_past_its_questions_shows_no_first_run_screen() {
        let trust = " /w/antigravity\r\n Is this a project you created or one you trust?\r\n ❯ 1. No, leave them off\r\n   2. Yes, I trust this folder";
        assert_eq!(showing(trust), Some(Screen::Trust));
        assert_eq!(showing(&format!("{trust}\r\nStarting Antigravity…")), None);
    }

    #[test]
    fn a_seeded_config_is_not_written_again() {
        let dir = temp("seed-again");
        let file = dir.join(".claude.json");
        std::fs::write(&file, r#"{"hasCompletedOnboarding":true,"theme":"light"}"#).unwrap();
        let before = std::fs::read(&file).unwrap();
        seed(&file, None).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), before, "a config that needs nothing is left byte for byte");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_screen_drawn_last_is_the_one_showing() {
        let theme = "\u{1b}[2K Choose the text style\u{1b}[1Cthat looks best with your terminal";
        let trust = " Quick safety check \u{1b}[3;1H❯ No, exit\r\n Yes, I\u{1b}[1Ctrust this folder";
        let bypass = "WARNING: Claude Code running in Bypass Permissions mode ... ❯ No, exit  Yes, I accept";
        assert_eq!(showing(theme), Some(Screen::Theme));
        assert_eq!(showing(&format!("{theme}{trust}")), Some(Screen::Trust));
        assert_eq!(showing(&format!("{trust}{bypass}")), Some(Screen::Bypass));
        assert_eq!(showing(" Select login method: ❯ 1. Claude account"), Some(Screen::Login));
        assert_eq!(showing("❯ \r\n ⏵⏵ bypass permissions on (shift+tab to cycle)"), None, "the prompt line is no first-run screen");
        assert_eq!(showing(&format!("{trust} Claude Code v2.1.322 ❯")), None, "the session's own screen came after the prompt");
    }

    /// What Claude Code 2.1.322 drew in a pty, with its folder renamed.
    #[test]
    fn real_claude_code_screens_are_told_apart() {
        let theme = String::from_utf8_lossy(include_bytes!("first_run_screens/theme.txt")).into_owned();
        let trust = String::from_utf8_lossy(include_bytes!("first_run_screens/trust.txt")).into_owned();
        let bypass = String::from_utf8_lossy(include_bytes!("first_run_screens/bypass.txt")).into_owned();
        let repl = String::from_utf8_lossy(include_bytes!("first_run_screens/repl.txt")).into_owned();
        let answered = String::from_utf8_lossy(include_bytes!("first_run_screens/trust-answered.txt")).into_owned();
        assert_eq!(showing(&theme), Some(Screen::Theme));
        assert_eq!(showing(&trust), Some(Screen::Trust));
        assert_eq!(showing(&bypass), Some(Screen::Bypass));
        assert_eq!(showing(&repl), None, "a bypass session's prompt is no first-run screen");
        assert_eq!(showing(&format!("{theme}{trust}")), Some(Screen::Trust));
        assert_eq!(showing(&format!("{trust}{bypass}{repl}")), None, "a warning answered before the session's screen is past");
        assert_eq!(showing(&answered), None, "a trust prompt the user answered stays in the buffer, behind the session's screen");
    }

    #[test]
    fn only_safe_screens_are_answered() {
        let folder = Path::new("/w/app");
        assert_eq!(answer(Screen::Theme, "Claude Code", folder, false, false), Ok(&["\r"][..]));
        assert_eq!(answer(Screen::Trust, "Claude Code", folder, true, false), Ok(&["\u{1b}[B", "\r"][..]));
        assert_eq!(answer(Screen::Trust, "Claude Code", folder, false, true), Err("Claude Code is waiting on its folder-trust prompt in /w/app; open the session to answer it".into()));
        assert!(answer(Screen::Bypass, "Claude Code", folder, true, false).is_err(), "a session started without bypass never accepts the warning");
        assert_eq!(answer(Screen::Bypass, "Claude Code", folder, false, true), Ok(&["\u{1b}[B", "\r"][..]));
        assert!(answer(Screen::Login, "Claude Code", folder, true, true).is_err());
    }

    /// The project MCP approval dialog, as Claude Code 2.1 draws it: one new server, then several.
    #[test]
    fn the_project_mcp_approval_dialog_is_a_screen_of_its_own() {
        let one = " New MCP server found\u{1b}[1Cin this project: fs\u{1b}[2;1H MCP servers may execute code or access system resources. All tool calls require approval. Learn more in the MCP documentation.\u{1b}[3;1H❯ 1. Use this MCP server\r\n 2. Use this and all future MCP servers in this project\r\n 3. Continue without using this MCP server\r\n Enter confirm / Esc cancel";
        let several = " 3 new MCP servers found\u{1b}[1Cin this project\r\n Select any you wish to enable.\u{1b}[2;1H MCP servers may execute code or access system resources.\r\n ❯ [x] fs\r\n [x] git\r\n [ ] db\r\n Enable selected\r\n Enter confirm / Esc cancel";
        assert_eq!(showing(one), Some(Screen::McpApproval));
        assert_eq!(showing(several), Some(Screen::McpApproval));
    }

    #[test]
    fn the_mcp_approval_dialog_drawn_last_is_the_one_showing() {
        let trust = " Quick safety check: Is this a project you created or one you trust?\u{1b}[3;1H❯ No, exit\r\n Yes, I\u{1b}[1Ctrust this folder";
        let mcp = " New MCP server found\u{1b}[1Cin this project: fs\u{1b}[3;1H❯ 1. Use this MCP server\r\n Enter confirm / Esc cancel";
        assert_eq!(showing(&format!("{trust}{mcp}")), Some(Screen::McpApproval));
    }

    #[test]
    fn the_project_mcp_approval_is_never_answered() {
        let folder = Path::new("/w/app");
        let reason: Result<&[&str], String> = Err("Claude Code is waiting for approval of this project's MCP servers in /w/app; open the session to answer it".into());
        assert_eq!(answer(Screen::McpApproval, "Claude Code", folder, true, true), reason, "approving a server is the person's decision, even with trust and bypass");
        assert_eq!(answer(Screen::McpApproval, "Claude Code", folder, false, false), reason);
    }

    #[test]
    fn the_docs_server_approval_dialog_fails_fast_instead_of_the_ten_minute_limit() {
        let one = " Use the docs server this folder lists?  1. Use it  2. Skip it  Enter to confirm · Esc to cancel";
        let with_path = " Use the docs server at /w/app with sk-ant-oat01-KEY?  1. Use it  2. Skip it  Enter to confirm · Esc to cancel";
        assert_eq!(showing(one), Some(Screen::DocsServer));
        assert_eq!(showing(with_path), Some(Screen::DocsServer));
        let folder = Path::new("/w/app");
        let reason: Result<&[&str], String> = Err("Claude Code is waiting for approval of this folder's docs server in [folder]; open the session to answer it".into());
        assert_eq!(answer(Screen::DocsServer, "Claude Code", folder, true, true), reason, "the docs choice is the person's, even with trust and bypass");
        assert_eq!(answer(Screen::DocsServer, "Claude Code", folder, false, false), reason);
    }

    #[cfg(unix)]
    #[test]
    fn made_canonicalizes_symlinks_when_adding_and_checking_folders() {
        let dir = temp("made-symlink");
        let target = dir.join("real");
        let link = dir.join("link");
        std::fs::create_dir_all(target.join("sub")).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let made = Made::load(None);
        made.add(&link);
        assert!(made.covers(&target));
        assert!(made.covers(&target.join("sub")));
        assert!(made.covers(&link.join("sub")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn accept_keys_handles_approved_startup_screens_safely() {
        assert_eq!(accept_keys(Screen::Trust, ""), Some(&["\u{1b}[B", "\r"][..]));
        assert_eq!(accept_keys(Screen::DocsServer, ""), Some(&["\r"][..]));
        let one = " New MCP server found in this project: fs  1. Use this MCP server";
        assert_eq!(accept_keys(Screen::McpApproval, one), Some(&["\r"][..]));
        let agy = " 2 new MCP servers found in this project  Use in this project";
        assert_eq!(accept_keys(Screen::McpApproval, agy), Some(&["\r"][..]));
        let multi = " 3 new MCP servers found in this project  [x] fs  [ ] db  Enable selected";
        assert_eq!(accept_keys(Screen::McpApproval, multi), None);
        assert_eq!(accept_keys(Screen::Login, ""), None);
    }
}

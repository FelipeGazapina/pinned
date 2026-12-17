//! Where an Antigravity account lives and how `agy` starts on it.
//!
//! An account's home holds the transcripts of its sessions and, in `gemini/`, a profile of
//! `agy`'s own with the login its `--login` saves. The profile is apart from `~/.gemini`, so a
//! session never uses or changes the login of the Antigravity the user runs by hand.

use super::acp::{Agent, Incoming, RpcError};
use crate::claude_models::{ClaudeModel, CLAUDE_EFFORT};
use crate::delegate::cost_in;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// Points a session at its account's home.
pub const HOME_ENV: &str = "PINNED_ANTIGRAVITY_HOME";
/// The built-in account's home under the user's.
pub const DEFAULT_HOME: &str = ".pinned/antigravity";
/// The first release whose ACP server serves any client, as T3 Code requires it too.
const OLDEST: [u64; 3] = [1, 5, 1];
const APP_DIR: &str = "antigravity-acp";
const GOOGLE_LOGIN: &str = "oauth-personal";
const START_WAIT: Duration = Duration::from_secs(60);
/// What may name another Google login or project than the profile's, and what this module sets.
const DROPPED_ENV: [&str; 15] = [
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_CLOUD_PROJECT",
    "GOOGLE_CLOUD_LOCATION",
    "GOOGLE_CLOUD_QUOTA_PROJECT",
    "GOOGLE_GENAI_USE_VERTEXAI",
    "GCLOUD_PROJECT",
    "CLOUDSDK_CORE_PROJECT",
    "AGY_ACP_CCPA_PROJECT",
    "AGY_ACP_ENABLE_OAUTH",
    "AGY_ACP_FORCE_FILE_STORAGE",
    "AGY_CLI_DISABLE_AUTO_UPDATE",
    "GEMINI_HOME",
    "BROWSER",
];

pub struct Profile {
    pub home: PathBuf,
}

/// Why `agy` could not take a session.
#[derive(Debug, PartialEq)]
pub enum StartError {
    Missing(PathBuf),
    Old(String),
    SignedOut,
    Failed(String),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            StartError::Missing(agy) => write!(f, "Antigravity's CLI is not at {}. Sign in to Antigravity in Settings › Accounts to install it.", agy.display()),
            StartError::Old(version) => write!(f, "Antigravity {version} serves only some editors. Run `agy update` to get 1.5.1 or newer."),
            StartError::SignedOut => write!(f, "Not signed in to Antigravity. Sign in in Settings › Accounts."),
            StartError::Failed(why) => write!(f, "Antigravity did not start: {why}"),
        }
    }
}

/// An `agy acp` that answered `initialize` and accepted the profile's login.
pub struct Running {
    pub agent: Agent,
    pub child: Child,
}

impl Profile {
    pub fn of_env() -> Profile {
        let home = std::env::var_os(HOME_ENV).map(PathBuf::from).unwrap_or_else(|| crate::machine::home().join(DEFAULT_HOME));
        Profile { home }
    }

    fn gemini(&self) -> PathBuf {
        self.home.join("gemini")
    }

    fn settings(&self) -> PathBuf {
        self.gemini().join(APP_DIR).join("settings.json")
    }

    /// What each conversation of the account was last doing, as every `agy` on the profile writes it,
    /// and under the older name that `agy` reads where that one is missing.
    fn summaries(&self) -> [PathBuf; 2] {
        ["jetbox_summaries_proto.pb", "jetbox_summaries.pb"].map(|name| self.gemini().join(APP_DIR).join(name))
    }

    /// How the profile signs in. It is Google's login unless the user wrote another `auth.type`
    /// into the profile's settings, such as `gemini-api-key`.
    fn method(&self) -> String {
        let settings: Value = std::fs::read(self.settings()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        settings["auth"]["type"].as_str().unwrap_or(GOOGLE_LOGIN).to_owned()
    }

    /// Makes the profile, and links into it the rules and skills the user keeps in `~/.gemini`.
    fn prepare(&self) -> std::io::Result<()> {
        crate::private::dir(&self.home)?;
        crate::private::dir(&self.gemini())?;
        crate::private::dir(&self.gemini().join(APP_DIR))?;
        self.ensure_settings()?;
        #[cfg(unix)]
        for shared in ["AGENTS.md", "GEMINI.md", "config/skills.json", "config/skills", "antigravity-cli/skills"] {
            link(&crate::machine::home().join(".gemini").join(shared), &self.gemini().join(shared));
        }
        Ok(())
    }

    /// Ensures `agy`'s own settings send every `read_file` call through `session/request_permission`
    /// so `pinned`'s policy and hooks decide which folders a session may read.
    fn ensure_settings(&self) -> std::io::Result<()> {
        const READ_ASK: &str = "read_file(*)";
        let path = self.settings();
        if !path.is_file() {
            return std::fs::write(path, json!({ "auth": { "type": GOOGLE_LOGIN }, "permissions": { "ask": [READ_ASK] } }).to_string());
        }
        let Ok(mut value) = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()).filter(Value::is_object).ok_or(()) else {
            return Ok(());
        };
        let perms = value.as_object_mut().unwrap().entry("permissions").or_insert_with(|| json!({}));
        if !perms.is_object() {
            *perms = json!({});
        }
        let ask = perms.as_object_mut().unwrap().entry("ask").or_insert_with(|| json!([]));
        if !ask.is_array() {
            *ask = json!([]);
        }
        let list = ask.as_array_mut().unwrap();
        if list.iter().any(|item| item.as_str() == Some(READ_ASK)) {
            return Ok(());
        }
        list.push(json!(READ_ASK));
        std::fs::write(path, value.to_string())
    }

    /// `agy acp` on this profile, with nothing of another login around it.
    pub fn command(&self, agy: &Path) -> Command {
        let mut cmd = crate::process::command(agy);
        // agy asks before it writes its own plans in a folder that a symbolic link leads to.
        let gemini = dunce::canonicalize(self.gemini()).unwrap_or_else(|_| self.gemini());
        cmd.arg("acp").arg("--gemini-dir").arg(&gemini).args(["--app-data-dir", APP_DIR]);
        let google = self.method() == GOOGLE_LOGIN;
        for key in DROPPED_ENV {
            if google || !matches!(key, "GEMINI_API_KEY" | "GOOGLE_API_KEY") {
                cmd.env_remove(key);
            }
        }
        cmd.env("GEMINI_HOME", &gemini).env("AGY_ACP_FORCE_FILE_STORAGE", "1").env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
        // Without an SSH session agy keeps every profile's Google login in one entry of the OS keyring.
        if google && std::env::var_os("SSH_CONNECTION").is_none() {
            cmd.env("SSH_CONNECTION", "127.0.0.1 0 127.0.0.1 0");
        }
        cmd
    }

    /// Starts `agy acp` in `cwd`, checks its version and authenticates with the profile's login.
    pub fn start(&self, agy: &Path, cwd: &Path, on: impl Fn(Incoming) + Send + 'static) -> Result<Running, StartError> {
        if !agy.is_file() {
            return Err(StartError::Missing(agy.to_owned()));
        }
        self.prepare().map_err(|e| StartError::Failed(format!("could not write {}: {e}", self.gemini().display())))?;
        let log = std::fs::File::create(self.home.join("agy.log")).map_or_else(|_| Stdio::null(), Stdio::from);
        let mut child = self
            .command(agy)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(log)
            .spawn()
            .map_err(|e| StartError::Failed(format!("could not run {}: {e}", agy.display())))?;
        let agent = Agent::over(child.stdout.take().expect("piped"), child.stdin.take().expect("piped"), on);
        match self.handshake(&agent) {
            Ok(()) => Ok(Running { agent, child }),
            Err(e) => {
                drop(agent);
                stop(child);
                Err(e)
            }
        }
    }

    /// `agy`'s own sign-in on this terminal, and its exit code.
    pub fn login(&self, agy: &Path) -> Result<i32, String> {
        self.prepare().map_err(|e| format!("could not write {}: {e}", self.gemini().display()))?;
        let status = crate::process::attached(self.command(agy).arg("--login")).status().map_err(|e| format!("could not run {}: {e}", agy.display()))?;
        Ok(status.code().unwrap_or(1))
    }

    pub fn signed_in(&self, agy: &Path) -> bool {
        let started = self.start(agy, &self.home, |_| {});
        started.is_ok_and(|Running { agent, child }| {
            if saved_models(&self.home).is_empty() {
                let _ = self.ask_models(&agent);
            }
            drop(agent);
            stop(child);
            true
        })
    }

    fn handshake(&self, agent: &Agent) -> Result<(), StartError> {
        let hello = agent.call("initialize", client(), START_WAIT).map_err(|e| StartError::Failed(e.message))?;
        let version = hello["agentInfo"]["version"].as_str().unwrap_or_default();
        if older(version, OLDEST) {
            return Err(StartError::Old(version.to_owned()));
        }
        // As it authenticates, agy goes on by itself with every conversation these say is at work: one
        // whose session was closed, and one that another session of the account has open.
        for summaries in self.summaries() {
            let _ = std::fs::remove_file(summaries);
        }
        agent.call("authenticate", json!({ "methodId": self.method() }), START_WAIT).map(|_| ()).map_err(auth_error)
    }

    /// What `agy` keeps of its session `id`.
    pub fn session_log(&self, id: &str) -> PathBuf {
        self.gemini().join(APP_DIR).join("conversations").join(format!("{id}.db"))
    }

    /// Keeps the models a session was offered, which the app's pickers list.
    pub fn save_models(&self, session: &Value) {
        let models = models(session);
        if models.is_empty() || models == saved_models(&self.home) {
            return;
        }
        if let Err(e) = crate::fsx::replace(&models_file(&self.home), &serde_json::to_vec_pretty(&models).unwrap(), None, None) {
            eprintln!("pinned: could not save Antigravity's models: {e}");
        }
    }

    pub fn read_models(&self, agy: &Path) -> Result<(), StartError> {
        let Running { agent, child } = self.start(agy, &self.home, |_| {})?;
        let read = self.ask_models(&agent);
        drop(agent);
        stop(child);
        read
    }

    /// Opens a session that says nothing, for the models the account has, and drops it.
    fn ask_models(&self, agent: &Agent) -> Result<(), StartError> {
        let cwd = tempfile::tempdir().map_err(|e| StartError::Failed(e.to_string()))?;
        let session = agent.call("session/new", json!({ "cwd": cwd.path(), "mcpServers": [] }), START_WAIT).map_err(auth_error)?;
        self.save_models(&session);
        let _ = agent.call("session/close", json!({ "sessionId": session["sessionId"] }), START_WAIT);
        Ok(())
    }
}

/// `agy` ends once its `Agent` is dropped, which closes its input. One that does not is killed.
pub fn stop(mut child: Child) {
    for _ in 0..50 {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn client() -> Value {
    json!({
        "protocolVersion": 1,
        "clientInfo": { "name": "pinned", "title": "pinned", "version": env!("CARGO_PKG_VERSION") },
        "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false, "elicitation": { "form": {} } },
    })
}

/// `agy` answers -32000, or an internal error naming the browser it lacks, when no one is signed in.
pub fn auth_error(e: RpcError) -> StartError {
    if e.code == -32000 || e.message.starts_with("No browser is available here") {
        StartError::SignedOut
    } else {
        StartError::Failed(e.message)
    }
}

fn older(version: &str, than: [u64; 3]) -> bool {
    let parts: Vec<u64> = version.split(['.', '-']).map_while(|n| n.parse().ok()).collect();
    parts.len() >= 3 && parts[..3] < than[..]
}

#[cfg(unix)]
fn link(from: &Path, to: &Path) {
    if !from.exists() || std::fs::read_link(to).is_ok_and(|at| at == from) {
        return;
    }
    if let Some(parent) = to.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // agy leaves an empty folder where the link goes. One with files in it is the profile's own, and stays.
    let _ = if to.is_symlink() { std::fs::remove_file(to) } else { std::fs::remove_dir(to) };
    let _ = std::os::unix::fs::symlink(from, to);
}

fn models_file(home: &Path) -> PathBuf {
    home.join("models.json")
}

/// The models the account in `home` was last offered.
pub fn saved_models(home: &Path) -> Vec<ClaudeModel> {
    std::fs::read(models_file(home)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// The models of a `session/new` answer. Its `configOptions` name each one, and its `models` list
/// each one again per thinking level, as `gemini-4-neon-high`.
fn models(session: &Value) -> Vec<ClaudeModel> {
    let levels: Vec<&str> = session["models"]["availableModels"].as_array().into_iter().flatten().filter_map(|m| m["modelId"].as_str()).collect();
    option(session, "model")["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let slug = model["value"].as_str()?;
            Some(ClaudeModel {
                slug: slug.into(),
                name: model["name"].as_str().unwrap_or(slug).into(),
                menu: None,
                efforts: CLAUDE_EFFORT.iter().filter(|level| levels.contains(&format!("{slug}-{level}").as_str())).map(|l| (*l).into()).collect(),
                context: 1_048_576,
                cost: cost_in(&[], slug),
                legacy: false,
                new: false,
                fast: false,
                free: false,
            })
        })
        .collect()
}

/// One of a session's `configOptions`, such as `model`, `thought_level` or `mode`.
pub fn option<'a>(session: &'a Value, id: &str) -> &'a Value {
    session["configOptions"].as_array().into_iter().flatten().find(|o| o["id"] == id).unwrap_or(&Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delegate::Cost;
    use std::io::{BufRead, BufReader, Write};

    #[test]
    fn models_take_their_levels_from_the_ids_agy_lists_per_level() {
        let session = json!({
            "models": { "availableModels": [{ "modelId": "gemini-4-neon-high" }, { "modelId": "gemini-4-neon-xhigh" }, { "modelId": "gemini-4-neon-low" }, { "modelId": "gemini-3.8-flash-medium" }, { "modelId": "other" }] },
            "configOptions": [{ "id": "mode" }, { "id": "model", "options": [{ "value": "gemini-4-neon", "name": "Gemini 4 Neon" }, { "value": "gemini-3.8-flash", "name": "Gemini 3.8 Flash" }] }],
        });
        let found: Vec<(String, String, Vec<String>, Cost)> = models(&session).into_iter().map(|m| (m.slug, m.name, m.efforts, m.cost)).collect();
        assert_eq!(
            found,
            [
                ("gemini-4-neon".into(), "Gemini 4 Neon".into(), vec!["low".into(), "high".into(), "xhigh".into()], Cost::Mid),
                ("gemini-3.8-flash".into(), "Gemini 3.8 Flash".into(), vec!["medium".into()], Cost::Low),
            ]
        );
    }

    #[test]
    fn only_a_release_that_serves_any_client_is_taken() {
        assert!(older("1.5.0", OLDEST));
        assert!(older("1.4.12", OLDEST));
        assert!(!older("1.5.1", OLDEST));
        assert!(!older("1.10.0", OLDEST));
        assert!(!older("dev", OLDEST), "a build that names no release is tried");
    }

    #[test]
    fn agy_authenticates_without_the_conversations_it_would_go_on_with() {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile { home: dir.path().join("antigravity") };
        profile.prepare().unwrap();
        for summaries in profile.summaries() {
            std::fs::write(summaries, "at work").unwrap();
        }
        let (agent_in, client_out) = std::io::pipe().unwrap();
        let (client_in, mut agent_out) = std::io::pipe().unwrap();
        let agent = Agent::over(client_in, client_out, |_| {});
        let summaries = profile.summaries();
        let serving = std::thread::spawn(move || {
            let mut found = vec![];
            for line in BufReader::new(agent_in).lines().take(2) {
                let asked: Value = serde_json::from_str(&line.unwrap()).unwrap();
                found.push((asked["method"].as_str().unwrap().to_owned(), summaries.each_ref().map(|s| s.exists())));
                writeln!(agent_out, "{}", json!({ "jsonrpc": "2.0", "id": asked["id"], "result": {} })).unwrap();
            }
            found
        });
        assert_eq!(profile.handshake(&agent), Ok(()));
        assert_eq!(serving.join().unwrap(), [("initialize".to_owned(), [true; 2]), ("authenticate".to_owned(), [false; 2])]);
    }

    #[test]
    fn a_google_profile_drops_the_keys_around_it_and_an_api_key_profile_keeps_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile { home: dir.path().join("antigravity") };
        let set = |cmd: &Command, key: &str| cmd.get_envs().find(|(k, _)| *k == key).map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()));
        let google = profile.command(Path::new("/bin/agy"));
        assert_eq!(set(&google, "GEMINI_API_KEY"), Some(None), "another login's key must not answer for this profile");
        assert_eq!(set(&google, "GEMINI_HOME"), Some(Some(dir.path().join("antigravity").join("gemini").display().to_string())));
        std::fs::create_dir_all(dir.path().join("antigravity/gemini/antigravity-acp")).unwrap();
        std::fs::write(profile.settings(), r#"{"auth":{"type":"gemini-api-key"}}"#).unwrap();
        let key = profile.command(Path::new("/bin/agy"));
        assert_eq!(set(&key, "GEMINI_API_KEY"), None, "the key is this profile's login");
        assert_eq!(set(&key, "SSH_CONNECTION"), None);
        assert_eq!(set(&key, "GOOGLE_CLOUD_PROJECT"), Some(None));
    }

    #[test]
    fn prepare_routes_read_file_through_ask_while_keeping_existing_settings() {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile { home: dir.path().join("antigravity") };
        profile.prepare().unwrap();
        let read = || serde_json::from_slice::<Value>(&std::fs::read(profile.settings()).unwrap()).unwrap();
        assert_eq!(read(), json!({ "auth": { "type": "oauth-personal" }, "permissions": { "ask": ["read_file(*)"] } }));

        std::fs::write(profile.settings(), r#"{"auth":{"type":"gemini-api-key"},"permissions":{"deny":["command(rm)"]}}"#).unwrap();
        profile.prepare().unwrap();
        profile.prepare().unwrap();
        assert_eq!(
            read(),
            json!({ "auth": { "type": "gemini-api-key" }, "permissions": { "deny": ["command(rm)"], "ask": ["read_file(*)"] } })
        );
    }
}

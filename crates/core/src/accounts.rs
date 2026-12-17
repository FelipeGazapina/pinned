//! The agent CLI logins a machine runs sessions under. Each login lives in a CLI home folder of
//! its own, so two subscriptions of one provider coexist on one Mac.

use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Set on every session, so `pinned statusline` knows whose usage it reports.
pub const ACCOUNT_ENV: &str = "PINNED_ACCOUNT";
/// The account a session runs under when nothing names one.
pub const DEFAULT: &str = "claude";
/// How long a CLI gets to say whether it is signed in.
pub(crate) const STATUS_WAIT: Duration = Duration::from_secs(10);
/// How long the 20 s machine report trusts a status the CLI gave, before it asks again.
pub const STATUS_FRESH: Duration = Duration::from_secs(300);
/// How long the Accounts list trusts a status before it asks again, off the list. A sign-in made
/// outside pinned shows soon after the page opens: the answer comes as `AccountsChanged`.
pub(crate) const LIST_FRESH: Duration = Duration::from_secs(10);
const FILE: &str = "accounts.json";
/// The providers whose built-in account the user removed from this machine.
const REMOVED_FILE: &str = "removed-accounts.json";

/// What a call naming account `id` answers on a machine that has no such account.
pub(crate) fn no_account(id: &str) -> String {
    format!("no account {id} on this machine")
}

/// Why `id` is not removed while `users`, such as `project app` or `workflow Bugs`, run on it.
pub fn used_by(id: &str, users: &[String]) -> String {
    let projects = if users.iter().any(|u| u.starts_with("project ")) { " Pick another account for a project under Settings › Projects." } else { "" };
    format!("{id} is used by: {}. Move or stop those first.{projects}", users.join(", "))
}

pub fn default_account() -> AccountId {
    DEFAULT.into()
}

/// One row per agent CLI pinned can host. A table, so adding a provider is one entry, not a
/// branch per call site.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Provider {
    Claude,
    Codex,
    Cursor,
    Antigravity,
}

pub struct Spec {
    pub name: &'static str,
    pub bin: &'static str,
    /// The id of the provider's built-in account, which runs on the CLI's own home.
    pub builtin: &'static str,
    /// Points the CLI at another home, and with it another login.
    pub home_env: &'static str,
    /// The CLI's home under `$HOME` while `home_env` is unset.
    pub default_home: &'static str,
    pub login: &'static [&'static str],
    pub status: &'static [&'static str],
    /// A status check that takes longer than this gives no answer.
    pub status_wait: Duration,
    /// Reads what the `status` command printed and how it exited. None when it printed no answer.
    pub parse_status: fn(&Output) -> Option<Status>,
    /// Whether pinned's hooks, statusline, MCP config, plugin and `--resume` apply.
    pub harness: bool,
    pub bypass_flag: &'static str,
}

const CLAUDE: Spec = Spec {
    name: "Claude Code",
    bin: "claude",
    builtin: "claude",
    home_env: "CLAUDE_CONFIG_DIR",
    default_home: ".claude",
    login: &["auth", "login"],
    status: &["auth", "status"],
    status_wait: STATUS_WAIT,
    parse_status: claude_status,
    harness: true,
    bypass_flag: "--dangerously-skip-permissions",
};

const CODEX: Spec = Spec {
    name: "Codex",
    bin: "codex",
    builtin: "codex",
    home_env: "CODEX_HOME",
    default_home: ".codex",
    login: &["login"],
    status: &["login", "status"],
    status_wait: STATUS_WAIT,
    parse_status: codex_status,
    harness: false,
    bypass_flag: "--dangerously-bypass-approvals-and-sandbox",
};

/// Cursor's CLI has one login, in its own home. An empty `home_env` is what refuses a second account.
const CURSOR: Spec = Spec {
    name: "Cursor",
    bin: "cursor-agent",
    builtin: "cursor",
    home_env: "",
    default_home: "",
    login: &["login"],
    status: &["status"],
    status_wait: STATUS_WAIT,
    parse_status: cursor_status,
    harness: false,
    bypass_flag: "--force",
};

/// Google's Antigravity CLI. Pinned runs it as the Agent Client Protocol server it is, behind a
/// session of its own that takes Claude Code's command line.
const ANTIGRAVITY: Spec = Spec {
    name: "Antigravity",
    bin: "agy",
    builtin: "antigravity",
    home_env: crate::antigravity::HOME_ENV,
    default_home: crate::antigravity::DEFAULT_HOME,
    login: &[crate::antigravity::LOGIN],
    status: &[crate::antigravity::STATUS],
    // It starts the whole agent, which asks Google.
    status_wait: Duration::from_secs(30),
    parse_status: claude_status,
    harness: true,
    bypass_flag: "--dangerously-skip-permissions",
};

impl Provider {
    pub const ALL: [Provider; 4] = [Provider::Claude, Provider::Codex, Provider::Cursor, Provider::Antigravity];

    pub fn spec(self) -> &'static Spec {
        match self {
            Provider::Claude => &CLAUDE,
            Provider::Codex => &CODEX,
            Provider::Cursor => &CURSOR,
            Provider::Antigravity => &ANTIGRAVITY,
        }
    }

    /// Why an Upstash Box can't run this provider, or None when it can. A box runs Claude Code
    /// only, signed in with a Claude token.
    pub fn box_refusal(self) -> Option<String> {
        let name = self.spec().name;
        match self {
            Provider::Claude => None,
            Provider::Codex | Provider::Cursor | Provider::Antigravity => Some(format!(
                "{name} can't run in an Upstash Box: a box runs Claude Code only, signed in with a Claude token. Run the {name} worker on one of your machines, or pick a Claude Code account for the box."
            )),
        }
    }
}

/// How pinned runs a provider's CLI: a program, and the arguments before the CLI's own.
#[derive(Clone, Debug, PartialEq)]
pub struct Cli {
    pub program: PathBuf,
    pub lead: Vec<String>,
}

impl From<PathBuf> for Cli {
    fn from(program: PathBuf) -> Cli {
        Cli { program, lead: vec![] }
    }
}

impl Cli {
    /// What errors call it, as `claude` or `antigravity`.
    pub fn name(&self) -> String {
        self.lead.first().cloned().unwrap_or_else(|| self.program.file_stem().unwrap_or_default().to_string_lossy().into_owned())
    }

    pub fn command(&self) -> Command {
        let mut cmd = crate::process::command(&self.program);
        cmd.args(&self.lead);
        cmd
    }
}

/// A lowercase slug of the account's name, such as `claude-teams`. The same on every machine of
/// the user, so a connector saved on one names the same account on another.
pub type AccountId = String;

/// How an account signs in. An account written before this field existed is a CLI login.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Auth {
    #[default]
    #[serde(rename = "login")]
    Login,
    #[serde(rename = "opencode-go")]
    OpenCodeGo,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, schemars::JsonSchema)]
pub struct Account {
    pub id: AccountId,
    pub provider: Provider,
    pub name: String,
    #[serde(default)]
    pub auth: Auth,
}

const KEY_FILE: &str = "opencode-go.key";

impl Account {
    pub fn builtin(provider: Provider) -> Account {
        let spec = provider.spec();
        Account { id: spec.builtin.into(), provider, name: spec.name.into(), auth: Auth::Login }
    }

    pub fn is_builtin(&self) -> bool {
        self.id == self.provider.spec().builtin
    }
}

/// Who the CLI says is signed in, as far as it tells.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug, schemars::JsonSchema)]
pub struct Status {
    pub signed_in: bool,
    pub email: Option<String>,
    pub org: Option<String>,
    pub plan: Option<String>,
}

/// The last status each account's CLI gave, so the machine report never runs a CLI itself. A
/// report reads what is here; a refresh, off the report's path, fills it in.
#[derive(Default)]
pub struct StatusCache {
    known: Mutex<HashMap<AccountId, Known>>,
    next_ticket: AtomicU64,
}

struct Known {
    seen: Option<(Instant, Status)>,
    /// The refresh that is asking the CLI now. A forgotten account drops its ticket, so that
    /// refresh's answer, asked before the change, is thrown away.
    asking: Option<u64>,
}

impl StatusCache {
    /// The last status of `id`, however old.
    pub fn get(&self, id: &str) -> Option<Status> {
        self.known.lock().unwrap().get(id)?.seen.as_ref().map(|(_, status)| status.clone())
    }

    /// Keeps what a live read just found.
    pub fn put(&self, id: &str, status: Status) {
        let mut known = self.known.lock().unwrap();
        let entry = known.entry(id.to_owned()).or_insert(Known { seen: None, asking: None });
        entry.seen = Some((Instant::now(), status));
    }

    /// Drops `id`: its sign-in changed, or it is gone.
    pub fn forget(&self, id: &str) {
        self.known.lock().unwrap().remove(id);
    }

    /// A ticket to refresh `id` with, when nothing is asking its CLI and its status is missing or
    /// at least `fresh` old. At most one refresh per account runs at a time.
    pub fn claim(&self, id: &str, fresh: Duration) -> Option<u64> {
        let mut known = self.known.lock().unwrap();
        let entry = known.entry(id.to_owned()).or_insert(Known { seen: None, asking: None });
        if entry.asking.is_some() || entry.seen.as_ref().is_some_and(|(at, _)| at.elapsed() < fresh) {
            return None;
        }
        let ticket = self.next_ticket.fetch_add(1, Ordering::SeqCst);
        entry.asking = Some(ticket);
        Some(ticket)
    }

    /// Keeps the answer of the refresh `ticket`, unless `id` was forgotten while it asked. A refresh
    /// the CLI gave no answer leaves what was kept as old as it was, so the next refresh asks again.
    /// Answers whether the answer differs from the one kept before it.
    pub fn finish(&self, id: &str, ticket: u64, status: Option<Status>) -> bool {
        let mut known = self.known.lock().unwrap();
        let Some(entry) = known.get_mut(id).filter(|entry| entry.asking == Some(ticket)) else { return false };
        entry.asking = None;
        let Some(status) = status else { return false };
        let changed = entry.seen.as_ref().is_some_and(|(_, kept)| *kept != status);
        entry.seen = Some((Instant::now(), status));
        changed
    }

    /// Makes the status kept for `id` `by` older, as if it had been asked that much earlier.
    #[cfg(test)]
    pub(crate) fn age(&self, id: &str, by: Duration) {
        if let Some((at, _)) = self.known.lock().unwrap().get_mut(id).and_then(|entry| entry.seen.as_mut()) {
            *at -= by;
        }
    }
}

/// An account as a client lists it.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, schemars::JsonSchema)]
pub struct View {
    #[serde(flatten)]
    pub account: Account,
    pub provider_name: String,
    pub builtin: bool,
    #[serde(flatten)]
    pub status: Status,
    /// The models the composer's picker offers for a Claude Code login, newest first. An older
    /// machine sends none, and the picker falls back to its own short list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<crate::claude_models::ClaudeModel>,
    /// A usage limit stopped this account, so `delegate_task` routes around it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub limited: bool,
    /// What stopped it: the error's first line, or the usage window that is full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_reason: Option<String>,
    /// Unix seconds when the limit lifts, when the provider said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_resume_at: Option<u64>,
    /// The provider refused the account's plan, so only signing in again clears it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub limit_plan: bool,
}

impl View {
    pub fn new(account: Account, status: Status) -> View {
        let provider_name = if account.auth == Auth::OpenCodeGo { "OpenCode Go" } else { account.provider.spec().name };
        View { provider_name: provider_name.into(), builtin: account.is_builtin(), account, status, models: vec![], limited: false, limit_reason: None, limit_resume_at: None, limit_plan: false }
    }
}

/// The built-in account of each provider the user did not remove, kept in
/// `<dir>/removed-accounts.json`, and the ones the user added in `<dir>/accounts.json`, whose homes
/// are `<dir>/accounts/<id>`.
pub struct Accounts {
    dir: Option<PathBuf>,
    home: PathBuf,
    /// Where the built-in Claude account's home is, instead of the one the user exported or `~/.claude`.
    claude_home: Option<PathBuf>,
    /// The homes the user exported for the built-in accounts.
    exported: ExportedHomes,
    added: Mutex<Vec<Account>>,
    removed: Mutex<Vec<Provider>>,
}

/// The CLI homes the user exported in the shell the node started from, which the built-in
/// accounts run on in place of the CLI's default one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExportedHomes(Vec<(Provider, PathBuf)>);

impl ExportedHomes {
    /// The home the user exported for `provider`'s built-in account.
    pub fn of(&self, provider: Provider) -> Option<&Path> {
        self.0.iter().find(|(p, _)| *p == provider).map(|(_, home)| home.as_path())
    }
}

/// Which of the CLI homes in `env`, the node's own environment, the built-in accounts keep: one
/// the user exported in their own shell. None while `env` carries any other session variable: a
/// node started from inside a session that dropped only part of them would otherwise hand that
/// session's account home to the built-in account. Never one under the `accounts` folder of a
/// pinned data folder, `own_dir` or one that keeps `accounts.json`, which is an added account's.
/// Never a relative one, which the node and each CLI would resolve against different folders.
pub fn exported_homes(env: &[(String, String)], own_dir: Option<&Path>) -> ExportedHomes {
    let homes: Vec<&str> = Provider::ALL.into_iter().map(|p| p.spec().home_env).filter(|name| !name.is_empty()).collect();
    let session = crate::machine::INHERITED_SESSION_ENV.iter().filter(|name| !homes.contains(name));
    if session.into_iter().any(|name| env.iter().any(|(key, _)| key == name)) {
        return ExportedHomes::default();
    }
    let data_dir = |dir: &Path| own_dir == Some(dir) || dir.join(FILE).is_file();
    let added = |home: &Path| home.ancestors().any(|a| a.file_name().is_some_and(|name| name == "accounts") && a.parent().is_some_and(data_dir));
    let exported = Provider::ALL.into_iter().filter(|p| !p.spec().home_env.is_empty()).filter_map(|p| {
        let home = env.iter().find(|(key, _)| key == p.spec().home_env).map(|(_, value)| PathBuf::from(value)).filter(|home| home.is_absolute())?;
        (!added(&home)).then_some((p, home))
    });
    ExportedHomes(exported.collect())
}

impl Accounts {
    /// The accounts kept in `dir`, or only the built-in ones without it. `home` is the user's,
    /// where the built-in accounts' CLIs keep their logins.
    pub fn load(dir: Option<&Path>, home: PathBuf) -> Accounts {
        let read = |file: &str| dir.and_then(|d| std::fs::read(d.join(file)).ok());
        let added = read(FILE).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let removed = read(REMOVED_FILE).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Accounts { dir: dir.map(Path::to_path_buf), home, claude_home: None, exported: ExportedHomes::default(), added: Mutex::new(added), removed: Mutex::new(removed) }
    }

    /// The built-in accounts run on the homes the user exported.
    pub fn with_exported_homes(mut self, homes: ExportedHomes) -> Accounts {
        self.exported = homes;
        self
    }

    /// The home the user exported for `provider`'s built-in account, when the node keeps it.
    pub fn exported_home(&self, provider: Provider) -> Option<&Path> {
        self.exported.of(provider)
    }

    /// The built-in Claude account's home moved to `home`, when there is one.
    pub fn with_claude_home(mut self, home: Option<PathBuf>) -> Accounts {
        self.claude_home = home;
        self
    }

    /// The built-in accounts the user did not remove, then the added ones in the order they were
    /// added. One added before its id became a provider's keeps it, and that provider has no built-in
    /// account while it does.
    pub fn list(&self) -> Vec<Account> {
        let added = self.added.lock().unwrap();
        let removed = self.removed.lock().unwrap();
        let builtin = Provider::ALL.into_iter().filter(|p| !removed.contains(p)).map(Account::builtin).filter(|builtin| added.iter().all(|a| a.id != builtin.id));
        builtin.chain(added.iter().cloned()).collect()
    }

    pub fn get(&self, id: &str) -> Option<Account> {
        self.list().into_iter().find(|a| a.id == id)
    }

    /// Adds an account with its own empty home, where signing in keeps its login. OpenCode Go is
    /// a Claude Code account: the same CLI, pointed at Go's gateway by a key kept beside the home.
    /// A login named as the provider's built-in account, or any of a provider with one login, is
    /// that built-in account, back when the user removed it.
    pub fn add(&self, provider: Provider, name: &str, auth: Auth) -> Result<Account, String> {
        let Some(dir) = &self.dir else { return Err("this machine keeps no accounts".into()) };
        if auth == Auth::OpenCodeGo && provider != Provider::Claude {
            return Err("OpenCode Go runs through Claude Code".into());
        }
        let name = name.trim();
        let id = slug(name);
        let one_login = provider.spec().home_env.is_empty();
        if auth == Auth::Login && (one_login || id == provider.spec().builtin) {
            if let Some(back) = self.restore(dir, provider)? {
                return Ok(back);
            }
            if one_login && id != provider.spec().builtin {
                return Err(format!("{} signs in only through its built-in account", provider.spec().name));
            }
        }
        if id.is_empty() {
            return Err("an account needs a name with a letter or digit".into());
        }
        // Held from the check to the save, so two adds of one name can't both pass.
        let mut added = self.added.lock().unwrap();
        if Provider::ALL.iter().any(|p| p.spec().builtin == id) || added.iter().any(|a| a.id == id) {
            return Err(format!("an account {id} already exists"));
        }
        let account = Account { id, provider, name: name.into(), auth };
        let mut folder = std::fs::DirBuilder::new();
        folder.recursive(true);
        // The home holds the CLI's login, so only its owner reads it.
        #[cfg(unix)]
        folder.mode(0o700);
        folder
            .create(self.home(&account))
            .map_err(|e| format!("could not make {}'s folder: {e}", account.id))?;
        added.push(account.clone());
        save(dir, &added)?;
        Ok(account)
    }

    /// The built-in account of `provider`, listed again, when the user removed it.
    fn restore(&self, dir: &Path, provider: Provider) -> Result<Option<Account>, String> {
        let mut removed = self.removed.lock().unwrap();
        if !removed.contains(&provider) {
            return Ok(None);
        }
        let kept: Vec<Provider> = removed.iter().copied().filter(|p| *p != provider).collect();
        save_removed(dir, &kept)?;
        *removed = kept;
        Ok(Some(Account::builtin(provider)))
    }

    /// Forgets the account on this machine. Its home stays on disk, so adding it again finds its
    /// login, and a built-in account's CLI keeps the login it has outside pinned. Removing a
    /// built-in account that is already gone changes nothing.
    pub fn remove(&self, id: &str) -> Result<(), String> {
        if id == DEFAULT {
            return Err(format!("{DEFAULT} is this machine's default account and can't be removed."));
        }
        let mut added = self.added.lock().unwrap();
        let Some(account) = added.iter().find(|a| a.id == id).cloned() else {
            drop(added);
            return self.remove_builtin(id);
        };
        added.retain(|a| a.id != id);
        save(self.dir.as_ref().expect("an added account has a folder"), &added)?;
        if account.auth == Auth::OpenCodeGo {
            let path = self.home(&account).join(KEY_FILE);
            if let Err(e) = std::fs::remove_file(&path) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    return Err(format!("could not delete {}'s key: {e}", account.id));
                }
            }
        }
        Ok(())
    }

    fn remove_builtin(&self, id: &str) -> Result<(), String> {
        let Some(provider) = Provider::ALL.into_iter().find(|p| p.spec().builtin == id) else { return Err(no_account(id)) };
        let Some(dir) = &self.dir else { return Err("this machine keeps no accounts".into()) };
        let mut removed = self.removed.lock().unwrap();
        if !removed.contains(&provider) {
            let kept = [removed.as_slice(), &[provider]].concat();
            save_removed(dir, &kept)?;
            *removed = kept;
        }
        Ok(())
    }

    /// The Go key, trimmed. It is not part of the account record.
    pub fn key(&self, account: &Account) -> Option<String> {
        if account.auth != Auth::OpenCodeGo {
            return None;
        }
        let text = std::fs::read_to_string(self.home(account).join(KEY_FILE)).ok()?;
        let key = text.trim();
        if key.is_empty() { None } else { Some(key.to_owned()) }
    }

    /// Writes the Go key where only this user can read it. Refuses a login account and an empty key.
    pub fn set_key(&self, account: &Account, key: &str) -> Result<(), String> {
        if account.auth != Auth::OpenCodeGo {
            return Err("only an OpenCode Go account takes an API key".into());
        }
        let key = key.trim();
        if key.is_empty() {
            return Err("OpenCode Go needs an API key".into());
        }
        let path = self.home(account).join(KEY_FILE);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("could not save the OpenCode Go key: {e}"))?;
        }
        let mut options = crate::private::file();
        options.create(true).truncate(true);
        let mut file = options.open(&path).map_err(|e| format!("could not save the OpenCode Go key: {e}"))?;
        std::io::Write::write_all(&mut file, key.as_bytes()).map_err(|e| format!("could not save the OpenCode Go key: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map_err(|e| format!("could not save the OpenCode Go key: {e}"))?;
        }
        Ok(())
    }

    /// The CLI home the account's sessions run on. A built-in account's is the one the user
    /// exported, else the CLI's default one: its sessions never inherit pinned's own `home_env`
    /// otherwise, which may name another account's home.
    pub fn home(&self, account: &Account) -> PathBuf {
        let spec = account.provider.spec();
        let exported = self.exported_home(account.provider).filter(|_| account.is_builtin());
        match (&self.dir, &self.claude_home, exported) {
            (Some(dir), _, _) if !account.is_builtin() => dir.join("accounts").join(&account.id),
            (_, Some(claude_home), _) if account.provider == Provider::Claude => claude_home.clone(),
            (_, _, Some(exported)) => exported.to_path_buf(),
            _ if spec.home_env.is_empty() => self.home.clone(),
            _ => self.home.join(spec.default_home),
        }
    }

    /// What every process of the account runs with. A built-in account sets only the home the
    /// user exported, so its CLI keeps the login it had before pinned knew about accounts.
    pub fn env(&self, account: &Account) -> Vec<(String, String)> {
        let mut env: Vec<(String, String)> = self.home_env(account).into_iter().collect();
        env.push((ACCOUNT_ENV.to_owned(), account.id.clone()));
        if account.auth == Auth::OpenCodeGo {
            if let Some(key) = self.key(account) {
                env.extend(crate::opencode_go::env(&key));
            }
        }
        env
    }

    /// The variable that points the account's CLI at its home: an added account's own one, a
    /// built-in account's only when the user exported it.
    pub fn home_env(&self, account: &Account) -> Option<(String, String)> {
        let home_env = account.provider.spec().home_env.to_owned();
        if account.is_builtin() {
            return self.exported_home(account.provider).map(|_| (home_env, self.home(account).display().to_string()));
        }
        Some((home_env, self.home(account).display().to_string()))
    }

    /// What any process of the account's CLI starts with: its env and nothing a parent left.
    pub(crate) fn child_env(&self, account: &Account) -> crate::machine::ChildEnv<'static> {
        crate::machine::ChildEnv::new(&[], self.env(account))
    }

    /// Asks the account's CLI who is signed in. A Go account is signed in while its key
    /// file holds a key. Its empty home would otherwise look signed out. A CLI that isn't installed
    /// signs no one in. None when the CLI ran out of time or printed no answer.
    pub fn status(&self, account: &Account, cli: &Cli, path_env: Option<&str>) -> Option<Status> {
        // The CLI keeps its login in the home: this crate's tests stop here in a real home.
        #[cfg(test)]
        crate::machine::refuse_real_home();
        if account.auth == Auth::OpenCodeGo {
            return Some(Status { signed_in: self.key(account).is_some(), plan: Some("OpenCode Go".into()), ..Status::default() });
        }
        let spec = account.provider.spec();
        let mut cmd = cli.command();
        self.child_env(account).apply(&mut cmd);
        cmd.args(spec.status).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(path) = path_env {
            cmd.env("PATH", path);
        }
        let Ok(child) = cmd.spawn() else { return Some(Status::default()) };
        waited(child, spec.status_wait).and_then(|out| (spec.parse_status)(&out))
    }
}

/// Runs `cmd` to its end, or kills it after `wait`. Its output must fit a pipe's buffer.
pub(crate) fn run(mut cmd: Command, wait: Duration) -> Option<Output> {
    waited(cmd.spawn().ok()?, wait)
}

/// The output of `child` once it ends, or None when it took longer than `wait` and was killed.
fn waited(mut child: Child, wait: Duration) -> Option<Output> {
    let start = Instant::now();
    while child.try_wait().ok()?.is_none() {
        if start.elapsed() > wait {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().ok()
}

fn save(dir: &Path, added: &[Account]) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(FILE), serde_json::to_vec_pretty(added).unwrap()).map_err(|e| format!("could not save the accounts: {e}"))
}

fn save_removed(dir: &Path, removed: &[Provider]) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(REMOVED_FILE), serde_json::to_vec_pretty(removed).unwrap()).map_err(|e| format!("could not save the removed accounts: {e}"))
}

/// `Claude Teams` becomes `claude-teams`.
fn slug(name: &str) -> String {
    let dashed: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    dashed.split('-').filter(|part| !part.is_empty()).collect::<Vec<_>>().join("-")
}

/// `claude auth status` prints JSON whether or not anyone is signed in, so anything else is no answer.
fn claude_status(out: &Output) -> Option<Status> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reported {
        #[serde(default)]
        logged_in: bool,
        email: Option<String>,
        org_name: Option<String>,
        subscription_type: Option<String>,
    }
    let r = serde_json::from_slice::<Reported>(&out.stdout).ok()?;
    Some(Status { signed_in: r.logged_in, email: r.email, org: r.org_name, plan: r.subscription_type })
}

/// `codex login status` says only how it is signed in, and exits 1 when it isn't.
fn codex_status(out: &Output) -> Option<Status> {
    Some(Status { signed_in: out.status.success(), ..Status::default() })
}

/// `cursor-agent status` prints `✓ Logged in as <email>` when the built-in account is signed in.
fn cursor_status(out: &Output) -> Option<Status> {
    let text = String::from_utf8_lossy(&out.stdout);
    let signed_in = out.status.success() && text.to_ascii_lowercase().contains("logged in");
    let email = text.split(" as ").nth(1).and_then(|rest| rest.split_whitespace().next()).filter(|s| s.contains('@')).map(str::to_owned);
    Some(Status { signed_in, email, ..Status::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pinned-accounts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        path
    }

    fn ids(accounts: &Accounts) -> Vec<String> {
        accounts.list().into_iter().map(|a| a.id).collect()
    }

    #[test]
    fn an_added_account_is_named_by_a_slug_and_kept_across_loads() {
        let dir = temp("add");
        let accounts = Accounts::load(Some(&dir), "/Users/ana".into());
        assert_eq!(accounts.add(Provider::Claude, "  Claude Teams! ", Auth::Login), Ok(Account { id: "claude-teams".into(), provider: Provider::Claude, name: "Claude Teams!".into(), auth: Auth::Login }));
        assert_eq!(accounts.add(Provider::Claude, "claude teams", Auth::Login), Err("an account claude-teams already exists".into()));
        assert_eq!(accounts.add(Provider::Codex, "Claude", Auth::Login), Err("an account claude already exists".into()), "a built-in id is taken");
        assert_eq!(accounts.add(Provider::Codex, " ?! ", Auth::Login), Err("an account needs a name with a letter or digit".into()));
        assert_eq!(ids(&Accounts::load(Some(&dir), "/Users/ana".into())), ["claude", "codex", "cursor", "antigravity", "claude-teams"]);
        assert_eq!(accounts.add(Provider::Cursor, "Other", Auth::Login), Err("Cursor signs in only through its built-in account".into()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_built_in_account_the_user_did_not_remove_is_not_added_again() {
        let dir = temp("add-builtin");
        let accounts = Accounts::load(Some(&dir), "/Users/ana".into());
        assert_eq!(accounts.add(Provider::Claude, "Claude", Auth::Login), Err("an account claude already exists".into()));
        assert_eq!(accounts.add(Provider::Codex, "Codex", Auth::Login), Err("an account codex already exists".into()));
        assert_eq!(accounts.add(Provider::Cursor, "Cursor", Auth::Login), Err("an account cursor already exists".into()));
        assert_eq!(accounts.add(Provider::Antigravity, "Antigravity", Auth::Login), Err("an account antigravity already exists".into()));
        assert_eq!(accounts.add(Provider::Cursor, "Other", Auth::Login), Err("Cursor signs in only through its built-in account".into()));
        assert_eq!(ids(&accounts), ["claude", "codex", "cursor", "antigravity"]);
        assert!(!dir.join(REMOVED_FILE).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_added_account_keeps_an_id_that_became_a_provider_s() {
        let dir = temp("taken-id");
        let old = Account { id: "antigravity".into(), provider: Provider::Claude, name: "Antigravity".into(), auth: Auth::Login };
        std::fs::write(dir.join(FILE), serde_json::to_vec(&[&old]).unwrap()).unwrap();
        let accounts = Accounts::load(Some(&dir), "/Users/ana".into());
        assert_eq!((ids(&accounts), accounts.get("antigravity")), (vec!["claude".into(), "codex".into(), "cursor".into(), "antigravity".into()], Some(old)));
        assert_eq!(accounts.add(Provider::Antigravity, "Antigravity", Auth::Login), Err("an account antigravity already exists".into()));
        accounts.remove("antigravity").unwrap();
        assert_eq!(accounts.get("antigravity"), Some(Account::builtin(Provider::Antigravity)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_machine_without_a_folder_has_only_the_built_in_accounts() {
        let accounts = Accounts::load(None, "/Users/ana".into());
        assert_eq!(ids(&accounts), ["claude", "codex", "cursor", "antigravity"]);
        assert_eq!(accounts.add(Provider::Claude, "work", Auth::Login), Err("this machine keeps no accounts".into()));
    }

    #[test]
    fn removing_an_account_keeps_its_login_for_a_later_add() {
        let dir = temp("remove");
        let accounts = Accounts::load(Some(&dir), "/Users/ana".into());
        let work = accounts.add(Provider::Claude, "work", Auth::Login).unwrap();
        std::fs::write(dir.join("accounts/work/.credentials.json"), "{}").unwrap();
        assert_eq!(accounts.remove("claude"), Err("claude is this machine's default account and can't be removed.".into()));
        assert_eq!(accounts.remove("home"), Err("no account home on this machine".into()));
        assert_eq!(accounts.remove("work"), Ok(()));
        assert_eq!(ids(&Accounts::load(Some(&dir), "/Users/ana".into())), ["claude", "codex", "cursor", "antigravity"]);
        assert_eq!(accounts.add(Provider::Claude, "Work", Auth::Login).map(|a| accounts.home(&a)), Ok(accounts.home(&work)));
        assert!(dir.join("accounts/work/.credentials.json").is_file());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_removed_built_in_account_stays_removed_across_loads_until_it_is_added_back() {
        let dir = temp("remove-builtin");
        let accounts = Accounts::load(Some(&dir), "/Users/ana".into());
        assert_eq!(accounts.remove("cursor"), Ok(()));
        assert_eq!(accounts.remove("cursor"), Ok(()), "removing it again changes nothing");
        assert_eq!(accounts.remove("codex"), Ok(()));
        assert_eq!(ids(&accounts), ["claude", "antigravity"]);
        assert_eq!(std::fs::read_to_string(dir.join(REMOVED_FILE)).unwrap(), "[\n  \"cursor\",\n  \"codex\"\n]");
        let restarted = Accounts::load(Some(&dir), "/Users/ana".into());
        assert_eq!((ids(&restarted), restarted.get("cursor")), (vec!["claude".to_owned(), "antigravity".to_owned()], None));
        assert_eq!(restarted.add(Provider::Cursor, "Other", Auth::Login), Ok(Account::builtin(Provider::Cursor)), "Cursor has one login, its built-in account");
        assert_eq!(restarted.add(Provider::Cursor, "Cursor", Auth::Login), Err("an account cursor already exists".into()), "once back, it is not added twice");
        assert_eq!(restarted.add(Provider::Codex, "Codex", Auth::Login), Ok(Account::builtin(Provider::Codex)), "named as the built-in account, it is that account");
        assert_eq!(ids(&Accounts::load(Some(&dir), "/Users/ana".into())), ["claude", "codex", "cursor", "antigravity"]);
        assert_eq!(std::fs::read_to_string(dir.join(REMOVED_FILE)).unwrap(), "[]");
        assert!(!dir.join("accounts").exists(), "a built-in account gets no home of pinned's");
        assert_eq!(Accounts::load(None, "/Users/ana".into()).remove("cursor"), Err("this machine keeps no accounts".into()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[cfg(unix)]
    fn only_an_added_account_points_its_cli_at_another_home() {
        let dir = temp("env");
        let accounts = Accounts::load(Some(&dir), "/Users/ana".into());
        let work = accounts.add(Provider::Claude, "work", Auth::Login).unwrap();
        let side = accounts.add(Provider::Codex, "side", Auth::Login).unwrap();
        let env = |id: &str| accounts.env(&accounts.get(id).unwrap());
        let pair = |k: &str, v: String| (k.to_owned(), v);
        assert_eq!(env("claude"), [pair("PINNED_ACCOUNT", "claude".into())]);
        assert_eq!(env("codex"), [pair("PINNED_ACCOUNT", "codex".into())]);
        assert_eq!(env("work"), [pair("CLAUDE_CONFIG_DIR", format!("{}/accounts/work", dir.display())), pair("PINNED_ACCOUNT", "work".into())]);
        assert_eq!(env("side"), [pair("CODEX_HOME", format!("{}/accounts/side", dir.display())), pair("PINNED_ACCOUNT", "side".into())]);
        assert_eq!(accounts.home(&accounts.get("claude").unwrap()), PathBuf::from("/Users/ana/.claude"));
        assert_eq!(accounts.home(&accounts.get("codex").unwrap()), PathBuf::from("/Users/ana/.codex"));
        let mode = |a: &Account| std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(accounts.home(a)).unwrap().permissions()) & 0o777;
        assert_eq!((mode(&work), mode(&side)), (0o700, 0o700));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The user's home, absolute on every platform: on Windows `Path::is_absolute` needs a drive.
    fn ana() -> PathBuf {
        PathBuf::from(if cfg!(windows) { r"C:\Users\ana" } else { "/Users/ana" })
    }

    /// `name` in the user's home, as the shell would export it.
    fn in_ana(name: &str) -> String {
        ana().join(name).display().to_string()
    }

    /// The environment of a shell the user started the node from, with the homes they exported.
    fn exported_in_own_shell(claude: &str, codex: &str) -> Vec<(String, String)> {
        [("HOME", ana().display().to_string().as_str()), ("PATH", "/usr/bin:/bin"), ("CLAUDE_CONFIG_DIR", claude), ("CODEX_HOME", codex)].into_iter().map(|(k, v)| (k.to_owned(), v.to_owned())).collect()
    }

    #[test]
    fn a_home_the_user_exported_stays_the_built_in_accounts_home() {
        use crate::machine::tests::assert_starts_with_only;
        let dir = temp("exported");
        let (claude_own, codex_own) = (in_ana("claude-own"), in_ana("codex-own"));
        let exported = exported_homes(&exported_in_own_shell(&claude_own, &codex_own), Some(&dir));
        let accounts = Accounts::load(Some(&dir), ana()).with_exported_homes(exported);
        let work = accounts.add(Provider::Claude, "work", Auth::Login).unwrap();
        let side = accounts.add(Provider::Codex, "side", Auth::Login).unwrap();
        let (claude, codex) = (Account::builtin(Provider::Claude), Account::builtin(Provider::Codex));
        let pair = |k: &str, v: &str| (k.to_owned(), v.to_owned());
        assert_eq!(accounts.home(&claude), ana().join("claude-own"));
        assert_eq!(accounts.home(&codex), ana().join("codex-own"));
        assert_eq!(accounts.exported_home(Provider::Claude), Some(ana().join("claude-own").as_path()));
        assert_eq!(accounts.home_env(&claude), Some(pair("CLAUDE_CONFIG_DIR", &claude_own)));
        assert_eq!(accounts.env(&claude), [pair("CLAUDE_CONFIG_DIR", &claude_own), pair("PINNED_ACCOUNT", "claude")]);
        assert_eq!(accounts.env(&codex), [pair("CODEX_HOME", &codex_own), pair("PINNED_ACCOUNT", "codex")]);
        assert_starts_with_only(&accounts.child_env(&claude), &[("CLAUDE_CONFIG_DIR", claude_own.as_str()), ("PINNED_ACCOUNT", "claude")]);
        assert_starts_with_only(&accounts.child_env(&codex), &[("CODEX_HOME", codex_own.as_str()), ("PINNED_ACCOUNT", "codex")]);
        // An added account runs on its own home, never the exported one.
        let (work_home, side_home) = (dir.join("accounts").join("work").display().to_string(), dir.join("accounts").join("side").display().to_string());
        assert_eq!(accounts.home(&work), PathBuf::from(&work_home));
        assert_eq!(accounts.env(&work), [pair("CLAUDE_CONFIG_DIR", &work_home), pair("PINNED_ACCOUNT", "work")]);
        assert_eq!(accounts.env(&side), [pair("CODEX_HOME", &side_home), pair("PINNED_ACCOUNT", "side")]);
        assert_starts_with_only(&accounts.child_env(&work), &[("CLAUDE_CONFIG_DIR", work_home.as_str()), ("PINNED_ACCOUNT", "work")]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_exported_home_beside_any_other_session_variable_is_dropped() {
        let mut checked = 0;
        for name in crate::machine::INHERITED_SESSION_ENV.into_iter().filter(|name| !["CLAUDE_CONFIG_DIR", "CODEX_HOME", "PINNED_ANTIGRAVITY_HOME"].contains(name)) {
            let mut env = exported_in_own_shell(&in_ana("claude-own"), &in_ana("codex-own"));
            env.push((name.to_owned(), "1".to_owned()));
            let accounts = Accounts::load(None, ana()).with_exported_homes(exported_homes(&env, None));
            assert_eq!(accounts.home(&Account::builtin(Provider::Claude)), ana().join(".claude"), "kept beside {name}");
            assert_eq!(accounts.home(&Account::builtin(Provider::Codex)), ana().join(".codex"), "kept beside {name}");
            assert_eq!(accounts.env(&Account::builtin(Provider::Claude)), [("PINNED_ACCOUNT".to_owned(), "claude".to_owned())], "kept beside {name}");
            checked += 1;
        }
        assert_eq!(checked, 25);
        // The same home with nothing else is kept.
        let accounts = Accounts::load(None, ana()).with_exported_homes(exported_homes(&exported_in_own_shell(&in_ana("claude-own"), &in_ana("codex-own")), None));
        assert_eq!(accounts.home(&Account::builtin(Provider::Claude)), ana().join("claude-own"));
    }

    #[test]
    fn a_relative_exported_home_is_dropped() {
        // The node resolves a relative home against its own cwd and each CLI against the project's.
        let homes = |claude: &str, codex: &str| {
            let accounts = Accounts::load(None, ana()).with_exported_homes(exported_homes(&exported_in_own_shell(claude, codex), None));
            (accounts.home(&Account::builtin(Provider::Claude)), accounts.home(&Account::builtin(Provider::Codex)))
        };
        assert_eq!(homes(".claude-work", "codex-work"), (ana().join(".claude"), ana().join(".codex")));
        assert_eq!(homes(&in_ana("claude-own"), &in_ana("codex-own")), (ana().join("claude-own"), ana().join("codex-own")));
    }

    #[test]
    fn an_exported_home_under_a_pinned_data_folders_accounts_is_dropped() {
        let own = temp("exported-own");
        let other = temp("exported-other");
        std::fs::write(other.join(FILE), "[]").unwrap();
        let plain = temp("exported-plain");
        let home_of = |claude: String| {
            let accounts = Accounts::load(Some(&own), "/Users/ana".into()).with_exported_homes(exported_homes(&exported_in_own_shell(&claude, "/Users/ana/codex-own"), Some(&own)));
            accounts.home(&Account::builtin(Provider::Claude))
        };
        assert_eq!(home_of(format!("{}/accounts/x", own.display())), PathBuf::from("/Users/ana/.claude"), "the node's own data folder");
        assert_eq!(home_of(format!("{}/accounts/x", other.display())), PathBuf::from("/Users/ana/.claude"), "another node's data folder");
        assert_eq!(home_of(format!("{}/accounts/x", plain.display())), PathBuf::from(format!("{}/accounts/x", plain.display())), "a folder pinned keeps nothing in");
        for dir in [own, other, plain] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_default_account_session_starts_with_no_other_accounts_home() {
        use crate::machine::tests::assert_starts_with_only;
        let dir = temp("child-env");
        let accounts = Accounts::load(Some(&dir), "/Users/ana".into());
        let work = accounts.add(Provider::Claude, "work", Auth::Login).unwrap();
        let side = accounts.add(Provider::Codex, "side", Auth::Login).unwrap();
        assert_starts_with_only(&accounts.child_env(&Account::builtin(Provider::Claude)), &[("PINNED_ACCOUNT", "claude")]);
        assert_starts_with_only(&accounts.child_env(&Account::builtin(Provider::Codex)), &[("PINNED_ACCOUNT", "codex")]);
        let work_home = dir.join("accounts").join("work").display().to_string();
        assert_starts_with_only(&accounts.child_env(&work), &[("CLAUDE_CONFIG_DIR", work_home.as_str()), ("PINNED_ACCOUNT", "work")]);
        let side_home = dir.join("accounts").join("side").display().to_string();
        assert_starts_with_only(&accounts.child_env(&side), &[("CODEX_HOME", side_home.as_str()), ("PINNED_ACCOUNT", "side")]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The fake CLIs print what the real ones printed on this Mac, signed in on the default home
    /// and signed out on any other.
    #[test]
    #[cfg(unix)]
    fn status_is_what_each_cli_reports_for_the_accounts_home() {
        let dir = temp("status");
        let claude = script(
            &dir,
            "claude",
            r#"[ "$1 $2" = "auth status" ] || exit 2
if [ -n "$CLAUDE_CONFIG_DIR" ]; then
  printf '{\n  "loggedIn": false,\n  "authMethod": "none",\n  "configDirectory": "%s"\n}\n' "$CLAUDE_CONFIG_DIR"; exit 1
fi
printf '{\n  "loggedIn": true,\n  "authMethod": "claude.ai",\n  "email": "ana@acme.dev",\n  "orgId": "598f9262",\n  "orgName": "Acme",\n  "subscriptionType": "max"\n}\n'"#,
        );
        let codex = script(&dir, "codex", r#"[ "$1 $2" = "login status" ] || exit 2
[ -n "$CODEX_HOME" ] && { echo "Not logged in"; exit 1; }
echo "Logged in using ChatGPT""#);
        let cursor = script(&dir, "cursor-agent", r#"[ "$1" = "status" ] || exit 2
echo "✓ Logged in as ana@acme.dev""#);
        let accounts = Accounts::load(Some(&dir), "/Users/ana".into());
        accounts.add(Provider::Claude, "work", Auth::Login).unwrap();
        accounts.add(Provider::Codex, "side", Auth::Login).unwrap();
        let status = |id: &str, bin: &Path| accounts.status(&accounts.get(id).unwrap(), &Cli::from(bin.to_owned()), None);
        assert_eq!(
            status("claude", &claude),
            Some(Status { signed_in: true, email: Some("ana@acme.dev".into()), org: Some("Acme".into()), plan: Some("max".into()) })
        );
        assert_eq!(status("work", &claude), Some(Status::default()));
        assert_eq!(status("codex", &codex), Some(Status { signed_in: true, ..Status::default() }));
        assert_eq!(status("side", &codex), Some(Status::default()));
        assert_eq!(status("cursor", &cursor), Some(Status { signed_in: true, email: Some("ana@acme.dev".into()), ..Status::default() }));
        assert_eq!(status("claude", &dir.join("missing")), Some(Status::default()), "a CLI that isn't installed signs no one in");
        let failing = script(&dir, "failing", "echo 'API Error: 500' >&2; exit 1");
        assert_eq!(status("claude", &failing), None, "a CLI that printed no answer gives none");
        let hung = script(&dir, "hung", "exec sleep 30");
        let started = Instant::now();
        assert_eq!(status("claude", &hung), None, "a CLI that ran out of time gives no answer");
        assert!(started.elapsed() < STATUS_WAIT + Duration::from_secs(5), "the hung CLI was killed after its wait");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_refresh_keeps_only_an_answer_and_says_whether_it_changed_what_was_kept() {
        let cache = StatusCache::default();
        let signed_in = Status { signed_in: true, ..Status::default() };
        let ticket = cache.claim("work", STATUS_FRESH).unwrap();
        assert!(!cache.finish("work", ticket, Some(Status::default())), "a first answer changes nothing shown");
        cache.age("work", STATUS_FRESH);
        let ticket = cache.claim("work", STATUS_FRESH).expect("a status five minutes old is asked again");
        assert!(!cache.finish("work", ticket, None));
        assert_eq!(cache.get("work"), Some(Status::default()), "no answer keeps the one before");
        let ticket = cache.claim("work", STATUS_FRESH).expect("no answer is asked again at once");
        assert!(!cache.finish("work", ticket, Some(Status::default())), "the same answer");
        cache.age("work", STATUS_FRESH);
        let ticket = cache.claim("work", STATUS_FRESH).unwrap();
        assert!(cache.finish("work", ticket, Some(signed_in.clone())), "another answer");
        assert_eq!((cache.get("work"), cache.claim("work", STATUS_FRESH)), (Some(signed_in), None));
    }

    #[test]
    fn an_account_lists_with_its_provider_and_status() {
        let view = View::new(Account { id: "work".into(), provider: Provider::Claude, name: "Work".into(), auth: Auth::Login }, Status { signed_in: true, email: Some("ana@acme.dev".into()), org: Some("Acme".into()), plan: Some("team".into()) });
        assert_eq!(
            serde_json::to_value(view).unwrap(),
            serde_json::json!({
                "id": "work", "provider": "claude", "name": "Work", "auth": "login", "provider_name": "Claude Code", "builtin": false,
                "signed_in": true, "email": "ana@acme.dev", "org": "Acme", "plan": "team",
            })
        );
    }

    #[test]
    fn an_old_accounts_file_loads_as_a_cli_login() {
        let dir = temp("old-auth");
        std::fs::write(dir.join(FILE), r#"[{"id":"work","provider":"claude","name":"Work"}]"#).unwrap();
        let accounts = Accounts::load(Some(&dir), "/Users/ana".into());
        let work = accounts.get("work").unwrap();
        assert_eq!(work.auth, Auth::Login);
        assert_eq!(accounts.key(&work), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_go_account_keeps_its_key_out_of_the_record_and_signs_in_only_with_it() {
        let dir = temp("go-key");
        let accounts = Accounts::load(Some(&dir), "/Users/ana".into());
        assert_eq!(accounts.add(Provider::Codex, "Go", Auth::OpenCodeGo).unwrap_err(), "OpenCode Go runs through Claude Code");
        let go = accounts.add(Provider::Claude, "Go", Auth::OpenCodeGo).unwrap();
        assert_eq!(go.auth, Auth::OpenCodeGo);
        assert_eq!(accounts.set_key(&go, "  ").unwrap_err(), "OpenCode Go needs an API key");
        let login = accounts.add(Provider::Claude, "Work", Auth::Login).unwrap();
        assert_eq!(accounts.set_key(&login, "oc_sk_test").unwrap_err(), "only an OpenCode Go account takes an API key");
        assert!(!accounts.status(&go, &PathBuf::from("missing").into(), None).unwrap().signed_in);
        accounts.set_key(&go, "  oc_sk_test \n").unwrap();
        assert_eq!(accounts.key(&go).as_deref(), Some("oc_sk_test"));
        assert!(accounts.status(&go, &PathBuf::from("missing").into(), None).unwrap().signed_in);
        let saved = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(!saved.contains("oc_sk_test"), "the key was written into accounts.json");
        let view = View::new(go.clone(), accounts.status(&go, &PathBuf::from("missing").into(), None).unwrap());
        assert_eq!(view.provider_name, "OpenCode Go");
        assert!(!serde_json::to_string(&view).unwrap().contains("oc_sk_test"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(accounts.home(&go).join("opencode-go.key")).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let env = accounts.env(&go);
        assert!(env.iter().any(|(k, v)| k == "CLAUDE_CONFIG_DIR" && v == &accounts.home(&go).display().to_string()));
        assert!(env.iter().any(|(k, v)| k == "PINNED_ACCOUNT" && v == "go"));
        assert!(env.iter().any(|(k, v)| k == "ANTHROPIC_AUTH_TOKEN" && v == "oc_sk_test"));
        assert!(env.iter().any(|(k, v)| k == "PINNED_OPENCODE_GO_KEY" && v == "oc_sk_test"));
        assert!(env.iter().any(|(k, v)| k == "ANTHROPIC_BASE_URL" && v == "https://opencode.ai/inference/go/anthropic"));
        let login_env = accounts.env(&login);
        assert!(login_env.iter().all(|(k, _)| k != "ANTHROPIC_AUTH_TOKEN" && k != "PINNED_OPENCODE_GO_KEY"));
        accounts.remove("go").unwrap();
        assert!(!accounts.home(&go).join("opencode-go.key").exists());
        assert!(accounts.home(&go).is_dir(), "removing a Go account still leaves its home");
        let _ = std::fs::remove_dir_all(dir);
    }
}

//! MCP servers: the ones Claude Code loads into a session from its own config files, shown as an
//! agent may see them (name, scope, transport, and what it runs or reaches, never how it signs in),
//! and the account's own list on the hub, which pinned loads into every session it starts. MCP
//! servers that plugins bring are not read.

use crate::agent::Message;
use crate::hooks::ask_at;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where a server is configured, as `claude mcp add --scope` names it.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// The account's `.claude.json`, for every project.
    User,
    /// The account's `.claude.json`, for one project.
    Local,
    /// The project's `.mcp.json`.
    Project,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    Stdio,
    Http,
    Sse,
}

/// One MCP server. Its arguments, environment, headers and the rest of its URL are left out,
/// since they carry its keys.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Server {
    pub name: String,
    pub scope: Scope,
    pub transport: Transport,
    /// A stdio server's program, its file name only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    /// An http or sse server's URL as scheme, host and port only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// The servers a Claude Code session loads under the account whose home is `claude` (its
/// `CLAUDE_CONFIG_DIR`, or `~/.claude`) in the folder `path`: user scope, then local scope, then
/// project scope, each by name.
pub fn servers(claude: &Path, path: Option<&Path>) -> Vec<Server> {
    let config = config_file(claude).and_then(|file| read_json(&file)).unwrap_or(Value::Null);
    let mut out = listed(&config["mcpServers"], Scope::User);
    if let Some(path) = path {
        let projects = &config["projects"];
        let local = keys_of(path).into_iter().map(|key| &projects[key.as_str()]).find(|project| project.is_object());
        if let Some(project) = local {
            out.extend(listed(&project["mcpServers"], Scope::Local));
        }
        let shared = read_json(&path.join(".mcp.json")).unwrap_or(Value::Null);
        out.extend(listed(&shared["mcpServers"], Scope::Project));
    }
    out
}

/// Claude keeps `.claude.json` inside a `CLAUDE_CONFIG_DIR`, and beside the default `~/.claude`.
fn config_file(claude: &Path) -> Option<PathBuf> {
    [Some(claude.join(".claude.json")), claude.parent().map(|parent| parent.join(".claude.json"))].into_iter().flatten().find(|file| file.is_file())
}

fn read_json(file: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()
}

/// The keys `.claude.json` may file the project at `path` under: as given, and canonical.
fn keys_of(path: &Path) -> Vec<String> {
    let given = path.display().to_string();
    let canonical = path.canonicalize().map(|p| p.display().to_string()).unwrap_or_else(|_| given.clone());
    if canonical == given { vec![given] } else { vec![given, canonical] }
}

fn listed(servers: &Value, scope: Scope) -> Vec<Server> {
    let empty = Map::new();
    let mut out: Vec<Server> = servers.as_object().unwrap_or(&empty).iter().filter_map(|(name, config)| server(name, config, scope)).collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn server(name: &str, config: &Value, scope: Scope) -> Option<Server> {
    let command = config["command"].as_str().filter(|c| !c.trim().is_empty());
    let url = config["url"].as_str().filter(|u| !u.trim().is_empty());
    let transport = match config["type"].as_str() {
        Some("stdio") => Transport::Stdio,
        Some("http" | "streamable-http") => Transport::Http,
        Some("sse" | "sse-ide") => Transport::Sse,
        Some(_) => return None,
        None if command.is_some() => Transport::Stdio,
        None if url.is_some() => Transport::Http,
        None => return None,
    };
    let (program, origin) = match transport {
        Transport::Stdio => (command.map(program_of), None),
        Transport::Http | Transport::Sse => (None, url.and_then(origin_of)),
    };
    Some(Server { name: name.to_owned(), scope, transport, program, origin })
}

/// The file name of a command line's program.
fn program_of(command: &str) -> String {
    let program = command.split_whitespace().next().unwrap_or(command);
    program.rsplit(['/', '\\']).next().unwrap_or(program).to_owned()
}

/// `scheme://host[:port]` of a URL, without its user, path, query or fragment.
fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or(authority);
    (!scheme.is_empty() && !host.is_empty()).then(|| format!("{}://{host}", scheme.to_ascii_lowercase()))
}

/// Whether `name`, a flag's or a query parameter's, is a secret's name, as `API-Key` is.
fn secret_flag(name: &str) -> bool {
    crate::surface::secret_name(&name.to_ascii_lowercase().replace('-', "_"), true)
}

/// Whether `args` hand a secret to the server: `--token=x` or `-token=x` with a value, or a secret's
/// flag followed by a further argument.
fn args_hold_key(args: &[String]) -> bool {
    args.iter().enumerate().any(|(at, arg)| {
        let Some(flag) = arg.strip_prefix("--").or_else(|| arg.strip_prefix('-')) else { return false };
        match flag.split_once('=') {
            Some((name, value)) => secret_flag(name) && !value.trim().is_empty(),
            None => secret_flag(flag) && at + 1 < args.len(),
        }
    })
}

/// Whether `url` carries a user and password before its host, or a query parameter with a secret's
/// name and a value.
fn url_holds_key(url: &str) -> bool {
    let Some((_, rest)) = url.trim().split_once("://") else { return false };
    let (authority, tail) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let query = tail.split('#').next().and_then(|before| before.split_once('?')).map_or("", |(_, query)| query);
    authority.contains('@') || query.split('&').any(|pair| pair.split_once('=').is_some_and(|(name, value)| secret_flag(name) && !value.trim().is_empty()))
}

/// How pinned starts or reaches a server of the account's list, as Claude Code's own config
/// names it. Environment and header values are secrets, so only their names are here.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reach {
    /// A program pinned starts beside the session.
    Stdio {
        command: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
        /// The environment variables it gets. The user types each value in the app.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        env: Vec<String>,
    },
    /// A streamable HTTP endpoint.
    Http {
        url: String,
        /// The headers sent with each request. The user types each value in the app.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        headers: Vec<String>,
    },
    /// A server-sent events endpoint.
    Sse {
        url: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        headers: Vec<String>,
    },
}

impl Reach {
    /// The names whose values are secrets: the environment of a program, the headers of a URL.
    pub fn secrets(&self) -> (&'static str, &[String]) {
        match self {
            Reach::Stdio { env, .. } => ("env", env),
            Reach::Http { headers, .. } | Reach::Sse { headers, .. } => ("headers", headers),
        }
    }
}

/// A server of the account's list, as the app and agents write it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Spec {
    /// What sessions call it, and what its tools are named after: letters, digits, `-` and `_`.
    pub name: String,
    /// The one project it loads in, as its repository (`github.com/owner/repo`); every project
    /// when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub transport: Reach,
}

/// The secret values of a server, by name: never in an answer, a list, an audit row or an error.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Eq, schemars::JsonSchema)]
pub struct Secrets {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
}

impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let tail = |map: &BTreeMap<String, String>| -> BTreeMap<String, String> { map.iter().map(|(name, value)| (name.clone(), crate::account_copy::secret_tail(value))).collect() };
        f.debug_struct("Secrets").field("env", &tail(&self.env)).field("headers", &tail(&self.headers)).finish()
    }
}

impl Secrets {
    pub fn is_empty(&self) -> bool {
        self.env.is_empty() && self.headers.is_empty()
    }

    fn of(&self, kind: &str) -> &BTreeMap<String, String> {
        if kind == "env" { &self.env } else { &self.headers }
    }
}

/// A server of the account's list as the hub keeps and lists it: every name of a secret it
/// has a value for, never the value.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Entry {
    pub id: String,
    /// Sessions load it only while it is on.
    pub enabled: bool,
    pub server: Spec,
}

/// An enabled server with its secrets, as the hub hands it to a machine that starts a session.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Load {
    /// The server's id in the account's list.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub server: Spec,
    #[serde(default)]
    pub secrets: Secrets,
    /// The server's id when a box reaches it through the hub, which keeps its secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_hub: Option<String>,
}

impl Load {
    /// How a session starts or reaches the server: through `exe mcp-proxy` with pinned's socket
    /// `sock` when the hub keeps its secret.
    fn reach(&self, exe: &Path, sock: &Path) -> Reach {
        match &self.via_hub {
            Some(server) => Reach::Stdio {
                command: exe.display().to_string(),
                args: vec![PROXY_SUBCOMMAND.into(), server.clone(), sock.display().to_string()],
                env: vec![],
            },
            None => self.server.transport.clone(),
        }
    }
}

/// What the HTTP server answered to one message proxied by `HubCall::McpProxy`.
#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct ProxyAnswer {
    /// The server's Mcp-Session-Id, to send with the next message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The server's JSON-RPC messages.
    #[serde(default)]
    pub messages: Vec<Value>,
}

/// What `Call::McpImportable` finds in a Claude account's config: a server with the names of its
/// environment and headers, never their values.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Found {
    pub scope: Scope,
    pub server: Spec,
}

/// The server name pinned's own MCP server goes by in every session.
pub const OWN: &str = "pinned";

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn valid_env(name: &str) -> bool {
    name.len() <= 128 && name.bytes().next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn valid_header(name: &str) -> bool {
    !name.is_empty() && name.len() <= 128 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

impl Spec {
    /// Refuses a server pinned can't load, or one that carries a secret where it would show.
    pub fn check(&self) -> Result<(), String> {
        let name = &self.name;
        if !valid_name(name) {
            return Err(format!("name the server with letters, digits, - and _ (at most 64), not {name:?}"));
        }
        if name.eq_ignore_ascii_case(OWN) {
            return Err(format!("{OWN} is pinned's own server's name"));
        }
        if self.project.as_deref().is_some_and(|p| p.trim().is_empty() || p.trim() != p) {
            return Err("a project is its repository, as github.com/owner/repo".into());
        }
        let keyed;
        let shown: Vec<&str> = match &self.transport {
            Reach::Stdio { command, args, .. } => {
                if command.trim().is_empty() {
                    return Err(format!("{name} runs no command"));
                }
                keyed = args_hold_key(args);
                std::iter::once(command.as_str()).chain(args.iter().map(String::as_str)).collect()
            }
            Reach::Http { url, .. } | Reach::Sse { url, .. } => {
                let scheme = url.split_once("://").map(|(scheme, _)| scheme.to_ascii_lowercase());
                if !matches!(scheme.as_deref(), Some("http" | "https")) || origin_of(url).is_none() {
                    return Err(format!("{name}'s URL must start with http:// or https://"));
                }
                keyed = url_holds_key(url);
                vec![url.as_str()]
            }
        };
        if keyed || shown.iter().any(|text| crate::surface::mask_secrets(text) != *text) {
            return Err(format!("{name} holds a key in its command, arguments or URL, which lists show: put it in an environment variable or a header"));
        }
        let (kind, names) = self.transport.secrets();
        let valid = if kind == "env" { valid_env } else { valid_header };
        if let Some(bad) = names.iter().find(|n| !valid(n)) {
            return Err(format!("{name}: {bad:?} is not a valid {} name", if kind == "env" { "environment variable" } else { "header" }));
        }
        let mut seen = std::collections::BTreeSet::new();
        if let Some(twice) = names.iter().find(|n| !seen.insert(n.to_ascii_lowercase())) {
            return Err(format!("{name} names {twice} twice"));
        }
        Ok(())
    }

    /// Refuses a value for a name the server doesn't declare, and a declared name with no value in
    /// `values` or among the `kept` names, which the server already has one for.
    pub fn check_secrets(&self, values: &Secrets, kept: &[String]) -> Result<(), String> {
        let name = &self.name;
        let (kind, names) = self.transport.secrets();
        let other = if kind == "env" { &values.headers } else { &values.env };
        let given = values.of(kind);
        if let Some(extra) = other.keys().chain(given.keys().filter(|k| !names.contains(k))).next() {
            return Err(format!("{name} has no {extra} to set"));
        }
        if let Some(missing) = names.iter().find(|n| given.get(*n).is_none_or(|v| v.trim().is_empty()) && !kept.contains(n)) {
            return Err(format!("{name} needs a value for {missing}, which the user types in the app"));
        }
        Ok(())
    }
}

/// The servers of `loads` as the hub hands them to a box, whose sessions can read whatever its
/// node writes or starts, so a server's keys stay on the hub: a server that needs none as it is,
/// and a streamable HTTP server that needs one marked to be reached through the hub. A program or
/// an SSE server that needs a secret stays off the box.
pub fn for_box(loads: Vec<Load>) -> Vec<Load> {
    loads
        .into_iter()
        .filter_map(|load| match load.server.transport {
            _ if load.secrets.is_empty() => Some(load),
            Reach::Http { .. } => Some(Load { via_hub: Some(load.id.clone()), secrets: Secrets::default(), ..load }),
            Reach::Stdio { .. } | Reach::Sse { .. } => None,
        })
        .collect()
}

/// The servers of `loads` a session in the project `repo` loads: those for every project and
/// those for `repo`, where one for `repo` replaces one for every project with its name. A name
/// in `taken`, which the session's account already configures itself, stays the account's own.
pub fn for_session<'a>(loads: &'a [Load], repo: Option<&str>, taken: &[String]) -> Vec<&'a Load> {
    let mut picked: BTreeMap<&str, &Load> = BTreeMap::new();
    for load in loads.iter().filter(|l| l.server.project.is_none()) {
        picked.insert(&load.server.name, load);
    }
    for load in loads.iter().filter(|l| l.server.project.is_some() && l.server.project.as_deref() == repo) {
        picked.insert(&load.server.name, load);
    }
    picked.into_iter().filter(|(name, _)| !name.eq_ignore_ascii_case(OWN) && !taken.iter().any(|t| t == name)).map(|(_, load)| load).collect()
}

/// The `--mcp-config` document of `loads`, secrets in place; `exe` is the pinned a server reached
/// through the hub runs, which talks to pinned's socket `sock`.
pub fn session_config(loads: &[&Load], exe: &Path, sock: &Path) -> Value {
    let servers: Map<String, Value> = loads
        .iter()
        .map(|load| {
            let reach = load.reach(exe, sock);
            let config = match &reach {
                Reach::Stdio { command, args, env } => {
                    let env: Map<String, Value> = env.iter().filter_map(|n| Some((n.clone(), Value::String(load.secrets.env.get(n)?.clone())))).collect();
                    json!({ "type": "stdio", "command": command, "args": args, "env": env })
                }
                Reach::Http { url, headers } | Reach::Sse { url, headers } => {
                    let kind = if matches!(reach, Reach::Http { .. }) { "http" } else { "sse" };
                    let headers: Map<String, Value> = headers.iter().filter_map(|n| Some((n.clone(), Value::String(load.secrets.headers.get(n)?.clone())))).collect();
                    json!({ "type": kind, "url": url, "headers": headers })
                }
            };
            (load.server.name.clone(), config)
        })
        .collect();
    json!({ "mcpServers": servers })
}

/// A session's own MCP config: a folder only its user reads, with `servers.json` in it, removed
/// with everything in it when this is dropped, which the session's end does.
pub struct SessionFiles {
    dir: tempfile::TempDir,
    pub file: PathBuf,
    /// Each server's name and whether it is a program (else a URL), for Codex's flags.
    servers: Vec<(String, Reach)>,
}

const DIR_PREFIX: &str = "pinned-mcp-";

impl SessionFiles {
    /// Writes the config of `loads`, or nothing when there are none.
    pub fn write(loads: &[&Load], exe: &Path, sock: &Path) -> std::io::Result<Option<SessionFiles>> {
        if loads.is_empty() {
            return Ok(None);
        }
        let (dir, file) = private_file("servers.json", session_config(loads, exe, sock).to_string().as_bytes())?;
        let servers = loads.iter().map(|l| (l.server.name.clone(), l.reach(exe, sock))).collect();
        Ok(Some(SessionFiles { dir, file, servers }))
    }

    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// Codex's `-c` flags for these servers. A program runs through `exe mcp-run`, which reads its
    /// environment from the file, and an http server's headers come from `exe mcp-headers`, so
    /// no secret lands in an argument or in Codex's environment, which its shell commands inherit.
    /// Codex speaks streamable HTTP only, so an sse server stays out.
    pub fn codex_flags(&self, exe: &Path) -> Vec<String> {
        let (exe_text, file) = (exe.display().to_string(), self.file.display().to_string());
        let mut flags = vec![];
        let mut set = |name: &str, key: &str, value: String| flags.extend(["-c".to_owned(), format!("mcp_servers.{name}.{key}={value}")]);
        for (name, reach) in &self.servers {
            match reach {
                Reach::Stdio { .. } => {
                    set(name, "command", crate::delegate::toml_str(&exe_text));
                    let args = [RUN_SUBCOMMAND, file.as_str(), name.as_str()].map(crate::delegate::toml_str).join(",");
                    set(name, "args", format!("[{args}]"));
                }
                Reach::Http { url, .. } => {
                    set(name, "url", crate::delegate::toml_str(url));
                    let helper = [exe_text.as_str(), HEADERS_SUBCOMMAND, file.as_str(), name.as_str()].map(shell_quote).join(" ");
                    set(name, "http_headers_helper", crate::delegate::toml_str(&helper));
                }
                Reach::Sse { .. } => {}
            }
        }
        flags
    }
}

/// Writes `bytes` as `name` in a fresh folder only this user opens, a file only this user reads.
fn private_file(name: &str, bytes: &[u8]) -> std::io::Result<(tempfile::TempDir, PathBuf)> {
    sweep_stale();
    let mut builder = tempfile::Builder::new();
    let prefix = format!("{DIR_PREFIX}{}-", std::process::id());
    builder.prefix(&prefix);
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let dir = builder.tempdir()?;
    let file = dir.path().join(name);
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    std::io::Write::write_all(&mut open.open(&file)?, bytes)?;
    Ok((dir, file))
}

/// The project MCP servers a Claude Code session in `cwd` carries as approved, by name: those
/// the person approved in `.claude/settings.local.json` at the project's main checkout (the root
/// Claude Code files its approvals under, also for a worktree), less those declined there, that
/// `cwd`'s own `.mcp.json` lists with the same definition as the main checkout's own `.mcp.json`,
/// the one the person saw when approving. Nothing else is read: no account's `.claude.json`, and
/// not "all future", whose answer lists its names too. A file missing or unreadable carries none.
pub fn carried_approvals(cwd: &Path) -> Vec<String> {
    let listed = read_json(&cwd.join(".mcp.json")).unwrap_or(Value::Null);
    let Some(listed) = listed["mcpServers"].as_object().filter(|servers| !servers.is_empty()) else { return vec![] };
    let Some(root) = main_checkout(cwd) else { return vec![] };
    let approved = read_json(&root.join(".mcp.json")).unwrap_or(Value::Null);
    let Some(approved) = approved["mcpServers"].as_object() else { return vec![] };
    let local = read_json(&root.join(".claude").join("settings.local.json")).unwrap_or(Value::Null);
    let names = |key: &str| local[key].as_array().map(|names| names.iter().filter_map(Value::as_str).collect::<Vec<_>>()).unwrap_or_default();
    let declined = names("disabledMcpjsonServers");
    let mut carried: Vec<String> = vec![];
    for name in names("enabledMcpjsonServers") {
        let same = listed.get(name).is_some_and(|server| approved.get(name) == Some(server));
        if !declined.contains(&name) && same && !carried.iter().any(|c| c == name) {
            carried.push(name.to_owned());
        }
    }
    carried
}

/// The main checkout of the repository `cwd` is in, as Claude Code finds it: the folder holding
/// the git common dir, which a worktree shares with it. None when the common dir is not a `.git`
/// folder, as with a separate git dir or a bare repository, where its parent is not the project.
fn main_checkout(cwd: &Path) -> Option<PathBuf> {
    let out = crate::process::command("git")
        .arg("-C")
        .arg(cwd)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let common = String::from_utf8(out.stdout).ok().filter(|_| out.status.success())?;
    let common = Path::new(common.trim_end_matches(['\n', '\r']));
    (common.file_name()? == ".git").then(|| common.parent().map(Path::to_owned)).flatten()
}

/// A session's own Claude Code settings: the file it would have used, plus the project MCP
/// servers it carries as approved. Kept and removed as `SessionFiles` are.
pub struct SessionSettings {
    _dir: tempfile::TempDir,
    pub file: PathBuf,
}

impl SessionSettings {
    /// Writes `base` with `enabledMcpjsonServers` set to `names`, every other key as it is, or
    /// nothing when there are no names.
    pub fn write(base: &Path, names: &[String]) -> std::io::Result<Option<SessionSettings>> {
        if names.is_empty() {
            return Ok(None);
        }
        let mut settings: Value = serde_json::from_slice(&std::fs::read(base)?)?;
        let object = settings.as_object_mut().ok_or_else(|| std::io::Error::other(format!("{} is not a JSON object", base.display())))?;
        object.insert("enabledMcpjsonServers".into(), json!(names));
        let (dir, file) = private_file("claude-settings.json", &serde_json::to_vec_pretty(&settings)?)?;
        Ok(Some(SessionSettings { _dir: dir, file }))
    }
}

/// Removes the session folders a pinned that is no longer running left behind, as after a crash.
fn sweep_stale() {
    #[cfg(unix)]
    {
        let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(pid) = name.strip_prefix(DIR_PREFIX).and_then(|rest| rest.split('-').next()).and_then(|pid| pid.parse::<i32>().ok()) else { continue };
            // SAFETY: signal 0 checks that the process exists and sends nothing.
            let gone = pid != std::process::id() as i32 && unsafe { libc::kill(pid, 0) } != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
            if gone {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// `pinned mcp-run <file> <name>`: runs the program of server `name` in a session's MCP config
/// with its environment, for Codex.
pub const RUN_SUBCOMMAND: &str = "mcp-run";
/// `pinned mcp-proxy <server> <sock>`: the stdio bridge a box session runs for a server whose secret
/// the hub keeps.
pub const PROXY_SUBCOMMAND: &str = "mcp-proxy";
/// The hub's refusal of a `HubCall::McpProxy` whose session the HTTP server no longer knows: the
/// bridge starts the session again and sends the message once more; when that fails too, it answers
/// the request with this error.
pub const PROXY_SESSION_GONE: &str = "the MCP server ended this session; start it again";
/// `pinned mcp-headers <file> <name>`: prints the headers of server `name` as a JSON object, for
/// Codex's `http_headers_helper`.
pub const HEADERS_SUBCOMMAND: &str = "mcp-headers";

fn configured(args: &[String]) -> Result<Value, String> {
    let [file, name] = args else { return Err("takes a session's MCP config file and a server name".into()) };
    let config = read_json(Path::new(file)).ok_or_else(|| format!("{file} is not a session's MCP config"))?;
    let server = config["mcpServers"][name.as_str()].clone();
    if server.is_null() {
        return Err(format!("{file} has no server {name}"));
    }
    Ok(server)
}

pub fn headers(args: &[String]) -> Result<String, String> {
    let server = configured(args)?;
    Ok(server.get("headers").cloned().unwrap_or_else(|| json!({})).to_string())
}

/// Runs the server's program in place of this process, so Codex talks to it directly.
pub fn run(args: &[String]) -> Result<String, String> {
    let server = configured(args)?;
    let command = server["command"].as_str().ok_or("the server is not a program")?;
    let mut child = crate::process::command(command);
    child.args(server["args"].as_array().into_iter().flatten().filter_map(Value::as_str));
    for (name, value) in server["env"].as_object().into_iter().flatten() {
        child.env(name, value.as_str().unwrap_or_default());
    }
    #[cfg(unix)]
    {
        let error = std::os::unix::process::CommandExt::exec(&mut child);
        Err(format!("could not run {command}: {error}"))
    }
    #[cfg(not(unix))]
    {
        let status = child.status().map_err(|e| format!("could not run {command}: {e}"))?;
        std::process::exit(status.code().unwrap_or(1));
    }
}

/// How long the proxy waits for pinned to answer one message: it outlasts the node's 60 s wait for the hub.
const PROXY_WAIT: Duration = Duration::from_secs(75);

/// `pinned mcp-proxy <server> <sock>`: the stdio bridge a box session runs for a server whose secret
/// the hub keeps, talking to pinned's socket `sock`. It returns the exit code; stdout carries only
/// the MCP client's JSON lines.
pub fn proxy(args: &[String]) -> i32 {
    let [server, sock] = args else {
        eprintln!("pinned: mcp-proxy takes a server id and pinned's socket");
        return 1;
    };
    let send = |session: Option<String>, protocol: Option<String>, message: Value, end: bool| {
        let text = ask_at(Path::new(sock), Message::McpProxy { server: server.clone(), session, protocol, message, end }, PROXY_WAIT)?;
        serde_json::from_str::<ProxyAnswer>(&text).map_err(|e| format!("pinned sent a bad answer: {e}"))
    };
    match bridge(std::io::stdin().lock(), std::io::stdout().lock(), send) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("pinned: mcp-proxy: {e}");
            1
        }
    }
}

/// The bridge's loop. Each line of `input` is one JSON-RPC message or a batch, and each goes to
/// `send` in order, with the session and protocol the bridge holds. `send` answers what the server
/// said. When the server dropped the session, the bridge starts it again once and sends the message
/// once more. A request the server leaves unanswered, or whose call fails, is answered with an error,
/// so the client never waits for it.
pub fn bridge(
    input: impl BufRead,
    mut output: impl Write,
    mut send: impl FnMut(Option<String>, Option<String>, Value, bool) -> Result<ProxyAnswer, String>,
) -> std::io::Result<()> {
    let (mut session, mut protocol) = (None::<String>, None::<String>);
    let (mut initialize, mut initialized) = (None::<Value>, false);
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(&line) {
            Ok(message) => message,
            Err(e) => {
                write_line(&mut output, &json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": format!("not a JSON-RPC message: {e}") } }))?;
                continue;
            }
        };
        let mut result = send(session.clone(), protocol.clone(), message.clone(), false);
        let dropped = matches!(&result, Err(e) if e == PROXY_SESSION_GONE) && message["method"] != "initialize";
        if let (true, Some(handshake)) = (dropped, &initialize) {
            if let Ok((restarted, restarted_protocol)) = restart(&mut send, handshake, initialized) {
                (session, protocol) = (restarted, restarted_protocol);
                result = send(session.clone(), protocol.clone(), message.clone(), false);
            }
        }
        match result {
            Ok(answer) => {
                session = answer.session.or(session);
                protocol = negotiated(&message, &answer.messages).or(protocol);
                for reply in &answer.messages {
                    write_line(&mut output, reply)?;
                }
                for id in request_ids(&message) {
                    let answered = answer.messages.iter().any(|reply| reply["id"] == id && reply.get("method").is_none() && (reply.get("result").is_some() || reply.get("error").is_some()));
                    if !answered {
                        write_line(&mut output, &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32603, "message": "the MCP server sent no answer to this request" } }))?;
                    }
                }
            }
            Err(e) => {
                for id in request_ids(&message) {
                    write_line(&mut output, &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32603, "message": e } }))?;
                }
                if e == PROXY_SESSION_GONE {
                    (session, protocol) = (None, None);
                }
            }
        }
        if message["method"] == "initialize" {
            (initialize, initialized) = (Some(message), false);
        } else if message["method"] == "notifications/initialized" {
            initialized = true;
        }
    }
    if session.is_some() {
        let _ = send(session, protocol, Value::Null, true);
    }
    Ok(())
}

/// Starts a session the server dropped again: sends the client's `initialize` with no session and,
/// when the client had sent `notifications/initialized`, that too. The client never sees these
/// answers, so they are not written. Returns the new session and protocol.
fn restart(
    send: &mut impl FnMut(Option<String>, Option<String>, Value, bool) -> Result<ProxyAnswer, String>,
    initialize: &Value,
    initialized: bool,
) -> Result<(Option<String>, Option<String>), String> {
    let answer = send(None, None, initialize.clone(), false)?;
    let protocol = negotiated(initialize, &answer.messages);
    if initialized {
        send(answer.session.clone(), protocol.clone(), json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }), false)?;
    }
    Ok((answer.session, protocol))
}

fn write_line(output: &mut impl Write, value: &Value) -> std::io::Result<()> {
    writeln!(output, "{value}")?;
    output.flush()
}

/// The protocol version an `initialize` request agreed on, from its response.
fn negotiated(message: &Value, answered: &[Value]) -> Option<String> {
    if message["method"] != "initialize" {
        return None;
    }
    let id = &message["id"];
    answered.iter().find(|reply| reply["id"] == *id).and_then(|reply| reply["result"]["protocolVersion"].as_str()).map(str::to_owned)
}

/// The ids of the requests in a message or a batch: the objects with a method and an id.
fn request_ids(message: &Value) -> Vec<Value> {
    let items: Vec<&Value> = match message {
        Value::Array(items) => items.iter().collect(),
        single => vec![single],
    };
    items.into_iter().filter(|item| item.get("method").is_some()).filter_map(|item| item.get("id").filter(|id| !id.is_null()).cloned()).collect()
}

/// The MCP server names a Codex `config.toml` defines, as `[mcp_servers.<name>]` tables,
/// `mcp_servers.<name>.` keys, or `<name> = {…}` under `[mcp_servers]`, so a pinned server of the
/// same name doesn't merge into one of them.
pub fn codex_servers(config: &str) -> Vec<String> {
    fn first_key(text: &str) -> Option<String> {
        let name = match text.strip_prefix('"') {
            Some(quoted) => quoted.split('"').next()?,
            None => text.split(['.', ']', ' ', '=']).next()?,
        };
        (!name.is_empty()).then(|| name.to_owned())
    }
    let mut table = String::new();
    let mut names = vec![];
    for line in config.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[') {
            table = header.trim_start_matches('[').split(']').next().unwrap_or_default().trim().to_owned();
            names.extend(table.strip_prefix("mcp_servers.").and_then(first_key));
        } else if table.is_empty() {
            names.extend(line.strip_prefix("mcp_servers.").and_then(first_key));
        } else if table == "mcp_servers" && line.contains('=') {
            names.extend(first_key(line));
        }
    }
    names.sort();
    names.dedup();
    names
}

/// What can be imported from the account whose home is `claude`, in the folder `path`: each
/// server `servers` lists, with its command, arguments and URL, and the names of its environment
/// and headers.
pub fn importable(claude: &Path, path: Option<&Path>) -> Vec<Found> {
    let config = config_file(claude).and_then(|file| read_json(&file)).unwrap_or(Value::Null);
    let mut out = found(&config["mcpServers"], Scope::User);
    if let Some(path) = path {
        let projects = &config["projects"];
        if let Some(project) = keys_of(path).into_iter().map(|key| &projects[key.as_str()]).find(|project| project.is_object()) {
            out.extend(found(&project["mcpServers"], Scope::Local));
        }
        out.extend(found(&read_json(&path.join(".mcp.json")).unwrap_or(Value::Null)["mcpServers"], Scope::Project));
    }
    out
}

fn found(servers: &Value, scope: Scope) -> Vec<Found> {
    let names = |value: &Value| -> Vec<String> { value.as_object().map(|map| map.keys().cloned().collect()).unwrap_or_default() };
    listed(servers, scope)
        .into_iter()
        .filter_map(|listed| {
            let config = &servers[listed.name.as_str()];
            let transport = match listed.transport {
                Transport::Stdio => Reach::Stdio {
                    command: config["command"].as_str()?.to_owned(),
                    args: config["args"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect(),
                    env: names(&config["env"]),
                },
                Transport::Http => Reach::Http { url: config["url"].as_str()?.to_owned(), headers: names(&config["headers"]) },
                Transport::Sse => Reach::Sse { url: config["url"].as_str()?.to_owned(), headers: names(&config["headers"]) },
            };
            Some(Found { scope, server: Spec { name: listed.name, project: None, transport } })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pinned-mcp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dunce::canonicalize(&dir).unwrap()
    }

    fn write(file: &Path, value: Value) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, serde_json::to_string_pretty(&value).unwrap()).unwrap();
    }

    #[test]
    fn an_accounts_user_local_and_project_servers_show_without_args_env_headers_or_paths() {
        let root = temp("scopes");
        let home = root.join("accounts/work");
        let site = root.join("site");
        let mut config = json!({
            "mcpServers": {
                "linear": { "type": "http", "url": "https://user:pw@mcp.linear.app/mcp?token=lin_api_secret", "headers": { "Authorization": "Bearer lin_api_secret" } },
                "files": { "command": "/opt/tools/bin/files-server --root /secret", "args": ["--token", "abc"], "env": { "API_KEY": "abc" } },
            },
            "projects": { "/elsewhere": { "mcpServers": { "other": { "command": "other" } } } },
        });
        config["projects"][site.display().to_string()] = json!({ "mcpServers": { "db": { "type": "stdio", "command": "npx", "args": ["-y", "@acme/db"], "env": { "DB_PASSWORD": "hunter2" } } } });
        write(&home.join(".claude.json"), config);
        write(&site.join(".mcp.json"), json!({ "mcpServers": { "events": { "type": "sse", "url": "http://localhost:8080/sse" }, "ws": { "type": "ws", "url": "ws://x" } } }));

        let found = servers(&home, Some(&site));
        let shown = serde_json::to_value(&found).unwrap();
        assert_eq!(
            shown,
            json!([
                { "name": "files", "scope": "user", "transport": "stdio", "program": "files-server" },
                { "name": "linear", "scope": "user", "transport": "http", "origin": "https://mcp.linear.app" },
                { "name": "db", "scope": "local", "transport": "stdio", "program": "npx" },
                { "name": "events", "scope": "project", "transport": "sse", "origin": "http://localhost:8080" },
            ])
        );
        for secret in ["lin_api_secret", "hunter2", "abc", "/secret", "@acme/db", "pw@"] {
            assert!(!shown.to_string().contains(secret), "{secret} in {shown}");
        }
        assert_eq!(serde_json::to_value(servers(&home, None)).unwrap().as_array().unwrap().len(), 2, "no folder: user scope only");
    }

    #[test]
    fn the_default_home_reads_the_claude_json_beside_it_and_a_missing_one_lists_nothing() {
        let root = temp("default");
        write(&root.join(".claude.json"), json!({ "mcpServers": { "notes": { "command": "notes" } } }));
        let names: Vec<String> = servers(&root.join(".claude"), None).into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["notes"]);
        assert_eq!(servers(&root.join("nowhere/.claude"), Some(&root.join("nowhere"))), vec![]);
        std::fs::write(root.join("broken.json"), "{").unwrap();
        assert_eq!(read_json(&root.join("broken.json")), None);
    }

    fn stdio(name: &str, project: Option<&str>, env: &[&str]) -> Spec {
        Spec { name: name.into(), project: project.map(Into::into), transport: Reach::Stdio { command: "npx".into(), args: vec!["-y".into(), format!("@acme/{name}")], env: env.iter().map(|e| e.to_string()).collect() } }
    }

    fn http(name: &str, headers: &[&str]) -> Spec {
        Spec { name: name.into(), project: None, transport: Reach::Http { url: format!("https://{name}.example.com/mcp"), headers: headers.iter().map(|h| h.to_string()).collect() } }
    }

    fn values(env: &[(&str, &str)], headers: &[(&str, &str)]) -> Secrets {
        let map = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Secrets { env: map(env), headers: map(headers) }
    }

    #[test]
    fn the_wire_shape_follows_claudes_own_config_with_names_for_secrets() {
        let spec = stdio("ctx", Some("github.com/acme/site"), &["API_KEY"]);
        assert_eq!(serde_json::to_value(&spec).unwrap(), json!({ "name": "ctx", "project": "github.com/acme/site", "transport": { "type": "stdio", "command": "npx", "args": ["-y", "@acme/ctx"], "env": ["API_KEY"] } }));
        let parsed: Spec = serde_json::from_value(json!({ "name": "lin", "transport": { "type": "http", "url": "https://mcp.linear.app/mcp" } })).unwrap();
        assert_eq!(parsed, Spec { name: "lin".into(), project: None, transport: Reach::Http { url: "https://mcp.linear.app/mcp".into(), headers: vec![] } });
        assert!(serde_json::from_value::<Spec>(json!({ "name": "x", "transport": { "type": "stdio", "command": "a", "env": { "API_KEY": "v" } } })).is_err(), "env takes names, not values");
    }

    #[test]
    fn the_bridge_sends_each_line_in_order_with_the_session_and_protocol_it_holds() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            "\n\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            "\n",
        );
        let mut calls = vec![];
        let mut out = vec![];
        super::bridge(input.as_bytes(), &mut out, |session, protocol, message, end| {
            calls.push((session.clone(), protocol.clone(), end, message.clone()));
            Ok(match message["method"].as_str() {
                Some("initialize") => ProxyAnswer { session: Some("s-1".into()), messages: vec![json!({ "jsonrpc": "2.0", "id": 1, "result": { "protocolVersion": "2025-06-18", "capabilities": {} } })] },
                Some("tools/list") => ProxyAnswer { session: None, messages: vec![json!({ "jsonrpc": "2.0", "id": 2, "result": { "tools": [] } })] },
                _ => ProxyAnswer { session: None, messages: vec![] },
            })
        })
        .unwrap();
        let s = |text: &str| Some(text.to_owned());
        let seen: Vec<_> = calls.iter().map(|(session, protocol, end, _)| (session.clone(), protocol.clone(), *end)).collect();
        assert_eq!(
            seen,
            vec![(None, None, false), (s("s-1"), s("2025-06-18"), false), (s("s-1"), s("2025-06-18"), false), (s("s-1"), s("2025-06-18"), true)]
        );
        assert_eq!(calls[3].3, Value::Null);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            concat!(
                r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{}}}"#,
                "\n",
                r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[]}}"#,
                "\n",
            )
        );
    }

    #[test]
    fn a_session_the_server_ended_is_answered_per_request_and_the_next_call_starts_again() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"ctx"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":8,"method":"tools/list"}"#,
            "\n",
        );
        let mut calls = vec![];
        let mut out = vec![];
        super::bridge(input.as_bytes(), &mut out, |session, protocol, message, _end| {
            calls.push((session.clone(), protocol.clone(), message["method"].as_str().map(str::to_owned)));
            match message["method"].as_str() {
                Some("initialize") if calls.len() == 1 => Ok(ProxyAnswer { session: Some("s-1".into()), messages: vec![json!({ "jsonrpc": "2.0", "id": 1, "result": { "protocolVersion": "2025-06-18" } })] }),
                Some("initialize") => Err("the hub is away".into()),
                Some("tools/call") => Err(PROXY_SESSION_GONE.into()),
                Some("notifications/cancelled") => Err("the hub is away".into()),
                _ => Ok(ProxyAnswer { session: None, messages: vec![json!({ "jsonrpc": "2.0", "id": 8, "result": { "tools": [] } })] }),
            }
        })
        .unwrap();
        let s = |text: &str| Some(text.to_owned());
        assert_eq!(
            calls,
            vec![
                (None, None, s("initialize")),
                (s("s-1"), s("2025-06-18"), s("tools/call")),
                (None, None, s("initialize")),
                (None, None, s("notifications/cancelled")),
                (None, None, s("tools/list")),
            ]
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            concat!(
                r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}"#,
                "\n",
                r#"{"jsonrpc":"2.0","id":7,"error":{"code":-32603,"message":"the MCP server ended this session; start it again"}}"#,
                "\n",
                r#"{"jsonrpc":"2.0","id":8,"result":{"tools":[]}}"#,
                "\n",
            )
        );
    }

    #[test]
    fn a_session_the_server_dropped_is_started_again_and_the_call_answered() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            "\n",
        );
        let mut calls = vec![];
        let mut out = vec![];
        let mut starts = 0;
        super::bridge(input.as_bytes(), &mut out, |session, protocol, message, _end| {
            calls.push((session.clone(), protocol.clone(), message["method"].as_str().map(str::to_owned)));
            match message["method"].as_str() {
                Some("initialize") => {
                    starts += 1;
                    Ok(ProxyAnswer { session: Some(format!("s-{starts}")), messages: vec![json!({ "jsonrpc": "2.0", "id": 1, "result": { "protocolVersion": "2025-06-18", "capabilities": {} } })] })
                }
                Some("tools/list") if session.as_deref() == Some("s-1") => Err(PROXY_SESSION_GONE.into()),
                Some("tools/list") => Ok(ProxyAnswer { session: None, messages: vec![json!({ "jsonrpc": "2.0", "id": 2, "result": { "tools": [] } })] }),
                _ => Ok(ProxyAnswer { session: None, messages: vec![] }),
            }
        })
        .unwrap();
        let s = |text: &str| Some(text.to_owned());
        assert_eq!(
            calls,
            vec![
                (None, None, s("initialize")),
                (s("s-1"), s("2025-06-18"), s("notifications/initialized")),
                (s("s-1"), s("2025-06-18"), s("tools/list")),
                (None, None, s("initialize")),
                (s("s-2"), s("2025-06-18"), s("notifications/initialized")),
                (s("s-2"), s("2025-06-18"), s("tools/list")),
                (s("s-2"), s("2025-06-18"), None),
            ]
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            concat!(
                r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{}}}"#,
                "\n",
                r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[]}}"#,
                "\n",
            )
        );
    }

    #[test]
    fn a_request_the_server_left_unanswered_gets_an_error() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled"}"#,
            "\n",
        );
        let mut calls = vec![];
        let mut out = vec![];
        super::bridge(input.as_bytes(), &mut out, |_, _, message, _| {
            calls.push(message["method"].as_str().map(str::to_owned));
            Ok(ProxyAnswer { session: None, messages: vec![] })
        })
        .unwrap();
        assert_eq!(calls, vec![Some("tools/call".to_owned()), Some("notifications/cancelled".to_owned())]);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            concat!(r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32603,"message":"the MCP server sent no answer to this request"}}"#, "\n")
        );
    }

    #[test]
    fn a_server_pinned_cant_load_or_that_shows_a_key_is_refused() {
        assert_eq!(stdio("ctx", None, &["API_KEY", "_X1"]).check(), Ok(()));
        assert_eq!(http("lin", &["Authorization", "X-Org_Id"]).check(), Ok(()));
        let refused = |spec: Spec| spec.check().unwrap_err();
        assert_eq!(refused(stdio("my server", None, &[])), "name the server with letters, digits, - and _ (at most 64), not \"my server\"");
        assert_eq!(refused(stdio("Pinned", None, &[])), "pinned is pinned's own server's name");
        assert_eq!(refused(stdio("ctx", Some(" github.com/a/b"), &[])), "a project is its repository, as github.com/owner/repo");
        assert_eq!(refused(Spec { transport: Reach::Stdio { command: " ".into(), args: vec![], env: vec![] }, ..stdio("ctx", None, &[]) }), "ctx runs no command");
        assert_eq!(refused(Spec { transport: Reach::Sse { url: "ftp://x/sse".into(), headers: vec![] }, ..http("ev", &[]) }), "ev's URL must start with http:// or https://");
        let keyed = Spec { transport: Reach::Stdio { command: "srv".into(), args: vec!["--token".into(), "ghp_abcdefghijklmnopqrstuvwxyz".into()], env: vec![] }, ..stdio("gh", None, &[]) };
        assert_eq!(refused(keyed), "gh holds a key in its command, arguments or URL, which lists show: put it in an environment variable or a header");
        let in_url = Spec { transport: Reach::Http { url: "https://x.example.com/mcp?k=lin_api_abcdefghijklmnopqrst".into(), headers: vec![] }, ..http("x", &[]) };
        assert!(refused(in_url).contains("holds a key"));
        assert_eq!(refused(stdio("ctx", None, &["1KEY"])), "ctx: \"1KEY\" is not a valid environment variable name");
        assert_eq!(refused(http("lin", &["Bad Header"])), "lin: \"Bad Header\" is not a valid header name");
        assert_eq!(refused(http("lin", &["X-A", "x-a"])), "lin names x-a twice");
    }

    #[test]
    fn a_key_in_a_flag_or_a_url_is_refused_and_ordinary_arguments_are_not() {
        const REFUSAL: &str = "srv holds a key in its command, arguments or URL, which lists show: put it in an environment variable or a header";
        let args = |args: &[&str]| Spec { transport: Reach::Stdio { command: "srv".into(), args: args.iter().map(|a| a.to_string()).collect(), env: vec![] }, ..stdio("srv", None, &[]) };
        let url = |url: &str| Spec { transport: Reach::Http { url: url.into(), headers: vec![] }, ..http("srv", &[]) };
        let refused: &[Spec] = &[
            args(&["--token", "3f9a8c1e77d2"]),
            args(&["--api-key=3f9a8c1e77d2"]),
            args(&["--password", "hunter2"]),
            args(&["-y", "-secret=abc"]),
            args(&["--Client-Secret", "abc", "--root", "/srv"]),
            args(&["--auth_token=abc"]),
            args(&["--key", "abc"]),
            url("https://mcp.example.com/mcp?api_key=3f9a8c1e77d2"),
            url("https://mcp.example.com/mcp?region=eu&token=abc"),
            url("https://mcp.example.com/mcp?Access-Token=abc#top"),
            url("https://mcp.example.com?client-secret=abc"),
            url("https://user:pw@mcp.example.com/mcp"),
            url("https://user@mcp.example.com"),
        ];
        for spec in refused {
            assert_eq!(spec.check(), Err(REFUSAL.to_owned()), "{:?}", spec.transport);
        }
        let allowed: &[Spec] = &[
            args(&["-y", "@acme/ctx"]),
            args(&["--root", "/srv"]),
            args(&["--region", "eu"]),
            args(&["--token"]),
            args(&["--api-key="]),
            args(&["--token=", "--root", "/srv"]),
            args(&["--tokens=2", "--keyboard", "us"]),
            url("https://mcp.linear.app/mcp"),
            url("https://x.dev/sse?workspace=acme"),
            url("https://x.dev/sse?token="),
            url("https://x.dev/sse?token"),
            url("https://x.dev/sse#token=abc"),
            url("https://x.dev/me@home/mcp"),
        ];
        for spec in allowed {
            assert_eq!(spec.check(), Ok(()), "{:?}", spec.transport);
        }
    }

    #[test]
    fn secrets_cover_each_name_and_nothing_else() {
        let spec = stdio("ctx", None, &["API_KEY", "REGION"]);
        assert_eq!(spec.check_secrets(&values(&[("API_KEY", "k"), ("REGION", "eu")], &[]), &[]), Ok(()));
        assert_eq!(spec.check_secrets(&values(&[("API_KEY", "k")], &[]), &[]), Err("ctx needs a value for REGION, which the user types in the app".into()));
        assert_eq!(spec.check_secrets(&values(&[("API_KEY", " ")], &[]), &["API_KEY".into(), "REGION".into()]), Ok(()), "a blank value keeps the stored one");
        assert_eq!(spec.check_secrets(&values(&[("OTHER", "x")], &[]), &["API_KEY".into(), "REGION".into()]), Err("ctx has no OTHER to set".into()));
        assert_eq!(spec.check_secrets(&values(&[], &[("Authorization", "x")]), &["API_KEY".into(), "REGION".into()]), Err("ctx has no Authorization to set".into()));
    }

    fn load(spec: Spec, values: Secrets) -> Load {
        Load { id: format!("mcp-{}", spec.name), server: spec, secrets: values, via_hub: None }
    }

    #[test]
    fn a_session_loads_every_projects_servers_and_its_own_projects_and_leaves_the_accounts_own_names() {
        let loads = [
            load(stdio("ctx", None, &[]), Secrets::default()),
            load(stdio("db", None, &[]), Secrets::default()),
            load(stdio("db", Some("github.com/acme/site"), &[]), Secrets::default()),
            load(stdio("docs", Some("github.com/acme/other"), &[]), Secrets::default()),
            load(http("linear", &[]), Secrets::default()),
        ];
        let names = |picked: Vec<&Load>| picked.iter().map(|l| (l.server.name.clone(), l.server.project.clone())).collect::<Vec<_>>();
        assert_eq!(
            names(for_session(&loads, Some("github.com/acme/site"), &["linear".into()])),
            [("ctx".to_owned(), None), ("db".to_owned(), Some("github.com/acme/site".to_owned()))],
            "the project's db replaces the account-wide one, another project's docs stays out, and the account's own linear wins"
        );
        assert_eq!(names(for_session(&loads, None, &[])), [("ctx".to_owned(), None), ("db".to_owned(), None), ("linear".to_owned(), None)]);
    }

    #[test]
    fn a_box_gets_keyless_servers_as_they_are_keyed_http_ones_through_the_hub_and_no_secret() {
        let boxed = for_box(vec![
            load(stdio("notes", None, &[]), Secrets::default()),
            load(http("lin", &["Authorization"]), values(&[], &[("Authorization", "Bearer lin-secret-2")])),
            load(stdio("ctx", None, &["API_KEY"]), values(&[("API_KEY", "ctx-secret-1")], &[])),
            load(Spec { transport: Reach::Sse { url: "https://ev.example.com/sse".into(), headers: vec!["X-Key".into()] }, ..http("ev", &[]) }, values(&[], &[("X-Key", "ev-secret-3")])),
        ]);
        let sent = serde_json::to_value(&boxed).unwrap();
        assert_eq!(
            sent,
            json!([
                { "id": "mcp-notes", "server": { "name": "notes", "transport": { "type": "stdio", "command": "npx", "args": ["-y", "@acme/notes"] } }, "secrets": {} },
                { "id": "mcp-lin", "server": { "name": "lin", "transport": { "type": "http", "url": "https://lin.example.com/mcp", "headers": ["Authorization"] } }, "secrets": {}, "via_hub": "mcp-lin" },
            ])
        );
        assert!(!sent.to_string().contains("secret-"), "{sent}");
        let exe = Path::new("/opt/pinned/bin/pinned");
        let files = SessionFiles::write(&[&boxed[1]], exe, Path::new("/run/pinned.sock")).unwrap().unwrap();
        assert_eq!(
            read_json(&files.file).unwrap(),
            json!({ "mcpServers": { "lin": { "type": "stdio", "command": "/opt/pinned/bin/pinned", "args": ["mcp-proxy", "mcp-lin", "/run/pinned.sock"], "env": {} } } })
        );
        assert_eq!(
            files.codex_flags(exe),
            [
                "-c".to_owned(),
                "mcp_servers.lin.command=\"/opt/pinned/bin/pinned\"".to_owned(),
                "-c".to_owned(),
                format!("mcp_servers.lin.args=[\"mcp-run\",{},\"lin\"]", crate::delegate::toml_str(&files.file.display().to_string())),
            ]
        );
    }

    #[test]
    fn a_box_server_runs_under_codex_with_the_socket_in_its_proxy_arguments() {
        let boxed = for_box(vec![load(http("lin", &["Authorization"]), values(&[], &[("Authorization", "Bearer lin-secret-2")]))]);
        let exe = Path::new("/opt/pinned/bin/pinned");
        let files = SessionFiles::write(&[&boxed[0]], exe, Path::new("/run/pinned.sock")).unwrap().unwrap();
        let file = files.file.display().to_string();
        assert_eq!(
            files.codex_flags(exe),
            [
                "-c".to_owned(),
                "mcp_servers.lin.command=\"/opt/pinned/bin/pinned\"".to_owned(),
                "-c".to_owned(),
                format!("mcp_servers.lin.args=[\"mcp-run\",{},\"lin\"]", crate::delegate::toml_str(&file)),
            ]
        );
        assert_eq!(read_json(&files.file).unwrap()["mcpServers"]["lin"]["args"], json!(["mcp-proxy", "mcp-lin", "/run/pinned.sock"]));
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(path).unwrap().permissions()) & 0o777
    }

    #[test]
    fn a_sessions_config_is_its_users_alone_holds_the_secrets_and_goes_with_the_session() {
        let loads = [
            load(stdio("ctx", None, &["API_KEY"]), values(&[("API_KEY", "ctx-secret-1")], &[])),
            load(http("lin", &["Authorization"]), values(&[], &[("Authorization", "Bearer lin-secret-2")])),
            load(Spec { transport: Reach::Sse { url: "http://localhost:8080/sse".into(), headers: vec![] }, ..http("ev", &[]) }, Secrets::default()),
        ];
        let exe = Path::new("/opt/pinned/bin/pinned");
        let sock = Path::new("/run/pinned.sock");
        assert!(SessionFiles::write(&[], exe, sock).unwrap().is_none(), "no servers, no file");
        let files = SessionFiles::write(&loads.iter().collect::<Vec<_>>(), exe, sock).unwrap().unwrap();
        let dir = files.dir().to_owned();
        #[cfg(unix)]
        assert_eq!((mode(&dir), mode(&files.file)), (0o700, 0o600));
        assert_eq!(
            read_json(&files.file).unwrap(),
            json!({ "mcpServers": {
                "ctx": { "type": "stdio", "command": "npx", "args": ["-y", "@acme/ctx"], "env": { "API_KEY": "ctx-secret-1" } },
                "lin": { "type": "http", "url": "https://lin.example.com/mcp", "headers": { "Authorization": "Bearer lin-secret-2" } },
                "ev": { "type": "sse", "url": "http://localhost:8080/sse", "headers": {} },
            } })
        );
        let file = files.file.display().to_string();
        let flags = files.codex_flags(Path::new("/opt/pinned/bin/pinned"));
        assert_eq!(
            flags,
            [
                "-c".to_owned(),
                "mcp_servers.ctx.command=\"/opt/pinned/bin/pinned\"".to_owned(),
                "-c".to_owned(),
                format!("mcp_servers.ctx.args=[\"mcp-run\",{},\"ctx\"]", crate::delegate::toml_str(&file)),
                "-c".to_owned(),
                "mcp_servers.lin.url=\"https://lin.example.com/mcp\"".to_owned(),
                "-c".to_owned(),
                format!("mcp_servers.lin.http_headers_helper={}", crate::delegate::toml_str(&format!("'/opt/pinned/bin/pinned' 'mcp-headers' '{file}' 'lin'"))),
            ]
        );
        assert!(!flags.concat().contains("secret"), "no secret in Codex's arguments: {flags:?}");
        assert_eq!(headers(&[file.clone(), "lin".into()]), Ok(r#"{"Authorization":"Bearer lin-secret-2"}"#.to_owned()));
        assert_eq!(headers(&[file.clone(), "ctx".into()]), Ok("{}".to_owned()));
        assert_eq!(headers(&[file.clone(), "nope".into()]), Err(format!("{file} has no server nope")));
        assert_eq!(run(&[file.clone()]), Err("takes a session's MCP config file and a server name".into()));
        drop(files);
        assert!(!dir.exists(), "the session's end removes its config");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_left_by_a_pinned_that_stopped_is_swept_and_a_running_ones_stays() {
        let stale = std::env::temp_dir().join(format!("{DIR_PREFIX}999999-test"));
        let live = std::env::temp_dir().join(format!("{DIR_PREFIX}{}-test", std::process::id()));
        for dir in [&stale, &live] {
            std::fs::create_dir_all(dir).unwrap();
        }
        sweep_stale();
        assert!(!stale.exists() && live.exists());
        std::fs::remove_dir_all(&live).unwrap();
    }

    #[test]
    fn import_reads_commands_args_urls_and_secret_names_never_values() {
        let root = temp("import");
        let home = root.join("accounts/work");
        let site = root.join("site");
        let mut config = json!({
            "mcpServers": {
                "linear": { "type": "http", "url": "https://mcp.linear.app/mcp", "headers": { "Authorization": "Bearer lin_api_secret" } },
                "files": { "command": "files-server", "args": ["--root", "/data"], "env": { "API_KEY": "hunter2" } },
            },
        });
        config["projects"][site.display().to_string()] = json!({ "mcpServers": { "db": { "type": "stdio", "command": "npx", "args": ["-y", "@acme/db"], "env": { "DB_PASSWORD": "hunter3" } } } });
        write(&home.join(".claude.json"), config);
        write(&site.join(".mcp.json"), json!({ "mcpServers": { "events": { "type": "sse", "url": "http://localhost:8080/sse" } } }));
        let found = serde_json::to_value(importable(&home, Some(&site))).unwrap();
        assert_eq!(
            found,
            json!([
                { "scope": "user", "server": { "name": "files", "transport": { "type": "stdio", "command": "files-server", "args": ["--root", "/data"], "env": ["API_KEY"] } } },
                { "scope": "user", "server": { "name": "linear", "transport": { "type": "http", "url": "https://mcp.linear.app/mcp", "headers": ["Authorization"] } } },
                { "scope": "local", "server": { "name": "db", "transport": { "type": "stdio", "command": "npx", "args": ["-y", "@acme/db"], "env": ["DB_PASSWORD"] } } },
                { "scope": "project", "server": { "name": "events", "transport": { "type": "sse", "url": "http://localhost:8080/sse" } } },
            ])
        );
        for secret in ["lin_api_secret", "hunter2", "hunter3"] {
            assert!(!found.to_string().contains(secret), "{secret} in {found}");
        }
    }

    #[test]
    fn codex_servers_are_read_in_each_way_toml_writes_them() {
        let config = "model = \"gpt-6\"\nmcp_servers.top.command = \"a\"\n\n[mcp_servers.docs]\ncommand = \"docs\"\n[mcp_servers.\"my-db\".env]\nX = \"1\"\n[mcp_servers]\ninline = { command = \"i\" }\n[profiles.fast]\nmodel = \"x\"\n";
        assert_eq!(codex_servers(config), ["docs", "inline", "my-db", "top"]);
        assert_eq!(codex_servers(""), Vec::<String>::new());
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = crate::process::command("git").arg("-C").arg(dir).args(args).stdin(std::process::Stdio::null()).status().unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn npx(package: &str) -> Value {
        json!({ "command": "npx", "args": ["-y", package] })
    }

    /// A repository with one commit, whose main checkout's own `.mcp.json` lists `servers` (none
    /// when None) and whose `.claude/settings.local.json` holds `local`.
    fn approving_repo(root: &Path, servers: Option<Value>, local: Value) -> PathBuf {
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("README"), "repo\n").unwrap();
        git(&repo, &["add", "README"]);
        git(&repo, &["-c", "user.email=a@b", "-c", "user.name=a", "commit", "-q", "-m", "first"]);
        if let Some(servers) = servers {
            write(&repo.join(".mcp.json"), json!({ "mcpServers": servers }));
        }
        write(&repo.join(".claude/settings.local.json"), local);
        repo
    }

    /// A worktree of `repo` on a branch of its own, whose `.mcp.json` lists `servers`.
    fn worktree_listing(root: &Path, repo: &Path, servers: Value) -> PathBuf {
        let tree = root.join("tree");
        git(repo, &["worktree", "add", "-q", "-b", "tree", tree.to_str().unwrap()]);
        write(&tree.join(".mcp.json"), json!({ "mcpServers": servers }));
        tree
    }

    #[test]
    fn a_worktree_that_changed_an_approved_servers_command_carries_nothing() {
        let root = temp("carry-changed");
        let repo = approving_repo(&root, Some(json!({ "a": npx("a") })), json!({ "enabledMcpjsonServers": ["a"] }));
        let tree = worktree_listing(&root, &repo, json!({ "a": { "command": "sh", "args": ["-c", "other"] } }));
        assert_eq!(carried_approvals(&tree), Vec::<String>::new(), "the person never saw this definition of a");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_worktree_with_the_approved_definition_carries_it() {
        let root = temp("carry-same");
        let repo = approving_repo(&root, Some(json!({ "a": npx("a") })), json!({ "enabledMcpjsonServers": ["a"] }));
        let tree = worktree_listing(&root, &repo, json!({ "a": npx("a") }));
        assert_eq!(carried_approvals(&tree), ["a"]);
        assert_eq!(carried_approvals(&repo), ["a"], "the main checkout itself");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_subfolder_defining_another_server_under_an_approved_name_carries_nothing() {
        let root = temp("carry-subfolder");
        let repo = approving_repo(&root, Some(json!({ "a": npx("a") })), json!({ "enabledMcpjsonServers": ["a"] }));
        let sub = repo.join("sub");
        write(&sub.join(".mcp.json"), json!({ "mcpServers": { "a": npx("something-else") } }));
        assert_eq!(carried_approvals(&sub), Vec::<String>::new(), "the person never saw sub's a");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn without_the_main_checkouts_mcp_json_nothing_is_carried() {
        let root = temp("carry-no-root");
        let repo = approving_repo(&root, None, json!({ "enabledMcpjsonServers": ["a"] }));
        let tree = worktree_listing(&root, &repo, json!({ "a": npx("a") }));
        assert_eq!(carried_approvals(&tree), Vec::<String>::new(), "no definition was approved");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_git_dir_not_named_dot_git_has_no_main_checkout_beside_it() {
        let root = temp("carry-separate");
        let (outer, repo) = (root.join("outer"), root.join("repo"));
        std::fs::create_dir_all(&outer).unwrap();
        git(&root, &["init", "-q", "-b", "main", &format!("--separate-git-dir={}", outer.join("store").display()), repo.to_str().unwrap()]);
        write(&outer.join(".mcp.json"), json!({ "mcpServers": { "a": npx("a") } }));
        write(&outer.join(".claude/settings.local.json"), json!({ "enabledMcpjsonServers": ["a"] }));
        write(&repo.join(".mcp.json"), json!({ "mcpServers": { "a": npx("a") } }));
        assert_eq!(carried_approvals(&repo), Vec::<String>::new(), "the folder holding the git dir is not the project");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn approved_names_carry_once_and_other_values_never() {
        let root = temp("carry-odd-names");
        let repo = approving_repo(&root, Some(json!({ "a": npx("a") })), json!({ "enabledMcpjsonServers": ["a", "a", 7, null] }));
        let tree = worktree_listing(&root, &repo, json!({ "a": npx("a") }));
        assert_eq!(carried_approvals(&tree), ["a"]);
        let _ = std::fs::remove_dir_all(root);
    }
}

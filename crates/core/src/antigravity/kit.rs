//! What a session brings along that Claude Code would load by itself: the MCP servers, the
//! commands and skills, and the instructions in `CLAUDE.md`.

use super::flags::Flags;
use super::policy::real;
use crate::commands::{front_matter, on_disk, Found};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// How deep a `CLAUDE.md` may import files that import others.
const IMPORTS: usize = 3;
/// The largest file one may import.
const IMPORT_BYTES: u64 = 256 << 10;

pub struct Kit {
    /// The MCP servers, as `session/new` takes them.
    pub servers: Vec<Value>,
    pub commands: Vec<Found>,
    plugins: Vec<PathBuf>,
    told: [String; 3],
    skills: String,
}

impl Kit {
    /// `approved` holds the project's own MCP servers to bring.
    pub fn read(home: &Path, cwd: &Path, approved: &Map<String, Value>, flags: &Flags) -> Kit {
        let commands = on_disk(home, cwd, &flags.plugins);
        let servers = servers(approved, flags);
        let told = [flags.system.join("\n\n"), naming(&servers), instructions(home, cwd)];
        Kit { servers, plugins: flags.plugins.clone(), told, skills: skills(&commands), commands }
    }

    /// What the model is told beyond its own system prompt.
    pub fn system(&self) -> String {
        let [first, naming, instructions] = &self.told;
        [first, naming, &self.skills, instructions].into_iter().filter(|part| !part.is_empty()).cloned().collect::<Vec<_>>().join("\n\n")
    }

    /// Reads the commands and the skills again, and returns what the model is told of the skills
    /// when that changed.
    pub fn reload(&mut self, home: &Path, cwd: &Path) -> Option<&str> {
        self.commands = on_disk(home, cwd, &self.plugins);
        let before = std::mem::replace(&mut self.skills, skills(&self.commands));
        (before != self.skills).then_some(&self.skills)
    }

    pub fn skill_names(&self) -> String {
        self.commands.iter().filter(|f| f.command.skill).map(|f| f.command.name.as_str()).collect::<Vec<_>>().join(", ")
    }

    pub fn server_names(&self) -> Vec<String> {
        self.servers.iter().filter_map(|s| s["name"].as_str().map(str::to_owned)).collect()
    }

    /// The folders of the skills, which the model may read without asking.
    pub fn skill_dirs(&self) -> impl Iterator<Item = &Path> {
        self.commands.iter().filter(|f| f.command.skill).filter_map(|f| f.file.parent())
    }

    /// The folders the model may read without asking: the skills' and the plugins' whole roots,
    /// so a read-only session reads a plugin's files beside its skills.
    pub fn readable(&self) -> impl Iterator<Item = &Path> {
        self.skill_dirs().chain(self.plugins.iter().map(PathBuf::as_path))
    }

    /// What the model is told for `/name args`, as Claude Code tells it.
    pub fn expand(&self, name: &str, args: &str) -> Option<String> {
        let found = self.commands.iter().find(|f| f.command.name == name)?;
        let text = std::fs::read_to_string(&found.file).ok()?;
        let body = front_matter(&text).1.trim();
        let mut told = match found.file.parent() {
            Some(dir) if found.command.skill => format!("Base directory for this skill: {}\n\n{body}", dir.display()),
            _ => body.to_owned(),
        };
        if told.contains("$ARGUMENTS") {
            told = told.replace("$ARGUMENTS", args);
        } else if !args.is_empty() {
            told.push_str(&format!("\n\nARGUMENTS: {args}"));
        }
        Some(told)
    }
}

/// The servers of each `--mcp-config`, then the project's own that the user approved.
fn servers(approved: &Map<String, Value>, flags: &Flags) -> Vec<Value> {
    let mut found: Vec<Value> = vec![];
    let mut add = |name: &str, config: &Value| {
        if found.iter().all(|s| s["name"] != name) {
            found.extend(server(name, config));
        }
    };
    let project = (!flags.strict_mcp).then_some(approved);
    flags.mcp.iter().filter_map(|config| config["mcpServers"].as_object()).chain(project).flatten().for_each(|(name, server)| add(name, server));
    found
}

/// A server of a Claude Code config in the Agent Client Protocol's form.
fn server(name: &str, config: &Value) -> Option<Value> {
    let env = |name: &str| std::env::var(name).ok();
    let text = |value: &Value| value.as_str().map(|v| filled(v, &env));
    let pairs = |map: &Value| map.as_object().into_iter().flatten().filter_map(|(k, v)| Some(json!({ "name": k, "value": text(v)? }))).collect::<Vec<_>>();
    if let Some(command) = text(&config["command"]) {
        let args: Vec<String> = config["args"].as_array().into_iter().flatten().filter_map(text).collect();
        return Some(json!({ "name": name, "command": command, "args": args, "env": pairs(&config["env"]) }));
    }
    let kind = if config["type"] == "sse" { "sse" } else { "http" };
    Some(json!({ "type": kind, "name": name, "url": text(&config["url"])?, "headers": pairs(&config["headers"]) }))
}

/// `text` with its `${NAME}` and `${NAME:-default}` filled in. One with no value stays as it is.
fn filled(text: &str, env: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, (inner, after))) = rest.split_once("${").and_then(|(before, rest)| Some((before, rest.split_once('}')?))) {
        let (name, default) = inner.split_once(":-").map_or((inner, None), |(name, default)| (name, Some(default)));
        out.push_str(before);
        out.push_str(&env(name).or(default.map(str::to_owned)).unwrap_or_else(|| format!("${{{inner}}}")));
        rest = after;
    }
    out + rest
}

fn naming(servers: &[Value]) -> String {
    if servers.is_empty() {
        return String::new();
    }
    "The tools of MCP servers are named `mcp_<server>_<tool>` here. An instruction that names `mcp__<server>__<tool>` means that tool.".into()
}

fn skills(commands: &[Found]) -> String {
    let listed: Vec<String> = commands.iter().filter(|f| f.command.skill).map(|f| format!("- {}: {} ({})", f.command.name, f.command.description, f.file.display())).collect();
    if listed.is_empty() {
        return String::new();
    }
    format!("These skills hold instructions for particular tasks. When a task fits one, read its file before you start and follow it. Paths in it are relative to its folder.\n{}", listed.join("\n"))
}

/// The `CLAUDE.md` files of the account and of each folder from the repository's root to `cwd`.
/// `agy` reads `AGENTS.md` and `GEMINI.md` by itself.
fn instructions(home: &Path, cwd: &Path) -> String {
    let root = cwd.ancestors().find(|dir| dir.join(".git").exists()).unwrap_or(cwd);
    let mut dirs: Vec<&Path> = cwd.ancestors().take_while(|dir| dir.starts_with(root)).collect();
    dirs.push(home);
    let inside = |dir: &Path| (dir != home).then(|| real(root));
    let files = dirs.iter().rev().flat_map(|dir| ["CLAUDE.md", ".claude/CLAUDE.md", "CLAUDE.local.md"].map(|name| (dir.join(name), inside(dir))));
    let mut seen = HashSet::new();
    let texts = files.filter_map(|(file, inside)| Some((imported(&file, inside.as_deref(), IMPORTS, &mut seen)?, file))).filter(|(text, _)| !text.is_empty());
    texts.map(|(text, file)| format!("Contents of {}:\n\n{text}", file.display())).collect::<Vec<_>>().join("\n\n")
}

/// The text of `file` with the files that its `@path` lines import, which is empty for one `seen`
/// before. All of them are `inside` that folder, if one is given.
fn imported(file: &Path, inside: Option<&Path>, depth: usize, seen: &mut HashSet<PathBuf>) -> Option<String> {
    let path = real(file);
    let fits = file.metadata().is_ok_and(|m| m.is_file() && m.len() <= IMPORT_BYTES) && inside.is_none_or(|dir| path.starts_with(dir));
    let text = fits.then(|| std::fs::read_to_string(file).ok())??;
    if !seen.insert(path) {
        return Some(String::new());
    }
    let mut import = |line: &str| {
        let path = line.trim().strip_prefix('@').filter(|path| !path.contains(char::is_whitespace))?;
        if matches!(Path::new(path).file_name()?.to_str()?, "AGENTS.md" | "GEMINI.md") {
            return Some(String::new());
        }
        let path = path.strip_prefix("~/").map_or_else(|| file.parent().unwrap_or(file).join(path), |path| crate::machine::home().join(path));
        imported(&path, inside, depth.checked_sub(1)?, seen)
    };
    Some(text.lines().map(|line| import(line).unwrap_or_else(|| line.to_owned())).collect::<Vec<_>>().join("\n").trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn servers_keep_their_programs_addresses_and_secrets() {
        let config = json!({ "mcpServers": {
            "db": { "command": "db-mcp", "args": ["--url", "${NO_SUCH_VARIABLE:-local}"], "env": { "KEY": "k" } },
            "web": { "type": "http", "url": "https://x/mcp", "headers": { "Authorization": "Bearer k" } },
        } });
        let project = Map::from_iter([("fs".to_owned(), json!({ "command": "fs-mcp" }))]);
        let flags = Flags { mcp: vec![config, json!({ "mcpServers": { "db": { "command": "other" } } })], ..Flags::default() };
        assert_eq!(
            servers(&project, &flags),
            [
                json!({ "name": "db", "command": "db-mcp", "args": ["--url", "local"], "env": [{ "name": "KEY", "value": "k" }] }),
                json!({ "type": "http", "name": "web", "url": "https://x/mcp", "headers": [{ "name": "Authorization", "value": "Bearer k" }] }),
                json!({ "name": "fs", "command": "fs-mcp", "args": [], "env": [] }),
            ]
        );
        let strict = Flags { strict_mcp: true, ..Flags::default() };
        assert_eq!(servers(&project, &strict), Vec::<Value>::new(), "the project's own stay off");
        let env = |name: &str| (name == "A").then(|| "1".to_owned());
        assert_eq!(filled("x${A}${B:-2}${C}$D", &env), "x12${C}$D");
    }

    #[test]
    fn a_session_is_told_its_skills_and_the_project_s_instructions() {
        let home = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let cwd = repo.path().join("app");
        write(repo.path().join(".git/HEAD"), "");
        write(repo.path().join("CLAUDE.md"), "@AGENTS.md\n@more.md\nUse tabs.");
        write(repo.path().join("more.md"), "Be brief.");
        write(cwd.join("CLAUDE.md"), "@AGENTS.md\n");
        write(cwd.join(".claude/skills/ship/SKILL.md"), "---\nname: ship\ndescription: Ships it\n---\nRun the checks.\n");
        write(cwd.join(".claude/commands/fix.md"), "---\ndescription: Fixes\n---\nFix $ARGUMENTS now.\n");
        write(cwd.join(".claude/commands/list.md"), "- one\n- two\n");
        write(home.path().join("p/.claude-plugin/plugin.json"), r#"{"name":"pinned"}"#);
        write(home.path().join("p/skills/bro/SKILL.md"), "---\nname: bro\ndescription: Says it plainly\n---\nPlain words.\n");
        let flags = Flags { plugins: vec![home.path().join("p")], system: vec!["Be a worker.".into()], ..Flags::default() };
        let mut kit = Kit::read(home.path(), &cwd, &Map::new(), &flags);
        let system = kit.system();
        assert!(system.starts_with("Be a worker.\n\n"), "{system}");
        assert!(system.contains("\n- ship: Ships it (") && system.contains("\n- pinned:bro: Says it plainly ("), "{system}");
        assert!(system.ends_with(&format!("Contents of {}:\n\nBe brief.\nUse tabs.", repo.path().join("CLAUDE.md").display())), "{system}");
        assert_eq!(kit.expand("fix", "the form").as_deref(), Some("Fix the form now."));
        assert_eq!(kit.expand("list", "").as_deref(), Some("- one\n- two"));
        let dir = cwd.join(".claude").join("skills").join("ship");
        assert_eq!(kit.expand("ship", "it").unwrap(), format!("Base directory for this skill: {}\n\nRun the checks.\n\nARGUMENTS: it", dir.display()));
        assert_eq!(kit.expand("nothing", ""), None);
        assert!(kit.skill_dirs().any(|d| d == dir));
        assert_eq!(kit.reload(home.path(), &cwd), None);
        write(cwd.join(".claude/skills/test/SKILL.md"), "---\nname: test\ndescription: Tests it\n---\nRun the tests.\n");
        assert!(kit.reload(home.path(), &cwd).is_some_and(|told| told.contains("\n- test: Tests it (")));
        assert!(kit.system().contains("\n- test: Tests it (") && kit.skill_names().contains("test"));
    }

    #[test]
    fn a_plan_mode_session_reads_any_file_of_its_plugins_without_asking() {
        use super::super::flags::Mode;
        use super::super::policy::{Said, Settings, Verdict};
        use super::super::tools::Call;
        let home = tempfile::tempdir().unwrap();
        let cwd = home.path().join("app");
        let plugin = home.path().join("p");
        write(plugin.join(".claude-plugin/plugin.json"), r#"{"name":"pinned"}"#);
        write(plugin.join("skills/arena/SKILL.md"), "---\nname: arena\ndescription: Bakes off\n---\nRun it.\n");
        write(plugin.join("README.md"), "pinned's plugin");
        let flags = Flags { plugins: vec![plugin.clone()], ..Flags::default() };
        let kit = Kit::read(home.path(), &cwd, &Map::new(), &flags);
        let mut settings = Settings::read(home.path(), &cwd, true, &flags);
        settings.read_freely(kit.readable());
        let read = |file: PathBuf| settings.verdict(&Call { id: "t".into(), agent: None, name: "Read".into(), input: json!({ "file_path": file.display().to_string() }) }, &cwd, Mode::Plan, &[], Said::default());
        assert_eq!(read(plugin.join("README.md")), Verdict::Allow, "the plugin's root");
        assert_eq!(read(plugin.join(".claude-plugin/plugin.json")), Verdict::Allow);
        assert_eq!(read(plugin.join("skills/arena/SKILL.md")), Verdict::Allow);
        assert_eq!(read(home.path().join("other/notes.md")), Verdict::Ask, "a folder outside the plugins");
    }

    #[cfg(unix)]
    #[test]
    fn a_project_s_instructions_import_only_its_own_files() {
        let dir = tempfile::tempdir().unwrap();
        let (home, repo) = (dir.path().join("home"), dir.path().join("repo"));
        write(dir.path().join("secret.md"), "a secret");
        write(repo.join(".git/HEAD"), "");
        std::os::unix::fs::symlink(dir.path().join("secret.md"), repo.join("link.md")).unwrap();
        write(repo.join("CLAUDE.md"), "@../secret.md\n@link.md\n@own.md");
        write(repo.join("own.md"), "its own");
        let path = repo.join("CLAUDE.md").display().to_string();
        assert_eq!(instructions(&home, &repo), format!("Contents of {path}:\n\n@../secret.md\n@link.md\nits own"));
        write(repo.join("CLAUDE.md"), "@own.md\n@own.md\n@twice.md\nonce");
        write(repo.join("twice.md"), "@own.md\n@CLAUDE.md\n@twice.md");
        assert_eq!(instructions(&home, &repo), format!("Contents of {path}:\n\nits own\n\n\nonce"), "a file is told once");
        write(home.join("CLAUDE.md"), "@../secret.md");
        assert!(instructions(&home, &repo).contains("a secret"), "the account's own may come from anywhere");
    }
}

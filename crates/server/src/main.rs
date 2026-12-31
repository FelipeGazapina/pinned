use pinned_core::account::{self, Credentials, Signup};
use pinned_core::link;
use pinned_core::machine::{Launch, Machine};
use pinned_core::reminders;
use pinned_core::stdio;
use pinned_core::telemetry;
use pinned_core::wire::MachineFrame;
use pinned_server::http::TrustedProxy;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Counts live heap bytes for the hub's census (`pinned_server::heap`).
#[global_allocator]
static HEAP: pinned_server::heap::Counting = pinned_server::heap::Counting;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const USAGE: &str = "usage:
  pinned-server hub --db <postgres url> --listen <addr> --ui <dir> --downloads <dir> [--public-url <url>] [--key-file <file>] [--signup first|open|invite] [--learning-db <postgres url>] [--trusted-proxy off|railway] [--max-accounts <n>] [--dev]
  pinned-server pair <hub url> <code> [--name <name>] [--config-dir <dir>]
  pinned-server login <hub url> <email> [--name <name>] [--config-dir <dir>]   (password on stdin or in PINNED_PASSWORD)
  pinned-server node [--config-dir <dir>]
  pinned-server backend --config-dir <dir>   (the hub's frames for a machine on stdin and stdout, one a line)";
const UNWATCHED: (u16, u16) = (120, 32);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // reqwest, the hub link and the statusline's OpenCode Go usage share rustls, built here with
    // no default crypto provider. The statusline runs as a subcommand below.
    let _ = rustls::crypto::ring::default_provider().install_default();
    // Claude Code calls back the binary that started the session, which on a node is this one.
    if let Some(code) = pinned_core::cli::dispatch(&args) {
        std::process::exit(code);
    }
    let result = match args.split_first() {
        Some((command, rest)) => match command.as_str() {
            "hub" => hub(rest),
            "pair" => pair(rest),
            "login" => login(rest),
            "node" => node(rest),
            "backend" => backend(rest),
            #[cfg(debug_assertions)]
            "fake-github" => fake_github(rest),
            "--version" | "version" => Ok(println!("pinned-server {VERSION}")),
            _ => Err(USAGE.into()),
        },
        None => Err(USAGE.into()),
    };
    if let Err(e) = result {
        eprintln!("pinned-server: {e}");
        std::process::exit(1);
    }
}

/// A dev hub runs from a checkout, so it holds the checkout to its file layout (crates/layout) the
/// way the app's build does: a broken layout keeps it from starting, missing tests only warn.
fn check_layout() -> Result<(), String> {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    if !repo.join("crates/layout").is_dir() {
        return Ok(());
    }
    let report = pinned_layout::check(&repo);
    eprintln!("pinned-server: {}; {} files have no tests (`cargo run -p pinned-layout` lists them)", report.coverage_line(), report.warnings.len());
    if report.errors.is_empty() {
        return Ok(());
    }
    Err(format!("the file layout is broken (`cargo run -p pinned-layout` for the whole report):\n{}", report.errors_text()))
}

struct Args {
    positional: Vec<String>,
    flags: HashMap<String, String>,
}

impl Args {
    fn parse(args: &[String], known: &[&str], positional: usize) -> Result<Args, String> {
        let (mut parsed, mut rest) = (Args { positional: vec![], flags: HashMap::new() }, args.iter());
        while let Some(arg) = rest.next() {
            match arg.strip_prefix("--") {
                Some(flag) if known.contains(&flag) => {
                    let value = rest.next().ok_or_else(|| format!("--{flag} needs a value\n{USAGE}"))?;
                    parsed.flags.insert(flag.to_owned(), value.clone());
                }
                Some(_) => return Err(format!("unknown option {arg}\n{USAGE}")),
                None => parsed.positional.push(arg.clone()),
            }
        }
        if parsed.positional.len() != positional {
            return Err(USAGE.into());
        }
        Ok(parsed)
    }

    fn required(&self, flag: &str) -> Result<String, String> {
        self.flags.get(flag).cloned().ok_or_else(|| format!("--{flag} is required\n{USAGE}"))
    }

    fn config_dir(&self) -> PathBuf {
        if let Some(dir) = self.flags.get("config-dir") {
            return dir.into();
        }
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"))
            .join("pinned")
    }

    fn name(&self) -> String {
        self.flags.get("name").cloned().unwrap_or_else(account::hostname)
    }
}

fn hub(args: &[String]) -> Result<(), String> {
    // `--dev` takes no value, so it is taken out before the flags are read.
    let dev_mode = args.iter().any(|arg| arg == "--dev");
    let flags: Vec<String> = args.iter().filter(|arg| arg.as_str() != "--dev").cloned().collect();
    let args = Args::parse(&flags, &["db", "listen", "ui", "downloads", "public-url", "key-file", "signup", "learning-db", "trusted-proxy", "max-accounts"], 0)?;
    let (signup, unknown) = signup_mode(args.flags.get("signup").map(String::as_str));
    if let Some(warning) = unknown {
        eprintln!("pinned-server: {warning}");
    }
    let (trusted_proxy, unknown) = trusted_proxy_flag(args.flags.get("trusted-proxy").map(String::as_str));
    if let Some(warning) = unknown {
        eprintln!("pinned-server: {warning}");
    }
    let max_accounts = args
        .flags
        .get("max-accounts")
        .map(|n| n.parse::<u32>().map_err(|_| format!("--max-accounts takes a number of accounts, not {n}\n{USAGE}")))
        .transpose()?;
    let (db, listen) = (args.required("db")?, args.required("listen")?);
    // Checked before the hub reads the database or binds the listener. Without a public URL the hub's
    // is its listen address, so the check sees the same host the hub will answer on.
    let dev = if dev_mode {
        let public_url = args.flags.get("public-url").cloned().unwrap_or_else(|| format!("http://{listen}"));
        match pinned_server::dev::check(&db, &listen, &public_url, &|key| std::env::var(key).ok()) {
            Ok(dev) => {
                if let Some(root) = &dev.slack_root {
                    if let Err(refusal) = pinned_core::slack::use_dev_root(root) {
                        eprintln!("pinned-server: {refusal}");
                        std::process::exit(2);
                    }
                }
                if let Err(broken) = check_layout() {
                    eprintln!("pinned-server: {broken}");
                    std::process::exit(2);
                }
                eprintln!("DEV HUB: not production (time scale {})", dev.time_scale);
                dev
            }
            Err(refusal) => {
                eprintln!("pinned-server: {refusal}");
                std::process::exit(2);
            }
        }
    } else {
        pinned_server::dev::Dev::OFF
    };
    let box_policy = if dev_mode { dev.policy(&pinned_server::boxes::Policy::default()) } else { pinned_server::boxes::Policy::default() };
    let sync_limits = pinned_server::sync_limits::from_env(&|name| std::env::var(name).ok(), &mut |warning| eprintln!("pinned-server: {warning}"));
    eprintln!("{}", sync_limits.line());
    let config = pinned_server::Config {
        db,
        listen,
        ui: args.required("ui")?.into(),
        downloads: args.required("downloads")?.into(),
        public_url: args.flags.get("public-url").cloned(),
        key_file: args.flags.get("key-file").map_or_else(|| args.config_dir().join("hub.key"), PathBuf::from),
        signup,
        box_api: std::sync::Arc::new(pinned_server::boxes::Upstash),
        box_policy,
        team_policy: pinned_core::teams::TeamPolicy::default(),
        dev,
        convex_http: std::sync::Arc::new(pinned_core::convex::client::Reqwest),
        learning_db: args.flags.get("learning-db").cloned(),
        access: pinned_server::http::Access { trusted_proxy, max_accounts, hashing: None },
        // A `--dev` hub files only on a local fake its override names, and reports nothing without one.
        reports: reports_config(dev_mode),
        telemetry: pinned_server::telemetry::Config::from_env(dev_mode, &|name| std::env::var(name).ok(), &mut |warning| eprintln!("pinned-server: {warning}")),
        sync_limits,
        silent: pinned_server::http::SILENT,
    };
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let pinned_server::Running { hub, server, addr } = pinned_server::start(config).await?;
        hub.watch_panics();
        let watchdog = pinned_server::watchdog::start(&tokio::runtime::Handle::current(), addr, pinned_server::watchdog::Timing::HUB, |why| {
            eprintln!("pinned-server: watchdog: {why}; exiting so the hub is restarted");
            std::process::exit(1);
        });
        let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).map_err(|e| e.to_string())?;
        let mut server = server;
        let ended = tokio::select! {
            ended = &mut server => Some(ended),
            _ = terminate.recv() => { eprintln!("pinned-server: SIGTERM, closing every socket before stopping"); None }
            _ = tokio::signal::ctrl_c() => { eprintln!("pinned-server: interrupted, closing every socket before stopping"); None }
        };
        // A stop closes the sockets on purpose; past here an unanswered request is not a freeze.
        watchdog.disarm();
        let ended = match ended {
            Some(ended) => ended,
            None => {
                pinned_server::hub::copies::stop(&hub).await;
                hub.going_away();
                server.await
            }
        };
        // The sockets are closed, but a connectors task may still run and save. Write what has not
        // reached Postgres, and again what was saved meanwhile, until a pass finds nothing waiting
        // or FLUSH_WITHIN passed. A save after that last pass is not written.
        if hub.flush_writes(pinned_server::FLUSH_WITHIN).await > 0 {
            eprintln!("pinned-server: stopped with saves not written after {}s", pinned_server::FLUSH_WITHIN.as_secs());
        }
        ended.map_err(|e| e.to_string())
    })
}

/// Where reports are filed, from the environment: `PINNED_REPORTS_GITHUB_TOKEN` on a release hub, a local fake API
/// and repository under `--dev`.
fn reports_config(dev: bool) -> Option<pinned_server::reports::Config> {
    let config = pinned_server::reports::Config::from_env(dev, &|name| std::env::var(name).ok());
    if config.is_none() {
        // Under `--dev`, `from_env` has already said why reporting is off, and the token is never read.
        if dev {
            eprintln!("pinned-server: reporting an issue from the app is not available");
            return None;
        }
        match std::env::var(pinned_server::reports::TOKEN_VARIABLE).map(|v| v.trim().is_empty()) {
            Ok(false) => eprintln!("pinned-server: reporting an issue from the app is not available"),
            _ => eprintln!("pinned-server: reporting an issue from the app is not available: {} is not set", pinned_server::reports::TOKEN_VARIABLE),
        }
    }
    config
}

/// `pinned-server fake-github --listen <addr>`: the in-memory GitHub the dev stack and the tests file reports in.
#[cfg(debug_assertions)]
fn fake_github(args: &[String]) -> Result<(), String> {
    let args = Args::parse(args, &["listen"], 0)?;
    let listen = args.flags.get("listen").cloned().unwrap_or_else(|| "127.0.0.1:0".into());
    if !listen.starts_with("127.0.0.1:") && !listen.starts_with("localhost:") && !listen.starts_with("[::1]:") {
        return Err("fake-github listens on a loopback address only".into());
    }
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let fake = pinned_server::reports::fake_github::serve(&listen).await?;
        eprintln!("pinned-server: fake GitHub listening on {}; use a token that starts fake-", fake.url);
        let _ = tokio::signal::ctrl_c().await;
        Ok(())
    })
}

/// The hub's sign up mode from `--signup`. Unset is first. A value that is none of the three is invite,
/// the closed mode that still lets invited people in, with a line saying so: a mistyped Railway variable
/// leaves the hub up and closed.
fn signup_mode(flag: Option<&str>) -> (Signup, Option<String>) {
    match flag {
        None | Some("first") => (Signup::First, None),
        Some("open") => (Signup::Open, None),
        Some("invite") => (Signup::Invite, None),
        Some(other) => (Signup::Invite, Some(format!("--signup takes first, open or invite, not {other:?}; using invite"))),
    }
}

/// The proxy the hub trusts from `--trusted-proxy`. Unset is off. A value that is neither off nor railway
/// is off, with a line saying so: a mistyped Railway variable leaves the hub up and trusting no proxy,
/// where it would otherwise not start.
fn trusted_proxy_flag(flag: Option<&str>) -> (TrustedProxy, Option<String>) {
    match flag.map(str::parse) {
        None => (TrustedProxy::Off, None),
        Some(Ok(proxy)) => (proxy, None),
        Some(Err(_)) => (TrustedProxy::Off, Some(format!("--trusted-proxy takes off or railway, not {:?}; using off", flag.unwrap_or_default()))),
    }
}

fn pair(args: &[String]) -> Result<(), String> {
    let args = Args::parse(args, &["name", "config-dir"], 2)?;
    let name = args.name();
    let creds = account::pair(&args.positional[0], &args.positional[1], &name, &account::os())?;
    creds.save(&args.config_dir())?;
    println!("{name}");
    Ok(())
}

fn login(args: &[String]) -> Result<(), String> {
    let args = Args::parse(args, &["name", "config-dir"], 2)?;
    let (hub, email) = (&args.positional[0], &args.positional[1]);
    let password = match std::env::var("PINNED_PASSWORD") {
        Ok(password) => password,
        Err(_) => {
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
            line.trim_end_matches(['\r', '\n']).to_owned()
        }
    };
    let (user_token, account) = account::login(hub, email, &password)?;
    let (machine, machine_token) = account::register_machine(hub, &user_token, &args.name(), &account::os())?;
    // The machine links with its own token; the login only added it.
    let creds = Credentials { hub: hub.trim_end_matches('/').to_owned(), email: account.email, user_token: String::new(), machine_id: machine.id, machine_token };
    creds.save(&args.config_dir())?;
    if let Err(e) = account::logout(hub, &user_token) {
        eprintln!("pinned-server: could not end the login that added this machine: {e}");
    }
    println!("{}", machine.name);
    Ok(())
}

fn running_version() -> String {
    match std::env::var(pinned_core::boot::VERSION_ENV) {
        Ok(version) if !version.is_empty() => version,
        _ => VERSION.to_owned(),
    }
}

/// This computer's machine for the Blood shell, which starts it and owns its pipes. The folder is
/// always named, so it never opens the one a running pinned writes.
fn backend(args: &[String]) -> Result<(), String> {
    let dir = PathBuf::from(Args::parse(args, &["config-dir"], 0)?.required("config-dir")?);
    std::fs::create_dir_all(&dir).map_err(|e| format!("could not make {}: {e}", dir.display()))?;
    let exe = std::env::current_exe().map_err(|e| format!("could not find pinned-server's own binary: {e}"))?;
    let mut launch = Launch::prepare(&exe).map_err(|e| format!("could not prepare claude's settings: {e}"))?;
    // The listener below answers no reminder.
    launch.reminders = false;
    if let Some(config) = &launch.mcp_config {
        reminders::write_mcp_config(config, &exe, false).map_err(|e| format!("could not write claude's MCP config: {e}"))?;
    }
    let out = stdio::Out::new(std::io::stdout());
    let events = out.clone();
    let machine = Machine::new(launch, Some(dir), None, move |event| events.send(&MachineFrame::Event { event }));
    machine.listen(|_| Err("the Blood shell does not answer this yet".into())).map_err(|e| format!("could not listen for claude's hooks: {e}"))?;
    machine.restore_tabs();
    stdio::serve(&machine, std::io::stdin().lock(), &out);
    machine.quit();
    Ok(())
}

fn node(args: &[String]) -> Result<(), String> {
    pinned_server::self_update::prove_or_restore();
    let args = Args::parse(args, &["config-dir"], 0)?;
    let dir = args.config_dir();
    let mut creds = Credentials::load(&dir).ok_or_else(|| format!("{} has no account.json: run `pinned-server pair <hub url> <code>` first", dir.display()))?;
    telemetry::keep_panics(&dir, telemetry::Build { version: VERSION.to_owned(), shell: telemetry::Shell::Node, os: account::os() });
    if let Some(login) = creds.forget_login(&dir)? {
        let hub = creds.hub.clone();
        std::thread::spawn(move || match account::logout(&hub, &login) {
            Ok(()) => eprintln!("pinned-server: ended the login an older pinned kept in account.json"),
            Err(e) => eprintln!("pinned-server: could not end the login an older pinned kept in account.json: {e}"),
        });
    }
    let exe = std::env::current_exe().map_err(|e| format!("could not find pinned-server's own binary: {e}"))?;
    let mut launch = Launch::prepare(&exe).map_err(|e| format!("could not prepare claude's settings: {e}"))?;
    // Reminders notify on a desktop, which a node doesn't have, so its sessions get delegation and the project tools.
    launch.reminders = false;
    if let Some(config) = &launch.mcp_config {
        reminders::write_mcp_config(config, &exe, false).map_err(|e| format!("could not write claude's MCP config: {e}"))?;
    }
    let machine = Machine::new(launch, Some(dir.clone()), None, |_| {});
    machine.set_installer(Arc::new(pinned_server::self_update::NodeUpdate::production()));
    let version = running_version();
    let machine_token = creds.machine_token.clone();
    let link = Arc::new(link::spawn(creds, machine.clone(), &version));
    let forward = link.clone();
    machine.listen(move |message| forward.forward(message)).map_err(|e| format!("could not listen for claude's hooks: {e}"))?;
    pinned_core::boot::ready();
    for tab in machine.restore_working() {
        if let Err(e) = machine.start_claude(&tab, UNWATCHED.0, UNWATCHED.1) {
            eprintln!("pinned-server: could not resume {tab}: {e}");
        }
    }

    let in_box = pinned_server::box_exit::in_box();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let refused = runtime.block_on(async {
        let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).map_err(|e| e.to_string())?;
        let refused = tokio::select! {
            _ = tokio::signal::ctrl_c() => false,
            _ = terminate.recv() => false,
            _ = pinned_server::self_update::roll_back_if_refused(&machine) => false,
            _ = pinned_server::box_exit::refused_in_box(in_box, link.refused_for()) => true,
        };
        Ok::<_, String>(refused)
    })?;
    if refused {
        // A box the hub ended but could not delete: no session runs on, and no start script relaunches the node.
        pinned_server::box_exit::leave(&dir, &machine_token, || machine.quit(), |line| eprintln!("{line}"));
    } else {
        // The sessions stay saved, so the next start resumes them.
        machine.quit();
    }
    let _ = std::fs::remove_file(&machine.launch().sock);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{signup_mode, trusted_proxy_flag};
    use pinned_core::account::Signup;
    use pinned_server::http::TrustedProxy;

    #[test]
    fn an_unknown_trusted_proxy_starts_the_hub_with_none_and_says_so() {
        assert_eq!(trusted_proxy_flag(None), (TrustedProxy::Off, None));
        assert_eq!(trusted_proxy_flag(Some("off")), (TrustedProxy::Off, None));
        assert_eq!(trusted_proxy_flag(Some("railway")), (TrustedProxy::Railway, None));
        assert_eq!(trusted_proxy_flag(Some("raliway")), (TrustedProxy::Off, Some(r#"--trusted-proxy takes off or railway, not "raliway"; using off"#.into())));
        assert_eq!(trusted_proxy_flag(Some("")), (TrustedProxy::Off, Some(r#"--trusted-proxy takes off or railway, not ""; using off"#.into())));
        assert_eq!(trusted_proxy_flag(Some("Railway")).0, TrustedProxy::Off, "the names are exact");
    }

    #[test]
    fn an_unknown_signup_mode_runs_as_invite_and_says_so() {
        assert_eq!(signup_mode(None), (Signup::First, None));
        assert_eq!(signup_mode(Some("first")), (Signup::First, None));
        assert_eq!(signup_mode(Some("open")), (Signup::Open, None));
        assert_eq!(signup_mode(Some("invite")), (Signup::Invite, None));
        assert_eq!(signup_mode(Some("bogus")), (Signup::Invite, Some(r#"--signup takes first, open or invite, not "bogus"; using invite"#.into())));
        assert_eq!(signup_mode(Some("")), (Signup::Invite, Some(r#"--signup takes first, open or invite, not ""; using invite"#.into())));
        assert_eq!(signup_mode(Some("Open")).0, Signup::Invite, "the names are exact");
    }
}

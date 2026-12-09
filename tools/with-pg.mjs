// Runs one command (argv after "--") with the throwaway Postgres cluster of target/proof/pg up on
// 127.0.0.1:5499 as a child, a fresh HOME under /tmp/x, TMPDIR=/tmp/x, the login variables unset
// and the build variables the brief asks for. Stops Postgres when the command ends and exits with
// the command's code. It ran from target/proof/tools/ in the checkout, with the cluster made once
// by `initdb -D target/proof/pg -U pinned --auth=trust -E UTF8`.
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync } from "node:fs";
import { fileURLToPath } from "node:url";

const bin = "/usr/lib/postgresql/15/bin";
const data = fileURLToPath(new URL("../pg", import.meta.url));
const cmd = process.argv.slice(process.argv.indexOf("--") + 1);
mkdirSync("/tmp/x", { recursive: true });
const home = mkdtempSync("/tmp/x/h");

const env = { ...process.env, HOME: home, TMPDIR: "/tmp/x", RUST_MIN_STACK: "16777216", CARGO_HOME: `${process.env.HOME}/.cargo`, RUSTUP_HOME: `${process.env.HOME}/.rustup`, CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS ?? "2", CARGO_PROFILE_DEV_DEBUG: "0", CARGO_PROFILE_TEST_DEBUG: "0", CARGO_INCREMENTAL: "0", PATH: `${process.env.HOME}/.cargo/bin:${process.env.PATH}` };
for (const k of ["CLAUDE_CONFIG_DIR", "CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CODEX_HOME", "GH_TOKEN", "GITHUB_TOKEN", "PINNED_SOCK", "PINNED_TAB", "PINNED_TASK", "XDG_CONFIG_HOME"]) delete env[k];

const pg = spawn(`${bin}/postgres`, ["-D", data, "-p", "5499", "-k", "/tmp/x", "-c", "listen_addresses=127.0.0.1", "-c", "max_connections=400", "-c", "fsync=off"], { stdio: ["ignore", "ignore", "inherit"] });
const stop = () => pg.exitCode === null && pg.kill("SIGINT");
process.on("exit", stop);
process.on("SIGINT", () => process.exit(130));
process.on("SIGTERM", () => process.exit(143));
for (let i = 0; i < 100; i++) {
  if (spawnSync(`${bin}/pg_isready`, ["-h", "127.0.0.1", "-p", "5499"]).status === 0) break;
  await new Promise((r) => setTimeout(r, 100));
}
spawnSync(`${bin}/createdb`, ["-h", "127.0.0.1", "-p", "5499", "-U", "pinned", "pinned"], { stdio: "ignore" });

const run = spawn(cmd[0], cmd.slice(1), { stdio: "inherit", env });
const code = await new Promise((r) => run.on("exit", (c, s) => r(c ?? (s ? 128 : 1))));
stop();
await new Promise((r) => (pg.exitCode !== null ? r() : pg.on("exit", r)));
process.exit(code);

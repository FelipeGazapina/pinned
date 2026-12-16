import assert from "node:assert/strict";
import test from "node:test";

const invoked = [];
globalThis.window = {
  __TAURI__: {
    core: {
      invoke: (cmd) => {
        invoked.push(cmd);
        return Promise.resolve(cmd);
      },
      Channel: class Channel {},
    },
  },
};
globalThis.document = { documentElement: { dataset: {} } };

test("update_self, list_projects and tabs are waiting calls and write_input is not", async () => {
  await import("./transport.js");
  const transport = globalThis.localTransport;
  assert.equal(await transport.call({ cmd: "update_self" }), "machine_call_slow");
  assert.equal(await transport.call({ cmd: "list_projects" }), "machine_call_slow");
  assert.equal(await transport.call({ cmd: "tabs" }), "machine_call_slow");
  assert.equal(await transport.call({ cmd: "write_input" }), "machine_call");
});

/** `source` from `from` to the first `until` after it. */
function between(source, from, until) {
  const start = source.indexOf(from);
  return source.slice(start, source.indexOf(until, start));
}
/** A `Call` variant's `cmd`, as serde's `rename_all = "snake_case"` writes it. */
const snake = (name) => name.replace(/[A-Z]/g, (c, i) => (i ? "_" : "") + c.toLowerCase());

test("the app runs off its main thread the calls Call::may_wait runs off the hub's queue, but Stop, a model change and Run now, and the starts", async () => {
  const { readFileSync } = await import("node:fs");
  const wire = readFileSync(new URL("../crates/core/src/wire.rs", import.meta.url), "utf8");
  const variants = [...between(wire, "pub enum Call {", "\n}\n").matchAll(/^ {4}([A-Z]\w*)\b/gm)].map((m) => snake(m[1]));
  const mayWait = [...between(wire, "pub fn may_wait(&self)", "\n    }\n").matchAll(/(?:\||self,)\s+Call::(\w+)/g)].map((m) => snake(m[1]));
  assert.ok(variants.includes("write_input") && mayWait.includes("thread"), "read the Call enum and may_wait from wire.rs");
  const keptWithKeys = ["stop_turn", "set_model", "run_now"];
  assert.deepEqual(keptWithKeys.filter((cmd) => mayWait.includes(cmd)), keptWithKeys);
  const starts = ["start_claude", "wake"];
  assert.deepEqual(starts.filter((cmd) => mayWait.includes(cmd)), [], "the hub keeps a start in order with the keys after it");
  const waiting = new Set([...mayWait.filter((cmd) => !keptWithKeys.includes(cmd)), ...starts]);
  const transport = globalThis.localTransport;
  const lane = async (cmd) => [cmd, (await transport.call({ cmd })) === "machine_call_slow"];
  const lanes = Object.fromEntries(await Promise.all(variants.map(lane)));
  assert.deepEqual(lanes, Object.fromEntries(variants.map((cmd) => [cmd, waiting.has(cmd)])));
});

test("a start, a wake, a project's scripts and a plan read leave the main thread, and keys, a resize and the threads watched stay on it", async () => {
  const transport = globalThis.localTransport;
  const lane = async (cmd) => [cmd, await transport.call({ cmd, tab: "tab-1" })];
  const lanes = Object.fromEntries(await Promise.all(["start_claude", "wake", "project_scripts", "write_input", "resize_pty", "plan", "watch_threads"].map(lane)));
  assert.deepEqual(lanes, {
    start_claude: "machine_call_slow",
    wake: "machine_call_slow",
    project_scripts: "machine_call_slow",
    write_input: "machine_call",
    resize_pty: "machine_call",
    plan: "machine_call_slow",
    watch_threads: "machine_call",
  });
});

test("localTransport hands pinnedPerf each call so a duplicate is the same op on the same target", async () => {
  const seen = [];
  globalThis.pinnedPerf = {
    startRpc(transport, op, call) {
      seen.push([transport, op, call]);
      return () => {};
    },
  };
  const transport = globalThis.localTransport;
  await transport.call({ cmd: "pr_status", tab: "1", pr: "https://github.com/o/r/pull/7" });
  await transport.call({ cmd: "read_file", tab: "1", path: "src/main.rs", root: true });
  await transport.call({ cmd: "list_projects" });
  await transport.close("3");
  assert.deepEqual(seen, [
    ["local-async", "pr_status", { cmd: "pr_status", tab: "1", pr: "https://github.com/o/r/pull/7" }],
    ["local-async", "read_file", { cmd: "read_file", tab: "1", path: "src/main.rs", root: true }],
    ["local-async", "list_projects", { cmd: "list_projects" }],
    ["local-sync", "close_tab", { tab: "3" }],
  ]);
  delete globalThis.pinnedPerf;
});

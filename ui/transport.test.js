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

test("update_self and list_projects are waiting calls and tabs is not", async () => {
  await import("./transport.js");
  const transport = globalThis.localTransport;
  assert.equal(await transport.call({ cmd: "update_self" }), "machine_call_slow");
  assert.equal(await transport.call({ cmd: "list_projects" }), "machine_call_slow");
  assert.equal(await transport.call({ cmd: "tabs" }), "machine_call");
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

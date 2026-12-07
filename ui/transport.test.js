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

test("localTransport passes per-tab dedup keys to pinnedPerf.startRpc", async () => {
  const seen = [];
  globalThis.pinnedPerf = {
    startRpc(transport, op, dedupKey) {
      seen.push([transport, op, dedupKey]);
      return () => {};
    },
  };
  const transport = globalThis.localTransport;
  await transport.call({ cmd: "thread", tab: "1" });
  await transport.call({ cmd: "thread", tab: "2" });
  await transport.call({ cmd: "list_projects" });
  assert.deepEqual(seen, [
    ["local-async", "thread", "tab:1"],
    ["local-async", "thread", "tab:2"],
    ["local-async", "list_projects", null],
  ]);
  delete globalThis.pinnedPerf;
});

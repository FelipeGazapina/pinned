import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const hubSrc = readFileSync(new URL("./hub.js", import.meta.url), "utf8");
const LOCKED = "unlock with your password in the app to do this";
const flush = () => new Promise((resolve) => setImmediate(resolve));
// Values built inside the vm carry its prototypes; a JSON round trip makes them comparable here.
const here = (value) => JSON.parse(JSON.stringify(value));

/** hub.js signed in with login "login", on sockets the test plays the hub on. `passwords` are what
 * the user types at each prompt, null for Cancel. */
function app(passwords, pinnedPerf) {
  const sockets = [];
  const asked = [];
  class WebSocket {
    static OPEN = 1;
    constructor() {
      this.readyState = 1;
      this.sent = [];
      sockets.push(this);
    }
    send(text) {
      this.sent.push(JSON.parse(text));
    }
    close() {}
  }
  const locked = passwords && (async (error) => (asked.push(error), passwords.shift()));
  // A reconnect runs at once; the 20 s deadline on each try never comes.
  const context = { WebSocket, setTimeout: (run, ms) => (ms === 20000 ? 0 : run()), clearTimeout() {}, locked, atob, pinnedPerf, performance };
  vm.createContext(context);
  vm.runInContext(`${hubSrc}\nthis.hub = new Hub("https://hub.example", "login", locked ? { locked } : {});`, context);
  const open = () => {
    const ws = sockets.at(-1);
    ws.onopen();
    ws.onmessage({ data: JSON.stringify({ type: "hello", tabs: {} }) });
    return ws;
  };
  const answer = (ws, reply) => ws.onmessage({ data: JSON.stringify({ type: "reply", ...reply }) });
  return { hub: context.hub, sockets, asked, open, answer };
}

test("the app locks its login, unlocks with the password on a locked call, and sends the call again", async () => {
  const { hub, asked, open, answer } = app(["correct horse"]);
  const ws = open();
  assert.deepEqual(ws.sent, [{ type: "auth", token: "login", lock: true }]);
  const removed = hub.hub({ cmd: "remove_machine", id: "imac" });
  answer(ws, { id: 1, err: LOCKED });
  await flush();
  assert.deepEqual(here(asked), [""]);
  assert.deepEqual(ws.sent.at(-1), { type: "hub", id: 2, call: { cmd: "unlock", password: "correct horse" } });
  answer(ws, { id: 2, ok: { token: "u-1", until: 1794300000 } });
  await flush();
  assert.deepEqual(ws.sent.at(-1), { type: "hub", id: 3, call: { cmd: "remove_machine", id: "imac" } });
  answer(ws, { id: 3, ok: null });
  assert.equal(await removed, null);
});

test("after a reconnect the app sends the unlock it holds with its login", async () => {
  const { hub, sockets, open, answer } = app(["correct horse"]);
  const ws = open();
  const decided = hub.hub({ cmd: "decide_confirmation", id: "c-1", approve: true });
  answer(ws, { id: 1, err: LOCKED });
  await flush();
  answer(ws, { id: 2, ok: { token: "u-1", until: 1794300000 } });
  await flush();
  answer(ws, { id: 3, ok: { decision: "approved", outcome: "done" } });
  await decided;
  ws.onclose({ code: 1006 });
  assert.equal(sockets.length, 2);
  assert.deepEqual(open().sent, [{ type: "auth", token: "login", lock: true, unlock: "u-1" }]);
});

test("a wrong password asks again with the hub's words, and Cancel fails the call", async () => {
  const { hub, asked, open, answer } = app(["nope", null]);
  const ws = open();
  const removed = assert.rejects(hub.hub({ cmd: "remove_machine", id: "imac" }), (e) => e === "this needs your password");
  answer(ws, { id: 1, err: LOCKED });
  await flush();
  answer(ws, { id: 2, err: "that is not this account's password" });
  await flush();
  assert.deepEqual(here(asked), ["", "that is not this account's password"]);
  await removed;
  assert.equal(ws.sent.length, 3, "nothing is sent again");
});

test("calls held up together ask for the password once", async () => {
  const { hub, asked, open, answer } = app(["correct horse"]);
  const ws = open();
  const updates = [hub.call("mini", { cmd: "update_self" }), hub.call("imac", { cmd: "update_self" })];
  answer(ws, { id: 1, err: LOCKED });
  answer(ws, { id: 2, err: LOCKED });
  await flush();
  assert.equal(asked.length, 1);
  answer(ws, { id: 3, ok: { token: "u-1", until: 1794300000 } });
  await flush();
  assert.deepEqual(here(ws.sent.slice(-2).map((f) => [f.machine, f.call.cmd])), [["mini", "update_self"], ["imac", "update_self"]]);
  answer(ws, { id: 4, ok: null });
  answer(ws, { id: 5, ok: null });
  assert.deepEqual(here(await Promise.all(updates)), [null, null]);
});

test("an app with no password prompt passes the refusal on", async () => {
  const { hub, open, answer } = app(null);
  const ws = open();
  const removed = hub.hub({ cmd: "remove_machine", id: "imac" });
  answer(ws, { id: 1, err: LOCKED });
  await assert.rejects(removed, (e) => e === LOCKED);
});

test("an attached tab's output reaches its terminal as the bytes the session wrote", () => {
  const { hub, open } = app(null);
  const ws = open();
  const written = [];
  hub.attach("imac", "tab-3", { write: (bytes) => written.push([...bytes]), reset() {} });
  const output = "\x1b[2K✻ Wrangling… é";
  ws.onmessage({ data: JSON.stringify({ type: "event", machine: "imac", event: { kind: "output", tab: "tab-3", data: Buffer.from(output).toString("base64") } }) });
  ws.onmessage({ data: JSON.stringify({ type: "event", machine: "imac", event: { kind: "output", tab: "tab-4", data: Buffer.from("other").toString("base64") } }) });
  assert.deepEqual(written, [[...Buffer.from(output)]]);
});

test("pinnedPerf sees each hub call with its target and each event frame under its kind", async () => {
  const started = [];
  const frames = [];
  const perf = {
    startRpc(transport, op, call) {
      started.push([transport, op, call ?? null]);
      return () => {};
    },
    recordWsFrame(bytes, parseMs, dispatchMs, frameType) {
      frames.push(frameType);
    },
  };
  const { hub, open, answer } = app(null, perf);
  const ws = open();
  hub.call("imac", { cmd: "thread", tab: "t-1" });
  hub.call("mini", { cmd: "thread", tab: "t-1" });
  hub.hub({ cmd: "pr_status", tab: "t-2", pr: "https://github.com/o/r/pull/3" });
  answer(ws, { id: 1, ok: null });
  ws.onmessage({ data: JSON.stringify({ type: "event", machine: "imac", event: { kind: "usage" } }) });
  ws.onmessage({ data: JSON.stringify({ type: "machines", machines: [], tabs: {} }) });
  assert.deepEqual(here(started), [
    ["remote", "thread", { cmd: "thread", tab: "t-1", machine: "imac" }],
    ["remote", "thread", { cmd: "thread", tab: "t-1", machine: "mini" }],
    ["hub", "pr_status", { cmd: "pr_status", tab: "t-2", pr: "https://github.com/o/r/pull/3" }],
  ]);
  assert.deepEqual(frames, ["hello", "reply", "event:usage", "machines"]);
});

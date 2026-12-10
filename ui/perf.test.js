import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const perfSrc = readFileSync(new URL("./perf.js", import.meta.url), "utf8");

function makeHarness({ workspace = "personal", page = "" } = {}) {
  let mono = 1000;
  let wall = 1770000000000;
  const store = new Map();
  const listeners = new Map();
  const bodyDataset = workspace === "team" ? { team: "on", ...(page ? { page } : {}) } : { ...(page ? { page } : {}) };
  const pendingRaf = [];
  const pendingTimers = [];
  const windowListeners = new Map();
  const doc = {
    hidden: false,
    body: { dataset: bodyDataset },
    getElementsByTagName: () => ({ length: 420 }),
    addEventListener: (type, fn) => {
      const list = listeners.get(type) ?? [];
      list.push(fn);
      listeners.set(type, list);
    },
  };
  const env = {
    document: doc,
    tabs: [{ key: "local:1" }, { key: "local:2" }],
    performance: { now: () => mono },
    Date: { now: () => wall },
    requestAnimationFrame: (fn) => pendingRaf.push(fn),
    setTimeout: (fn) => {
      pendingTimers.push(fn);
      return pendingTimers.length;
    },
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
    addEventListener: (type, fn) => {
      const list = windowListeners.get(type) ?? [];
      list.push(fn);
      windowListeners.set(type, list);
    },
    localStorage: {
      getItem: (k) => (store.has(k) ? store.get(k) : null),
      setItem: (k, v) => store.set(k, String(v)),
      removeItem: (k) => store.delete(k),
    },
  };
  const ctx = { globalThis: {} };
  ctx.globalThis = ctx;
  vm.createContext(ctx);
  vm.runInContext(perfSrc, ctx);
  const perf = ctx.createPerfMonitor(env);
  const advance = (ms) => {
    mono += ms;
    wall += ms;
  };
  const flushFrames = (paintDelayMs = 0) => {
    while (pendingRaf.length || pendingTimers.length) {
      if (paintDelayMs) advance(paintDelayMs);
      const rafs = pendingRaf.splice(0);
      for (const fn of rafs) fn();
      const timers = pendingTimers.splice(0);
      for (const fn of timers) fn();
    }
  };
  const setContext = ({ team = false, page: nextPage = "" } = {}) => {
    if (team) bodyDataset.team = "on";
    else delete bodyDataset.team;
    if (nextPage) bodyDataset.page = nextPage;
    else delete bodyDataset.page;
  };
  const fire = (type, event = {}) => {
    for (const fn of listeners.get(type) ?? []) fn({ type, ...event });
    for (const fn of windowListeners.get(type) ?? []) fn({ type, ...event });
  };
  const now = () => mono;
  /** Time passing with the main thread free: the heartbeat ticks on time. */
  const idle = (ms) => {
    for (let left = ms; left > 0; left -= 250) {
      advance(Math.min(250, left));
      if (left >= 250) perf.heartbeatTick();
    }
  };
  return { perf, env, doc, store, listeners, advance, idle, flushFrames, setContext, fire, now };
}

const kinds = (perf, kind) => perf.snapshot().incidents.filter((i) => i.kind === kind);

test("interaction latency and main-thread stalls separate Personal and Teams workspaces and capture lag incidents", () => {
  const { perf, advance, setContext } = makeHarness();
  const seen = [];
  perf.onIncident((inc) => seen.push(inc));

  // Personal workspace: fast interaction, no stalls.
  perf.recordInteraction("click:button[nav:needs-you]", 35);
  advance(250);
  perf.heartbeatTick();

  // Switch to Teams workspace: slow interaction + main-thread freeze.
  setContext({ team: true, page: "team-calls" });
  perf.recordInteraction("click:button[tc-nav:team-calls]", 280);
  advance(520); // 270ms drift past 250ms heartbeat
  perf.heartbeatTick();

  const snap = perf.snapshot();
  assert.equal(snap.workspaces.personal.interactions.p95, 35);
  assert.equal(snap.workspaces.personal.incidents.total, 0);
  assert.equal(snap.workspaces.team.interactions.p95, 280);
  assert.equal(snap.workspaces.team.stalls.count, 1);
  assert.equal(snap.workspaces.team.stalls.maxMs, 270);
  assert.equal(snap.workspaces.team.incidents.total, 2);
  assert.equal(seen.length, 2);
  assert.deepEqual(seen.map((i) => i.kind), ["interaction", "stall"]);
  assert.equal(seen[0].workspace, "team");
  assert.equal(seen[0].page, "page:team-calls");
  assert.equal(snap.health.grade, "laggy");
});

test("heartbeat ignores time spent hidden so OS sleep never creates fake stalls", () => {
  const { perf, doc, listeners, advance } = makeHarness();
  perf.install();
  doc.hidden = true;
  for (const fn of listeners.get("visibilitychange") ?? []) fn();
  advance(120_000);
  doc.hidden = false;
  for (const fn of listeners.get("visibilitychange") ?? []) fn();
  advance(10_000);
  perf.heartbeatTick();
  const snap = perf.snapshot();
  assert.equal(snap.stalls.count, 0, "the first tick after returning from hidden resets the baseline");
  perf.destroy();
});

test("RPC tracking detects concurrent duplicate calls, slow sync main-thread IPC, and team switch bursts", () => {
  const { perf, advance, flushFrames, setContext } = makeHarness();

  // Simulate switching from Personal to Teams where two overlapping `team:calls` fire.
  setContext({ team: true, page: "team-calls" });
  const nav = perf.markTeamSwitchStart(null, "team-1");
  const r1 = perf.startRpc("team", "calls");
  const r2 = perf.startRpc("team", "calls");
  const syncIpc = perf.startRpc("local-sync", "tabs");
  advance(120);
  syncIpc(true);
  nav.syncDone();
  flushFrames(10);
  advance(1600);
  r1(true);
  r2(false);
  perf.markTeamSwitchSettled();

  const snap = perf.snapshot();
  const teamCalls = snap.rpcs.find((r) => r.key === "team:calls");
  assert.equal(teamCalls.count, 2);
  assert.equal(teamCalls.duplicates, 1);
  assert.equal(teamCalls.errors, 1);
  assert.equal(teamCalls.peakInFlight, 2);
  assert.equal(snap.dupRpcTotal, 1);
  assert.equal(snap.syncIpcSlow, 1);
  assert.equal(snap.syncIpcMax, 120);
  const sw = snap.navs.find((n) => n.label === "workspace:personal->team");
  assert.equal(sw.rpcBurstMax, 3);
  assert.ok(sw.settledMax >= 1700);
  assert.ok(snap.incidents.some((i) => i.kind === "ipc-sync" && i.label === "local-sync:tabs"));
  assert.ok(snap.incidents.some((i) => i.kind === "navigation" && i.label === "workspace:personal->team (settled)"));
});

test("render storms and slow WebSocket frames auto-capture incidents with preceding breadcrumbs", () => {
  const { perf, advance } = makeHarness({ workspace: "team", page: "team-calls" });
  for (let i = 0; i < 6; i++) {
    advance(20);
    perf.recordRender("tcDrawCalls", 40);
  }
  perf.recordWsFrame(48_000, 75, 50, "event");

  const snap = perf.snapshot();
  const storm = snap.incidents.find((i) => i.kind === "render-storm");
  assert.ok(storm, "render storm captured once 1s render sum crosses 200ms");
  assert.ok(storm.meta.top[0].startsWith("tcDrawCalls"));
  assert.ok(storm.trail.length > 0);
  const ws = snap.incidents.find((i) => i.kind === "ws-frame");
  assert.ok(ws);
  assert.equal(snap.ws.frames, 1);
  assert.equal(snap.ws.bytes, 48_000);
});

test("describeTarget stays privacy-safe and never leaks element text or values", () => {
  const { perf } = makeHarness();
  const el = {
    tagName: "BUTTON",
    id: "pick-team",
    dataset: { teamPick: "team-secret-uuid" },
    textContent: "Secret Company Name",
    value: "my-secret-prompt",
    closest: () => el,
  };
  const tag = perf.describeTarget(el);
  assert.equal(tag, "button#pick-team[team-switch]");
  assert.ok(!tag.includes("Secret"));
  assert.ok(!tag.includes("uuid"));
  assert.ok(!tag.includes("prompt"));
});

test("persist saves rolling session history and incidents into localStorage and reset clears them on request", () => {
  const { perf, store } = makeHarness({ workspace: "team", page: "team-bot" });
  perf.recordInteraction("click:button[tb:save]", 260);
  perf.persist();
  const saved = JSON.parse(store.get("pinned-perf-v1"));
  assert.equal(saved.version, 1);
  assert.equal(saved.sessions.length, 1);
  assert.equal(saved.sessions[0].teamInpP95, 260);
  assert.equal(saved.incidents.length, 1);

  perf.reset({ includeHistory: true });
  assert.equal(store.has("pinned-perf-v1"), false);
  assert.equal(perf.snapshot().incidents.length, 0);
});

test("nested startRender records exclusive self time and does not triple-count into a render storm", () => {
  const { perf, advance } = makeHarness();
  const endOuter = perf.startRender("render");
  advance(5);
  const endMid = perf.startRender("renderSidebar");
  advance(25);
  const endInner = perf.startRender("renderThread");
  advance(120);
  endInner();
  advance(5);
  endMid();
  advance(5);
  endOuter();

  const snap = perf.snapshot();
  const byName = Object.fromEntries(snap.renders.map((r) => [r.name, r.totalMs]));
  assert.deepEqual(byName, { renderThread: 120, renderSidebar: 30, render: 10 });
  assert.equal(snap.incidents.filter((i) => i.kind === "render-storm").length, 0);
});

test("render-storm cooldown deduplicates consecutive renders inside the same 1500ms burst", () => {
  const { perf, advance } = makeHarness();
  for (let i = 0; i < 12; i++) {
    advance(20);
    perf.recordRender("renderThread", 40);
  }
  const storms = perf.snapshot().incidents.filter((i) => i.kind === "render-storm");
  assert.equal(storms.length, 1);
});

test("startRpc distinguishes concurrent calls for different targets from true duplicates", () => {
  const { perf, advance } = makeHarness();
  const tab1 = perf.startRpc("local-async", "thread", { cmd: "thread", tab: "1" });
  const tab2 = perf.startRpc("local-async", "thread", { cmd: "thread", tab: "2" });
  const tab1Dup = perf.startRpc("local-async", "thread", { cmd: "thread", tab: "1" });
  advance(15);
  tab1(true);
  tab2(true);
  tab1Dup(true);

  const row = perf.snapshot().rpcs.find((r) => r.key === "local-async:thread");
  assert.equal(row.count, 3);
  assert.equal(row.peakInFlight, 3);
  assert.equal(row.duplicates, 1);
  assert.equal(perf.snapshot().dupRpcTotal, 1);
});

test("a call that only waited behind a JS freeze already under way is not IPC lag", () => {
  const { perf, advance } = makeHarness();
  advance(1);
  const plan = perf.startRpc("local-sync", "plan");
  advance(410);
  perf.recordStall(411);
  advance(39);
  plan(true);
  assert.equal(kinds(perf, "ipc-sync").length, 0, "449 ms minus the 410 ms of the freeze inside the call is 39 ms");
  assert.equal(kinds(perf, "stall").length, 1, "the freeze itself is still filed");

  const tabs = perf.startRpc("local-sync", "tabs");
  advance(450);
  tabs(true);
  assert.equal(kinds(perf, "ipc-sync").length, 1, "a call that waited 450 ms with no freeze is lag");
});

test("a freeze the heartbeat was already late for when a call started counts against the call", () => {
  const { perf, advance, idle } = makeHarness();
  perf.install();
  advance(400);
  const wake = perf.startRpc("local-sync", "wake");
  advance(450);
  wake(true);
  assert.equal(kinds(perf, "ipc-sync").length, 0, "the heartbeat due at 250 ms was 150 ms late when wake started");

  perf.heartbeatTick();
  idle(1_000);
  const tabs = perf.startRpc("local-sync", "tabs");
  idle(450);
  tabs(true);
  assert.equal(kinds(perf, "ipc-sync").length, 1, "a call that waited while the heartbeat ticked on time is lag");
  perf.destroy();
});

test("a sync call that holds the main thread is charged for the freeze it caused", () => {
  const { perf, advance, idle } = makeHarness();
  perf.install();
  idle(1_000);
  const close = perf.startRpc("local-sync", "close_tab", { tab: "1" });
  const thread = perf.startRpc("local-async", "thread", { tab: "2" });
  advance(9_020);
  close(true);
  thread(true);
  perf.heartbeatTick();
  assert.deepEqual(JSON.parse(JSON.stringify(kinds(perf, "ipc-sync").map((i) => [i.label, i.severity, Math.round(i.ms)]))), [["local-sync:close_tab", "critical", 9020]]);
  assert.equal(kinds(perf, "ipc-async").length, 0, "an async call that waited behind the freeze is not charged for it");
  assert.equal(kinds(perf, "stall").length, 1, "the heartbeat still files the freeze");
  perf.destroy();
});

test("background calls, calls that wait on the person, network calls and a resume file lag by their own measure", () => {
  const { perf, advance } = makeHarness();
  const at = (transport, op, ms, call = null) => {
    const done = perf.startRpc(transport, op, call);
    advance(ms);
    done(true);
  };
  at("hub", "telemetry", 14_000);
  at("hub", "report_observability", 9_000);
  at("remote", "mark_sessions", 9_000);
  at("local-async", "favicon", 9_000);
  at("hub", "mint_box_claude_token", 60_000);
  at("local-async", "pr_status", 1_200);
  at("local-async", "pull_request", 2_500);
  at("local-async", "pull_requests", 2_900);
  at("local-async", "pr_comment", 2_900);
  at("hub", "github_repos", 2_900);
  at("remote", "branches", 2_900);
  at("local-async", "run", 15_500);
  assert.equal(perf.snapshot().incidents.length, 0);

  at("local-async", "pr_status", 3_500);
  at("local-async", "pr_action", 9_000);
  at("local-async", "branches", 1_500);
  at("local-async", "run", 17_000);
  at("local-sync", "close_tab", 9_000);
  assert.deepEqual(
    JSON.parse(JSON.stringify(perf.snapshot().incidents.map((i) => [i.label, i.severity]).reverse())),
    [
      ["local-async:pr_status", "warn"],
      ["local-async:pr_action", "critical"],
      ["local-async:branches", "warn"],
      ["local-async:run", "critical"],
      ["local-sync:close_tab", "critical"],
    ],
  );
});

test("a call that failed because the connection was lost is not lag, and one nobody answered in time is", () => {
  const { perf, advance } = makeHarness();
  for (const error of ["not connected to the hub", "lost the connection to the hub", "the connection to the hub dropped", "this connection closed", "imac went offline", "the hub stopped answering"]) {
    const done = perf.startRpc("remote", "thread");
    advance(5_000);
    done(false, error);
    advance(2_000);
  }
  assert.equal(perf.snapshot().incidents.length, 0);

  for (const [op, ms, error] of [
    ["thread", 60_000, "the hub did not answer within 60 seconds"],
    ["pull_requests", 9_000, "GitHub did not answer in time: operation timed out"],
    ["thread", 5_000, "no such tab"],
  ]) {
    const failed = perf.startRpc("remote", op);
    advance(ms);
    failed(false, error);
  }
  assert.deepEqual(JSON.parse(JSON.stringify(kinds(perf, "hub-rpc").map((i) => [i.label, Math.round(i.ms)]).reverse())), [
    ["remote:thread", 60_000],
    ["remote:pull_requests", 9_000],
    ["remote:thread", 5_000],
  ]);
});

test("nothing measured while the window was hidden is lag", () => {
  const { perf, doc, advance, idle, fire } = makeHarness();
  perf.install();
  const hiddenAtEnd = perf.startRpc("hub", "tabs");
  idle(5_000);
  doc.hidden = true;
  hiddenAtEnd(true);
  perf.recordInteraction("click:button", 600);
  perf.recordWsFrame(1_000, 200, 200, "machines");
  doc.hidden = false;

  const hiddenBetween = perf.startRpc("hub", "tabs", { tab: "2" });
  idle(1_000);
  doc.hidden = true;
  fire("visibilitychange");
  advance(10_000);
  doc.hidden = false;
  fire("visibilitychange");
  idle(1_000);
  hiddenBetween(true);
  assert.equal(perf.snapshot().incidents.length, 0);

  idle(2_000);
  const visible = perf.startRpc("hub", "tabs");
  idle(5_000);
  visible(true);
  assert.equal(kinds(perf, "hub-rpc").length, 1);
  perf.destroy();
});

test("two calls in flight are a duplicate only when they act on the same tab, pull request and path", () => {
  const { perf, advance } = makeHarness();
  const calls = [
    { cmd: "pr_status", tab: "1", pr: "https://github.com/o/r/pull/1" },
    { cmd: "pr_status", tab: "1", pr: "https://github.com/o/r/pull/2" },
    { cmd: "pr_status", tab: "2", pr: "https://github.com/o/r/pull/1" },
    { cmd: "read_file", tab: "1", path: "a.rs" },
    { cmd: "read_file", tab: "1", path: "b.rs" },
  ].map((call) => perf.startRpc("local-async", call.cmd, call));
  const again = perf.startRpc("local-async", "pr_status", { cmd: "pr_status", tab: "1", pr: "https://github.com/o/r/pull/1" });
  advance(10);
  for (const done of [...calls, again]) done(true);
  assert.equal(perf.snapshot().dupRpcTotal, 1);
});

test("a click whose frame lands after the window lost focus to a native picker is no sample", () => {
  const { perf, advance, flushFrames, fire, now } = makeHarness();
  perf.install();
  const target = { tagName: "BUTTON", dataset: { action: "pick-folder" } };
  fire("click", { timeStamp: now(), target });
  fire("blur");
  flushFrames(900);
  assert.equal(perf.snapshot().interactions.count, 0);
  assert.equal(perf.snapshot().incidents.length, 0);

  advance(2_000);
  fire("click", { timeStamp: now(), target });
  flushFrames(300);
  assert.equal(perf.snapshot().interactions.count, 1);
  assert.equal(kinds(perf, "interaction").length, 1, "a click that kept the window is still measured");
  perf.destroy();
});

test("a click that moves focus into a page frame inside the app is still measured", () => {
  const { perf, doc, flushFrames, fire, now } = makeHarness();
  perf.install();
  fire("click", { timeStamp: now(), target: { tagName: "BUTTON", dataset: { action: "open-page" } } });
  doc.activeElement = { tagName: "IFRAME" };
  fire("blur");
  flushFrames(300);
  assert.equal(perf.snapshot().interactions.count, 1);
  assert.equal(kinds(perf, "interaction").length, 1);
  perf.destroy();
});

test("a slow event frame is filed under its event kind with the parse and dispatch split in its trail", () => {
  const { perf } = makeHarness();
  perf.recordWsFrame(48_000, 20, 150, "event:usage");
  perf.recordWsFrame(900, 5, 140, "event:tabs");
  const ws = kinds(perf, "ws-frame").reverse();
  assert.deepEqual(JSON.parse(JSON.stringify(ws.map((i) => i.label))), ["ws:event:usage (48000B)", "ws:event:tabs (900B)"]);
  assert.equal(ws[0].trail.at(-1).label, "event:usage 48000B · parse 20ms · dispatch 150ms");
});

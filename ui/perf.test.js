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
  return { perf, env, doc, store, listeners, advance, flushFrames, setContext };
}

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
  const tab1 = perf.startRpc("local-async", "thread", "tab:1");
  const tab2 = perf.startRpc("local-async", "thread", "tab:2");
  const tab1Dup = perf.startRpc("local-async", "thread", "tab:1");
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

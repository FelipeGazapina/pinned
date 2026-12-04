import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
const connectionSrc = read("connection.js");
const hubSrc = read("hub.js");
const sidebarSrc = read("gui-sidebar.js");
const agentsSrc = read("gui-agents.js");
const accountSrc = read("account.js");

const flush = () => new Promise((resolve) => setImmediate(resolve));
// Values built inside the vm carry its prototypes; a JSON round trip makes them comparable here.
const here = (value) => JSON.parse(JSON.stringify(value));
const line = (src, start) => src.slice(src.indexOf(start), src.indexOf("\n", src.indexOf(start)));
const fn = (src, name, async = false) => {
  const head = `${async ? "async " : ""}function ${name}(`;
  const at = src.indexOf(`\n${head}`) + 1;
  return src.slice(at, src.indexOf("\n}\n", at) + 2);
};

const NOW = 1_800_000_000;
const seen = (unix) => `seen ${Math.round((NOW - unix) / 60)} min ago`;
const machine = (name, online, last_seen = NOW - 60) => ({ view: { name, online, last_seen }, tabs: [] });

/** connection.js on its own. */
function connection() {
  const context = { URL };
  vm.createContext(context);
  vm.runInContext(`${connectionSrc}\nObject.assign(globalThis, { offlineMachines, offlineLine, emptyListText, signInProblem, hubUnreachable });`, context);
  return context;
}

test("an offline machine is named with when it was last seen, an online one is not", () => {
  const { offlineMachines, offlineLine } = connection();
  const machines = new Map([
    ["local", machine("This Mac", true, 0)],
    ["a", machine("mini", false)],
    ["b", machine("sweep-node", true)],
    ["c", machine("box", false, 0)],
  ]);
  const away = offlineMachines(machines, { local: "local", threadsSeen: {}, seen, name: (id) => machines.get(id).view.name });
  assert.deepEqual(here(away.map(offlineLine)), ["box offline", "mini offline · seen 1 min ago"]);
});

test("a machine known to have had no threads is not named, one with threads or unknown is", () => {
  const { offlineMachines } = connection();
  const machines = new Map([
    ["empty", machine("empty-box", false)],
    ["busy", machine("busy-box", false)],
    ["new", machine("new-box", false)],
  ]);
  const away = offlineMachines(machines, { local: "local", threadsSeen: { empty: false, busy: true }, seen, name: (id) => machines.get(id).view.name });
  assert.deepEqual(here(away.map((m) => m.name)), ["busy-box", "new-box"]);
});

test("no machine offline, nothing is named, and the empty list says no threads yet", () => {
  const { offlineMachines, emptyListText } = connection();
  const machines = new Map([["local", machine("This Mac", true, 0)], ["a", machine("mini", true)]]);
  assert.deepEqual(here(offlineMachines(machines, { local: "local", threadsSeen: {}, seen, name: () => "mini" })), []);
  assert.equal(emptyListText(false), "No threads yet");
  assert.equal(emptyListText(true), "No threads to show while machines are offline");
});

test("a machine seen online is remembered as having had threads, and closing them on the way out doesn't undo it", () => {
  const stored = [];
  const machines = new Map([["a", machine("mini", true)], ["b", machine("box", true)], ["local", machine("This Mac", true, 0)]]);
  const context = { machines, LOCAL: "local", load: () => null, save: (key, value) => stored.push([key, value]) };
  vm.createContext(context);
  vm.runInContext(`${sidebarSrc.slice(sidebarSrc.indexOf("const threadsSeen"), sidebarSrc.indexOf("/** One line for a machine that is offline"))}\nObject.assign(globalThis, { threadsSeen, noteThreadsSeen });`, context);
  context.noteThreadsSeen("a", 0);
  context.noteThreadsSeen("b", 2);
  context.noteThreadsSeen("local", 3);
  assert.deepEqual(here(context.threadsSeen), { a: false, b: true });
  context.noteThreadsSeen("a", 1);
  context.noteThreadsSeen("b", 0);
  assert.deepEqual(here(context.threadsSeen), { a: true, b: true });
  machines.get("a").view.online = false;
  context.noteThreadsSeen("a", 0);
  assert.deepEqual(here(context.threadsSeen), { a: true, b: true }, "offline changes nothing");
  assert.deepEqual(JSON.parse(stored.at(-1)[1]), { a: true, b: true });
  assert.equal(stored.at(-1)[0], "machine-threads");
});

const element = () => ({
  className: "",
  dataset: {},
  attributes: {},
  innerHTML: "",
  title: "",
  type: "",
  classList: {
    names: new Set(),
    toggle(name, on) {
      this.names[on ? "add" : "delete"](name);
    },
  },
  setAttribute(name, value) {
    this.attributes[name] = String(value);
  },
});

/** The sidebar nav's Orchestrator row on a page whose machines are `entries`, with the rest stubbed. */
function orchestratorNav(entries) {
  const machines = new Map(entries);
  const part = () => ({
    ...element(),
    textContent: "",
    hidden: false,
    style: {},
    parts: {},
    removeAttribute(name) {
      delete this.attributes[name];
    },
    querySelector(selector) {
      return (this.parts[selector] ??= part());
    },
  });
  const rows = {};
  const context = {
    machines,
    LOCAL: "local",
    active: null,
    globalSettings: { name: "Orchestrator" },
    askGlobalSettings() {},
    navCounts: () => ({ needsYou: 0, orchestrator: 0, reviews: 0, usage: null, machinesOnline: 0, machinesTotal: machines.size }),
    shellPage: () => null,
    settingsOpen: () => false,
    navRow: (name) => (rows[name] ??= part()),
    isGlobalOrchestratorTab: () => false,
    machineName: (id) => machines.get(id)?.view.name ?? "machine",
    globalHostMachine: () => [...machines.entries()].find(([, m]) => m.view.online)?.[0] ?? null,
    document: { getElementById: () => part() },
    accountButton: part(),
    bindingLabel: () => null,
  };
  vm.createContext(context);
  vm.runInContext(`${line(sidebarSrc, "const setText")}\n${fn(sidebarSrc, "drawCount")}\n${fn(sidebarSrc, "drawNav")}\ndrawNav();`, context);
  return rows.orchestrator;
}

test("with every machine offline the Orchestrator row stays, disabled, with the machine's name and why", () => {
  const row = orchestratorNav([["a", machine("sweep-node", false)], ["b", machine("sweep-node-2", false)]]);
  assert.equal(row.hidden, false);
  assert.equal(row.attributes["aria-disabled"], "true");
  assert.ok(row.classList.names.has("disabled"));
  assert.equal(row.title, "sweep-node is offline, so the orchestrator can't open");
  assert.equal(row.parts[".host"].textContent, "sweep-node · offline");
  assert.equal(row.parts[".name"].textContent, "Orchestrator");
});

test("with a machine online the Orchestrator row is on it and not disabled", () => {
  const row = orchestratorNav([["a", machine("sweep-node", false)], ["b", machine("sweep-node-2", true)]]);
  assert.ok(!row.classList.names.has("disabled"));
  assert.equal(row.attributes["aria-disabled"], undefined);
  assert.equal(row.title, "");
  assert.equal(row.parts[".host"].textContent, "sweep-node-2");
});

test("a machine that dropped is named in the sidebar by a note with its name and last seen", () => {
  const context = { document: { createElement: element }, esc: (text) => String(text) };
  vm.createContext(context);
  vm.runInContext(`${fn(sidebarSrc, "machineNote")}\nthis.note = machineNote;`, context);
  const note = context.note({ id: "m-1", name: "mini", seen: "seen 1 min ago" });
  assert.equal(note.className, "machine-note");
  assert.equal(note.attributes.role, "status");
  assert.equal(note.innerHTML, `<span class="dot"></span><span class="text"><b>mini</b> offline · seen 1 min ago</span>`);
});

test("with the hub link down a thread on another machine holds its timer and this computer's keeps counting", () => {
  const timer = (remote) => ({ dataset: { since: "1000" }, textContent: "", closest: (selector) => (selector === "[data-remote]" && remote ? {} : null) });
  const here = timer(false);
  const away = timer(true);
  let now = 1600;
  const context = {
    LOCAL: "local",
    nowS: () => now,
    durationLabel: (s) => `${s}s`,
    threadList: { querySelectorAll: () => [here, away] },
    document: { querySelectorAll: () => [] },
  };
  vm.createContext(context);
  vm.runInContext(`let linkDownAt = null;\n${fn(sidebarSrc, "noteHubLink")}\n${line(sidebarSrc, "const clockMs")}\n${fn(sidebarSrc, "tickDurations")}\nObject.assign(globalThis, { noteHubLink, tickDurations, clockMs });`, context);
  context.tickDurations();
  assert.deepEqual([here.textContent, away.textContent], ["600s", "600s"]);
  context.noteHubLink(false);
  now = 1900;
  context.tickDurations();
  assert.deepEqual([here.textContent, away.textContent], ["900s", "600s"], "the remote one held at the moment the link dropped");
  context.noteHubLink(false);
  now = 2000;
  context.tickDurations();
  assert.deepEqual([here.textContent, away.textContent], ["1000s", "600s"], "a second drop report doesn't move it");
  context.noteHubLink(true);
  context.tickDurations();
  assert.deepEqual([here.textContent, away.textContent], ["1000s", "1000s"]);
});

test("the open thread's timer holds at the drop only for a thread on another machine", () => {
  const context = { LOCAL: "local", nowS: () => 1900, Date: { now: () => 1_900_000 } };
  vm.createContext(context);
  vm.runInContext(`let linkDownAt = null;\n${fn(sidebarSrc, "noteHubLink")}\n${line(sidebarSrc, "const clockMs")}\nObject.assign(globalThis, { noteHubLink, clockMs });`, context);
  assert.equal(context.clockMs("mini"), 1_900_000);
  context.nowS = () => 1700;
  context.noteHubLink(false);
  assert.equal(context.clockMs("mini"), 1_700_000, "held at the drop, in ms");
  assert.equal(context.clockMs("local"), 1_900_000, "this computer's thread keeps the real clock");
  context.noteHubLink(true);
  assert.equal(context.clockMs("mini"), 1_900_000);
  assert.match(read("gui-timeline.js"), /ticking\(clockMs\(ticker\.dataset\.machine \|\| active\?\.machine\) - Number\(ticker\.dataset\.since\)\)/);
});

test("a project's running badge is remote only while every running thread is on another machine", () => {
  const context = { LOCAL: "local", phaseOf: (tab) => tab.phase };
  vm.createContext(context);
  vm.runInContext(`${fn(sidebarSrc, "projectRunsAway")}\nObject.assign(globalThis, { projectRunsAway });`, context);
  const local = { machine: "local", phase: "working" };
  const away = { machine: "mini", phase: "working" };
  const done = { machine: "mini", phase: "done" };
  assert.equal(context.projectRunsAway([away, done]), true);
  assert.equal(context.projectRunsAway([local, away]), false);
  assert.equal(context.projectRunsAway([done]), false);
  assert.equal(context.projectRunsAway([away, { machine: "studio", phase: "delegating" }]), true);
});

test("a worker row takes its own machine's clock, and the summary stays live while any worker is on this Mac", () => {
  const context = { LOCAL: "local" };
  vm.createContext(context);
  vm.runInContext(`${fn(agentsSrc, "workerMachine")}\n${fn(agentsSrc, "workersClock")}\nObject.assign(globalThis, { workerMachine, workersClock });`, context);
  const parent = { machine: "mini" };
  const here = { state: "working", tab: { machine: "local" } };
  const away = { state: "working", tab: { machine: "studio" } };
  const agent = { state: "working", tab: null };
  const done = { state: "done", tab: { machine: "local" } };
  assert.equal(context.workerMachine(parent, away), "studio");
  assert.equal(context.workerMachine(parent, agent), "mini", "an agent worker runs inside the thread that shows it");
  assert.equal(context.workersClock(parent, [away, here]), "local");
  assert.equal(context.workersClock(parent, [away, agent]), "studio");
  assert.equal(context.workersClock(parent, [done, agent]), "mini");
  assert.match(agentsSrc, /tickerHtml\(row\.since, workerMachine\(tab, row\)\)/);
  assert.match(agentsSrc, /tickerHtml\(s\.since, workersClock\(tab, all\)\)/);
  assert.match(agentsSrc, /data-machine="\$\{esc\(machine\)\}"/);
});

test("the live states held still and dimmed with the hub link down are those of threads on other machines", () => {
  const css = read("gui-sidebar.css") + read("gui-glyph.css");
  const offline = css.split("\n").filter((rule) => rule.startsWith('body[data-hub="offline"]') && !rule.includes("#reconnect-bar"));
  assert.deepEqual(offline, [
    'body[data-hub="offline"] :is(.thread-row[data-remote] .stamp.status.info, .project-head[data-remote] .state.running, .thread-row[data-remote] .term-run) { opacity: 0.45; }',
    'body[data-hub="offline"] :is(.thread-row[data-remote] .stamp.status.info .i, .thread-row[data-remote] .term-run .i, #thread[data-remote] .shimmer) { animation-play-state: paused; }',
    'body[data-hub="offline"] #thread[data-remote] :is(.work.live, .live-tool) { opacity: 0.45; }',
    'body[data-hub="offline"] #chat-sidebar-toggle .running[data-remote] { opacity: 0.45; }',
    'body[data-hub="offline"] [data-remote] .status-glyph[data-glyph="working"] { opacity: 0.45; animation-play-state: paused; }',
  ]);
  assert.match(read("gui-glyph.css"), /^html\[data-shell="web"\] body\[data-hub="offline"\] \.status-glyph\[data-glyph="working"\],$/m, "the web app, where every thread is remote, dims them all");
});

/** hub.js on sockets the test closes itself. `draws` are the jitter draws in order; waits are what the
 * socket asked setTimeout for between tries, and `retries` their timers. The timer set as a socket is
 * made is that try's deadline, `socket.deadline`. A timer runs only when the test fires it, and not
 * once cleared. `hello` is the app's handler for the hub's hello. */
function app({ draws = [], start = 0, hello } = {}) {
  const sockets = [];
  const waits = [];
  const retries = [];
  const timers = [];
  const reports = [];
  const time = { now: start };
  class WebSocket {
    static OPEN = 1;
    constructor() {
      this.readyState = 1;
      this.sent = [];
      this.closed = false;
      this.deadline = null;
      sockets.push(this);
    }
    send(text) {
      this.sent.push(JSON.parse(text));
    }
    close() {
      this.closed = true;
    }
  }
  const context = {
    WebSocket,
    setTimeout: (run, ms) => {
      const timer = { run, ms, cleared: false, fired: false };
      timers.push(timer);
      const socket = sockets.at(-1);
      if (!socket.deadline) socket.deadline = timer;
      else waits.push(ms), retries.push(timer);
      return timer;
    },
    clearTimeout: (timer) => timer && (timer.cleared = true),
    draw: () => (draws.length ? draws.shift() : 0.5),
    now: () => time.now,
    on: { online: (on) => reports.push(on), ...(hello ? { hello } : {}) },
  };
  vm.createContext(context);
  vm.runInContext(`${hubSrc}\nthis.hub = new Hub("https://hub.example", "login", on, { draw, now });`, context);
  const fire = (timer) => {
    if (!timer || timer.cleared || timer.fired) return;
    timer.fired = true;
    timer.run();
  };
  /** Timers set and neither fired nor cleared. */
  const live = () => timers.filter((t) => !t.cleared && !t.fired);
  const helloFrame = { data: JSON.stringify({ type: "hello", tabs: {} }) };
  const open = () => sockets.at(-1).onmessage(helloFrame);
  const drop = (code) => {
    sockets.at(-1).onclose({ code });
    fire(retries.at(-1));
  };
  return { hub: context.hub, sockets, waits, retries, reports, time, open, drop, fire, live, helloFrame };
}

test("a hub that stays away is retried after 1, 2, 4 … 30 s, and no wait passes 30 s", () => {
  const { drop, waits } = app();
  for (let i = 0; i < 8; i++) drop(1006);
  assert.deepEqual(waits, [1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000]);
});

test("each wait varies by at most 25% either way, from an injected draw, and still never passes 30 s", () => {
  const { drop, waits } = app({ draws: [0, 0.999999, 0, 1, 0, 0.999999, 0.999999, 0.999999] });
  for (let i = 0; i < 8; i++) drop(1006);
  assert.deepEqual(waits, [750, 2500, 3000, 10000, 12000, 30000, 30000, 30000]);
  for (const [i, wait] of waits.entries()) {
    const base = Math.min(1000 * 2 ** i, 30000);
    assert.ok(wait >= base * 0.75 - 1 && wait <= Math.min(base * 1.25 + 1, 30000), `wait ${i} is ${wait}`);
  }
});

test("a connection that stayed up 30 s starts the waits over, one that dropped at once does not", () => {
  const { drop, open, time, waits } = app();
  drop(1006);
  drop(1006);
  assert.deepEqual(waits, [1000, 2000]);
  open();
  time.now += 29_999;
  drop(1006);
  assert.equal(waits.at(-1), 4000, "29.999 s is not stable, the wait keeps growing");
  open();
  time.now += 30_000;
  drop(1006);
  assert.equal(waits.at(-1), 1000, "30 s is stable, back to 1 s");
  drop(1006);
  assert.equal(waits.at(-1), 2000, "and doubling again from there");
});

test("the hub closing with 1001, going away, is retried in about a second even after many misses", () => {
  const { drop, open, waits } = app({ draws: [0.5, 0.5, 0.5, 0.5, 0, 0.999999] });
  for (let i = 0; i < 4; i++) drop(1006);
  assert.deepEqual(waits, [1000, 2000, 4000, 8000]);
  open();
  drop(1001);
  assert.equal(waits.at(-1), 750, "the lowest quick reconnect is 0.75 s");
  open();
  drop(1001);
  assert.equal(waits.at(-1), 1250, "the highest is 1.25 s");
  drop(1006);
  assert.equal(waits.at(-1), 2000, "a plain drop after one starts the climb again");
});

test("the app tells its UI the link is down once per outage, and up when the hub answers", () => {
  const { drop, open, reports } = app();
  drop(1006);
  drop(1006);
  drop(1006);
  assert.deepEqual(reports, [false], "down once, however many tries fail");
  open();
  assert.deepEqual(reports, [false, true]);
  drop(1001);
  assert.deepEqual(reports, [false, true, false]);
});

test("closing the hub on purpose reports no outage and schedules no retry", () => {
  const { hub, sockets, reports, waits } = app();
  hub.close();
  sockets.at(-1).onclose({ code: 1005 });
  assert.deepEqual(reports, []);
  assert.deepEqual(waits, []);
});

test("a refused sign-in is not retried or reported as an outage", () => {
  const { sockets, reports, waits } = app();
  sockets.at(-1).onclose({ code: 1008 });
  assert.deepEqual(reports, []);
  assert.deepEqual(waits, []);
});

test("a try whose socket never opens is given up at 20 s, retried after the next wait, and its socket stays quiet", () => {
  const { hub, sockets, waits, retries, reports, fire, live, helloFrame } = app();
  const first = sockets[0];
  assert.equal(first.deadline.ms, 20000);
  fire(first.deadline);
  assert.equal(first.closed, true, "the socket given up on is closed");
  assert.deepEqual(reports, [false], "down once, without waiting for the socket's own close");
  assert.deepEqual(waits, [1000], "a try the hub never accepted backs off from 1 s");
  assert.equal(sockets.length, 1);
  first.onclose({ code: 1006 });
  first.onopen();
  first.onmessage(helloFrame);
  assert.deepEqual(reports, [false], "a late close, open or hello from it changes nothing");
  assert.deepEqual(first.sent, []);
  assert.equal(hub.online, false);
  assert.deepEqual(waits, [1000], "and schedules nothing");
  assert.equal(live().length, 1, "only the wait before the next try");
  fire(retries[0]);
  assert.equal(sockets.length, 2, "the next try runs after the wait");
  first.onclose({ code: 1006 });
  assert.equal(sockets.length, 2);
  assert.deepEqual(reports, [false]);
  assert.deepEqual(live(), [sockets[1].deadline], "only the new try's deadline is left");
  fire(sockets[1].deadline);
  assert.deepEqual(reports, [false], "a second miss in the same outage is not reported again");
  assert.deepEqual(waits, [1000, 2000]);
});

test("a try that sent its login but heard no hello in 20 s is given up the same way", () => {
  const { sockets, waits, reports, fire } = app();
  const first = sockets[0];
  first.onopen();
  assert.deepEqual(first.sent, [{ type: "auth", token: "login", lock: true }]);
  fire(first.deadline);
  assert.equal(first.closed, true);
  assert.deepEqual(reports, [false]);
  assert.deepEqual(waits, [1000]);
  first.onclose({ code: 1006 });
  assert.deepEqual(reports, [false]);
  assert.deepEqual(waits, [1000]);
});

test("a try the hub accepts in time is not given up when 20 s pass, and one that closes first ends its deadline", () => {
  const { hub, sockets, reports, fire, open, drop } = app();
  sockets[0].onopen();
  open();
  assert.equal(sockets[0].deadline.cleared, true);
  fire(sockets[0].deadline);
  assert.equal(sockets[0].closed, false);
  assert.equal(hub.online, true);
  assert.deepEqual(reports, [true]);
  drop(1006);
  assert.equal(sockets.length, 2);
  sockets[1].onclose({ code: 1006 });
  assert.equal(sockets[1].deadline.cleared, true, "the close ends the try, not the deadline");
});

test("retry now cuts the wait short and keeps the backoff where it was", () => {
  const { hub, sockets, waits, retries, fire } = app();
  sockets[0].onclose({ code: 1006 });
  assert.deepEqual(waits, [1000]);
  hub.retryNow();
  assert.equal(sockets.length, 2, "a new try at once");
  assert.equal(retries[0].cleared, true);
  fire(retries[0]);
  assert.equal(sockets.length, 2, "the wait it cut short starts no second try");
  sockets[1].onclose({ code: 1006 });
  assert.deepEqual(waits, [1000, 2000], "the try after a cut-short 1 s wait waits 2 s");
});

test("retry now does nothing while the link is up, while a try runs, after sign-out or after a refused login", () => {
  const up = app();
  up.open();
  up.hub.retryNow();
  assert.equal(up.sockets.length, 1, "link up");
  assert.deepEqual(up.live(), []);

  const trying = app();
  trying.hub.retryNow();
  assert.equal(trying.sockets.length, 1, "first try running");
  trying.drop(1006);
  trying.hub.retryNow();
  assert.equal(trying.sockets.length, 2, "a retried try running");
  assert.deepEqual(trying.live(), [trying.sockets[1].deadline]);

  const signedOut = app();
  signedOut.sockets[0].onclose({ code: 1006 });
  signedOut.hub.close();
  signedOut.hub.retryNow();
  assert.equal(signedOut.sockets.length, 1, "after sign-out");
  assert.deepEqual(signedOut.live(), []);

  const refused = app();
  refused.sockets[0].onclose({ code: 1008 });
  refused.hub.retryNow();
  assert.equal(refused.sockets.length, 1, "after a refused login");
  assert.deepEqual(refused.waits, []);
  assert.deepEqual(refused.live(), []);
});

test("the UI hears the link is up even when handling the hello throws", () => {
  const { hub, reports, open } = app({
    hello() {
      throw new Error("hello handler broke");
    },
  });
  assert.throws(open, /hello handler broke/);
  assert.equal(hub.online, true);
  assert.deepEqual(reports, [true]);
});

test("the window coming back or the network returning tries the hub at once, set up once at load", () => {
  const main = read("main.js");
  const connect = fn(main, "connectHub");
  assert.ok(!connect.includes("retryNow"), "not once per sign-in");
  assert.ok(main.includes('addEventListener("online", () => hub?.retryNow());'));
  assert.ok(main.includes('addEventListener("focus", () => hub?.retryNow());'));
  assert.ok(main.includes('document.addEventListener("visibilitychange", () => document.hidden || hub?.retryNow());'));
});

test("sign-in says plainly when the hub can't be reached, in each browser's words and the app's", () => {
  const { signInProblem, hubUnreachable } = connection();
  const plain = "Can't reach the hub at hub.example.test. Check your connection and try again.";
  for (const error of [new TypeError("Failed to fetch"), "TypeError: Load failed", "NetworkError when attempting to fetch resource.", "error sending request for url (https://hub.example.test/api/login): error trying to connect: tcp connect error: Connection refused (os error 61)", "operation timed out"]) {
    assert.equal(signInProblem(error, "https://hub.example.test/"), plain, String(error));
    assert.equal(hubUnreachable(error), true);
  }
  assert.equal(signInProblem("TypeError: Failed to fetch", "http://127.0.0.1:1"), "Can't reach the hub at 127.0.0.1:1. Check your connection and try again.");
});

test("sign-in passes the hub's own answers through, such as a wrong password", () => {
  const { signInProblem, hubUnreachable } = connection();
  assert.equal(signInProblem("wrong email or password", "https://hub.example.test"), "wrong email or password");
  assert.equal(hubUnreachable("wrong email or password"), false);
});

/** The web sign-in form, with fetch failing the way `fetch` does when nothing answers. */
function loginPage(fetchFails) {
  const error = { textContent: "" };
  const retry = { hidden: true, onclick: null };
  const fields = { email: { value: "sweep@example.test" }, password: { value: "pw" }, invite: { value: "" } };
  const loginForm = { ...fields, querySelector: (sel) => (sel === ".error" ? error : retry) };
  let calls = 0;
  const context = {
    loginForm,
    URL,
    location: { origin: "https://hub.example.test" },
    fetch: async () => {
      calls++;
      if (fetchFails) throw new TypeError("Failed to fetch");
      return { ok: false, text: async () => JSON.stringify({ error: "wrong email or password" }), statusText: "" };
    },
    save() {},
    connectHub() {},
    document: { body: { dataset: {} } },
    console,
  };
  vm.createContext(context);
  vm.runInContext(`${connectionSrc}\n${fn(accountSrc, "showSignInError")}\n${fn(accountSrc, "loginWeb", true)}\nthis.loginWeb = loginWeb;`, context);
  return { context, error, retry, calls: () => calls };
}

test("web sign-in with the hub down shows the plain sentence and a Retry that tries again", async () => {
  const { context, error, retry, calls } = loginPage(true);
  await context.loginWeb(false);
  assert.equal(error.textContent, "Can't reach the hub at hub.example.test. Check your connection and try again.");
  assert.equal(retry.hidden, false);
  await retry.onclick();
  await flush();
  assert.equal(calls(), 2, "Retry sends the sign-in again");
});

test("web sign-in with a wrong password shows the hub's words and no Retry", async () => {
  const { context, error, retry } = loginPage(false);
  await context.loginWeb(false);
  assert.equal(error.textContent, "wrong email or password");
  assert.equal(retry.hidden, true);
});

function accountPage(state, TAURI = {}) {
  const page = { innerHTML: "", querySelector: () => ({ current: { value: "" }, password: { value: "" } }) };
  const context = {
    URL,
    TAURI,
    COMPUTER: "Mac",
    LOCAL: "local",
    account: { email: "owner@example.test", hub: "https://hub.example.test" },
    machines: new Map([["local", { hubView: { name: "owner-mbp" } }]]),
    document: { body: { dataset: state ? { hub: state } : {} } },
    settingsPage: page,
    esc: (text) => String(text),
    repoInsightHtml: () => "",
    telemetryHtml: () => "",
    notificationsHtml: () => "",
    invitesHtml: () => "",
    bindRepoInsight() {},
    bindTelemetry() {},
    loadInvites() {},
    invitesUi: {},
  };
  vm.createContext(context);
  vm.runInContext(`${connectionSrc}\n${fn(accountSrc, "showAccount")}\nshowAccount();`, context);
  const text = page.innerHTML.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
  return { badge: /<span class="badge"[^>]*>([^<]*)<\/span>/.exec(page.innerHTML)[1], text };
}

test("signed in with the hub out of reach, the Account page names the hub's host instead of Connecting forever", () => {
  const offline = accountPage("offline");
  assert.equal(offline.badge, "Can't reach the hub");
  assert.ok(offline.text.includes("Can't reach the hub at hub.example.test. This Mac keeps working and reconnects once the hub answers."), offline.text);
  assert.ok(accountPage("offline", null).text.includes("Can't reach the hub at hub.example.test. This page reconnects once the hub answers."));
  assert.equal(accountPage(undefined).badge, "Connecting…", "before the socket's first event it is still connecting");
  assert.ok(!accountPage(undefined).text.includes("Can't reach"));
  assert.equal(accountPage("online").badge, "Connected");
  assert.equal(accountPage("refused").badge, "Refused by the hub");
});

test("in the app the reconnect bar says this computer keeps working; the web page keeps its own words", () => {
  const bar = (TAURI) => {
    const el = { textContent: "Reconnecting… showing the last state" };
    const context = { TAURI, COMPUTER: "Mac", document: { getElementById: (id) => (id === "reconnect-bar" ? el : null) } };
    vm.createContext(context);
    vm.runInContext(line(read("main.js"), 'if (TAURI) document.getElementById("reconnect-bar")'), context);
    return el.textContent;
  };
  assert.equal(bar({}), "Can't reach the hub. This Mac keeps working.");
  assert.equal(bar(null), "Reconnecting… showing the last state");
});

test("the reconnect bar and the Retry button are in the page, hidden until their state", () => {
  const html = read("index.html");
  assert.match(html, /<div id="reconnect-bar" role="status">[^<]*<span class="spin"><\/span>Reconnecting… showing the last state<\/div>/);
  assert.match(html, /<button type="button" class="retry" name="retry" hidden>Retry<\/button>/);
  const css = read("gui-sidebar.css");
  assert.match(css, /body\[data-hub="offline"\] #reconnect-bar \{ display: flex; \}/);
});

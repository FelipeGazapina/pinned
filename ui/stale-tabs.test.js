import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const src = readFileSync(new URL("./main.js", import.meta.url), "utf8");

const snapshot = (value) => JSON.parse(JSON.stringify(value));

function runSlice(startAt, endAt, extra = "") {
  const start = src.indexOf(startAt);
  const end = src.indexOf(endAt);
  const context = { console, LOCAL: "local" };
  vm.createContext(context);
  vm.runInContext(`${src.slice(start, end)}\n${extra}`, context);
  return context;
}

function showMachinesContext() {
  const applied = [];
  const refreshed = [];
  const retried = [];
  const asked = [];
  const context = runSlice("function showMachines", "function disconnectHub");
  context.account = { machine_id: "this-mac" };
  context.TAURI = {};
  context.viewListeners = [];
  context.page = "";
  context.machinesUi = { renaming: false };
  context.settingsOpen = () => false;
  context.render = () => {};
  context.hub = { transport: () => ({}) };
  context.machines = new Map([
    ["box", { view: { id: "box", name: "railway", online: true }, tabs: [{ id: "tab-old" }] }],
  ]);
  context.applyTabs = (machine, views) => applied.push({ machine, ids: views.map((view) => view.id) });
  context.applyPushedTabs = context.applyTabs;
  context.refreshTabs = (machine) => {
    refreshed.push(machine);
    return Promise.resolve();
  };
  context.retryUploadImages = () => retried.push("retry");
  context.refreshSyncStopped = (machine) => asked.push(machine);
  return { context, applied, refreshed, retried, asked };
}

function whenListedHarness() {
  const context = runSlice("const tabListed", "async function revealTab");
  context.tabs = [];
  context.asked = [];
  context.applied = [];
  context.keyOf = (machine, id) => `${machine}:${id}`;
  context.tabByKey = (key) => context.tabs.find((tab) => tab.key === key) ?? null;
  context.setTabs = (machine, views) => {
    context.applied.push(views.map((view) => view.id));
    context.tabs = views.map((view) => ({ key: context.keyOf(machine, view.id), view }));
  };
  context.callOn = async (machine, call) => {
    context.asked.push(`${machine}:${call.cmd}`);
    if (call.cmd === "tabs") return [{ id: "tab-1" }];
    return null;
  };
  context.refreshTabs = async (machine) => {
    context.asked.push(`${machine}:refresh`);
    context.setTabs(machine, [{ id: "tab-1" }]);
  };
  context.setTimeout = setTimeout;
  context.clearTimeout = clearTimeout;
  return context;
}

test("a tab push is shown without waiting out the two second fallback", async () => {
  const context = whenListedHarness();
  const waits = [];
  let pendingTimer = null;
  context.setTimeout = (fn, ms) => {
    waits.push(ms);
    pendingTimer = fn;
    return 1;
  };
  context.clearTimeout = () => {
    pendingTimer = null;
  };
  const started = Date.now();
  const pending = context.whenListed("box", "tab-new");
  context.tabs.push({ key: "box:tab-new", view: { id: "tab-new" } });
  context.noteTabs("box");
  await pending;
  assert.ok(Date.now() - started < 500, `the push took ${Date.now() - started} ms`);
  assert.deepEqual(waits, [2000]);
  assert.equal(pendingTimer, null);
  assert.deepEqual(context.asked, []);
  assert.equal(context.tabByKey("box:tab-new").view.id, "tab-new");
});

test("a tab list that never arrives is asked once the fallback fires", async () => {
  const context = whenListedHarness();
  const waits = [];
  let fire = null;
  context.setTimeout = (fn, ms) => {
    waits.push(ms);
    fire = fn;
    return 1;
  };
  context.clearTimeout = () => {};
  const pending = context.whenListed("box", "tab-1");
  assert.deepEqual(context.asked, []);
  assert.deepEqual(waits, [2000]);
  fire();
  await pending;
  assert.deepEqual(context.asked, ["box:refresh"]);
  assert.equal(context.tabByKey("box:tab-1").view.id, "tab-1");
});

test("an already-online machine keeps its tabs when the update has no snapshot", () => {
  const { context, applied, refreshed, asked } = showMachinesContext();
  context.showMachines([{ id: "box", name: "railway", online: true }]);
  assert.deepEqual(snapshot(applied), []);
  assert.deepEqual(snapshot(refreshed), []);
  assert.deepEqual(snapshot(asked), []);
});

test("an already-online machine applies a tab snapshot without asking again", () => {
  const { context, applied, refreshed } = showMachinesContext();
  context.showMachines([{ id: "box", name: "railway", online: true }], { box: [{ id: "tab-new" }] });
  assert.deepEqual(snapshot(applied), [{ machine: "box", ids: ["tab-new"] }]);
  assert.deepEqual(snapshot(refreshed), []);
});

test("this machine asks once whether its sync stopped when the hub first lists it", () => {
  const { context, asked } = showMachinesContext();
  context.machines.set("local", {});
  const list = [
    { id: "this-mac", name: "mac", online: true },
    { id: "box", name: "railway", online: true },
  ];
  context.showMachines(list);
  context.showMachines(list);
  assert.deepEqual(snapshot(asked), ["local"]);
});

test("a machine going offline drops its tabs", () => {
  const { context, applied } = showMachinesContext();
  context.showMachines([{ id: "box", name: "railway", online: false }]);
  assert.deepEqual(snapshot(applied), [{ machine: "box", ids: [] }]);
});

test("a machine that just came online asks for its tabs when the hub sent none", () => {
  const { context, refreshed, retried } = showMachinesContext();
  context.machines.get("box").view.online = false;
  context.showMachines([{ id: "box", name: "railway", online: true }]);
  assert.deepEqual(snapshot(refreshed), ["box"]);
  assert.deepEqual(snapshot(retried), ["retry"]);
});

function startClaudeContext() {
  const context = runSlice("async function startClaude", "async function setBypass");
  context.started = [];
  context.notes = [];
  context.writes = [];
  context.guiOn = () => true;
  context.refit = () => {};
  context.render = () => {};
  context.activate = (tab) => {
    context.activated = tab.key;
  };
  context.showComposerNote = (text, error) => context.notes.push({ text, error });
  context.agentOf = () => "Claude";
  context.startTab = (tab) => context.started.push(tab.view.id);
  context.callOn = async () => {
    throw "no tab tab-old";
  };
  return context;
}

test("a machine that just came online uses the snapshot instead of asking", () => {
  const { context, applied, refreshed, retried, asked } = showMachinesContext();
  context.machines.get("box").view.online = false;
  context.showMachines([{ id: "box", name: "railway", online: true }], { box: [{ id: "tab-new" }] });
  assert.deepEqual(snapshot(applied), [{ machine: "box", ids: ["tab-new"] }]);
  assert.deepEqual(snapshot(refreshed), []);
  assert.deepEqual(snapshot(retried), ["retry"]);
  assert.deepEqual(snapshot(asked), ["box"], "a machine that comes online is asked whether its sync stopped");
});

test("Enter starts the restored session when the old tab id is gone", async () => {
  const context = startClaudeContext();
  const old = { key: "box:tab-old", machine: "box", view: { id: "tab-old", session: "conv-1", running: false }, attached: Promise.resolve(), term: { cols: 80, rows: 24, write() {} } };
  const restored = { key: "box:tab-new", machine: "box", view: { id: "tab-new", session: "conv-1", running: true }, attached: Promise.resolve(), term: { cols: 80, rows: 24, write() {} } };
  context.tabs = [restored];
  await context.startClaude(old);
  assert.deepEqual(snapshot(context.started), []);
  assert.deepEqual(snapshot(context.notes), []);
  assert.equal(context.activated, "box:tab-new");
});

test("Enter says the session ended when the machine has no tab for it", async () => {
  const context = startClaudeContext();
  const old = { key: "box:tab-old", machine: "box", view: { id: "tab-old", session: "conv-1", running: false }, attached: Promise.resolve(), term: { cols: 80, rows: 24, write(text) { context.writes.push(text); } } };
  context.tabs = [];
  await context.startClaude(old);
  assert.deepEqual(snapshot(context.notes), [{ text: "That session ended when the machine restarted. Open it again to continue.", error: true }]);
  assert.deepEqual(snapshot(context.writes), []);
});

test("Enter reports a start error on a tab the machine still has", async () => {
  const context = startClaudeContext();
  const tab = {
    key: "box:tab-old",
    machine: "box",
    view: { id: "tab-old", running: false },
    attached: Promise.resolve(),
    term: { cols: 80, rows: 24, write(text) { context.writes.push(text); } },
  };
  context.tabs = [tab];
  context.guiOn = () => false;
  await context.startClaude(tab);
  assert.equal(context.writes.length, 1);
  assert.match(context.writes[0], /could not start Claude: no tab tab-old/);
});

test("a no-tab error reloads that machine's tabs and is still reported", async () => {
  const context = runSlice("const missingTabId", "const IS_MAC", "globalThis.callOn = callOn;");
  const calls = [];
  context.machines = new Map([["box", { transport: { call: async (call) => { calls.push(call.cmd); throw "no tab tab-9"; } } }]]);
  context.refreshed = [];
  context.refreshTabs = async (machine) => context.refreshed.push(machine);
  await assert.rejects(context.callOn("box", { cmd: "start_claude", tab: "tab-9" }), (error) => error === "no tab tab-9");
  assert.deepEqual(context.refreshed, ["box"]);
  context.refreshed.length = 0;
  await assert.rejects(context.callOn("box", { cmd: "tabs" }), (error) => error === "no tab tab-9");
  assert.deepEqual(context.refreshed, []);
  assert.deepEqual(calls, ["start_claude", "tabs"]);
});

test("an already-online machine keeps its tabs when the snapshot omits that machine", () => {
  const { context, applied, refreshed } = showMachinesContext();
  context.showMachines([{ id: "box", name: "railway", online: true }], {});
  assert.deepEqual(snapshot(applied), []);
  assert.deepEqual(snapshot(refreshed), []);
});

test("Enter on a stale tab activates the restored one and does not start it", async () => {
  const context = runSlice("const starting", "async function setBypass");
  context.calls = [];
  context.notes = [];
  context.guiOn = () => true;
  context.refit = () => {};
  context.render = () => {};
  context.activate = (tab) => {
    context.activated = tab.key;
  };
  context.showComposerNote = (text, error) => context.notes.push({ text, error });
  context.callOn = async (_machine, call) => {
    context.calls.push(call);
    if (call.tab === "tab-old") throw "no tab tab-old";
    return "/work";
  };
  const old = {
    key: "box:tab-old",
    machine: "box",
    view: { id: "tab-old", session: "conv-1", running: false },
    attached: Promise.resolve(),
    term: { cols: 80, rows: 24, write() {} },
  };
  const restored = {
    key: "box:tab-new",
    machine: "box",
    view: { id: "tab-new", session: "conv-1", running: false },
    attached: Promise.resolve(),
    term: { cols: 80, rows: 24, write() {} },
  };
  context.tabs = [restored];
  await context.startTab(old);
  assert.equal(context.activated, "box:tab-new");
  assert.deepEqual(
    context.calls.map((call) => [call.cmd, call.tab]),
    [["start_claude", "tab-old"]],
  );
});

test("overlapping no-tab errors refresh a machine once", async () => {
  const context = runSlice("const missingTabId", "const IS_MAC", "globalThis.callOn = callOn;");
  let release;
  const gate = new Promise((resolve) => {
    release = resolve;
  });
  context.machines = new Map([["box", { transport: { call: async () => { throw "no tab tab-9"; } } }]]);
  context.refreshed = [];
  context.refreshTabs = (machine) => {
    context.refreshed.push(machine);
    return gate;
  };
  const first = context.callOn("box", { cmd: "start_claude", tab: "tab-9" });
  const second = context.callOn("box", { cmd: "write_input", tab: "tab-9", data: "x" });
  const third = context.callOn("box", { cmd: "list_accounts" });
  const settled = Promise.allSettled([first, second, third]);
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.deepEqual(context.refreshed, ["box"]);
  release();
  const results = await settled;
  assert.deepEqual(
    results.map((result) => (result.status === "rejected" ? result.reason : result.value)),
    ["no tab tab-9", "no tab tab-9", "no tab tab-9"],
  );
  assert.deepEqual(context.refreshed, ["box"]);
});

/** setTabs and removeTab as main.js runs them, over tabs with no terminal. */
function tabsContext() {
  const take = (startAt, endAt) => {
    const start = src.indexOf(startAt);
    return src.slice(start, src.indexOf(endAt, start));
  };
  const context = { console, LOCAL: "local", tabs: [], active: null, order: [], unseen: new Set() };
  vm.createContext(context);
  const machine = () => ({ tabs: [], tabPaths: "", transport: { detach() {} } });
  context.machines = new Map([["box", machine()], ["mini", machine()]]);
  context.activate = (tab) => {
    context.active = tab;
  };
  context.addTab = (machine, view) => {
    const tab = { key: `${machine}:${view.id}`, machine, view, sink: {}, term: { dispose() {} }, el: { remove() {} }, button: { remove() {} } };
    context.tabs.push(tab);
    if (!context.active) context.activate(tab);
    return tab;
  };
  context.updateView = (tab, view) => {
    tab.view = view;
  };
  for (const name of ["placeTabs", "refreshProjects", "render", "noteTabs", "renderUnseen"]) context[name] = () => {};
  vm.runInContext(`${take("const keyOf =", "const missingTabId")}\n${take("// Tabs closed here", "const refreshTabs")}\n${take("function removeTab", "function activate")}`, context);
  const list = (machine, views, options) => vm.runInContext("setTabs", context)(machine, views, options);
  list("box", [{ id: "tab-a-1", session: "s1", cwd: "/w" }, { id: "tab-a-2", session: "s2", cwd: "/w" }]);
  list("mini", [{ id: "tab-m-1", session: "s9", cwd: "/w" }, { id: "tab-m-2", session: "s8", cwd: "/w" }]);
  context.activate(context.tabs.find((t) => t.key === "box:tab-a-2"));
  return { context, list, pick: (key) => context.activate(context.tabs.find((t) => t.key === key)) };
}
const restarted = [{ id: "tab-b-1", session: "s1", cwd: "/w" }, { id: "tab-b-2", session: "s2", cwd: "/w" }];

test("the thread on screen when its machine restarts is back on screen under its new tab id", () => {
  const { context, list } = tabsContext();
  list("box", [], { forget: false });
  assert.equal(context.active.key, "mini:tab-m-1", "another thread fills the screen while the machine is away");
  list("box", restarted);
  assert.equal(context.active.key, "box:tab-b-2");
});

test("the thread on screen is back at once when its machine lists it under a new id without going offline", () => {
  const { context, list } = tabsContext();
  list("box", restarted);
  assert.equal(context.active.key, "box:tab-b-2");
});

test("the thread on screen when its machine drops off is back on screen when it reconnects with the same ids", () => {
  const { context, list } = tabsContext();
  list("box", [], { forget: false });
  list("box", [{ id: "tab-a-1", session: "s1", cwd: "/w" }, { id: "tab-a-2", session: "s2", cwd: "/w" }]);
  assert.equal(context.active.key, "box:tab-a-2");
});

test("a thread picked while the machine was away stays on screen when the machine comes back", () => {
  const { context, list, pick } = tabsContext();
  list("box", [], { forget: false });
  pick("mini:tab-m-2");
  list("box", restarted);
  assert.equal(context.active.key, "mini:tab-m-2");
});

test("a thread closed elsewhere does not come back when a later restart lists its session", () => {
  const { context, list } = tabsContext();
  list("box", [{ id: "tab-a-1", session: "s1", cwd: "/w" }]);
  assert.equal(context.active.key, "mini:tab-m-1", "a neighbour fills the screen");
  list("box", [], { forget: false });
  list("box", restarted);
  assert.equal(context.active.key, "mini:tab-m-1");
});

test("a tab list that comes back after a later one does not replace it", async () => {
  const context = runSlice("let tabsAsked", "const tabListed");
  const replies = [];
  const applied = [];
  context.callOn = (machine, call) => new Promise((resolve) => replies.push({ machine, cmd: call.cmd, resolve }));
  context.setTabs = (machine, views) => applied.push({ machine, ids: views.map((view) => view.id) });
  const refresh = vm.runInContext("refreshTabs", context);

  const older = refresh("box");
  const newer = refresh("box");
  const other = refresh("mini");
  assert.deepEqual(replies.map((reply) => `${reply.machine}:${reply.cmd}`), ["box:tabs", "box:tabs", "mini:tabs"]);
  replies[1].resolve([{ id: "tab-1" }]);
  await newer;
  replies[0].resolve([{ id: "tab-1" }, { id: "tab-closed" }]);
  await older;
  replies[2].resolve([{ id: "tab-m" }]);
  await other;

  assert.deepEqual(snapshot(applied), [{ machine: "box", ids: ["tab-1"] }, { machine: "mini", ids: ["tab-m"] }]);
});

test("a tab list asked before a pushed one does not bring back a tab the push closed", async () => {
  const take = (startAt, endAt) => {
    const start = src.indexOf(startAt);
    return src.slice(start, src.indexOf(endAt, start));
  };
  const context = { console, LOCAL: "local", machines: new Map([["box", {}]]) };
  vm.createContext(context);
  vm.runInContext(`${take("let tabsAsked", "const tabListed")}\n${take("function onMachineEvent", "// A page a session here asks")}`, context);
  const replies = [];
  const applied = [];
  context.callOn = (machine, call) => new Promise((resolve) => replies.push({ machine, cmd: call.cmd, resolve }));
  context.setTabs = (machine, views) => applied.push({ machine, ids: views.map((view) => view.id) });

  const older = vm.runInContext("refreshTabs", context)("box");
  vm.runInContext("onMachineEvent", context)("box", { kind: "tabs", tabs: [{ id: "tab-1" }] });
  replies[0].resolve([{ id: "tab-1" }, { id: "tab-closed" }]);
  await older;

  assert.deepEqual(snapshot(applied), [{ machine: "box", ids: ["tab-1"] }]);
});

test("a thread closed while it starts shows no error, as its machine never restarted", async () => {
  const take = (startAt, endAt) => {
    const start = src.indexOf(startAt);
    return src.slice(start, src.indexOf(endAt, start));
  };
  const context = { console, LOCAL: "local", closing: new Set(), notes: [], asked: [] };
  vm.createContext(context);
  vm.runInContext(`${take("const starting", "async function setBypass")}\n${take("function closeTab", "function removeTab")}`, context);
  let refuse;
  context.callOn = (machine, call) => {
    context.asked.push(`${machine}:${call.cmd}`);
    if (call.cmd === "start_claude") return new Promise((_, reject) => (refuse = reject));
    return Promise.resolve(null);
  };
  context.guiOn = () => true;
  context.refit = () => {};
  context.render = () => {};
  context.rememberClosed = () => {};
  context.removeTab = (tab) => context.tabs.splice(context.tabs.indexOf(tab), 1);
  context.showComposerNote = (text, error) => context.notes.push({ text, error });
  context.agentOf = () => "Claude";
  const tab = { key: "box:tab-1", machine: "box", view: { id: "tab-1", session: null, running: false }, attached: Promise.resolve(), term: { cols: 80, rows: 24, write() {} } };
  context.tabs = [tab];

  const started = context.startTab(tab);
  while (!refuse) await new Promise((resolve) => setTimeout(resolve, 1));
  context.closeTab(tab);
  refuse("no tab tab-1");
  await started;

  assert.deepEqual(context.asked, ["box:start_claude", "box:close_tab"]);
  assert.deepEqual(snapshot(context.notes), []);
});

test("a thread closed on another device while it starts shows no error, and one its machine took away does", async () => {
  const take = (startAt, endAt) => {
    const start = src.indexOf(startAt);
    return src.slice(start, src.indexOf(endAt, start));
  };
  const started = async (removal) => {
    const context = { console, LOCAL: "local", notes: [], active: null, lost: null };
    vm.createContext(context);
    vm.runInContext(`${take("const closing", "/** The thread on screen when")}\n${take("const starting", "async function setBypass")}`, context);
    let refuse;
    context.callOn = (_machine, call) => (call.cmd === "start_claude" ? new Promise((_, reject) => (refuse = reject)) : Promise.resolve(null));
    context.machines = new Map([["box", { tabs: [] }]]);
    context.keyOf = (machine, id) => `${machine}:${id}`;
    context.tabByKey = (key) => context.tabs.find((tab) => tab.key === key) ?? null;
    context.removeTab = (tab) => context.tabs.splice(context.tabs.indexOf(tab), 1);
    for (const name of ["updateView", "addTab", "placeTabs", "refreshProjects", "noteTabs", "render", "refit"]) context[name] = () => {};
    context.guiOn = () => true;
    context.showComposerNote = (text, error) => context.notes.push({ text, error });
    context.agentOf = () => "Claude";
    const tab = { key: "box:tab-1", machine: "box", view: { id: "tab-1", session: null, running: false }, attached: Promise.resolve(), term: { cols: 80, rows: 24, write() {} } };
    context.tabs = [tab];

    const starting = context.startTab(tab);
    while (!refuse) await new Promise((resolve) => setTimeout(resolve, 1));
    removal(context);
    refuse("no tab tab-1");
    await starting;
    return snapshot(context.notes);
  };

  assert.deepEqual(await started((context) => context.setTabs("box", [])), []);
  assert.deepEqual(await started((context) => context.setTabs("box", [], { forget: false })), [
    { text: "That session ended when the machine restarted. Open it again to continue.", error: true },
  ]);
});

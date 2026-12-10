import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

function read(name) {
  return readFileSync(new URL(name, import.meta.url), "utf8");
}

function between(src, startAt, endAt) {
  const start = src.indexOf(startAt);
  const end = src.indexOf(endAt, start + startAt.length);
  if (start < 0 || end < 0) throw new Error(`missing slice ${startAt}`);
  return src.slice(start, end);
}

function element() {
  return {
    hidden: true,
    dataset: {},
    innerHTML: "",
    attrs: {},
    style: {},
    setAttribute(name, value) {
      this.attrs[name] = String(value);
    },
    getAttribute(name) {
      return this.attrs[name] ?? null;
    },
    toggleAttribute(name, force) {
      this.attrs[name] = !!force;
    },
    append() {},
    querySelector() {
      return null;
    },
    querySelectorAll() {
      return [];
    },
    addEventListener() {},
  };
}

const tasksTab = element();
const contextMeter = element();
const composerBanners = element();
const threadView = element();
const crumb = element();

const clock = { now: 0, timers: [] };
const listeners = {};
clock.advance = (ms) => {
  clock.now += ms;
  const due = clock.timers.filter((timer) => timer.at <= clock.now).sort((a, b) => a.at - b.at);
  clock.timers = clock.timers.filter((timer) => timer.at > clock.now);
  for (const timer of due) timer.run();
};
clock.next = () => {
  if (!clock.timers.length) throw new Error("clock.next() with no timer set");
  clock.advance(Math.min(...clock.timers.map((timer) => timer.at)) - clock.now);
};

const sandbox = {
  navigator: { userAgent: "Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36" },
  tasksTab,
  contextMeter,
  composerBanners,
  threadView,
  contextCard: { hidden: true },
  approval: { hidden: true },
  composer: { dataset: {} },
  tabs: [],
  active: null,
  machines: new Map([["box", {}]]),
  ui: { sidebarOpen: true },
  performance: { now: () => clock.now },
  setTimeout: (run, ms = 0) => {
    const timer = { at: clock.now + ms, run };
    clock.timers.push(timer);
    return timer;
  },
  clearTimeout: (timer) => (clock.timers = clock.timers.filter((other) => other !== timer)),
  setInterval: () => 0,
  clearInterval() {},
  document: {
    hidden: false,
    activeElement: null,
    body: { dataset: { mode: "gui" }, toggleAttribute() {} },
    addEventListener(type, listener) {
      (listeners[type] ??= []).push(listener);
    },
    getElementById(id) {
      if (id === "context-meter") return contextMeter;
      return element();
    },
    querySelector() {
      return crumb;
    },
  },
  callOn: async () => null,
  APP_LOCALE: "en-US",
};
vm.createContext(sandbox);

const gui = read("./gui.js");
const main = read("./main.js");
const timeline = read("./gui-timeline.js");
const agents = read("./gui-agents.js");
const model = read("./redesign-model.js");
const composer = read("./gui-composer.js");
const chat = read("./global-chat.js");
vm.runInContext(read("./vendor/marked.js"), sandbox);
vm.runInContext(
  `
function threadOf(tab) { return tab.thread; }
function statusOf(tab) { return tab.view.status ?? "idle"; }
function keyOf(machine, id) { return machine + ":" + id; }
function tabByKey(key) { return tabs.find((tab) => tab.key === key) ?? null; }
function modelOf() { return null; }
function modelName(tab) { return tab.model ?? "Default"; }
function highlightLines(lines) { return lines; }
const highlighted = new Map();
function threadKey(tab) { return tab.key; }
function limitBanner() { return null; }
const LOCAL = "local";
function isBoxMachine() { return false; }
const boxInfo = new Map();
function convexBannerFor() { return null; }
function tell() {}
function icon(name, cls = "") { return '<svg data-icon="' + name + '" class="' + cls + '"></svg>'; }
function esc(text) { return String(text ?? "").replace(/[&<>"']/g, (c) => "&#" + c.charCodeAt(0) + ";"); }
function terminalOnly() { return false; }
function renderSidebar() {}
function markThreadSeen() {}
function fetchHistory() {}
function renderTerminalOnly() {}
function renderUnsupported() {}
function watchMenu() {}
function terminalMenu() { return null; }
function terminalDialog() { return null; }
function fetchWorkspace() {}
function noteVisit() {}
function renderPanel() {}
function crumbHtml() { return ""; }
function promptLinkFor() { return null; }
function windowStale() { return false; }
function drawUploadImages() {}
function markClippedTables() {}
function renderDialog() {}
function showScrollEnd() {}
function renderMinimap() {}
function workersKey() { return ""; }
function workersNow(tab) { return workersOf(tab); }
function threadTitle(tab) { return tab.view.title ?? "New thread"; }
function threadState() { return "idle"; }
function pendingAsk() { return null; }
function unixOf(at) { return Date.parse(at) / 1000; }
function lastPrompt() { return null; }
function clockMs() { return clock.now; }
function save() {}
function refit() {}
function focusInput() {}
function refreshBoxInfo() {}
const TAURI = null;
function renderComposer(tab) {
  renderBanners(tab);
  renderTasks(tab);
  renderContext(tab);
}
const threads = new Map();
const finder = { open: false };
const laneGrowth = { observe() {}, disconnect() {} };
let threadAtEnd = true;
const bannerDismissed = new Set();
let restoringBranch = null;
let bannersOpen = false;

${between(gui, "const guiOn", "\n")}
${between(gui, "const POLL_MS", "\n")}
${between(gui, "const THREAD_READ_GAP_MS", "\n")}
${between(gui, "const THREAD_PAGE", "\n")}
${between(gui, "function setMode", "async function fitWindowTo")}
${between(main, "const tilde =", "\n")}
${between(main, "const visibleTimers", "const machines = new Map();")}
${between(timeline, "const PLAN_TOOL", "let uploadImages = null;")}
${between(timeline, "function userHtml", "const DIALOG_KEYS")}
${between(timeline, "const CITATIONS_BLOCK", "const citeButton")}
${agents.slice(agents.indexOf("const agentsOf"))}
${between(model, "const STEP_KINDS", "function needsYouItem")}
${between(chat, "function waitingKindOf", "/** What a thread blocked")}
${between(model, "const GLYPH_LOOKS", "\n")}
${between(model, "const glyphHtml", "\n")}
${between(model, "const runsInBox", "\n")}
${between(model, "const boxMarkHtml", "\n")}
${between(gui, "function hookPhase", "async function fetchWorkspace")}
${between(composer, "let tasksOpen = false;", "tasksTab.addEventListener")}
${between(composer, "function branchBanner", "composerBanners.addEventListener")}
${between(composer, "const formatTokens", "const contextCard")}
${between(gui, "const statusBeforeRender", "const followed =")}
${between(gui, "const followed =", "function stepThread")}
${between(main, "function onMachineEvent", 'listen("machine"')}
`,
  sandbox,
);

function transcript(session = "s") {
  let lines = [{ size: 10, item: { kind: "user", at: "t0", text: "start" }, branch: "main" }];
  return {
    session,
    agents: [],
    partial: 0,
    append(line) {
      lines.push({ size: 10, ...line });
    },
    rewind(keep) {
      lines = lines.slice(0, keep);
    },
    restart(next, first) {
      this.session = next;
      lines = [{ size: 10, ...first }];
    },
    page(from) {
      const whole = lines.reduce((n, line) => n + line.size, 0);
      const reset = from > whole + this.partial;
      const start = reset ? 0 : from;
      let at = 0;
      const delta = [];
      for (const line of lines) {
        if (at >= start) delta.push(line);
        at += line.size;
      }
      const page = {
        session: this.session,
        items: delta.filter((line) => line.item).map((line) => line.item),
        next: start + delta.reduce((n, line) => n + line.size, 0),
        reset,
        agents: this.agents,
      };
      for (const key of ["context", "branch", "todos"]) {
        const last = delta.findLast((line) => line[key]);
        if (last) page[key] = last[key];
      }
      return structuredClone(page);
    },
  };
}

const settle = () => new Promise((resolve) => setImmediate(resolve));

function network(transcripts) {
  const queue = [];
  const watches = [];
  const net = { reads: 0 };
  sandbox.callOn = (_machine, call) => {
    if (call.cmd === "watch_threads") {
      watches.push([...call.tabs].sort());
      return Promise.resolve(null);
    }
    assert.equal(call.cmd, "thread");
    net.reads++;
    const page = transcripts[call.tab].page(call.from);
    return new Promise((resolve) => queue.push(() => resolve(page)));
  };
  return Object.assign(net, {
    queue,
    watches,
    nudge(tab) {
      queue.push(() => sandbox.onThreadEvent("box", { kind: "thread", tab }));
    },
    async deliver(at = 0) {
      const [next] = queue.splice(at, 1);
      next();
      await settle();
    },
    async flush(pick = () => 0) {
      await settle();
      while (queue.length) await this.deliver(pick(queue.length));
    },
    async drain(pick = () => 0) {
      for (;;) {
        await this.flush(pick);
        if (!clock.timers.length) return;
        clock.next();
      }
    },
  });
}

function tabFor(id, status = "working") {
  return {
    key: `box:${id}`,
    machine: "box",
    view: { id, status, cwd: "/repo", message: "" },
    thread: { session: null, next: 0, items: [], loaded: false, history: null, open: new Set(), workspace: { branch: "main" } },
  };
}

function clearScreen() {
  Object.assign(tasksTab, { innerHTML: "", hidden: true, dataset: {} });
  Object.assign(contextMeter, { innerHTML: "", hidden: true, attrs: {}, dataset: {} });
  Object.assign(composerBanners, { innerHTML: "", hidden: true, dataset: {} });
  Object.assign(threadView, { innerHTML: "", dataset: {} });
}

function blocks(html, open) {
  const tag = /^<(\w+)/.exec(open)[1];
  const edges = new RegExp(`<${tag}\\b|</${tag}>`, "g");
  const out = [];
  for (let at = html.indexOf(open); at >= 0; at = html.indexOf(open, at + 1)) {
    let depth = 0;
    for (const edge of html.slice(at).matchAll(edges)) {
      depth += edge[0][1] === "/" ? -1 : 1;
      if (depth) continue;
      out.push(html.slice(at, at + edge.index + edge[0].length));
      break;
    }
  }
  return out;
}

const textOf = (html) => html.replace(/<[^>]*>/g, "").trim();
const LINES = {
  '<div class="body md': textOf,
  '<div class="narration md': textOf,
  '<div class="assistant md': textOf,
  '<details class="tool': (row) => textOf(/<span class="label">.*?<\/span>/s.exec(row)[0]),
};

function inTranscriptOrderThenStale(lines, items) {
  const order = items.map((item) => item.text ?? item.name);
  const rank = (line) => (order.includes(line) ? order.indexOf(line) : order.length);
  return lines.sort((a, b) => rank(a) - rank(b));
}

function painted() {
  const html = threadView.innerHTML;
  const lines = Object.entries(LINES).flatMap(([open, text]) => blocks(html, open).map(text));
  return {
    items: inTranscriptOrderThenStale(lines, sandbox.active.thread.items),
    tasks: tasksTab.hidden ? "" : tasksTab.innerHTML,
    context: contextMeter.hidden ? null : contextMeter.getAttribute("aria-label"),
    branch: composerBanners.innerHTML,
    agents: blocks(html, '<section class="workers"').join(""),
  };
}

async function opened() {
  clearScreen();
  const tab = tabFor("tab-1");
  const s = transcript();
  const net = network({ "tab-1": s });
  sandbox.tabs = [tab];
  sandbox.active = tab;
  sandbox.fetchThread(tab);
  await net.drain();
  assert.deepEqual(painted().items, ["start"]);
  return { tab, s, net };
}

async function poll(tab, net) {
  sandbox.fetchThread(tab);
  await net.drain();
}

async function startUnansweredRead(tab) {
  sandbox.fetchThread(tab);
  clock.next();
  await settle();
}

const text = (body) => ({ kind: "text", at: "t3", text: body });
const todos = { at: "t1", steps: [{ step: "Ship the fix", status: "in_progress" }] };
const spawning = { kind: "tool", at: "t4", id: "toolu_1", name: "spawning" };
const runningAgent = { id: "a1", name: "Look around", state: "running", updated: "t5", steps: [] };
const spawnedAgent = { ...runningAgent, tool: spawning.id };

test("a task list line with no other item repaints the tasks", async () => {
  const { tab, s, net } = await opened();
  s.append({ todos });
  await poll(tab, net);
  assert.match(painted().tasks, /Ship the fix/);
});

test("a usage line with no other item repaints the context ring", async () => {
  const { tab, s, net } = await opened();
  s.append({ context: { tokens: 500000, at: "t2" } });
  await poll(tab, net);
  assert.equal(painted().context, "Context window 50% used");
});

test("a branch line with no other item repaints the branch notice", async () => {
  const { tab, s, net } = await opened();
  s.append({ branch: "feature" });
  await poll(tab, net);
  assert.match(painted().branch, /<code[^>]*>feature<\/code>/);
});

test("an agent that starts with no new line shows its card", async () => {
  const { tab, s, net } = await opened();
  s.agents = [runningAgent];
  await poll(tab, net);
  assert.match(painted().agents, /Look around/);
});

test("an agent with no steps yet shows what it was asked from the spawn brief", async () => {
  const { tab, s, net } = await opened();
  s.append({ item: { kind: "user", at: "t1", text: "fix the login" } });
  s.append({ item: { kind: "tool", at: "t2", id: "toolu_9", name: "Agent", summary: "Fix the login bug", detail: "Trace the session flow in src/auth.ts and prove it with npm test." } });
  s.agents = [{ ...runningAgent, id: "a9", tool: "toolu_9", name: "Fix the login bug", steps: [] }];
  await poll(tab, net);
  const row = () => blocks(threadView.innerHTML, '<div class="worker-row" data-worker="box:tab-1:a9"')[0] ?? "";
  assert.match(textOf(row()), /Fix the login bug\s*Delegated Fix the login bug/);
  assert.doesNotMatch(row(), /Starting|Trace the session flow/);
  tab.thread.open.add("worker:box:tab-1:a9");
  sandbox.renderThread();
  assert.match(row(),/<div class="narration md"><p>Trace the session flow in src\/auth.ts and prove it with npm test.<\/p><\/div>/);
});

test("a task another agent started has its own row under that agent's, with its state and its actions", async () => {
  const { tab, s, net } = await opened();
  s.append({ item: { kind: "tool", at: "t2", id: "toolu_p", name: "mcp__pinned__delegate_task", summary: "Port the updater" } });
  s.agents = [
    { id: "task-1", name: "Port the updater", state: "running", updated: "t5", steps: [] },
    { id: "task-2", parent: "task-1", name: "Port the Windows half", state: "running", updated: "t5", steps: [] },
    { id: "a7", parent: "task-2", name: "Read the installer", state: "done", updated: "t6", steps: [], conversation: null },
  ];
  await poll(tab, net);
  const block = painted().agents;
  assert.match(textOf(blocks(block, '<div class="workers-head"')[0]), /^Workers\s*1 of 3 done\s*2 working$/, "the nested ones count");
  const rows = blocks(block, '<div class="worker-row"').map((r) => /^<div class="worker-row"[^>]*>/.exec(r)[0]);
  assert.deepEqual(rows, [
    '<div class="worker-row" data-worker="box:tab-1:task-1" data-state="working" data-agent="task-1">',
    '<div class="worker-row" data-worker="box:tab-1:task-2" data-state="working" data-agent="task-2" data-depth="1" style="--depth: 1">',
  ]);
  assert.match(block, /<button type="button" class="workers-finished" data-toggle="workers:finished" aria-expanded="false">.*1 finished/, "the finished one folds away");
  tab.thread.open.add("workers:finished");
  sandbox.renderThread();
  assert.match(painted().agents, /<div class="worker-row" data-worker="box:tab-1:a7" data-state="done" data-agent="a7" data-depth="2" style="--depth: 2">/);
  tab.thread.open.add("worker:box:tab-1:task-2");
  sandbox.renderThread();
  const nested = blocks(painted().agents, '<div class="worker-row" data-worker="box:tab-1:task-2"')[0];
  assert.match(nested, /<div class="worker-actions"><button type="button" class="outline danger" data-cancel-task="task-2">Cancel<\/button><\/div>/);
});

test("a Captain's worker threads fill one Workers block after its lead paragraph", async () => {
  const { tab, s, net } = await opened();
  s.append({ item: { kind: "tool", at: "t2", id: "toolu_d", name: "mcp__pinned__delegate_task", summary: "Run the CI" } });
  s.append({ item: { kind: "text", at: "t3", text: "I split this into workers." } });
  const worker = (id, title, status, extra = {}) => ({ ...tabFor(id, status), view: { id, status, cwd: "/repo", message: "", title, role: "worker", spawned_by: "tab-1", opened: Number(id.slice(-1)), ...extra } });
  sandbox.threadState = (w) => ({ working: "working", "needs-input": "needs", done: "done" })[w.view.status];
  sandbox.pendingAsk = (w) => (w.view.status === "needs-input" ? { kind: "approval", command: "git push origin readme-tidy", text: null, choices: [], typed: true } : null);
  const ci = worker("tab-2", "Run the CI on main", "working");
  ci.thread.items = [
    { kind: "tool", at: "t1", id: "toolu_f", name: "Bash", summary: "cargo fmt --check", detail: "cargo fmt --check" },
    { kind: "result", at: "t1", tool: "toolu_f", text: "" },
    { kind: "tool", at: "t2", id: "toolu_t", name: "Bash", summary: "cargo test -p pinned-server", detail: "cargo test -p pinned-server" },
  ];
  sandbox.tabs = [tab, ci, worker("tab-3", "Tidy the README", "needs-input"), worker("tab-4", "Changelog for v0.17.21", "done", { stats: { active_ms: 118000 } })];
  try {
    await poll(tab, net);
    const html = threadView.innerHTML;
    const block = painted().agents;
    assert.ok(html.indexOf("I split this into workers.") < html.indexOf('<section class="workers"'), "the block follows the lead paragraph");
    assert.match(textOf(blocks(block, '<div class="workers-head"')[0]), /^Workers\s*1 of 3 done\s*1 working\s*1 needs you$/);
    const rows = blocks(block, '<div class="worker-row"').map((r) => r.replace(/<[^>]*>/g, " ").replace(/\s+/g, " ").trim());
    assert.deepEqual(rows, ["Run the CI on main Running cargo test -p pinned-server", "Tidy the README Asks to run git push origin readme-tidy Review"], "the done one folds away");
    assert.match(block, /1 finished/);
    assert.match(block, /<button type="button" class="worker-review" data-worker-open="box:tab-3">Review<\/button>/);
    tab.thread.open.add("worker:box:tab-2");
    sandbox.renderThread();
    assert.match(painted().agents, /data-worker-open="box:tab-2">Open thread<\/button><button type="button" class="outline" data-toggle="say:box:tab-2">Send it a message<\/button><button type="button" class="outline danger" data-worker-cancel="box:tab-2">Cancel<\/button>/);
    for (const key of ["worker:box:tab-3", "say:box:tab-3", "say:box:tab-2"]) tab.thread.open.add(key);
    sandbox.renderThread();
    const row = (id) => blocks(painted().agents, `<div class="worker-row" data-worker="box:${id}"`)[0];
    assert.match(row("tab-2"), /<input type="text" class="worker-say" data-worker-say="box:tab-2"/, "a working worker takes a message");
    assert.doesNotMatch(row("tab-3"), /worker-say"/, "a waiting worker's line takes no message");
    assert.match(row("tab-3"), /<div class="worker-say-waiting" role="status"><span>Tidy the README is waiting on you\. A message would answer its ask, so answer it in its thread\.<\/span><button type="button" class="outline" data-worker-open="box:tab-3">Open<\/button><\/div>/);
  } finally {
    sandbox.threadState = () => "idle";
    sandbox.pendingAsk = () => null;
  }
});

test("a Workers block lists only the workers not done, and whose turn is not shown follows the thread", async () => {
  const { tab, s, net } = await opened();
  s.append({ item: { kind: "tool", at: "t2", id: "toolu_d", name: "mcp__pinned__delegate_task", summary: "Read the docs" } });
  s.append({ item: { kind: "text", at: "t3", text: "Three readers are on it." } });
  s.append({ item: { kind: "user", at: "t4", text: "anything else?" } });
  s.append({ item: { kind: "text", at: "t5", text: "Nothing else for now." } });
  const worker = (id, title, status) => ({ ...tabFor(id, status), view: { id, status, cwd: "/repo", message: "", title, role: "worker", spawned_by: "tab-1", opened: Number(id.slice(-1)) } });
  sandbox.threadState = (w) => ({ working: "working", done: "done" })[w.view.status];
  const api = worker("tab-4", "Read the API", "working");
  sandbox.tabs = [tab, worker("tab-2", "Read the README", "done"), worker("tab-3", "Read the SDK", "done"), api];
  const turnWith = (words) => blocks(threadView.innerHTML, '<section class="turn"').filter((x) => x.includes(words));
  const block = (turn) => {
    const workers = blocks(turn, '<section class="workers"')[0];
    return workers ? [textOf(blocks(workers, '<div class="workers-head"')[0]), ...blocks(workers, '<span class="worker-title"').map(textOf)] : null;
  };
  try {
    await poll(tab, net);
    assert.deepEqual(block(turnWith("Three readers are on it.")[0]), ["Workers2 of 3 done1 working", "Read the API"], "the turn that started them lists the one at work and folds the two done");
    assert.equal(block(turnWith("Nothing else for now.")[0]), null);
    tab.thread.limit = 1;
    sandbox.renderThread();
    assert.deepEqual(turnWith("Three readers are on it."), []);
    assert.deepEqual(block(turnWith("Nothing else for now.")[0]), ["Workers2 of 3 done1 working", "Read the API"], "the last turn counts all three workers and lists only the one still at work");
    api.view.status = "done";
    threadView.dataset.key = "";
    sandbox.renderThread();
    assert.equal(painted().agents, "", "with every worker done, no block follows the thread");
    tab.thread.limit = undefined;
    sandbox.renderThread();
    assert.deepEqual(block(turnWith("Three readers are on it.")[0]), ["Workers3 of 3 done"], "their own turn keeps the block, folded");
    tab.thread.open.add("workers:finished");
    sandbox.renderThread();
    assert.deepEqual(block(turnWith("Three readers are on it.")[0]), ["Workers3 of 3 done", "Read the README", "Read the SDK", "Read the API"], "and opens to them");
  } finally {
    sandbox.threadState = () => "idle";
  }
});

test("a prompt of worker notices draws a rule per notice that opens to its words", async () => {
  const { tab, s, net } = await opened();
  s.append({ item: { kind: "user", at: "2026-11-11T21:47:00Z", text: '[pinned] Worker tab-4 "Changelog" finished. Its last message:\n\nWrote CHANGELOG.md.\n[pinned] Delegated task task-1 "Lint" (Claude Code · haiku) finished: failed: exit 1. Call task_status with taskId "task-1".' } });
  await poll(tab, net);
  const rules = blocks(threadView.innerHTML, '<details class="reported"');
  assert.deepEqual(rules.map((r) => textOf(/<summary>[\s\S]*?<\/summary>/.exec(r)[0]).replace(/ · .*/, "")), ["Changelog reported back", "Lint failed"]);
  assert.match(rules[0], /Wrote CHANGELOG\.md\./);
  assert.deepEqual(blocks(threadView.innerHTML, '<div class="bubble"').map(textOf), ["start"]);
});

test("a working turn shows a plain live row with its full latest step", async () => {
  const { tab, s, net } = await opened();
  s.append({ item: { kind: "thinking", at: "t3", text: "Planning the build" } });
  s.append({ item: { kind: "tool", at: "t4", id: "toolu_bash", name: "Bash", summary: "Build the app", detail: "cd app && npm run build" } });
  await poll(tab, net);
  const row = threadView.innerHTML.match(/<button[^>]*class="live-tool"[\s\S]*?<\/button>/)?.[0] ?? "";
  assert.doesNotMatch(row, /agent-card|live-agent|live-head/);
  assert.doesNotMatch(row, />Claude</);
  assert.match(row, /Planning the build[\s\S]*npm run build/);
  assert.doesNotMatch(row, /Running cd/);
});

test("a compacting tab shows Compacting… on its live turn with no /compact prompt, and a message sent meanwhile reads queued", async () => {
  const { tab, s, net } = await opened();
  s.append({ item: { kind: "text", at: "t3", text: "Shipped." } });
  await poll(tab, net);
  assert.doesNotMatch(threadView.innerHTML, /Compacting…/, "no mark, no shimmer");
  tab.view.compacting = true;
  sandbox.renderThread();
  assert.match(threadView.innerHTML, /<span class="shimmer">Compacting…<\/span>/, "the mark shows the shimmer, as /compact does");
  assert.doesNotMatch(threadView.innerHTML, /Working for/, "the compaction's turn does not read as a plain work fold");

  tab.thread.pending = [{ id: "pending:1", text: "keep going", at: Date.now(), state: "sending", sent: true }];
  sandbox.renderThread();
  const row = blocks(threadView.innerHTML, '<section class="pending-turn"')[0] ?? "";
  assert.match(textOf(row), /keep going\s*Queued · the agent is busy/, "a message sent meanwhile waits in the queue");

  tab.view.compacting = false;
  sandbox.renderThread();
  assert.doesNotMatch(threadView.innerHTML, /Compacting…/, "the shimmer goes once the mark is cleared, with the tab still busy");
  assert.match(threadView.innerHTML, /Working for/, "the busy turn reads as it did");
});

test("a rewind that rewrites the last line in place repaints it", async () => {
  const { tab, s, net } = await opened();
  s.append({ item: text("before") });
  await poll(tab, net);
  s.rewind(1);
  s.append({ item: text("after"), size: 5 });
  await poll(tab, net);
  assert.deepEqual(painted().items, ["start", "after"]);
});

test("a nudge reads the new line without waiting for the poll", async () => {
  const { s, net } = await opened();
  s.append({ item: text("visible") });
  net.nudge("tab-1");
  await net.drain();
  assert.deepEqual(painted().items, ["start", "visible"]);
});

test("a nudge reads only a tab the page follows, and nothing while the page is hidden", async () => {
  clearScreen();
  const shown = tabFor("tab-1", "idle");
  const background = tabFor("tab-2", "idle");
  const net = network({ "tab-1": transcript(), "tab-2": transcript() });
  sandbox.tabs = [shown, background];
  sandbox.active = shown;
  net.nudge("tab-2");
  await net.drain();
  assert.equal(net.reads, 0, "a background tab that only the phone follows");
  sandbox.document.hidden = true;
  try {
    net.nudge("tab-1");
    await net.drain();
    assert.equal(net.reads, 0, "the shown tab of a hidden page");
  } finally {
    sandbox.document.hidden = false;
  }
  sandbox.document.body.dataset.mode = "terminal";
  try {
    net.nudge("tab-1");
    await net.drain();
    assert.equal(net.reads, 0, "the shown tab of a page in terminal mode");
  } finally {
    sandbox.document.body.dataset.mode = "gui";
  }
  net.nudge("tab-1");
  await net.drain();
  assert.equal(net.reads, 1, "the shown tab of a visible page");
});

test("a nudge dropped while the page was hidden or in terminal mode is read once the page shows the thread", async () => {
  const { s, net } = await opened();
  try {
    sandbox.document.hidden = true;
    s.append({ item: text("while hidden") });
    net.nudge("tab-1");
    await net.drain();
    sandbox.document.hidden = false;
    for (const listener of listeners.visibilitychange) listener();
    await net.drain();
    assert.deepEqual(painted().items, ["start", "while hidden"], "the page shown again");
    sandbox.document.body.dataset.mode = "terminal";
    s.append({ item: text("in the terminal") });
    net.nudge("tab-1");
    await net.drain();
    sandbox.setMode("gui");
    await net.drain();
    assert.deepEqual(painted().items, ["start", "while hidden", "in the terminal"], "the app view opened again");
  } finally {
    sandbox.document.hidden = false;
    sandbox.document.body.dataset.mode = "gui";
  }
});

test("a thread event from the hub reads the tab and paints the new line", async () => {
  const { s, net } = await opened();
  s.append({ item: text("pushed") });
  sandbox.onMachineEvent("box", { kind: "thread", tab: "tab-1" });
  await net.drain();
  assert.deepEqual(painted().items, ["start", "pushed"]);
});

test("a render watches the shown thread at once, not on the next poll tick", async () => {
  const { net } = await opened();
  sandbox.forgetThreadWatch();
  sandbox.renderGui();
  await settle();
  assert.deepEqual(net.watches, [["tab-1"]]);
});

test("a streaming tab reads at most once per gap, and the first nudge after a pause reads at once", async () => {
  const { s, net } = await opened();
  clock.advance(1000);
  s.append({ item: text("a") });
  net.nudge("tab-1");
  await net.flush();
  assert.deepEqual(painted().items, ["start", "a"], "the first nudge after a pause reads at once");
  for (const body of ["b", "c", "d"]) {
    clock.advance(10);
    s.append({ item: text(body) });
    net.nudge("tab-1");
    await net.flush();
  }
  assert.deepEqual(painted().items, ["start", "a"], "nudges 10 ms apart wait for the gap");
  clock.advance(69);
  await net.flush();
  assert.deepEqual(painted().items, ["start", "a"], "99 ms after the read nothing has been read yet");
  clock.advance(1);
  await net.flush();
  assert.deepEqual(painted().items, ["start", "a", "b", "c", "d"]);
  assert.equal(net.reads, 3, "the open, the first nudge, and one read for the three that followed");
});

test("a nudge during a read reads again, so the new line and its agent card show", async () => {
  const { tab, s, net } = await opened();
  await startUnansweredRead(tab);
  s.append({ item: spawning });
  s.agents = [spawnedAgent];
  net.nudge("tab-1");
  await net.deliver(1);
  await net.drain();
  assert.deepEqual(painted().items, ["start", "spawning"]);
  assert.match(painted().agents, /Look around/);
});

test("a thread off screen keeps only what the sidebar reads once its first read ends, and reads all of it again on screen", async () => {
  clearScreen();
  const kinds = (tab) => Array.from(tab.thread.items, (item) => item.kind);
  const [background, shown] = [tabFor("tab-1", "idle"), tabFor("tab-2", "idle")];
  const quiet = transcript();
  quiet.append({ item: { kind: "tool", at: "t1", id: "toolu_1", name: "Bash", summary: "cargo test", detail: "cargo test" } });
  quiet.append({ item: text("Done.") });
  const net = network({ "tab-1": quiet, "tab-2": transcript() });
  sandbox.tabs = [background, shown];
  sandbox.active = shown;
  sandbox.fetchThread(background);
  sandbox.fetchThread(shown);
  await net.drain();
  assert.deepEqual(kinds(background), ["user", "text"]);
  assert.deepEqual(kinds(shown), ["user"]);
  const reads = net.reads;
  sandbox.active = background;
  sandbox.renderGui();
  await net.drain();
  assert.deepEqual(kinds(background), ["user", "tool", "text"]);
  assert.equal(net.reads, reads + 1, "one read from the start brings the thread back");
});

test("a thread that comes on screen while a read of its newest lines is out still shows all of it", async () => {
  clearScreen();
  const kinds = (tab) => Array.from(tab.thread.items, (item) => item.kind);
  const [background, shown] = [tabFor("tab-1", "idle"), tabFor("tab-2", "idle")];
  const quiet = transcript();
  quiet.append({ item: { kind: "tool", at: "t1", id: "toolu_1", name: "Bash", summary: "cargo test", detail: "cargo test" } });
  quiet.append({ item: text("Done.") });
  const net = network({ "tab-1": quiet, "tab-2": transcript() });
  sandbox.tabs = [background, shown];
  sandbox.active = shown;
  sandbox.fetchThread(background);
  sandbox.fetchThread(shown);
  await net.drain();
  assert.deepEqual(kinds(background), ["user", "text"]);
  quiet.append({ item: text("One more thing.") });
  await startUnansweredRead(background);
  assert.equal(net.queue.length, 1, "the read of the newest lines is out");
  sandbox.active = background;
  sandbox.renderGui();
  await net.drain();
  assert.deepEqual(kinds(background), ["user", "tool", "text", "text"]);
});

test("ten tabs at load read their threads four at a time, the shown tab's first", async () => {
  clearScreen();
  const tabs = Array.from({ length: 10 }, (_, i) => tabFor(`tab-${i}`, "idle"));
  const net = network(Object.fromEntries(tabs.map((tab) => [tab.view.id, transcript()])));
  const read = sandbox.callOn;
  const sent = [];
  let [out, most] = [0, 0];
  sandbox.callOn = (machine, call) => {
    if (call.cmd !== "thread") return read(machine, call);
    sent.push(call.tab);
    most = Math.max(most, ++out);
    return read(machine, call).finally(() => out--);
  };
  sandbox.tabs = tabs;
  sandbox.active = tabs[7];
  sandbox.renderGui();
  await net.drain();
  assert.deepEqual({ first: sent[0], atOnce: most }, { first: "tab-7", atOnce: 4 });
  assert.deepEqual(sent.toSorted(), tabs.map((tab) => tab.view.id).toSorted(), "each thread is read once");
  assert.deepEqual(tabs.map((tab) => tab.thread.items.length), Array(10).fill(1));
});

test("a workspace read asked again goes out once while the same read waits, and once more after it while it is out", async () => {
  const sent = [];
  const held = [];
  const context = {
    navigator: { userAgent: "" },
    active: null,
    guiOn: () => false,
    threadOf: (tab) => tab.thread,
    setTimeout: () => {},
    clearTimeout: () => {},
    callOn: (_machine, call) => {
      sent.push(call.tab);
      return new Promise((resolve) => held.push(() => resolve({ project: "/repo" })));
    },
  };
  vm.createContext(context);
  vm.runInContext(between(gui, "async function fetchThread(", "async function fetchHistory"), context);
  const tabOf = (id) => ({ key: `box:${id}`, machine: "box", view: { id, cwd: "/repo" }, thread: {} });
  const answerAll = async () => {
    while (held.length) {
      held.shift()();
      await settle();
    }
  };
  const asked = tabOf("tab-5");
  // What a checkout or a commit does once it is done.
  const askAgain = () => {
    asked.thread.workspaceFor = null;
    context.fetchWorkspace(asked);
  };
  for (const id of ["tab-1", "tab-2", "tab-3", "tab-4"]) context.fetchWorkspace(tabOf(id));
  askAgain();
  askAgain();
  askAgain();
  await answerAll();
  assert.deepEqual(sent, ["tab-1", "tab-2", "tab-3", "tab-4", "tab-5"]);
  sent.length = 0;
  askAgain();
  askAgain();
  askAgain();
  await answerAll();
  assert.deepEqual(sent, ["tab-5", "tab-5"]);
  assert.deepEqual(asked.thread.workspace, { project: "/repo" });
});

test("reads that never answer give their places up after ten seconds, so the shown tab's read goes out, and their answers still come", async () => {
  const sent = [];
  const hung = [];
  const timers = [];
  let now = 0;
  const context = {
    navigator: { userAgent: "" },
    active: null,
    guiOn: () => false,
    threadOf: (tab) => tab.thread,
    setTimeout: (run, ms) => timers.push({ at: now + ms, run }),
    clearTimeout: () => {},
    callOn: (_machine, call) => {
      sent.push(call.tab);
      if (call.tab === "shown") return Promise.resolve({ project: "/shown" });
      return new Promise((resolve) => hung.push(() => resolve({ project: `/${call.tab}` })));
    },
  };
  vm.createContext(context);
  vm.runInContext(between(gui, "async function fetchThread(", "async function fetchHistory"), context);
  const advance = async (ms) => {
    now += ms;
    for (const timer of timers.filter((t) => t.at <= now)) timer.run();
    await settle();
  };
  const tabOf = (id) => ({ key: `box:${id}`, machine: "box", view: { id, cwd: "/repo" }, thread: {} });
  const others = ["tab-1", "tab-2", "tab-3", "tab-4"].map(tabOf);
  for (const tab of others) context.fetchWorkspace(tab);
  const shown = tabOf("shown");
  context.active = shown;
  context.fetchWorkspace(shown);
  await advance(9_999);
  assert.deepEqual(sent, ["tab-1", "tab-2", "tab-3", "tab-4"]);
  await advance(1);
  assert.deepEqual(sent, ["tab-1", "tab-2", "tab-3", "tab-4", "shown"]);
  assert.deepEqual(shown.thread.workspace, { project: "/shown" });
  hung.shift()();
  await settle();
  assert.deepEqual(others[0].thread.workspace, { project: "/tab-1" }, "the read that took long is still answered");
});

test("the threads of a machine that goes offline are kept until it lists its tabs again, and only those that changed meanwhile are read again", () => {
  const reads = [];
  const watched = [];
  const askedTabs = [];
  const noop = () => {};
  const context = {
    tabs: [],
    active: null,
    account: { machine_id: "me" },
    LOCAL: "local",
    TAURI: null,
    viewListeners: [],
    settingsOpen: () => false,
    keyOf: (machine, id) => `${machine}:${id}`,
    addTab: (machine, view) => context.tabs.push({ key: context.keyOf(machine, view.id), machine, view }),
    removeTab: (tab) => context.tabs.splice(context.tabs.indexOf(tab), 1),
    updateView: (tab, view) => (tab.view = view),
    refreshTabs: (machine) => {
      askedTabs.push(machine);
      return new Promise(noop);
    },
    render: () => context.renderGui(),
    machines: new Map([["box", { view: { id: "box", online: true }, tabs: [] }]]),
    statusBeforeRender: new Map(),
    rendered: new Map(),
    highlighted: new Map(),
    ui: { sidebarOpen: true },
    document: { body: { dataset: {} }, getElementById: () => ({ dataset: {} }) },
    guiOn: () => true,
    statusOf: (tab) => tab.view.status,
    tabByKey: (key) => context.tabs.find((tab) => tab.key === key),
    terminalOnly: () => false,
    screenRead: () => null,
    watchMenu: (tab) => watched.push(tab),
    fetchThread(tab) {
      reads.push(tab.view.id);
      Object.assign(context.threadOf(tab), { loaded: true, items: [{ kind: "user", text: tab.view.id }] });
    },
    ...Object.fromEntries(["terminalMenu", "terminalDialog", "fetchWorkspace", "fetchHistory", "lightenThreads", "markThreadSeen", "noteVisit", "clearPendingGuiDraw", "renderSidebar", "renderThread", "renderPanel", "publishThreadWatch", "placeTabs", "refreshProjects", "noteTabs", "retryUploadImages", "refreshSyncStopped"].map((name) => [name, noop])),
  };
  vm.createContext(context);
  vm.runInContext(
    `${between(gui, "const threads = new Map();", "/** What the page saves")}\nglobalThis.threadOf = threadOf;\nlet lastShown = null;\nlet shownClock = 0;\n${between(gui, "function renderGui()", "const followed =")}\n${between(main, "const closing = new Set();", "const refreshTabs")}\n${between(main, "function showMachines(", "function disconnectHub(")}`,
    context,
  );
  const view = (id, session, last) => ({ id, status: "idle", session, last_message_at: last });
  const kept = () => [...vm.runInContext("threads.keys()", context)].sort();
  context.setTabs("box", [view("tab-1", "s1", 100), view("tab-2", "s2", 200), view("tab-3", "s3", 300)]);
  assert.deepEqual(reads.splice(0), ["tab-1", "tab-2", "tab-3"]);
  context.showMachines([{ id: "box", online: false }]);
  assert.deepEqual(context.tabs, []);
  // The hub tells the machine is back before the machine's tabs come.
  context.showMachines([{ id: "box", online: true }]);
  assert.deepEqual({ askedTabs, tabs: context.tabs, kept: kept() }, { askedTabs: ["box"], tabs: [], kept: ["box:tab-1", "box:tab-2", "box:tab-3"] });
  context.setTabs("box", [view("tab-1", "s1", 100), view("tab-2", "s2", 250), view("tab-4", "s4", 400)]);
  assert.deepEqual(reads, ["tab-2", "tab-4"], "the thread that went on and a new tab are read; the one that did not change is not");
  const [back] = context.tabs;
  assert.deepEqual(context.threadOf(back).items, [{ kind: "user", text: "tab-1" }]);
  assert.ok(watched.includes(back), "the kept thread's new tab has its terminal watched");
  assert.deepEqual(kept(), ["box:tab-1", "box:tab-2", "box:tab-4"], "the thread of a tab the machine no longer lists is dropped");
});

test("what was drawn for a thread is forgotten when another thread comes on screen, and kept while it stays", async () => {
  clearScreen();
  const [first, second] = [tabFor("tab-1", "idle"), tabFor("tab-2", "idle")];
  const net = network({ "tab-1": transcript(), "tab-2": transcript() });
  sandbox.tabs = [first, second];
  sandbox.active = first;
  sandbox.renderGui();
  await net.drain();
  vm.runInContext('rendered.set("# a", "<h1>a</h1>"); highlighted.set("rs:let a", ["let a"]);', sandbox);
  const kept = () => vm.runInContext('[rendered.has("# a"), highlighted.has("rs:let a")].join()', sandbox);
  sandbox.renderGui();
  assert.equal(kept(), "true,true");
  sandbox.active = second;
  sandbox.renderGui();
  await net.drain();
  assert.equal(kept(), "false,false");
});

test("a background tab's agents arrive during its turn and keep it watched after", async () => {
  clearScreen();
  const background = tabFor("tab-1", "working");
  const shown = tabFor("tab-2", "idle");
  const busy = transcript();
  const net = network({ "tab-1": busy, "tab-2": transcript() });
  sandbox.tabs = [background, shown];
  sandbox.active = shown;
  sandbox.fetchThread(background);
  sandbox.fetchThread(shown);
  await net.drain();
  await startUnansweredRead(background);
  busy.append({ item: spawning });
  busy.agents = [spawnedAgent];
  net.nudge("tab-1");
  await net.deliver(1);
  await net.drain();
  background.view.status = "done";
  assert.equal(sandbox.phaseOf(background), "delegating");
  sandbox.forgetThreadWatch();
  sandbox.publishThreadWatch();
  await settle();
  assert.deepEqual(net.watches.at(-1), ["tab-1", "tab-2"]);
  sandbox.active = background;
  sandbox.renderThread();
  assert.match(painted().agents, /Look around/);
});

test("a rewound transcript replaces the lines, the tasks, the branch, and the context ring", async () => {
  const { tab, s, net } = await opened();
  s.append({ item: text("gone"), todos, context: { tokens: 500000, at: "t2" }, branch: "feature" });
  await poll(tab, net);
  assert.equal(painted().context, "Context window 50% used");
  s.rewind(1);
  await poll(tab, net);
  assert.deepEqual(painted(), { items: ["start"], tasks: "", context: null, branch: "", agents: "" });
});

test("a new session longer than the old cursor hides the old context ring", async () => {
  const { tab, s, net } = await opened();
  s.append({ item: text("answer"), context: { tokens: 500000, at: "t2" } });
  await poll(tab, net);
  assert.equal(painted().context, "Context window 50% used");
  s.restart("s2", { item: { kind: "user", at: "t9", text: "fresh" }, size: 50 });
  await poll(tab, net);
  assert.deepEqual(painted().items, ["fresh"]);
  assert.equal(painted().context, null);
});

function random(seed) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function appends(seed) {
  const rand = random(seed);
  const pick = (list) => list[Math.floor(rand() * list.length)];
  const steps = [];
  const count = 1 + Math.floor(rand() * 10);
  for (let i = 1; i <= count; i++) {
    const kind = pick(["item", "todos", "context", "branch", "agents", "partial"]);
    if (kind === "item") steps.push({ item: text(`line ${i}`) });
    if (kind === "todos") steps.push({ todos: { at: `t${i}`, steps: [{ step: `task ${i}`, status: "in_progress" }] } });
    if (kind === "context") steps.push({ context: { tokens: 100000 * (1 + (i % 9)), at: `t${i}` } });
    if (kind === "branch") steps.push({ branch: pick(["main", "feature", "fix"]) });
    if (kind === "agents") steps.push({ agents: [{ ...runningAgent, id: `a${i}`, name: `agent ${i}` }] });
    if (kind === "partial") steps.push({ partial: true, item: text(`slow ${i}`) });
  }
  return { steps, rand };
}

function expected(steps) {
  const last = (key) => steps.findLast((step) => step[key])?.[key];
  const agentsNow = last("agents") ?? [];
  const tasks = last("todos");
  const context = last("context");
  const branch = last("branch") ?? "main";
  return {
    items: ["start", ...steps.filter((step) => step.item).map((step) => step.item.text)],
    tasks: tasks ? new RegExp(`<span class="current">${tasks.steps[0].step}</span>`) : /^$/,
    context: context ? `Context window ${(context.tokens / 1e4).toFixed(0)}% used` : null,
    branch: branch === "main" ? /^$/ : new RegExp(`<code[^>]*>${branch}</code>`),
    agents: agentsNow.map((agent) => agent.name),
  };
}

async function play(seed, how) {
  const { tab, s, net } = await opened();
  const { steps, rand } = appends(seed);
  for (const step of steps) {
    const changes = step.partial
      ? [() => (s.partial = 4), () => ((s.partial = 0), s.append({ item: step.item }))]
      : [() => (step.agents ? (s.agents = step.agents) : s.append(step))];
    for (const change of changes) {
      change();
      if (how === "push") net.nudge("tab-1");
      else if (rand() < 0.4) sandbox.fetchThread(tab);
      const deliveries = Math.floor(rand() * (net.queue.length + 1));
      for (let i = 0; i < deliveries && net.queue.length; i++) await net.deliver(Math.floor(rand() * net.queue.length));
    }
  }
  await net.drain(() => Math.floor(rand() * net.queue.length));
  if (how === "poll") await poll(tab, net);
  return { screen: painted(), steps };
}

test("nudged reads and poll-only reads leave the screen a fresh read shows, for any run of appends", async () => {
  for (let seed = 1; seed <= 300; seed++) {
    const pushed = await play(seed, "push");
    const polled = await play(seed, "poll");
    const want = expected(pushed.steps);
    assert.deepEqual(pushed.screen, polled.screen, `seed ${seed}: nudged and polled screens differ`);
    assert.deepEqual(pushed.screen.items, want.items, `seed ${seed} items`);
    assert.match(pushed.screen.tasks, want.tasks, `seed ${seed} tasks`);
    assert.equal(pushed.screen.context, want.context, `seed ${seed} context`);
    assert.match(pushed.screen.branch, want.branch, `seed ${seed} branch`);
    for (const name of want.agents) assert.match(pushed.screen.agents, new RegExp(name), `seed ${seed} agents`);
  }
});

/** A thread view with layout: 600px on screen, each drawn turn 100px tall, the spacers as tall as
 * their style says, so a scroll puts a known turn at the top. */
function laidOutView() {
  const view = { dataset: {}, clientHeight: 600, html: "", top: 0, firstElementChild: {}, toggleAttribute() {} };
  const parts = () => [...view.html.matchAll(/<div class="spacer" style="height:(\d+)px"><\/div>|<section class="turn" data-turn-id="([^"]+)"/g)];
  const layout = () => {
    let y = 0;
    const turns = [];
    for (const [, spacer, id] of parts()) {
      if (spacer) y += Number(spacer);
      else {
        turns.push({ id, y });
        y += 100;
      }
    }
    return { turns, height: y };
  };
  const turnEl = ({ id, y }) => ({
    dataset: { turnId: id },
    getBoundingClientRect: () => ({ top: y - view.top, bottom: y + 100 - view.top }),
    nextElementSibling: { getBoundingClientRect: () => ({ top: y + 100 - view.top }) },
  });
  Object.defineProperties(view, {
    innerHTML: { get: () => view.html, set: (html) => (view.html = html) },
    scrollHeight: { get: () => layout().height },
    scrollTop: { get: () => view.top, set: (top) => (view.top = Math.max(0, Math.min(top, layout().height - view.clientHeight))) },
  });
  view.getBoundingClientRect = () => ({ top: 0, bottom: 600 });
  view.querySelectorAll = (selector) => (selector === ".lane > .turn" ? layout().turns.map(turnEl) : []);
  view.querySelector = (selector) => {
    if (selector === ".lane > .spacer") return { getBoundingClientRect: () => ({ top: -view.top }) };
    const id = /data-turn-id="([^"]+)"/.exec(selector)?.[1];
    const turn = id && layout().turns.find((t) => t.id === id);
    return turn ? turnEl(turn) : null;
  };
  view.firstOnScreen = () => layout().turns.find(({ y }) => y + 100 > view.top)?.id;
  return view;
}

function longThreadTab(id) {
  const tab = tabFor(id, "idle");
  const items = Array.from({ length: 30 }, (_, i) => [
    { kind: "user", id: `${id}-${i + 1}`, at: `t${i}`, text: `ask ${i + 1}` },
    { kind: "text", at: `t${i}`, text: `answer ${i + 1}` },
  ]).flat();
  Object.assign(tab.thread, { session: `s-${id}`, loaded: true, items, heights: new Map(items.filter((i) => i.kind === "user").map((i) => [i.id, 100])) });
  return tab;
}

test("a thread left scrolled up shows the same turn when the reader comes back to it", () => {
  const plain = sandbox.threadView;
  const view = laidOutView();
  sandbox.threadView = view;
  sandbox.CSS = { escape: (text) => text };
  try {
    const a = longThreadTab("tab-a");
    const b = longThreadTab("tab-b");
    sandbox.tabs = [a, b];
    sandbox.active = a;
    sandbox.renderThread();
    assert.equal(view.firstOnScreen(), "tab-a-25", "a thread opens at its end");
    view.scrollTop = 2050;
    vm.runInContext("threadAtEnd = false", sandbox);
    assert.equal(view.firstOnScreen(), "tab-a-21");
    sandbox.active = b;
    sandbox.renderThread();
    assert.equal(view.firstOnScreen(), "tab-b-25", "another thread opens at its own end");
    sandbox.active = a;
    sandbox.renderThread();
    assert.equal(view.firstOnScreen(), "tab-a-21");
    assert.equal(view.scrollTop, 2050);
  } finally {
    sandbox.threadView = plain;
  }
});

test("a thread left at its end is at its end when the reader comes back, turns that came meanwhile included", () => {
  const plain = sandbox.threadView;
  const view = laidOutView();
  sandbox.threadView = view;
  sandbox.CSS = { escape: (text) => text };
  try {
    const a = longThreadTab("tab-a");
    const b = longThreadTab("tab-b");
    sandbox.tabs = [a, b];
    sandbox.active = a;
    sandbox.renderThread();
    vm.runInContext("threadAtEnd = true", sandbox);
    sandbox.active = b;
    sandbox.renderThread();
    a.thread.items.push({ kind: "user", id: "tab-a-31", at: "t31", text: "ask 31" }, { kind: "text", at: "t31", text: "answer 31" });
    a.thread.heights.set("tab-a-31", 100);
    sandbox.active = a;
    sandbox.renderThread();
    assert.equal(view.firstOnScreen(), "tab-a-26");
    assert.equal(view.scrollTop, view.scrollHeight - view.clientHeight);
  } finally {
    sandbox.threadView = plain;
  }
});

test("a permission prompt on the open thread is read when another tab's screen trips the reader", async () => {
  clearScreen();
  const broken = tabFor("tab-1", "done");
  const asking = tabFor("tab-2", "needs-input");
  asking.view.message = "Claude needs your permission to use Bash";
  const menu = { question: "Bash command\nrm -rf build", options: [{ n: 1, label: "Yes", head: "Yes" }, { n: 2, label: "No", head: "No" }] };
  const read = sandbox.terminalMenu;
  const logged = [];
  sandbox.console = { warn: (...args) => logged.push(args.map(String).join(" ")), error: (...args) => logged.push(args.map(String).join(" ")) };
  sandbox.terminalMenu = (tab) => {
    if (tab === broken) throw new TypeError("Cannot read properties of undefined (reading 'length')");
    return tab === asking ? menu : null;
  };
  const net = network({ "tab-1": transcript(), "tab-2": transcript() });
  sandbox.tabs = [broken, asking];
  sandbox.active = asking;
  try {
    sandbox.renderGui();
    await net.drain();
    sandbox.renderGui();
    assert.equal(asking.menu, menu);
    assert.equal(sandbox.phaseOf(asking), "asking");
    assert.equal(broken.menu, null);
    assert.deepEqual(painted().items, ["start"]);
    assert.equal(logged.length, 1, "each tab's trip is logged once");
    assert.match(logged[0], /box:tab-1/);
  } finally {
    sandbox.terminalMenu = read;
    delete sandbox.console;
  }
});

/** A machine holding a transcript of `count` turns, a prompt and a reply each, that answers a
 * `thread` read with a limit as a newer pinned does: whole turns back from `before` or the end. */
function pagedMachine(count) {
  const turns = Array.from({ length: count }, (_, i) => [
    { kind: "user", id: `p-${i + 1}`, at: `t${i}`, text: `ask ${i + 1}` },
    { kind: "text", at: `t${i}`, text: `answer ${i + 1}` },
  ]);
  const machine = { calls: [], pending: [] };
  machine.grow = (n) => {
    for (let i = 0; i < n; i++) turns.push([{ kind: "user", id: `p-${turns.length + 1}`, at: "t", text: `ask ${turns.length + 1}` }, { kind: "text", at: "t", text: `answer ${turns.length + 1}` }]);
  };
  sandbox.callOn = (_machine, call) => {
    if (call.cmd !== "thread") return Promise.resolve(null);
    machine.calls.push(call);
    let page;
    if (call.limit) {
      const end = call.before ?? turns.length;
      let start = end;
      while (start > 0 && (end - start) * 2 < call.limit) start--;
      page = { items: turns.slice(start, end).flat(), next: end, start };
    } else page = { items: turns.slice(call.from).flat(), next: turns.length };
    const answer = structuredClone({ session: "s-paged", reset: false, agents: [], ...page });
    return new Promise((resolve) => machine.pending.push(() => resolve(answer)));
  };
  machine.answer = async () => {
    while (machine.pending.length) machine.pending.shift()();
    await settle();
  };
  return machine;
}

test("a long thread opens on its newest page, reads the page before it as the reader scrolls up keeping the turn on screen, and ends at the start", async () => {
  const plain = sandbox.threadView;
  const view = laidOutView();
  sandbox.threadView = view;
  sandbox.CSS = { escape: (text) => text };
  try {
    const PAGE = vm.runInContext("THREAD_PAGE", sandbox);
    const total = PAGE + 10;
    const machine = pagedMachine(total);
    const tab = tabFor("tab-paged", "idle");
    sandbox.tabs = [tab];
    sandbox.active = tab;
    sandbox.fetchThread(tab);
    await machine.answer();
    const t = tab.thread;
    assert.deepEqual(machine.calls.map((c) => [c.from, c.limit, c.before]), [[0, PAGE, undefined]], "it asks for the newest page only");
    assert.equal(t.items.length, PAGE, "and holds that page");
    assert.equal(t.items[0].text, `ask ${total - PAGE / 2 + 1}`);
    assert.equal(t.start, total - PAGE / 2);
    assert.equal(view.firstOnScreen(), `p-${total - 5}`, "it opens at the latest turn");

    // The reader scrolls up: the turns held come in first, then the page before them is read.
    vm.runInContext("threadAtEnd = false", sandbox);
    const scrollUp = () => {
      view.scrollTop = 0;
      // As the scroll handler does: the turns now in view are drawn (the harness's windowStale says
      // no, so the drawn window is dropped), then the earlier ones asked for.
      view.dataset.content = "";
      sandbox.renderThread();
      const anchor = view.firstOnScreen();
      if (view.scrollTop < view.clientHeight) sandbox.readEarlier();
      return anchor;
    };
    for (let i = 0; i < 10 && machine.calls.length === 1; i++) {
      const anchor = scrollUp();
      assert.equal(view.firstOnScreen(), anchor, "turns drawn above keep the turn on screen");
    }
    assert.deepEqual(machine.calls.slice(1).map((c) => [c.limit, c.before]), [[PAGE, total - PAGE / 2]], "one page, the one before those held");
    assert.match(view.innerHTML, /class="older loading"[^]*Loading earlier messages/, "the top shows the page loading");
    const anchor = view.firstOnScreen();
    const before = t.items.length;
    // A turn arrives while the older page is out.
    machine.grow(1);
    sandbox.fetchThread(tab);
    await settle();
    while (clock.timers.length) clock.next();
    await settle();
    await machine.answer();
    assert.equal(view.firstOnScreen(), anchor, "the page put in front keeps the turn on screen");
    assert.equal(t.items.length, before + PAGE + 2, "the older page and the new turn, each once");
    assert.equal(t.items.at(-2).text, `ask ${total + 1}`);
    assert.equal(t.start, 10);
    assert.doesNotMatch(view.innerHTML, /Loading earlier messages/);

    for (let i = 0; i < 20 && t.start > 0; i++) {
      scrollUp();
      await machine.answer();
    }
    assert.equal(t.start, 0);
    assert.deepEqual([...t.items.filter((i) => i.kind === "user").map((i) => i.text)], Array.from({ length: total + 1 }, (_, i) => `ask ${i + 1}`), "every turn once, in order");
    for (let i = 0; i < 20 && !/Start of conversation/.test(view.innerHTML); i++) scrollUp();
    assert.match(view.innerHTML, /class="older start">Start of conversation/, "the top says the conversation starts there");
    assert.equal(machine.calls.length, 4, "no read past the start");
  } finally {
    vm.runInContext("threadAtEnd = true", sandbox);
    sandbox.threadView = plain;
  }
});

test("a thread from a machine that ignores the limit holds all of it and reads no page back", async () => {
  const machine = pagedMachine(5);
  const call = sandbox.callOn;
  sandbox.callOn = (m, c) => call(m, { ...c, limit: undefined });
  const tab = tabFor("tab-old", "idle");
  sandbox.tabs = [tab];
  sandbox.active = tab;
  sandbox.fetchThread(tab);
  await machine.answer();
  assert.equal(tab.thread.items.length, 10);
  assert.equal(tab.thread.start, 0);
  await sandbox.fetchOlder(tab);
  assert.equal(machine.calls.length, 1);
  assert.doesNotMatch(threadView.innerHTML, /Start of conversation|earlier messages/);
});

test("a sent message the transcript has not written yet is drawn after the turns, in an empty thread too, and goes once it is written", async () => {
  const { tab, s, net } = await opened();
  tab.thread.pending = [{ id: "pending:1", text: "rename the helper", at: Date.now(), state: "sending", sent: true }];
  sandbox.renderThread();
  const row = () => blocks(threadView.innerHTML, '<section class="pending-turn"')[0] ?? "";
  assert.match(textOf(row()), /rename the helper\s*Queued · the agent is busy/, "the tab is working");
  assert.ok(threadView.innerHTML.indexOf('<section class="turn"') < threadView.innerHTML.indexOf('<section class="pending-turn"'), "after the turns");
  s.append({ item: { kind: "user", at: "t1", text: "rename the helper" } });
  await poll(tab, net);
  assert.equal(row(), "");
  assert.deepEqual(painted().items, ["start", "rename the helper"]);

  clearScreen();
  const empty = tabFor("tab-2", "idle");
  empty.thread = { ...empty.thread, loaded: true, session: "s", pending: [{ id: "pending:2", text: "first words", at: Date.now(), state: "unconfirmed", sent: false }] };
  sandbox.tabs = [empty];
  sandbox.active = empty;
  sandbox.renderThread();
  assert.doesNotMatch(threadView.innerHTML, /Send a message to start the conversation/);
  assert.match(textOf(row()), /first words\s*Could not confirm it was delivered\. Check the session before sending again\.\s*Send again/);
});

test("a Captain thread draws the pending row as a plain thread does", async () => {
  clearScreen();
  const captain = tabFor("tab-9", "idle");
  captain.view.role = "orchestrator";
  captain.thread = { ...captain.thread, loaded: true, session: "s", pending: [{ id: "pending:3", text: "check the board", at: Date.now(), state: "sending", sent: false }] };
  sandbox.tabs = [captain];
  sandbox.active = captain;
  sandbox.renderThread();
  assert.match(textOf(blocks(threadView.innerHTML, '<section class="pending-turn"')[0]), /check the board\s*Sending…/);
});

test("a delivered message an idle thread still lacks after 30 s is drawn as stale, with Send again", async () => {
  clearScreen();
  const idle = tabFor("tab-8", "idle");
  idle.thread = { ...idle.thread, loaded: true, session: "s", pending: [{ id: "pending:4", text: "bump the version", at: Date.now() - 40_000, state: "sending", sent: true, sentAt: Date.now() - 40_000 }] };
  sandbox.tabs = [idle];
  sandbox.active = idle;
  sandbox.renderThread();
  assert.match(textOf(blocks(threadView.innerHTML, '<section class="pending-turn"')[0]), /bump the version\s*Sent · not in the session yet\s*Send again/);
  idle.thread.pending[0].sentAt = Date.now();
  sandbox.renderThread();
  assert.match(textOf(blocks(threadView.innerHTML, '<section class="pending-turn"')[0]), /bump the version\s*Sending…/, "the render key carries the stale state both ways");
});

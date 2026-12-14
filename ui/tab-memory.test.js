import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const source = (file) => readFileSync(new URL(`./${file}`, import.meta.url), "utf8");
const slice = (src, from, to) => src.slice(src.indexOf(from), src.indexOf(to, src.indexOf(from)));

/** A stand-in for xterm's Terminal: what was written, its options, and whether it has elements. */
function fakeTerm(modes = {}) {
  return {
    written: [],
    resets: 0,
    element: null,
    cols: 80,
    rows: 24,
    options: { scrollback: 0 },
    buffer: { active: { type: modes.alternate ? "alternate" : "normal" } },
    modes: { applicationCursorKeysMode: false, applicationKeypadMode: false, bracketedPasteMode: false, sendFocusMode: false, mouseTrackingMode: "none", ...modes },
    write(data) {
      this.written.push(typeof data === "string" ? data : [...data]);
    },
    reset() {
      this.resets++;
      this.written.push("reset");
    },
    loadAddon() {},
    open(el) {
      this.element = { parent: el, remove() {} };
    },
    resize(cols, rows) {
      Object.assign(this, { cols, rows });
    },
    paste(text) {
      this.written.push(`pasted:${text}`);
    },
  };
}

/** main.js's terminal plumbing over fake terminals and a transport that records its calls. */
function terminals({ gui = true, drawer = "closed" } = {}) {
  const main = source("main.js");
  const calls = [];
  const typed = [];
  const state = { tabs: [], active: null, gui, drawer };
  const transport = {
    sinks: new Map(),
    attach(tab, sink) {
      calls.push(`attach ${tab}`);
      this.sinks.set(tab, sink);
    },
    async detach(tab) {
      calls.push(`detach ${tab}`);
    },
  };
  const sandbox = {
    calls,
    typed,
    console,
    machines: new Map([["m", { transport }]]),
    guiOn: () => state.gui,
    callOn: (machine, call) => (calls.push(`${call.cmd} ${call.cols}x${call.rows}`), Promise.resolve()),
    Terminal: function () {
      return fakeTerm();
    },
    FitAddon: { FitAddon: function () {
      return { proposeDimensions: () => ({ cols: 120, rows: 40 }), fit() {} };
    } },
  };
  sandbox.Terminal.prototype = {};
  Object.defineProperty(sandbox, "document", { get: () => ({ body: { dataset: { view: "expanded", drawer: state.drawer } }, documentElement: { dataset: {}, style: { cssText: "" } }, getElementById: () => ({}) }) });
  Object.defineProperty(sandbox, "tabs", { get: () => state.tabs });
  Object.defineProperty(sandbox, "active", { get: () => state.active });
  vm.createContext(sandbox);
  vm.runInContext(
    `${slice(main, "function newTerminal()", "function addTab(")}
     ${slice(main, "const TERMINAL_PIECE", "function typeInto(")}
     function typeInto(tab, data) { typed.push(data); }
     ${slice(main, "let ruler = null;", "function render()")}
     ${slice(main, "function pasteInto(", "// Claude Code attaches")}`,
    sandbox,
  );
  const tab = (id) => {
    const made = { machine: "m", view: { id, running: true }, term: fakeTerm(), fit: { proposeDimensions: () => ({ cols: 100, rows: 30 }), fit() {} }, el: { hidden: false, append() {} }, sink: null, attached: Promise.resolve() };
    state.tabs.push(made);
    sandbox.attachTerm(made);
    return made;
  };
  return { sandbox, state, calls, typed, transport, tab };
}

test("a terminal is fed its session's output a few kilobytes at a time", () => {
  const { sandbox } = terminals();
  const term = fakeTerm();
  sandbox.feed(term, Uint8Array.from({ length: 10000 }, (_, i) => i % 251));
  assert.deepEqual(term.written.map((piece) => piece.length), [4096, 4096, 1808]);
  assert.deepEqual(term.written.flat(), Array.from({ length: 10000 }, (_, i) => i % 251));
});

test("a tab's terminal off screen has no elements and no history, and its session still gets the size the terminal view would give it", async () => {
  const { sandbox, state, calls, tab } = terminals({ gui: true, drawer: "closed" });
  const a = tab("a");
  state.active = a;
  await a.attached;
  sandbox.refit(a);
  assert.equal(a.term.element, null);
  assert.equal(a.term.options.scrollback, 0);
  assert.deepEqual([a.term.cols, a.term.rows], [120, 40]);
  assert.deepEqual(calls, ["attach a", "resize_pty 120x40"]);
});

test("the app view measures the terminal's size once for the tabs it shows at one window size, and again when the window resizes", async () => {
  const { sandbox, state, tab } = terminals({ gui: true, drawer: "closed" });
  const size = { cols: 120, rows: 40 };
  let measures = 0;
  sandbox.FitAddon = { FitAddon: function () {
    return { proposeDimensions: () => (measures++, { ...size }), fit() {} };
  } };
  let resized;
  sandbox.terms = {};
  sandbox.ResizeObserver = function (callback) {
    resized = callback;
    return { observe() {} };
  };
  vm.runInContext(`${slice(source("main.js"), "new ResizeObserver(() =>", ".observe(terms);")}.observe(terms);`, sandbox);
  const a = tab("a");
  const b = tab("b");
  await Promise.all([a.attached, b.attached]);
  state.active = a;
  sandbox.refit(a);
  state.active = b;
  sandbox.refit(b);
  assert.equal(measures, 1);
  assert.deepEqual([b.term.cols, b.term.rows], [120, 40]);
  Object.assign(size, { cols: 90, rows: 30 });
  resized();
  assert.equal(measures, 2);
  assert.deepEqual([b.term.cols, b.term.rows], [90, 30]);
  state.active = a;
  sandbox.refit(a);
  assert.equal(measures, 2);
  assert.deepEqual([a.term.cols, a.term.rows], [90, 30]);
  sandbox.terminalLook = () => ({ fontFamily: "Menlo", fontSize: 14 });
  Object.assign(size, { cols: 80, rows: 26 });
  sandbox.refit(a);
  assert.equal(measures, 3, "a new terminal font measures again");
  assert.deepEqual([a.term.cols, a.term.rows], [80, 26]);
});
test("a terminal that comes on screen gets its elements and its history replayed, with the modes its session had set", async () => {
  const { sandbox, state, calls, transport, tab } = terminals({ gui: false });
  const a = tab("a");
  await a.attached;
  Object.assign(a.term.modes, { bracketedPasteMode: true, applicationCursorKeysMode: true, mouseTrackingMode: "vt200" });
  state.active = a;
  sandbox.refit(a);
  await a.attached;
  assert.equal(a.term.element.parent, a.el);
  assert.equal(a.term.options.scrollback, 1000);
  assert.deepEqual(calls, ["attach a", "resize_pty 80x24", "detach a", "attach a"]);
  assert.deepEqual(a.term.written, ["reset", "\x1b[?1h\x1b[?66l\x1b[?2004h\x1b[?1004l\x1b[?1000h"]);
  transport.sinks.get("a").write(Uint8Array.of(104, 105));
  assert.deepEqual(a.term.written.at(-1), [104, 105]);
});

test("output an earlier attach still delivers does not land in the terminal twice", async () => {
  const { sandbox, state, transport, tab } = terminals({ gui: false });
  const a = tab("a");
  await a.attached;
  const first = transport.sinks.get("a");
  state.active = a;
  sandbox.refit(a);
  await a.attached;
  first.write(Uint8Array.of(1, 2, 3));
  assert.deepEqual(a.term.written, ["reset", "\x1b[?1l\x1b[?66l\x1b[?2004l\x1b[?1004l"]);
});

test("the line that says how to restart an exited session goes back under the replay", async () => {
  const { sandbox, state, transport, tab } = terminals({ gui: false });
  const a = tab("a");
  await a.attached;
  a.exitNote = "[claude exited, press Enter to restart]";
  state.active = a;
  sandbox.refit(a);
  await a.attached;
  const sink = transport.sinks.get("a");
  sink.write(Uint8Array.of(7));
  sink.write(Uint8Array.of(8));
  assert.deepEqual(a.term.written.slice(2), [[7], "[claude exited, press Enter to restart]", [8]]);
});

test("the three terminals shown last keep their history, and one shown before them gives it up", async () => {
  const { sandbox, state, calls, tab } = terminals({ gui: false });
  const shown = ["a", "b", "c", "d"].map(tab);
  for (const each of shown) {
    for (const other of shown) other.el.hidden = other !== each;
    state.active = each;
    sandbox.refit(each);
    await each.attached;
  }
  assert.deepEqual(shown.map((t) => t.term.options.scrollback), [0, 1000, 1000, 1000]);
  const replays = () => calls.filter((call) => call.startsWith("detach")).length;
  const before = replays();
  for (const other of shown) other.el.hidden = other !== shown[2];
  state.active = shown[2];
  sandbox.refit(shown[2]);
  await shown[2].attached;
  assert.equal(replays(), before, "a terminal that still has its history is not replayed again");
  for (const other of shown) other.el.hidden = other !== shown[0];
  state.active = shown[0];
  sandbox.refit(shown[0]);
  assert.deepEqual(shown.map((t) => t.term.options.scrollback), [1000, 0, 1000, 1000]);
});

/** Two tabs whose terminals fit `screen`, and a way to put one of them on screen. Their machine
 * reports the size a resize gave each tab's pty, as its tab list does, unless it is too old to. */
async function twoTabsOn(screen, { reports = true } = {}) {
  const made = terminals({ gui: false });
  const [a, b] = ["a", "b"].map(made.tab);
  for (const t of [a, b]) t.fit = { proposeDimensions: () => ({ ...screen }), fit: () => t.term.resize(screen.cols, screen.rows) };
  const machine = { takes: true, reports };
  made.sandbox.callOn = (_, call) => {
    made.calls.push(`${call.cmd} ${call.cols}x${call.rows}`);
    if (!machine.takes) return Promise.reject("the hub is down");
    const t = [a, b].find((t) => t.view.id === call.tab);
    if (machine.reports) t.view = { ...t.view, pty_size: { cols: call.cols, rows: call.rows } };
    return Promise.resolve();
  };
  const show = async (t) => {
    for (const other of [a, b]) other.el.hidden = other !== t;
    made.state.active = t;
    made.sandbox.refit(t);
    await t.attached;
  };
  await show(a);
  await show(b);
  return { ...made, a, b, machine, show, resizes: () => made.calls.filter((call) => call.startsWith("resize_pty")) };
}

test("a tab shown again at the size its machine reports for its session sends its machine no resize", async () => {
  const { a, b, show, resizes, transport } = await twoTabsOn({ cols: 100, rows: 30 });
  transport.sinks.get("a").write(Uint8Array.of(27, 91, 72));
  await show(a);
  await show(b);
  await show(a);
  assert.deepEqual(resizes(), ["resize_pty 100x30", "resize_pty 100x30"]);
});

test("a tab shown again at another size sends its machine the new size", async () => {
  const screen = { cols: 100, rows: 30 };
  const { a, b, show, resizes } = await twoTabsOn(screen);
  await show(a);
  Object.assign(screen, { cols: 140, rows: 45 });
  await show(b);
  assert.deepEqual(resizes(), ["resize_pty 100x30", "resize_pty 100x30", "resize_pty 140x45"]);
});

test("a tab another device resized, whose session wrote nothing since, gets this screen's size again when shown", async () => {
  const { a, show, resizes } = await twoTabsOn({ cols: 100, rows: 30 });
  a.view = { ...a.view, pty_size: { cols: 100, rows: 45 } };
  await show(a);
  assert.deepEqual(resizes(), ["resize_pty 100x30", "resize_pty 100x30", "resize_pty 100x30"]);
});

test("a machine that reports no size for its tabs gets the size each time a tab is shown", async () => {
  const { a, b, show, resizes } = await twoTabsOn({ cols: 100, rows: 30 }, { reports: false });
  await show(a);
  await show(b);
  assert.deepEqual(resizes(), ["resize_pty 100x30", "resize_pty 100x30", "resize_pty 100x30", "resize_pty 100x30"]);
});

test("a resize its machine did not take is sent again the next time the tab is shown", async () => {
  const { a, b, machine, show, resizes } = await twoTabsOn({ cols: 100, rows: 30 });
  a.view = { ...a.view, pty_size: { cols: 100, rows: 45 } };
  machine.takes = false;
  await show(a);
  await new Promise((done) => setImmediate(done));
  machine.takes = true;
  await show(b);
  await show(a);
  assert.deepEqual(resizes(), ["resize_pty 100x30", "resize_pty 100x30", "resize_pty 100x30", "resize_pty 100x30"]);
});

test("a stopped tab gets no resize, and gets this screen's size once it runs", async () => {
  const { a, b, show, resizes } = await twoTabsOn({ cols: 100, rows: 30 });
  a.view = { ...a.view, running: false, pty_size: { cols: 100, rows: 45 } };
  await show(a);
  assert.deepEqual(resizes(), ["resize_pty 100x30", "resize_pty 100x30"]);
  await show(b);
  a.view = { ...a.view, running: true };
  await show(a);
  assert.deepEqual(resizes(), ["resize_pty 100x30", "resize_pty 100x30", "resize_pty 100x30"]);
});

test("a resize out and back before the machine reports the first size still tells the pty the final size", async () => {
  const screen = { cols: 100, rows: 30 };
  const { sandbox, a, machine, show, resizes } = await twoTabsOn(screen);
  await show(a);
  const before = resizes().length;
  machine.reports = false;
  Object.assign(screen, { cols: 101, rows: 30 });
  sandbox.refit(a);
  Object.assign(screen, { cols: 100, rows: 30 });
  sandbox.refit(a);
  assert.deepEqual(resizes().slice(before), ["resize_pty 101x30", "resize_pty 100x30"]);
});

test("a refit whose resize_pty rejects sends again on the next refit at the same size", async () => {
  const screen = { cols: 100, rows: 30 };
  const { sandbox, a, machine, show, resizes } = await twoTabsOn(screen);
  await show(a);
  const before = resizes().length;
  machine.reports = false;
  Object.assign(screen, { cols: 101, rows: 30 });
  sandbox.refit(a);
  machine.takes = false;
  Object.assign(screen, { cols: 100, rows: 30 });
  sandbox.refit(a);
  await new Promise((done) => setImmediate(done));
  machine.takes = true;
  sandbox.refit(a);
  sandbox.refit(a);
  assert.deepEqual(resizes().slice(before), ["resize_pty 101x30", "resize_pty 100x30", "resize_pty 100x30"]);
});

/** gui-composer.js's drawer, open on the thread's terminal split beside a shell, over main.js's
 * refit, on a screen where the thread's terminal fits `screen`. */
async function splitDrawer(screen) {
  const made = terminals({ gui: true, drawer: "open" });
  const a = made.tab("a");
  made.state.active = a;
  const place = () => ({ hidden: false, style: {}, classList: { remove() {}, toggle() {} } });
  Object.assign(a.el, place());
  a.fit = { proposeDimensions: () => ({ ...screen }), fit: () => a.term.resize(screen.cols, screen.rows) };
  const shell = { id: "s", tab: a, el: place(), term: fakeTerm() };
  shell.fit = { fit: () => shell.term.resize(screen.cols, screen.rows) };
  const group = { vertical: false, members: [null, shell] };
  shell.group = group;
  const thread = { drawerShell: null, claudeGroup: group };
  const machine = { takes: true };
  made.sandbox.callOn = (_, call) => {
    made.calls.push(`${call.cmd} ${call.tab} ${call.cols}x${call.rows}`);
    return machine.takes ? Promise.resolve() : Promise.reject("the hub is down");
  };
  Object.assign(made.sandbox, { scriptShells: [shell], threadOf: () => thread, narrow: () => false, drawerTabs: {}, setPressed() {}, setHtml() {}, icon: () => "", accountIcon() {}, accountOf() {}, agentOf: () => "Claude", esc: String });
  vm.runInContext(slice(source("gui-composer.js"), "function renderDrawer()", 'drawerTabs.addEventListener("click"'), made.sandbox);
  await a.attached;
  return { ...made, a, shell, machine, resizes: () => made.calls.filter((call) => call.startsWith("resize_pty")) };
}

test("a tab list that says another device resized the thread's terminal sends its machine no resize while the drawer shows it split", async () => {
  const { sandbox, a, resizes } = await splitDrawer({ cols: 100, rows: 30 });
  a.view = { ...a.view, pty_size: { cols: 100, rows: 30 } };
  sandbox.renderDrawer();
  const before = resizes();
  a.view = { ...a.view, pty_size: { cols: 140, rows: 45 } };
  sandbox.renderDrawer();
  a.view = { ...a.view, pty_size: { cols: 90, rows: 20 } };
  sandbox.renderDrawer();
  assert.deepEqual(resizes(), before, "each render of a tab list leaves both terminals' sizes alone");
});

test("a split drawer that this screen's resize gives the thread's terminal another size sends that size, once", async () => {
  const screen = { cols: 100, rows: 30 };
  const { sandbox, a, resizes } = await splitDrawer(screen);
  a.view = { ...a.view, pty_size: { cols: 100, rows: 30 } };
  sandbox.renderDrawer();
  const before = resizes().length;
  Object.assign(screen, { cols: 60, rows: 30 });
  sandbox.renderDrawer();
  a.view = { ...a.view, pty_size: { cols: 60, rows: 30 } };
  sandbox.renderDrawer();
  assert.deepEqual(resizes().slice(before), ["resize_pty a 60x30", "resize_pty s 60x30"]);
});

test("a drawer shell whose resize_pty rejects is resized again on the next render", async () => {
  const { sandbox, a, machine, resizes } = await splitDrawer({ cols: 100, rows: 30 });
  a.view = { ...a.view, pty_size: { cols: 100, rows: 30 } };
  machine.takes = false;
  sandbox.renderDrawer();
  await new Promise((done) => setImmediate(done));
  const before = resizes().length;
  machine.takes = true;
  sandbox.renderDrawer();
  sandbox.renderDrawer();
  assert.deepEqual(resizes().slice(before), ["resize_pty s 100x30"]);
});

test("a split drawer thread terminal whose resize_pty rejects is resized again on the next render", async () => {
  const screen = { cols: 100, rows: 30 };
  const { sandbox, a, machine, resizes } = await splitDrawer(screen);
  a.view = { ...a.view, pty_size: { cols: 100, rows: 30 } };
  sandbox.renderDrawer();
  Object.assign(screen, { cols: 60, rows: 30 });
  machine.takes = false;
  sandbox.renderDrawer();
  await new Promise((done) => setImmediate(done));
  const before = resizes().length;
  machine.takes = true;
  sandbox.renderDrawer();
  sandbox.renderDrawer();
  assert.deepEqual(resizes().slice(before), ["resize_pty a 60x30", "resize_pty s 60x30"]);
});

test("a paste into a terminal without elements is sent as xterm sends it", () => {
  const { sandbox, typed } = terminals();
  const plain = { term: fakeTerm() };
  sandbox.pasteInto(plain, "one\r\ntwo\nthree");
  const bracketed = { term: fakeTerm({ bracketedPasteMode: true }) };
  sandbox.pasteInto(bracketed, "a b ");
  assert.deepEqual(typed, ["one\rtwo\rthree", "\x1b[200~a b \x1b[201~"]);
  const opened = { term: Object.assign(fakeTerm(), { element: {} }) };
  sandbox.pasteInto(opened, "x");
  assert.deepEqual(opened.term.written, ["pasted:x"]);
});

const CHROME = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36";
const WEBKIT = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";

/** gui.js's handling of the threads off screen, over threads a test fills in, in a page whose engine says `userAgent`. */
function threads(userAgent = CHROME) {
  const gui = source("gui.js");
  const state = { tabs: [], active: null, live: new Set() };
  const store = new Map();
  const sandbox = {
    navigator: { userAgent },
    threadOf: (tab) => store.get(tab) ?? store.set(tab, { items: [], loaded: false, next: 0 }).get(tab),
    followed: (tab) => tab === state.active || state.live.has(tab),
  };
  Object.defineProperty(sandbox, "tabs", { get: () => state.tabs });
  Object.defineProperty(sandbox, "active", { get: () => state.active });
  vm.createContext(sandbox);
  vm.runInContext(`${slice(gui, "const WHOLE_THREADS", "function onThreadEvent(")}\nglobalThis.show = (tab) => { threadOf(tab).shownAt = ++shownClock; };`, sandbox);
  return { sandbox, state };
}

const transcript = () => [
  { kind: "model", name: "Opus 5.5" },
  { kind: "user", id: "u1", text: "fix the parser", pictures: ["data:image/png;base64,AAAA"], images: 1 },
  { kind: "thinking", id: "t1", text: "the cursor is off by one" },
  { kind: "tool", id: "c1", name: "Bash", detail: "cargo test" },
  { kind: "result", id: "r1", tool: "c1", text: "ok" },
  { kind: "text", id: "a1", text: "Fixed the cursor." },
  { kind: "pr", number: 7, url: "https://github.com/acme/parser/pull/7", repo: "acme/parser", at: "2026-11-10T12:00:00Z" },
];

test("a thread shown before the last six keeps what the sidebar reads and drops tool calls, results, reasoning and pictures", () => {
  const { sandbox, state } = threads();
  const tabs = Array.from({ length: 8 }, (_, i) => ({ key: `t${i}` }));
  state.tabs.push(...tabs);
  for (const tab of tabs) {
    Object.assign(sandbox.threadOf(tab), { items: transcript(), loaded: true, history: [{ patch: "diff" }] });
    sandbox.show(tab);
  }
  state.active = tabs[7];
  sandbox.lightenThreads();
  const kinds = (tab) => sandbox.threadOf(tab).items.map((i) => i.kind);
  assert.deepEqual(kinds(tabs[0]), ["model", "user", "text", "pr"]);
  assert.deepEqual(kinds(tabs[1]), ["model", "user", "text", "pr"]);
  assert.equal(JSON.stringify(sandbox.threadOf(tabs[0]).items[1]), '{"kind":"user","id":"u1","text":"fix the parser","pictures":[],"images":1}');
  assert.equal(sandbox.threadOf(tabs[0]).history, null);
  for (const tab of tabs.slice(2)) assert.equal(kinds(tab).length, 7, `${tab.key} is one of the six shown last`);
});

test("a thread that dropped its tool calls holds them nowhere else, and still builds its turns from what it kept", () => {
  const timeline = source("gui-timeline.js");
  const { turnsFor } = new Function(`${slice(timeline, "const PLAN_TOOL", "function duration(ms)")}; return { turnsFor };`)();
  const { sandbox, state } = threads();
  const tabs = Array.from({ length: 8 }, (_, i) => ({ key: `t${i}` }));
  state.tabs.push(...tabs);
  for (const tab of tabs) {
    Object.assign(sandbox.threadOf(tab), { items: transcript(), loaded: true });
    // What the thread view does when the thread is on screen.
    turnsFor(sandbox.threadOf(tab));
    sandbox.show(tab);
  }
  state.active = tabs[7];
  sandbox.lightenThreads();
  const reachable = (root) => {
    const seen = new Set();
    for (const stack = [root]; stack.length; ) {
      const value = stack.pop();
      if (!value || typeof value !== "object" || seen.has(value)) continue;
      seen.add(value);
      stack.push(...(value instanceof Map ? [...value.keys(), ...value.values()] : Object.values(value)));
    }
    return [...seen];
  };
  const tools = (tab) => reachable(sandbox.threadOf(tab)).filter((value) => value.kind === "tool" || value.kind === "result").length;
  assert.deepEqual([tools(tabs[0]), tools(tabs[1])], [0, 0]);
  assert.ok(tools(tabs[2]) > 0, "one of the six shown last keeps its turns");
  assert.deepEqual(turnsFor(sandbox.threadOf(tabs[0])).map((turn) => [turn.user.text, turn.answer.text]), [["fix the parser", "Fixed the cursor."]]);
});

test("a thread never shown keeps only what the sidebar reads too, and one with a turn running keeps its transcript", () => {
  const { sandbox, state } = threads();
  const tabs = Array.from({ length: 9 }, (_, i) => ({ key: `t${i}` }));
  state.tabs.push(...tabs);
  for (const tab of tabs) Object.assign(sandbox.threadOf(tab), { items: transcript(), loaded: true });
  for (const tab of tabs.slice(1)) sandbox.show(tab);
  state.live.add(tabs[1]);
  state.active = tabs[8];
  sandbox.lightenThreads();
  assert.deepEqual(tabs.map((tab) => sandbox.threadOf(tab).items.length), [4, 7, 4, 7, 7, 7, 7, 7, 7]);
});

test("in WebKit, which keeps the memory it would free, a thread never shown keeps its first read", () => {
  const { sandbox, state } = threads(WEBKIT);
  const tabs = Array.from({ length: 9 }, (_, i) => ({ key: `t${i}` }));
  state.tabs.push(...tabs);
  for (const tab of tabs) Object.assign(sandbox.threadOf(tab), { items: transcript(), loaded: true });
  for (const tab of tabs.slice(2)) sandbox.show(tab);
  state.active = tabs[8];
  sandbox.lightenThreads();
  assert.deepEqual(tabs.map((tab) => sandbox.threadOf(tab).items.length), [7, 7, 4, 7, 7, 7, 7, 7, 7], "the two never shown are whole, and the one shown before the last six is not");
});

test("the threads shown last stay whole only while together they hold 16 MB of transcript", () => {
  const { sandbox, state } = threads();
  const tabs = Array.from({ length: 5 }, (_, i) => ({ key: `t${i}` }));
  state.tabs.push(...tabs);
  const sizes = [1, 9, 3, 6, 20].map((mb) => mb << 20);
  tabs.forEach((tab, i) => {
    Object.assign(sandbox.threadOf(tab), { items: transcript(), loaded: true, next: sizes[i] });
    sandbox.show(tab);
  });
  sandbox.lightenThreads();
  assert.deepEqual(tabs.map((tab) => sandbox.threadOf(tab).items.length), [4, 4, 4, 4, 7], "the thread shown last is whole whatever its size, and nothing fits beside 20 MB");
  const again = threads();
  again.state.tabs.push(...tabs);
  tabs.slice(0, 4).forEach((tab, i) => {
    Object.assign(again.sandbox.threadOf(tab), { items: transcript(), loaded: true, next: sizes[i] });
    again.sandbox.show(tab);
  });
  Object.assign(again.sandbox.threadOf(tabs[4]), { items: transcript(), loaded: true, next: sizes[4] });
  again.sandbox.lightenThreads();
  assert.deepEqual(tabs.map((tab) => again.sandbox.threadOf(tab).items.length), [4, 4, 7, 7, 4], "6 MB and 3 MB fit, and 9 MB more would not");
});

test("a read of a thread whose turn runs leaves the other threads as they are, and a thread's read once its turn ended drops what it no longer needs", async () => {
  const { sandbox, state } = threads();
  const gui = source("gui.js");
  Object.assign(sandbox, {
    performance,
    setTimeout,
    clearTimeout,
    THREAD_READ_GAP_MS: 0,
    THREAD_PAGE: 300,
    guiOn: () => false,
    callOn: async () => ({ session: "s", items: [], next: 7, reset: false }),
    settlePending() {},
    takeAgents() {},
    fetchHistory() {},
  });
  vm.runInContext(`const drawnOf = ${slice(gui, "const drawnOf = ", "\n").slice("const drawnOf = ".length)}\n${slice(gui, "async function fetchThread(", "/** Threads that keep their whole")}`, sandbox);
  const tabs = Array.from({ length: 8 }, (_, i) => ({ key: `t${i}`, machine: "m", view: { id: `t${i}` } }));
  state.tabs.push(...tabs);
  for (const tab of tabs) {
    Object.assign(sandbox.threadOf(tab), { items: transcript(), loaded: true, session: "s", next: 7 });
    sandbox.show(tab);
  }
  state.active = tabs[7];
  state.live.add(tabs[0]);
  const kept = () => tabs.slice(0, 2).map((tab) => sandbox.threadOf(tab).items.length);
  await sandbox.fetchThread(tabs[0]);
  assert.deepEqual(kept(), [7, 7], "the working thread's read leaves the idle one shown before the last six as it was");
  state.live.delete(tabs[0]);
  await sandbox.fetchThread(tabs[0]);
  assert.deepEqual(kept(), [4, 4], "its read once the turn ended drops tool calls, results and reasoning from both");
});

test("the tab on screen is named to its machine when it comes on screen and every minute it stays, and a stopped tab or a sign-in is not", () => {
  const calls = [];
  const timers = [];
  const state = { active: null };
  const sandbox = { callOn: (machine, call) => (calls.push([machine, call]), Promise.resolve()), visibleInterval: (fn, ms) => timers.push([fn, ms]) };
  Object.defineProperty(sandbox, "active", { get: () => state.active });
  vm.createContext(sandbox);
  vm.runInContext(slice(source("main.js"), "const AWAKE_EVERY_MS", "function show("), sandbox);
  const tab = (view) => ({ machine: "m", view: { id: "tab-1", program: "agent", ...view }, term: { cols: 120, rows: 40 } });
  sandbox.wakeSession(tab({ running: true }));
  sandbox.wakeSession(tab({ running: false }));
  sandbox.wakeSession(tab({ running: true, program: "sign-in" }));
  sandbox.wakeSession(undefined);
  const wake = ["m", { cmd: "wake", tab: "tab-1", cols: 120, rows: 40 }];
  assert.equal(JSON.stringify(calls), JSON.stringify([wake]));
  assert.deepEqual(timers.map(([, ms]) => ms), [60000]);
  timers[0][0]();
  assert.equal(calls.length, 1, "no tab is on screen yet");
  state.active = tab({ running: true });
  timers[0][0]();
  assert.equal(JSON.stringify(calls), JSON.stringify([wake, wake]));
});

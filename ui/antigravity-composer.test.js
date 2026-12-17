import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const main = readFileSync(new URL("./main.js", import.meta.url), "utf8");
const composer = readFileSync(new URL("./gui-composer.js", import.meta.url), "utf8");
/** A top-level declaration of `src`: to its line's end, or to the brace that closes it at the margin. */
const decl = (src, start) => {
  const from = src.indexOf(start);
  assert.ok(from >= 0, `missing ${start}`);
  const line = src.slice(from, src.indexOf("\n", from));
  return line.endsWith(";") ? line : src.slice(from, from + src.slice(from).search(/\n\};?\n/) + 3);
};

const GEMINI = [
  { slug: "gemini-3.1-pro", name: "Gemini 3.1 Pro", efforts: ["low", "high"], context: 1048576, fast: false },
  { slug: "gemini-3.8-flash", name: "Gemini 3.8 Flash", efforts: ["low", "medium", "high"], context: 1048576, fast: false },
];
const accounts = () => [
  { id: "claude", provider: "claude", auth: "login", name: "Claude Code", provider_name: "Claude Code", builtin: true, signed_in: true, models: [{ slug: "claude-opus-5-5", name: "Claude Opus 5.5", menu: "Opus", efforts: ["low"] }, { slug: "claude-opus-4", name: "Claude Opus 4", efforts: ["low"], legacy: true }] },
  { id: "antigravity", provider: "antigravity", auth: "login", name: "Antigravity", provider_name: "Antigravity", builtin: true, signed_in: true, models: GEMINI },
  { id: "spare", provider: "antigravity", auth: "login", name: "Spare", provider_name: "Antigravity", builtin: false, signed_in: false, models: [] },
];

/** The composer's model and effort controls on `view`'s thread. `sent` is what reaches its machine. */
function thread(view, items = []) {
  const sent = [];
  const list = { innerHTML: "", querySelectorAll: () => [] };
  const tab = { machine: "mac", view: { id: "t1", running: true, session: null, ...view }, term: { cols: 80, rows: 24 }, traits: { effort: "high", ultracode: false, fast: false } };
  const state = { items };
  const context = {
    machines: new Map([["mac", { accounts: accounts() }]]),
    DEFAULT_ACCOUNT: "claude",
    active: null,
    prompt: { value: "" },
    modelPicker: { provider: view.account, search: "", legacy: false, highlight: 0 },
    modelFavorites: [],
    composerMenu: { hidden: false, dataset: { kind: "models" }, querySelectorAll: () => [], querySelector: (sel) => (sel === ".list" ? list : null) },
    esc: String,
    icon: (name) => `<i ${name}></i>`,
    markModelJumps() {},
    refit() {},
    focusInput() {},
    renderComposer() {},
    fetchThread() {},
    setTimeout() {},
    refreshTabs: async () => {},
    threadOf: () => state,
    phaseOf: () => "idle",
    waitsOnMenu: () => false,
    closeClaudeDialog: async () => true,
    showComposerNote: (text) => assert.fail(text),
    callOn: async (_machine, call) => sent.push({ ...call }),
  };
  vm.createContext(context);
  const fromMain = ["const accountOf", "const agentOf", "const accountIcon", "const HARNESS", "const terminalOnly", "const switchTargets", "const resetThreadConversation", "async function switchAccount"];
  const fromComposer = ["const REASONING", "const ALL_REASONING", "const ULTRATHINK", "const modelsForAccount", "const modelsFor =", "const modelOf", "function modelName", "function modelAccounts", "const providerLabel", "function renderModels", "function pickModel", "function pickEffort", "function traitEntries", "const ultrathinking", "const ultrathinkInText", "const effortChoice", "function whenIdle", "function sendSlash"];
  vm.runInContext([...fromMain.map((d) => decl(main, d)), ...fromComposer.map((d) => decl(composer, d))].join("\n"), context);
  const run = (code) => vm.runInContext(code, Object.assign(context, { tab }));
  const settled = () => new Promise((r) => setImmediate(r));
  return { run, sent, list, state, settled };
}

test("a new thread may start on any signed-in account, and a conversation only on one of its provider", () => {
  assert.deepEqual(Array.from(thread({ account: "claude" }).run("modelAccounts(tab).map((a) => a.id)")), ["claude", "antigravity"]);
  assert.deepEqual(Array.from(thread({ account: "claude", session: "s1" }).run("modelAccounts(tab).map((a) => a.id)")), ["claude"]);
  assert.deepEqual(Array.from(thread({ account: "antigravity", session: "s1" }).run("modelAccounts(tab).map((a) => a.id)")), ["antigravity"]);
  assert.deepEqual(Array.from(thread({ account: "claude", orchestrator_global: true }).run("modelAccounts(tab).map((a) => a.id)")), ["claude", "antigravity"], "the Orchestrator offers any harness provider");
  assert.deepEqual(Array.from(thread({ account: "claude", session: "s1", orchestrator_global: true }).run("modelAccounts(tab).map((a) => a.id)")), ["claude", "antigravity"], "an active Orchestrator still switches between harness providers");
  assert.deepEqual(Array.from(thread({ account: "antigravity", session: "s1", orchestrator_global: true }).run("modelAccounts(tab).map((a) => a.id)")), ["antigravity", "claude"]);
});

test("Antigravity's models are listed under its mark, with no empty Legacy row", () => {
  const { run, list } = thread({ account: "antigravity" });
  run("renderModels(tab)");
  assert.deepEqual([...list.innerHTML.matchAll(/data-row="([^"]+)"/g)].map((m) => m[1]), ["gemini-3.1-pro", "gemini-3.8-flash"]);
  assert.match(list.innerHTML, /<i antigravity><\/i><span>Antigravity<\/span>/);
});

test("a search lists a model that Claude and Antigravity both serve once for each", () => {
  const { run, list } = thread({ account: "claude" });
  run(`accountOf("mac", "antigravity").models.push(accountOf("mac", "claude").models[0]); modelPicker.search = "opus 5.5"; renderModels(tab)`);
  assert.deepEqual([...list.innerHTML.matchAll(/data-row="([^"]+)" data-account="([^"]+)"/g)].map(([, model, account]) => [model, account]), [["claude-opus-5-5", "claude"], ["claude-opus-5-5", "antigravity"]]);
});

test("a thread moved to another account no longer shows the model picked on the one it left", async () => {
  const { run, sent } = thread({ account: "claude" });
  await run(`threadOf(tab).picked = "Opus 5.5"; switchAccount(tab, "antigravity")`);
  assert.deepEqual(sent, [{ cmd: "switch_account", tab: "t1", account: "antigravity", cols: 80, rows: 24 }]);
  assert.equal(run("modelName(tab)"), "Default");
});

test("a model of Antigravity is set by the machine, on the account that serves it", async () => {
  const { run, sent, state, settled } = thread({ account: "claude" });
  run(`pickModel(tab, accountOf("mac", "antigravity").models[1], accountOf("mac", "antigravity"))`);
  await settled();
  assert.deepEqual(sent, [{ cmd: "set_model", tab: "t1", model: "gemini-3.8-flash", cols: 80, rows: 24, account: "antigravity" }]);
  assert.equal(state.picked, "Gemini 3.8 Flash");
});

test("the Reasoning menu lists the model's own levels, and picking one sends /effort with it", async () => {
  const { run, sent, settled } = thread({ account: "antigravity", session: "s1" }, [{ kind: "model", name: "Gemini 3.8 Flash" }]);
  const entries = () => Array.from(run("traitEntries(tab)"));
  assert.deepEqual(entries().map((e) => e.heading ?? `${e.label}${e.checked ? " on" : ""}${e.badge}`), ["Reasoning", "Low", "Medium", "High on"]);
  entries()[1].run();
  await settled();
  assert.deepEqual(sent, [{ cmd: "prompt", tab: "t1", text: "/effort low" }]);
});

test("a model the account has not listed offers none of Claude's levels or its fast mode", () => {
  const { run } = thread({ account: "antigravity" }, [{ kind: "model", name: "Gemini 5" }]);
  assert.deepEqual(Array.from(run("traitEntries(tab)")), []);
});

test("switching an active Global Orchestrator between providers clears stale session items", async () => {
  const first = thread({ account: "claude", session: "s1", orchestrator_global: true }, [{ kind: "user", text: "hi" }]);
  first.state.session = "s1";
  await first.run(`switchAccount(tab, "antigravity")`);
  assert.deepEqual(first.sent, [{ cmd: "switch_account", tab: "t1", account: "antigravity", cols: 80, rows: 24 }]);
  assert.equal(first.state.session, null);
  assert.deepEqual(Array.from(first.state.items), []);

  const second = thread({ account: "claude", session: "s1", orchestrator_global: true }, [{ kind: "user", text: "hi" }]);
  second.state.session = "s1";
  second.run(`pickModel(tab, accountOf("mac", "antigravity").models[1], accountOf("mac", "antigravity"))`);
  await second.settled();
  assert.deepEqual(second.sent, [{ cmd: "set_model", tab: "t1", model: "gemini-3.8-flash", cols: 80, rows: 24, account: "antigravity" }]);
  assert.equal(second.state.session, null);
  assert.deepEqual(Array.from(second.state.items), []);
  assert.equal(second.state.picked, "Gemini 3.8 Flash");
});

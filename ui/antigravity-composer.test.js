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

/** The composer's model and effort controls on `view`'s thread. `sent` is what reaches its machine,
 * `asked` the confirmations the user is shown, answered `confirm`, and `notes` the composer's notes,
 * which fail the test unless `refuse` or `noted`. The machine refuses every call with `refuse` when it is set. */
function thread(view, items = [], { confirm = true, refuse = null, noted = false } = {}) {
  const sent = [];
  const asked = [];
  const notes = [];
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
    showComposerNote: (text) => (refuse || noted ? notes.push(text) : assert.fail(text)),
    confirmAction: async (title, about, verb) => asked.push({ title, about, verb }) && confirm,
    callOn: async (_machine, call) => {
      sent.push({ ...call });
      if (refuse) throw refuse;
    },
  };
  vm.createContext(context);
  const fromMain = ["const accountOf", "const agentOf", "const accountIcon", "const HARNESS", "const terminalOnly", "const switchTargets", "async function switchAccount"];
  const fromComposer = ["const REASONING", "const ALL_REASONING", "const ULTRATHINK", "const modelsForAccount", "const modelsFor =", "const modelOf", "function modelName", "function modelAccounts", "const startsOver", "const providerLabel", "function renderModels", "async function pickModel", "function pickEffort", "function traitEntries", "const ultrathinking", "const ultrathinkInText", "const effortChoice", "function whenIdle", "function sendSlash"];
  vm.runInContext([...fromMain.map((d) => decl(main, d)), ...fromComposer.map((d) => decl(composer, d))].join("\n"), context);
  const run = (code) => vm.runInContext(code, Object.assign(context, { tab }));
  const settled = () => new Promise((r) => setImmediate(r));
  return { run, sent, asked, notes, list, state, settled };
}

test("a thread may go on on any signed-in account, the global Orchestrator too", () => {
  assert.deepEqual(Array.from(thread({ account: "claude" }).run("modelAccounts(tab).map((a) => a.id)")), ["claude", "antigravity"]);
  assert.deepEqual(Array.from(thread({ account: "claude", session: "s1", role: "orchestrator" }).run("modelAccounts(tab).map((a) => a.id)")), ["claude", "antigravity"], "a Captain's chat with a conversation");
  assert.deepEqual(Array.from(thread({ account: "antigravity", session: "s1" }).run("modelAccounts(tab).map((a) => a.id)")), ["antigravity", "claude"]);
  assert.deepEqual(Array.from(thread({ account: "claude", orchestrator_global: true }).run("modelAccounts(tab).map((a) => a.id)")), ["claude", "antigravity"]);
  assert.deepEqual(Array.from(thread({ account: "claude", session: "s1", orchestrator_global: true }).run("modelAccounts(tab).map((a) => a.id)")), ["claude", "antigravity"]);
  assert.deepEqual(Array.from(thread({ account: "antigravity", session: "s1", orchestrator_global: true }).run("modelAccounts(tab).map((a) => a.id)")), ["antigravity", "claude"]);
});

test("the global Orchestrator moves to Antigravity and back the way a Captain does, asked first", async () => {
  const there = thread({ account: "claude", session: "s1", orchestrator_global: true });
  there.run(`pickModel(tab, accountOf("mac", "antigravity").models[0], accountOf("mac", "antigravity"))`);
  await there.settled();
  assert.equal(there.asked[0].title, "Continue on Antigravity?");
  assert.deepEqual(there.sent, [{ cmd: "set_model", tab: "t1", model: "gemini-3.1-pro", cols: 80, rows: 24, account: "antigravity", new_conversation: true }]);

  const back = thread({ account: "antigravity", session: "s1", orchestrator_global: true });
  back.run(`pickModel(tab, accountOf("mac", "claude").models[0], accountOf("mac", "claude"))`);
  await back.settled();
  assert.equal(back.asked[0].title, "Continue on Claude Code?");
  assert.deepEqual(back.sent, [{ cmd: "set_model", tab: "t1", model: "claude-opus-5-5", cols: 80, rows: 24, account: "claude", new_conversation: true }]);
});

test("while the global Orchestrator works, its model picker says to wait and switches nothing", async () => {
  const wait = "Espere o Orquestrador terminar o turno para trocar de modelo";
  for (const [account, to] of [["claude", "antigravity"], ["antigravity", "claude"], ["claude", "claude"]]) {
    const { run, sent, asked, notes, settled } = thread({ account, session: "s1", orchestrator_global: true }, [], { noted: true });
    run(`phaseOf = () => "working"; pickModel(tab, accountOf("mac", "${to}").models[1] ?? accountOf("mac", "${to}").models[0], accountOf("mac", "${to}"))`);
    await settled();
    assert.deepEqual({ sent, asked, notes }, { sent: [], asked: [], notes: [wait] }, `${account} to ${to}`);
  }
});

test("a Captain's pick of Antigravity asks first, then starts a new session there told the conversation", async () => {
  const { run, sent, asked, state, settled } = thread({ account: "claude", session: "s1", role: "orchestrator" });
  run(`pickModel(tab, accountOf("mac", "antigravity").models[0], accountOf("mac", "antigravity"))`);
  await settled();
  assert.deepEqual(asked, [{
    title: "Continue on Antigravity?",
    about: "Antigravity can't resume a conversation of Claude Code. A new session starts there with Gemini 3.1 Pro, and its first prompt is this conversation as text.",
    verb: "Continue there",
  }]);
  assert.deepEqual(sent, [{ cmd: "set_model", tab: "t1", model: "gemini-3.1-pro", cols: 80, rows: 24, account: "antigravity", new_conversation: true }]);
  assert.equal(state.picked, "Gemini 3.1 Pro");
});

test("the pick back to Claude Code asks the same, and a pick the user declines sends nothing", async () => {
  const back = thread({ account: "antigravity", session: "s1" });
  back.run(`pickModel(tab, accountOf("mac", "claude").models[0], accountOf("mac", "claude"))`);
  await back.settled();
  assert.equal(back.asked[0].title, "Continue on Claude Code?");
  assert.deepEqual(back.sent, [{ cmd: "set_model", tab: "t1", model: "claude-opus-5-5", cols: 80, rows: 24, account: "claude", new_conversation: true }]);

  const declined = thread({ account: "claude", session: "s1" }, [], { confirm: false });
  declined.run(`pickModel(tab, accountOf("mac", "antigravity").models[0], accountOf("mac", "antigravity"))`);
  await declined.settled();
  assert.equal(declined.asked.length, 1);
  assert.deepEqual(declined.sent, []);
});

test("a thread whose session ended asks the same before another provider is told its conversation", async () => {
  const ended = thread({ account: "claude", session: null, conversation: "c1" });
  ended.run(`pickModel(tab, accountOf("mac", "antigravity").models[0], accountOf("mac", "antigravity"))`);
  await ended.settled();
  assert.deepEqual(ended.asked.map((a) => a.title), ["Continue on Antigravity?"]);
  assert.deepEqual(ended.sent, [{ cmd: "set_model", tab: "t1", model: "gemini-3.1-pro", cols: 80, rows: 24, account: "antigravity", new_conversation: true }]);
  assert.deepEqual(Array.from(ended.run("switchTargets(tab).map((a) => a.id)")), [], "the account menu moves it to its own provider only");

  const fresh = thread({ account: "claude", session: null, conversation: null });
  fresh.run(`pickModel(tab, accountOf("mac", "antigravity").models[0], accountOf("mac", "antigravity"))`);
  await fresh.settled();
  assert.deepEqual(fresh.asked, [], "a thread that never held one leaves nothing");
  assert.deepEqual(Array.from(fresh.run("switchTargets(tab).map((a) => a.id)")), ["antigravity"]);
});

test("a switch while the agent works reaches the machine at once, and its refusal shows in the composer", async () => {
  const refusal = "claude is working in this tab. Switch accounts when the turn ends.";
  const { run, sent, notes, settled } = thread({ account: "claude", session: "s1" }, [], { refuse: refusal });
  run(`phaseOf = () => "working"; pickModel(tab, accountOf("mac", "antigravity").models[0], accountOf("mac", "antigravity"))`);
  await settled();
  assert.equal(sent.length, 1, "not held for the turn's end");
  assert.deepEqual(notes, [refusal]);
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

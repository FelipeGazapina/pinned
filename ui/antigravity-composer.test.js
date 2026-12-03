import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const main = readFileSync(new URL("./main.js", import.meta.url), "utf8");
const composer = readFileSync(new URL("./gui-composer.js", import.meta.url), "utf8");
const sidebar = readFileSync(new URL("./gui-sidebar.js", import.meta.url), "utf8");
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
const REASON = "The Orchestrator runs only on Claude Code. Antigravity can read files without asking, so the Orchestrator's folder limits would not hold there.";
const ITEMS = [{ kind: "user", text: "hello" }, { kind: "assistant", text: "hi" }];

/** The composer's model and effort controls on `view`'s thread. `sent` is what reaches its machine. `options`
 * sets the machine's side: `accounts`, `turn` (the phase claude is in), `answer` (what the confirmation gives:
 * true, or null for Cancel), `error` (what set_model throws), `after` (what the view becomes once a call
 * lands, as the refresh reads it back). */
function thread(view, items = ITEMS, options = {}) {
  const sent = [];
  const notes = [];
  const asked = [];
  const archived = [];
  const fetched = [];
  const counts = { focus: 0, saves: 0 };
  const sideMarks = { titles: {}, pins: [] };
  const list = { innerHTML: "", querySelectorAll: () => [] };
  const search = { value: "", focus() {} };
  const providers = {};
  const tab = { machine: "mac", view: { id: "t1", running: true, session: null, ...view }, term: { cols: 80, rows: 24 }, traits: { effort: "high", ultracode: false, fast: false } };
  const state = { session: tab.view.session, items, next: 3, history: {}, todos: [], branch: "main", context: {}, loaded: true };
  const threadKey = (t) => (t.view.session ? `session:${t.view.session}` : t.key);
  const context = {
    machines: new Map([["mac", { accounts: options.accounts ?? accounts() }]]),
    DEFAULT_ACCOUNT: "claude",
    active: null,
    prompt: { value: "" },
    modelPicker: { provider: view.account, search: "", legacy: false, highlight: 0 },
    modelFavorites: [],
    composerMenu: { hidden: false, dataset: { kind: "models" }, innerHTML: "", querySelectorAll: () => [], querySelector: (sel) => ({ ".list": list, ".search": search, ".providers": providers })[sel] ?? null },
    esc: String,
    icon: (name) => `<i ${name}></i>`,
    markModelJumps() {},
    placeMenu() {},
    refit() {},
    focusInput() {
      counts.focus++;
    },
    renderComposer() {},
    fetchThread: (t) => fetched.push(t),
    setTimeout() {},
    refreshTabs: async () => Object.assign(tab.view, options.after ?? {}),
    threadOf: () => state,
    phaseOf: () => options.turn ?? "idle",
    waitsOnMenu: () => false,
    closeClaudeDialog: async () => true,
    showComposerNote: (text) => notes.push(text),
    confirmAction: async (title, about, verb) => {
      asked.push({ title, about, verb });
      return options.answer === undefined ? true : options.answer;
    },
    saveArchived: () => counts.saves++,
    archived,
    sideMarks,
    threadKey,
    isPinned: (t) => sideMarks.pins.includes(threadKey(t)),
    threadTitle: (t) => sideMarks.titles[threadKey(t)] || "Old thread",
    projectName: () => "pinned",
    nowS: () => 1000,
    unixOf: () => 0,
    callOn: async (_machine, call) => {
      sent.push({ ...call });
      if (options.error && call.cmd === "set_model") throw options.error;
    },
  };
  vm.createContext(context);
  const fromMain = ["const accountOf", "const agentOf", "const accountIcon", "const HARNESS", "const terminalOnly", "const switchTargets", "async function switchAccount"];
  const fromSidebar = ["const closedEntry", "const archiveEntry"];
  const fromComposer = ["const REASONING", "const ALL_REASONING", "const ULTRATHINK", "const modelsForAccount", "const modelsFor =", "const modelOf", "function modelName", "function modelAccounts", "function pickBlocked", "const startsOver", "const providerLabel", "function renderModels", "function openModels", "async function pickModel", "function pickEffort", "function traitEntries", "const ultrathinking", "const ultrathinkInText", "const effortChoice", "function whenIdle", "function drainIdle", "function sendSlash"];
  vm.runInContext([...fromMain.map((d) => decl(main, d)), ...fromSidebar.map((d) => decl(sidebar, d)), ...fromComposer.map((d) => decl(composer, d))].join("\n"), context);
  const run = (code) => vm.runInContext(code, Object.assign(context, { tab }));
  const settled = () => new Promise((r) => setImmediate(r));
  return { run, sent, list, state, notes, asked, archived, counts, fetched, sideMarks, options, settled, context };
}

test("every signed-in account is listed, the tab's own first, whatever the thread's conversation", () => {
  assert.deepEqual(Array.from(thread({ account: "claude" }).run("modelAccounts(tab).map((a) => a.id)")), ["claude", "antigravity"]);
  assert.deepEqual(Array.from(thread({ account: "claude", session: "s1" }).run("modelAccounts(tab).map((a) => a.id)")), ["claude", "antigravity"]);
  assert.deepEqual(Array.from(thread({ account: "antigravity", session: "s1" }).run("modelAccounts(tab).map((a) => a.id)")), ["antigravity", "claude"]);
  assert.deepEqual(Array.from(thread({ account: "claude", orchestrator_global: true }).run("modelAccounts(tab).map((a) => a.id)")), ["claude", "antigravity"], "the Orchestrator's tab lists the other provider too, with its reason");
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

test("a Captain's thread with a conversation lists both providers, and a signed-out account never shows", () => {
  assert.deepEqual(Array.from(thread({ account: "claude", session: "s1", role: "orchestrator" }).run("modelAccounts(tab).map((a) => a.id)")), ["claude", "antigravity"]);
  assert.deepEqual(Array.from(thread({ account: "claude" }).run("modelAccounts(tab).map((a) => a.id)")), ["claude", "antigravity"]);
});

test("a sign-in or a terminal-only tab lists its own account alone, and a machine with none falls back to Claude Code", () => {
  assert.deepEqual(Array.from(thread({ account: "claude", program: "sign-in" }).run("modelAccounts(tab).map((a) => a.id)")), ["claude"]);
  const gpt = { id: "gpt", provider: "gpt", auth: "login", name: "GPT", provider_name: "GPT", signed_in: true, models: [] };
  assert.deepEqual(Array.from(thread({ account: "gpt" }, ITEMS, { accounts: [...accounts(), gpt] }).run("modelAccounts(tab).map((a) => a.id)")), ["gpt"]);
  assert.deepEqual(Array.from(thread({ account: "claude" }, ITEMS, { accounts: [] }).run("modelAccounts(tab).map((a) => a.id)")), ["claude"]);
});

test("switchTargets still offers a conversation only its own provider, so a move copies it", () => {
  const work = { id: "work", provider: "claude", auth: "login", name: "Work", provider_name: "Claude Code", builtin: false, signed_in: true, models: [] };
  assert.deepEqual(Array.from(thread({ account: "claude", session: "s1" }, ITEMS, { accounts: [...accounts(), work] }).run("switchTargets(tab).map((a) => a.id)")), ["work"]);
  assert.deepEqual(Array.from(thread({ account: "claude", session: "s1" }).run("switchTargets(tab).map((a) => a.id)")), []);
  assert.deepEqual(Array.from(thread({ account: "antigravity", session: "s1" }).run("switchTargets(tab).map((a) => a.id)")), []);
  assert.deepEqual(Array.from(thread({ account: "claude" }).run("switchTargets(tab).map((a) => a.id)")), ["antigravity"]);
  assert.deepEqual(Array.from(thread({ account: "claude", orchestrator_global: true }).run("switchTargets(tab).map((a) => a.id)")), []);
});

test("a confirmed pick of Antigravity sends new_conversation, archives the old conversation and empties the thread", async () => {
  const { run, sent, state, asked, archived, counts, fetched, settled } = thread({ account: "claude", session: "s1" }, ITEMS, { after: { session: null, account: "antigravity" } });
  run(`pickModel(tab, accountOf("mac", "antigravity").models[1], accountOf("mac", "antigravity"))`);
  await settled();
  assert.deepEqual(asked, [{ title: "Start a new conversation on Antigravity?", about: "Claude Code and Antigravity can't continue each other's conversations. This thread starts a new one with Gemini 3.8 Flash, and the current conversation moves to Settings › Archive.", verb: "Start new conversation" }]);
  assert.deepEqual(sent, [{ cmd: "set_model", tab: "t1", model: "gemini-3.8-flash", cols: 80, rows: 24, account: "antigravity", new_conversation: true }]);
  assert.equal(archived.length, 1);
  assert.deepEqual(JSON.parse(JSON.stringify(archived[0])), { machine: "mac", session: "s1", name: "Old thread", project: "pinned", at: 1000, pinned: false });
  assert.deepEqual(Array.from(state.items), [], "the old messages are gone from the thread");
  assert.equal(state.session, null);
  assert.equal(state.loaded, false);
  assert.equal(state.picked, "Gemini 3.8 Flash");
  assert.equal(counts.saves, 1);
  assert.equal(fetched.length, 1, "the empty thread is read back");
});

test("a confirmed pick of Claude from Antigravity starts over the same way", async () => {
  const { run, sent, state, asked, archived, settled } = thread({ account: "antigravity", session: "s2" }, ITEMS, { after: { session: null, account: "claude" } });
  run(`pickModel(tab, accountOf("mac", "claude").models[0], accountOf("mac", "claude"))`);
  await settled();
  assert.equal(asked[0].title, "Start a new conversation on Claude Code?");
  assert.deepEqual(sent, [{ cmd: "set_model", tab: "t1", model: "claude-opus-5-5", cols: 80, rows: 24, account: "claude", new_conversation: true }]);
  assert.equal(archived[0].session, "s2");
  assert.deepEqual(Array.from(state.items), []);
});

test("a Captain's conversation is said to keep its role, its plan and its workers", async () => {
  const { run, asked, settled } = thread({ account: "claude", session: "s1", role: "orchestrator" });
  run(`pickModel(tab, accountOf("mac", "antigravity").models[1], accountOf("mac", "antigravity"))`);
  await settled();
  assert.equal(asked[0].about, "Claude Code and Antigravity can't continue each other's conversations. This thread starts a new one with Gemini 3.8 Flash, and the current conversation moves to Settings › Archive. The Captain keeps its role, its plan and its workers.");
});

test("a named and pinned conversation is archived with its name and pin, and the new one starts without them", async () => {
  const { run, sideMarks, archived, settled } = thread({ account: "claude", session: "s1" }, ITEMS, { after: { session: null, account: "antigravity" } });
  sideMarks.titles["session:s1"] = "Ship the form";
  sideMarks.pins.push("session:s1");
  run(`pickModel(tab, accountOf("mac", "antigravity").models[1], accountOf("mac", "antigravity"))`);
  await settled();
  assert.equal(archived[0].name, "Ship the form");
  assert.equal(archived[0].title, "Ship the form");
  assert.equal(archived[0].pinned, true);
  assert.equal(run("isPinned(tab)"), false, "the new conversation is not pinned");
});

test("cancel or Esc sends nothing, archives nothing, keeps the thread and gives the focus back to the prompt", async () => {
  const { run, sent, state, notes, asked, archived, counts, settled } = thread({ account: "claude", session: "s1" }, ITEMS, { answer: null });
  run(`pickModel(tab, accountOf("mac", "antigravity").models[1], accountOf("mac", "antigravity"))`);
  await settled();
  assert.equal(asked.length, 1);
  assert.deepEqual(sent, []);
  assert.deepEqual(archived, []);
  assert.equal(counts.saves, 0);
  assert.equal(state.items, ITEMS);
  assert.equal(state.session, "s1");
  assert.deepEqual(notes, []);
  assert.equal(counts.focus, 1);
});

test("an error from the machine archives nothing, keeps the messages and shows the error", async () => {
  const { run, sent, state, notes, archived, counts, settled } = thread({ account: "claude", session: "s1" }, ITEMS, { error: "account antigravity is not signed in on this machine" });
  run(`pickModel(tab, accountOf("mac", "antigravity").models[1], accountOf("mac", "antigravity"))`);
  await settled();
  assert.equal(sent.length, 1);
  assert.deepEqual(notes, ["account antigravity is not signed in on this machine"]);
  assert.deepEqual(archived, []);
  assert.equal(counts.saves, 0);
  assert.equal(state.items, ITEMS);
  assert.equal(state.session, "s1");
});

test("a pick inside the same provider, and a pick on a new thread, ask nothing and send no new_conversation", async () => {
  const same = thread({ account: "claude", session: "s1" });
  same.run(`pickModel(tab, accountOf("mac", "claude").models[1], accountOf("mac", "claude"))`);
  await same.settled();
  assert.deepEqual(same.asked, []);
  assert.deepEqual(same.sent, [{ cmd: "set_model", tab: "t1", model: "claude-opus-4", cols: 80, rows: 24, account: "claude" }]);
  assert.deepEqual(same.archived, []);

  const fresh = thread({ account: "claude" }, []);
  fresh.run(`pickModel(tab, accountOf("mac", "antigravity").models[1], accountOf("mac", "antigravity"))`);
  await fresh.settled();
  assert.deepEqual(fresh.asked, []);
  assert.equal(fresh.sent.length, 1);
  assert.equal("new_conversation" in fresh.sent[0], false);
});

test("the Orchestrator refuses a model of Antigravity: nothing is asked or sent, and the reason is the answer", async () => {
  const { run, sent, asked, archived, settled } = thread({ account: "claude", session: "s1", orchestrator_global: true });
  assert.equal(run(`pickBlocked(tab, accountOf("mac", "antigravity"))`), REASON);
  assert.equal(run(`pickBlocked(tab, accountOf("mac", "claude"))`), null);
  run(`pickModel(tab, accountOf("mac", "antigravity").models[1], accountOf("mac", "antigravity"))`);
  await settled();
  assert.deepEqual(sent, []);
  assert.deepEqual(asked, []);
  assert.deepEqual(archived, []);
});

test("the Orchestrator's rail dims Antigravity with its reason, and picking it shows the reason instead of models", () => {
  const { run, context, list } = thread({ account: "claude", orchestrator_global: true });
  run("active = tab; openModels({})");
  const html = context.composerMenu.innerHTML;
  assert.ok(html.includes(`data-provider="antigravity" aria-disabled="true" title="${REASON}" aria-label="Antigravity, Antigravity. ${REASON}"`), html);
  assert.ok(!html.includes(`data-provider="claude" aria-disabled`));
  assert.ok(html.includes(`data-provider="claude" title="Claude Code · Claude Code"`));
  run(`modelPicker.provider = "antigravity"; renderModels(tab)`);
  assert.equal(list.innerHTML, `<p class="none">${REASON}</p>`);
});

test("an account the Orchestrator cannot run on stays out of search and Favorites", () => {
  const { run, list, context } = thread({ account: "claude", orchestrator_global: true });
  context.modelFavorites.push("gemini-3.1-pro", "claude-opus-5-5");
  run(`modelPicker.search = "gemini"; renderModels(tab)`);
  assert.deepEqual([...list.innerHTML.matchAll(/data-row="([^"]+)"/g)].map((m) => m[1]), []);
  run(`modelPicker.search = ""; modelPicker.provider = "favorites"; renderModels(tab)`);
  assert.deepEqual([...list.innerHTML.matchAll(/data-row="([^"]+)"/g)].map((m) => m[1]), ["claude-opus-5-5"]);
});

test("while a turn runs, the confirmed pick waits for its end, and is not sent when the conversation changed meanwhile", async () => {
  const waits = thread({ account: "claude", session: "s1" }, ITEMS, { turn: "working", after: { session: null, account: "antigravity" } });
  waits.run(`pickModel(tab, accountOf("mac", "antigravity").models[1], accountOf("mac", "antigravity"))`);
  await waits.settled();
  assert.deepEqual(waits.sent, [], "nothing is sent while the turn runs");
  assert.deepEqual(waits.notes, ["This applies once Claude finishes the turn."]);
  waits.options.turn = "idle";
  waits.run("drainIdle(tab)");
  await waits.settled();
  assert.deepEqual(waits.sent, [{ cmd: "set_model", tab: "t1", model: "gemini-3.8-flash", cols: 80, rows: 24, account: "antigravity", new_conversation: true }]);
  assert.equal(waits.archived.length, 1);

  const moved = thread({ account: "claude", session: "s1" }, ITEMS, { turn: "working" });
  moved.run(`pickModel(tab, accountOf("mac", "antigravity").models[1], accountOf("mac", "antigravity"))`);
  await moved.settled();
  moved.run(`tab.view.session = "s9"`);
  moved.options.turn = "idle";
  moved.run("drainIdle(tab)");
  await moved.settled();
  assert.deepEqual(moved.sent, [], "a changed conversation is not sent");
  assert.deepEqual(moved.archived, []);
  assert.equal(moved.state.items, ITEMS);
  assert.equal(moved.notes.at(-1), "The thread changed before Gemini 3.8 Flash was set. Pick the model again.");
});

test("the thread's conversation changed while the confirmation is open: the pick is not sent, and the note says so", async () => {
  const { run, sent, archived, notes, context, settled } = thread({ account: "claude", session: "s1" });
  context.confirmAction = async () => {
    run(`tab.view.session = "s9"`);
    return true;
  };
  run(`pickModel(tab, accountOf("mac", "antigravity").models[1], accountOf("mac", "antigravity"))`);
  await settled();
  assert.deepEqual(sent, []);
  assert.deepEqual(archived, []);
  assert.deepEqual(notes, ["The thread changed before Gemini 3.8 Flash was set. Pick the model again."]);
});

test("during a turn, a confirmed switch to Antigravity then a Claude pick sends only the Claude pick", async () => {
  const { run, sent, archived, counts, options, settled } = thread({ account: "claude", session: "s1" }, ITEMS, { turn: "working" });
  run(`pickModel(tab, accountOf("mac", "antigravity").models[1], accountOf("mac", "antigravity"))`);
  await settled();
  run(`pickModel(tab, accountOf("mac", "claude").models[1], accountOf("mac", "claude"))`);
  await settled();
  options.turn = "idle";
  run("drainIdle(tab)");
  await settled();
  assert.deepEqual(sent, [{ cmd: "set_model", tab: "t1", model: "claude-opus-4", cols: 80, rows: 24, account: "claude" }]);
  assert.deepEqual(archived, []);
  assert.equal(counts.saves, 0);
});

test("during a turn, a switch the user cancels after a confirmed one leaves the confirmed one to run", async () => {
  const { run, sent, archived, counts, options, settled } = thread({ account: "claude", session: "s1" }, ITEMS, { turn: "working", after: { session: null, account: "antigravity" } });
  run(`pickModel(tab, accountOf("mac", "antigravity").models[1], accountOf("mac", "antigravity"))`);
  await settled();
  options.answer = null;
  run(`pickModel(tab, accountOf("mac", "antigravity").models[0], accountOf("mac", "antigravity"))`);
  await settled();
  options.turn = "idle";
  run("drainIdle(tab)");
  await settled();
  assert.deepEqual(sent, [{ cmd: "set_model", tab: "t1", model: "gemini-3.8-flash", cols: 80, rows: 24, account: "antigravity", new_conversation: true }]);
  assert.equal(archived.length, 1);
  assert.equal(counts.saves, 1);
});

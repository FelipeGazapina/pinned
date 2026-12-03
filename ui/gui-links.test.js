import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const src = readFileSync(new URL("./gui-links.js", import.meta.url), "utf8");
const between = (from, to) => src.slice(src.indexOf(from), src.indexOf(to, src.indexOf(from)));

const CLAUDE = { id: "claude", provider: "claude", auth: "login", provider_name: "Claude Code", models: [{ slug: "claude-opus-5-5", menu: "Opus" }] };
const ORCHESTRATOR_REASON = "The Orchestrator runs only on Claude Code. Antigravity can read files without asking, so the Orchestrator's folder limits would not hold there.";
const GOOGLE = { id: "google", provider: "antigravity", auth: "login", provider_name: "Antigravity", models: [{ slug: "gemini-3.1-pro" }] };

/** What opening a link with `provider` and `model` in a thread on `account` tells, and what it picks
 * by the time it has told it. `session` is the thread's conversation, which its first prompt starts. */
async function opened(link, { accounts = [CLAUDE, GOOGLE], account = "claude", session = null, orchestrator = false } = {}) {
  const picked = [];
  const tab = { key: "book/t1", machine: "book", view: { account, session } };
  let known = [CLAUDE];
  const context = {
    accountsOf: async () => (known = accounts),
    modelAccounts: () => known,
    pickBlocked: (_tab, account) => (orchestrator && account.provider !== "claude" ? ORCHESTRATOR_REASON : null),
    startsOver: (tab, account) => !!tab.view.session && account.provider !== "claude",
    modelsForAccount: (account) => account.models,
    agentOf: () => "Claude",
    tabByKey: () => tab,
    setTimeout: (run) => setImmediate(run),
    pickModel: async (_tab, model, account) => picked.push([model.slug, account.id]),
    switchAccount: async (_tab, account) => picked.push([account]),
  };
  vm.createContext(context);
  vm.runInContext(`${between("const linkedModel", "\n")}\n${between("async function untilClaudeStarts", "async function projectsWithRepo")}\nthis.pickLinkedModel = pickLinkedModel;`, context);
  const notes = [...(await context.pickLinkedModel(tab, { provider: null, model: null, ...link }))];
  if (session) await new Promise((r) => setImmediate(r));
  return { notes, picked };
}

test("a link's model is picked on an account of the provider it names", async () => {
  assert.deepEqual(await opened({ provider: "claudeagent", model: "opus" }, { session: "s1" }), { notes: [], picked: [["claude-opus-5-5", "claude"]] });
  assert.deepEqual(await opened({ provider: "antigravity", model: "gemini-3.1-pro" }), { notes: [], picked: [["gemini-3.1-pro", "google"]] });
  assert.deepEqual(await opened({ model: "opus" }), { notes: [], picked: [] });
});

test("a link to another provider on a thread with a conversation goes through the model pick, which asks first", async () => {
  assert.deepEqual(await opened({ provider: "antigravity", model: "gemini-3.1-pro" }, { session: "s1" }), { notes: [], picked: [["gemini-3.1-pro", "google"]] });
  assert.deepEqual(await opened({ provider: "antigravity" }, { session: "s1" }), { notes: ["The link asks for antigravity; this thread runs Claude."], picked: [] }, "without a model it switches no account");
});

test("the Orchestrator's tab takes no link to another provider", async () => {
  assert.deepEqual(await opened({ provider: "antigravity", model: "gemini-3.1-pro" }, { orchestrator: true }), { notes: [ORCHESTRATOR_REASON], picked: [] });
});

test("what the machine sets is set before the thread's first prompt, a model of claude's menu once claude is up", async () => {
  assert.deepEqual(await opened({ provider: "antigravity", model: "gemini-3.1-pro" }, { account: "google" }), { notes: [], picked: [["gemini-3.1-pro", "google"]] });
  assert.deepEqual(await opened({ provider: "antigravity" }), { notes: [], picked: [["google"]] });
  assert.deepEqual(await opened({ provider: "antigravity" }, { account: "google" }), { notes: [], picked: [] });
  assert.deepEqual(await opened({ provider: "claudeagent", model: "opus" }), { notes: [], picked: [] });
});

test("a link that names what this machine lacks says so and changes no more than it has", async () => {
  assert.deepEqual(await opened({ provider: "antigravity" }, { accounts: [CLAUDE] }), { notes: ["The link asks for antigravity; this thread runs Claude."], picked: [] });
  assert.deepEqual(await opened({ provider: "antigravity", model: "opus" }), { notes: ["The model opus isn't one Antigravity offers here, so your default stands in."], picked: [["google"]] });
  assert.deepEqual(await opened({ provider: "antigravity", model: "opus" }, { account: "google" }), { notes: ["The model opus isn't one Antigravity offers here, so your default stands in."], picked: [] });
});

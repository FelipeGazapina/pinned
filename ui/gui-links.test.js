import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const src = readFileSync(new URL("./gui-links.js", import.meta.url), "utf8");
const between = (from, to) => src.slice(src.indexOf(from), src.indexOf(to, src.indexOf(from)));

const CLAUDE = { id: "claude", provider: "claude", auth: "login", provider_name: "Claude Code", models: [{ slug: "claude-opus-5-5", menu: "Opus" }] };
const GOOGLE = { id: "google", provider: "antigravity", auth: "login", provider_name: "Antigravity", models: [{ slug: "gemini-3.1-pro" }] };

/** What opening a link with `provider` and `model` tells, and the pick it makes once the session is up. */
async function opened(link, accounts = [CLAUDE, GOOGLE]) {
  const picked = [];
  const context = {
    modelAccounts: () => accounts,
    modelsForAccount: (account) => account.models,
    agentOf: () => "Claude",
    untilClaudeStarts: async () => true,
    pickModel: (_tab, model, account) => picked.push([model.slug, account.id]),
  };
  vm.createContext(context);
  vm.runInContext(`${between("const linkedModel", "\n")}\n${between("function pickLinkedModel", "async function projectsWithRepo")}\nthis.pickLinkedModel = pickLinkedModel;`, context);
  const notes = [...context.pickLinkedModel({}, { provider: null, model: null, ...link })];
  await new Promise((r) => setImmediate(r));
  return { notes, picked };
}

test("a link's model is picked on an account of the provider it names", async () => {
  assert.deepEqual(await opened({ provider: "claudeagent", model: "opus" }), { notes: [], picked: [["claude-opus-5-5", "claude"]] });
  assert.deepEqual(await opened({ provider: "antigravity", model: "gemini-3.1-pro" }), { notes: [], picked: [["gemini-3.1-pro", "google"]] });
  assert.deepEqual(await opened({ model: "opus" }), { notes: [], picked: [] });
});

test("a link that names what this machine lacks says so and changes nothing", async () => {
  assert.deepEqual(await opened({ provider: "antigravity" }, [CLAUDE]), { notes: ["The link asks for antigravity; this thread runs Claude."], picked: [] });
  assert.deepEqual(await opened({ provider: "antigravity", model: "opus" }), { notes: ["The model opus isn't one Antigravity offers here, so your default stands in."], picked: [] });
});

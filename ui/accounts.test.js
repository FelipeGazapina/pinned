import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

/** accounts.js run as the page runs it, with a machine whose calls land in `calls`. */
function page(answer = () => null) {
  const calls = [];
  const local = { view: { online: true }, accounts: [] };
  const context = {
    console,
    addEventListener() {},
    LOCAL: "local",
    actions: {},
    settingsSection() {},
    DEFAULT_ACCOUNT: "claude",
    accountName: () => "Claude Code",
    machineName: () => "MacBook",
    agentAsking: () => null,
    agentAskingHtml: () => "",
    icon: () => "",
    machines: new Map([["local", local]]),
    callOn: async (machine, call) => (calls.push([machine, call]), answer(call)),
    setAccounts: (machine, list) => (local.accounts = list),
    esc: (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/"/g, "&quot;"),
    document: { getElementById: () => null },
  };
  vm.createContext(context);
  const exposed = "\nthis.accountCardHtml = accountCardHtml; this.removedBuiltinsHtml = removedBuiltinsHtml; this.removing = (id) => (accountsUi.removing = id);";
  vm.runInContext(readFileSync(new URL("./accounts.js", import.meta.url), "utf8") + exposed, context);
  return { context, calls, local };
}

const builtin = (id, name) => ({ id, provider: id, auth: "login", name, provider_name: name, builtin: true, signed_in: true });
const claude = builtin("claude", "Claude Code");
const cursor = builtin("cursor", "Cursor");
const codex = builtin("codex", "Codex");
const antigravity = builtin("antigravity", "Antigravity");
const removeButton = '<button class="secondary danger" data-action="remove-account">Remove</button>';

test("every account but the default one offers Remove, built-in ones too", () => {
  const { context } = page();
  assert.ok(context.accountCardHtml(cursor).includes(removeButton));
  assert.ok(context.accountCardHtml(codex).includes(removeButton));
  assert.ok(!context.accountCardHtml(claude).includes(removeButton));
});

test("removing asks first, saying it is this computer only, nothing running stops, and the CLI's login stays", () => {
  const { context } = page();
  context.removing("cursor");
  const text = context.accountCardHtml(cursor).replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
  assert.match(
    text,
    /Remove Cursor on this computer\? Boxes and your other computers keep their own accounts\. Running workers and Captains are not stopped: removal is refused while a tab, task, project, workflow or worker profile uses it\. A box Claude token kept for it is deleted\. The Cursor CLI's own login stays on this computer, so adding it again finds it signed in\. Remove Cancel/,
  );
});

test("a removed built-in account is offered back, and adding it back goes through add_account", async () => {
  const { context, calls, local } = page(() => cursor);
  assert.equal(context.removedBuiltinsHtml([claude, codex, cursor, antigravity]), "");
  assert.equal(context.removedBuiltinsHtml([]), "", "nothing is offered before the list arrives");
  const offered = context.removedBuiltinsHtml([claude, codex, antigravity]);
  assert.deepEqual([...offered.matchAll(/data-provider="([^"]+)">([^<]+)</g)].map((m) => [m[1], m[2]]), [["cursor", "Add back Cursor"]]);
  local.accounts = [claude, codex, antigravity];
  await context.actions["add-back-account"]({ dataset: { provider: "cursor" } });
  assert.deepEqual(JSON.parse(JSON.stringify(calls)), [["local", { cmd: "add_account", provider: "cursor", name: "Cursor" }]]);
  assert.deepEqual(JSON.parse(JSON.stringify(local.accounts.map((a) => a.id))), ["claude", "codex", "antigravity", "cursor"]);
});

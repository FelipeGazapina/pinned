import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

/** accounts.js run as the page runs it, with a machine whose calls land in `calls`, and the hub's in `hubCalls`. */
function page(answer = () => null, { signedIn = false } = {}) {
  const calls = [];
  const hubCalls = [];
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
    account: signedIn ? { machine_id: "this-mac" } : null,
    hubUp: () => signedIn,
    hub: { transport: (machine) => ({ call: async (call) => (hubCalls.push([machine, call]), answer(call)) }) },
    setAccounts: (machine, list) => (local.accounts = list),
    esc: (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/"/g, "&quot;"),
    document: { getElementById: () => null },
  };
  vm.createContext(context);
  const exposed = "\nthis.accountCardHtml = accountCardHtml; this.removedBuiltinsHtml = removedBuiltinsHtml; this.removing = (id) => (accountsUi.removing = id); this.ui = (change) => (accountsUi = { ...accountsUi, ...change });";
  vm.runInContext(readFileSync(new URL("./accounts.js", import.meta.url), "utf8") + exposed, context);
  return { context, calls, hubCalls, local };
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

/** A call that answers when the test says. */
function later() {
  const settle = {};
  const answered = new Promise((resolve, reject) => Object.assign(settle, { resolve, reject }));
  return { answer: () => answered, settle };
}

const plain = (html) => html.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim();

test("Remove sends one removal however often it is clicked, and its buttons wait for the answer", async () => {
  const slow = later();
  const { context, calls, local } = page(slow.answer);
  local.accounts = [claude, cursor];
  context.removing("cursor");
  const sent = context.actions["confirm-remove-account"]();
  await context.actions["confirm-remove-account"]();
  assert.deepEqual(JSON.parse(JSON.stringify(calls)), [["local", { cmd: "remove_account", account: "cursor" }]]);
  const waiting = context.accountCardHtml(cursor);
  assert.match(waiting, /data-action="confirm-remove-account" disabled>Removing…<\/button>/);
  assert.match(waiting, /data-action="cancel-remove-account" disabled>Cancel<\/button>/);
  slow.settle.resolve(null);
  await sent;
  assert.deepEqual(local.accounts.map((a) => a.id), ["claude"]);
  assert.equal(plain(context.accountCardHtml(cursor)).endsWith("Remove"), true, "the confirmation is gone");
  assert.equal(context.ui({}).error, "");
});

test("a refused removal shows why on the machine it was for, and only there", async () => {
  const refused = "cursor is used by: project app. Move or stop those first. Pick another account for a project under Settings › Projects.";
  const first = page(async () => Promise.reject(refused));
  first.local.accounts = [claude, cursor];
  first.context.removing("cursor");
  await first.context.actions["confirm-remove-account"]();
  assert.deepEqual([first.context.ui({}).error, first.context.ui({}).removing, first.local.accounts.length], [refused, null, 2]);

  const slow = later();
  const moved = page(slow.answer);
  moved.local.accounts = [claude, cursor];
  moved.context.removing("cursor");
  const sent = moved.context.actions["confirm-remove-account"]();
  moved.context.ui({ machine: "mini", removing: null, sending: false, error: "" });
  slow.settle.reject(refused);
  await sent;
  assert.deepEqual({ ...moved.context.ui({}) }, { machine: "mini", removing: null, sending: false, replacing: null, error: "" });
});

test("adding an account back writes its error only on the machine it was for", async () => {
  const slow = later();
  const { context, local } = page(slow.answer);
  local.accounts = [claude, codex];
  const added = context.actions["add-back-account"]({ dataset: { provider: "cursor" } });
  context.ui({ machine: "mini", error: "" });
  slow.settle.reject("this machine keeps no accounts");
  await added;
  assert.equal(context.ui({}).error, "");
});

test("a signed-in app removes this computer's account through the hub, which checks its workflows and token", async () => {
  const { context, calls, hubCalls, local } = page(() => null, { signedIn: true });
  local.accounts = [claude, cursor];
  context.removing("cursor");
  await context.actions["confirm-remove-account"]();
  assert.deepEqual(JSON.parse(JSON.stringify([calls, hubCalls])), [[], [["this-mac", { cmd: "remove_account", account: "cursor" }]]]);
  assert.deepEqual(local.accounts.map((a) => a.id), ["claude"]);
});

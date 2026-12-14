import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

/** accounts.js run as the page runs it, with a machine whose calls land in `calls`, the hub's in
 * `hubCalls`, the box Claude tokens the hub keeps in `tokens`, and the drawn account list in `list`. */
function page(answer = () => null, { signedIn = false, tokens = {} } = {}) {
  const calls = [];
  const hubCalls = [];
  const local = { view: { online: true }, accounts: [] };
  const list = { innerHTML: "", querySelector: () => null };
  const context = {
    console,
    addEventListener() {},
    LOCAL: "local",
    actions: {},
    settingsSection() {},
    DEFAULT_ACCOUNT: "claude",
    settings: { box_claude_tokens: tokens },
    accountName: () => "Claude Code",
    machineName: (id) => ({ local: "This Mac", mini: "Mac mini" })[id],
    agentAsking: () => null,
    agentAskingHtml: () => "",
    icon: () => "",
    machines: new Map([["local", local], ["mini", { view: { online: true }, accounts: [] }]]),
    callOn: async (machine, call) => (calls.push([machine, call]), answer(call)),
    account: signedIn ? { machine_id: "this-mac" } : null,
    hubUp: () => signedIn,
    hub: { transport: (machine) => ({ call: async (call) => (hubCalls.push([machine, call]), answer(call)) }) },
    setAccounts: (machine, list) => (context.machines.get(machine).accounts = list),
    accountsOf: async (machine) => (context.machines.get(machine).accounts = await context.callOn(machine, { cmd: "list_accounts" })),
    onlineMachines: () => [...context.machines].filter(([, m]) => m.view.online).map(([id]) => id),
    machineChipsHtml: () => "",
    options: () => "",
    page: "accounts",
    settingsPage: { innerHTML: "", querySelector: () => ({ provider: {}, key: {} }) },
    esc: (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/"/g, "&quot;"),
    document: { getElementById: (id) => (id === "account-list" ? list : null) },
  };
  vm.createContext(context);
  const exposed = "\nthis.accountCardHtml = accountCardHtml; this.removedBuiltinsHtml = removedBuiltinsHtml; this.tokenKeptHtml = tokenKeptHtml; this.removing = (id) => (accountsUi.removing = id); this.ui = (change) => (accountsUi = { ...accountsUi, ...change });";
  vm.runInContext(readFileSync(new URL("./accounts.js", import.meta.url), "utf8") + exposed, context);
  return { context, calls, hubCalls, local, list };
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
    /Remove Cursor on this computer\? Boxes and your other computers keep their own accounts\. Running workers and Captains are not stopped: removal is refused while a tab, task, project, workflow or worker profile uses it\. The Cursor CLI's own login stays on this computer, so adding it again finds it signed in\. Remove Cancel/,
  );
});

test("the confirmation says a box Claude token is deleted only for an account the hub keeps one for", () => {
  const side = { id: "side", provider: "claude", auth: "login", name: "Side", provider_name: "Claude Code", builtin: false, signed_in: true };
  const { context } = page(() => null, { tokens: { side: "…oken" } });
  const confirmation = (a) => (context.removing(a.id), plain(context.accountCardHtml(a)));
  assert.match(confirmation(side), /uses it\. The box Claude token kept for it is deleted once no other computer has it\. The Claude Code CLI's own login stays/);
  assert.doesNotMatch(confirmation(cursor), /box Claude token/);
  assert.doesNotMatch(confirmation(codex), /box Claude token/);
});

test("a removed built-in account is offered back, and adding it back goes through add_account", async () => {
  const { context, calls, local } = page(() => cursor);
  assert.equal(context.removedBuiltinsHtml([claude, codex, cursor, antigravity]), "");
  assert.equal(context.removedBuiltinsHtml([]), "", "nothing is offered before the list arrives");
  const offered = context.removedBuiltinsHtml([claude, codex, antigravity]);
  assert.deepEqual([...offered.matchAll(/data-provider="([^"]+)">([^<]+)</g)].map((m) => [m[1], m[2]]), [["cursor", "Add back Cursor"]]);
  const work = { id: "work", provider: "claude", auth: "login", name: "Work", provider_name: "Claude Code", builtin: false, signed_in: true };
  local.accounts = [claude, codex, antigravity, work];
  await context.actions["add-back-account"]({ dataset: { provider: "cursor" } });
  assert.deepEqual(JSON.parse(JSON.stringify(calls)), [["local", { cmd: "add_account", provider: "cursor", name: "Cursor" }]]);
  assert.deepEqual(JSON.parse(JSON.stringify(local.accounts.map((a) => a.id))), ["claude", "codex", "cursor", "antigravity", "work"], "where the machine lists it, before the added accounts");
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
  assert.deepEqual({ ...moved.context.ui({}) }, { machine: "mini", removing: null, sending: false, replacing: null, error: "", tokenKept: null, retryingToken: false });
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

test("an account whose box Claude token the hub kept leaves the list, says so, and deleting the token again goes through the hub", async () => {
  const answers = [{ box_claude_token_kept: "the store is unreadable" }, null];
  const { context, calls, hubCalls, local, list } = page(() => answers.shift(), { signedIn: true });
  local.accounts = [claude, cursor];
  context.removing("cursor");
  await context.actions["confirm-remove-account"]();
  assert.deepEqual(local.accounts.map((a) => a.id), ["claude"], "the account stays removed");
  assert.match(plain(list.innerHTML), /Cursor is removed from this computer, but the hub could not delete its box Claude token: the store is unreadable Delete the token again/);
  await context.actions["retry-remove-account-token"]();
  await context.actions["confirm-remove-account-token"]();
  const removals = [["this-mac", { cmd: "remove_account", account: "cursor" }], ["this-mac", { cmd: "remove_account", account: "cursor", token_only: true }]];
  assert.deepEqual(JSON.parse(JSON.stringify([calls, hubCalls])), [[], removals]);
  assert.doesNotMatch(list.innerHTML, /box Claude token|retry-remove-account-token/, "the token went, and so did the notice");
  assert.equal(context.ui({}).error, "");
});

/** A page whose first removal of Cursor left its box Claude token kept for `why`, and whose next calls answer `next`. */
async function tokenKeptPage(kept, next = () => null) {
  const answers = [kept];
  const shown = page((call) => (call.cmd === "remove_account" && answers.length ? answers.shift() : next(call)), { signedIn: true });
  shown.local.accounts = [claude, cursor];
  shown.context.removing("cursor");
  await shown.context.actions["confirm-remove-account"]();
  return shown;
}

const removals = (hubCalls, calls) => [...hubCalls, ...calls].filter(([, call]) => call.cmd === "remove_account").length;

test("Delete the token again asks first, and only Delete token sends the removal", async () => {
  const { context, calls, hubCalls, list } = await tokenKeptPage({ box_claude_token_kept: "the store is unreadable" });
  await context.actions["retry-remove-account-token"]();
  assert.equal(removals(hubCalls, calls), 1, "asking sends nothing");
  assert.match(plain(list.innerHTML), /Delete the box Claude token kept for Cursor\? Boxes can no longer sign in as Cursor\. Delete token Cancel/);
  await context.actions["cancel-remove-account-token"]();
  assert.equal(removals(hubCalls, calls), 1);
  assert.match(plain(list.innerHTML), /the store is unreadable Delete the token again Removed/);
  await context.actions["confirm-remove-account-token"]();
  assert.equal(removals(hubCalls, calls), 1, "Delete token without the question sends nothing");
  await context.actions["retry-remove-account-token"]();
  await context.actions["confirm-remove-account-token"]();
  assert.equal(removals(hubCalls, calls), 2);
});

test("an account added back takes its token notice with it, and deleting the token again never removes it", async () => {
  const { context, calls, hubCalls, local, list } = await tokenKeptPage({ box_claude_token_kept: "the store is unreadable" }, (call) => (call.cmd === "add_account" ? cursor : null));
  await context.actions["add-back-account"]({ dataset: { provider: "cursor" } });
  assert.deepEqual([...local.accounts.map((a) => a.id)], ["claude", "cursor"]);
  assert.doesNotMatch(list.innerHTML, /box Claude token|retry-remove-account-token/, "the notice went with the account's return");
  await context.actions["retry-remove-account-token"]();
  await context.actions["confirm-remove-account-token"]();
  assert.equal(removals(hubCalls, calls), 1, "no removal after the first");
  assert.deepEqual([...local.accounts.map((a) => a.id)], ["claude", "cursor"]);

  const stale = await tokenKeptPage({ box_claude_token_kept: "the store is unreadable" });
  stale.local.accounts = [claude, cursor];
  stale.context.ui({ retryingToken: true });
  await stale.context.actions["confirm-remove-account-token"]();
  assert.equal(removals(stale.hubCalls, stale.calls), 1, "an account the machine lists again is never removed by the token's retry");
  assert.deepEqual([...stale.local.accounts.map((a) => a.id)], ["claude", "cursor"]);
  assert.equal(stale.context.ui({}).tokenKept, null);
});

test("deleting the token again of an account added back where this page did not see it asks only for the token", async () => {
  const back = "cursor is on This Mac again, so the hub keeps its box Claude token.";
  const { context, calls, hubCalls, local, list } = await tokenKeptPage({ box_claude_token_kept: "the store is unreadable" }, (call) => {
    if (call.cmd === "remove_account") throw back;
    return call.cmd === "list_accounts" ? [claude, cursor] : null;
  });
  assert.deepEqual(local.accounts.map((a) => a.id), ["claude"], "the page has not seen Cursor come back");
  await context.actions["retry-remove-account-token"]();
  await context.actions["confirm-remove-account-token"]();
  const sent = [...hubCalls, ...calls].map(([, call]) => call).filter((call) => call.cmd === "remove_account");
  assert.deepEqual(JSON.parse(JSON.stringify(sent)), [{ cmd: "remove_account", account: "cursor" }, { cmd: "remove_account", account: "cursor", token_only: true }]);
  assert.deepEqual(local.accounts.map((a) => a.id), ["claude", "cursor"], "the page lists Cursor again");
  assert.doesNotMatch(list.innerHTML, /retry-remove-account-token|confirm-remove-account-token/);
  assert.match(plain(list.innerHTML), /cursor is on This Mac again, so the hub keeps its box Claude token\./);
});

test("a refused token deletion whose account is back drops the token's notice, so it never comes back stale", async () => {
  const { context, local, list } = await tokenKeptPage({ box_claude_token_kept: "the store is unreadable" }, (call) => {
    if (call.cmd === "remove_account") throw "cursor is on This Mac again, so the hub keeps its box Claude token.";
    return call.cmd === "list_accounts" ? [claude, cursor] : null;
  });
  await context.actions["retry-remove-account-token"]();
  await context.actions["confirm-remove-account-token"]();
  assert.equal(context.ui({}).tokenKept, null);
  local.accounts = [claude];
  context.ui({});
  context.actions["cancel-remove-account"]();
  assert.doesNotMatch(list.innerHTML, /token-kept|retry-remove-account-token/, "Cursor gone again by other means brings back no old notice");

  const offline = await tokenKeptPage({ box_claude_token_kept: "the store is unreadable" }, (call) => {
    if (call.cmd === "remove_account") throw "the store is unreadable";
    return call.cmd === "list_accounts" ? [claude] : null;
  });
  await offline.context.actions["retry-remove-account-token"]();
  await offline.context.actions["confirm-remove-account-token"]();
  assert.equal(offline.context.ui({}).tokenKept.id, "cursor", "a refusal for another reason keeps the notice to try again");
});

test("removing an account on another machine takes it off that machine's list only", async () => {
  const { context, calls, local } = page();
  local.accounts = [claude, cursor];
  context.machines.get("mini").accounts = [claude, cursor];
  context.ui({ machine: "mini" });
  context.removing("cursor");
  await context.actions["confirm-remove-account"]();
  assert.deepEqual(JSON.parse(JSON.stringify(calls)), [["mini", { cmd: "remove_account", account: "cursor" }]]);
  assert.deepEqual([context.machines.get("mini").accounts.map((a) => a.id), local.accounts.map((a) => a.id)], [["claude"], ["claude", "cursor"]]);
});

test("a token notice whose account a reload lists again is dropped, so the account removed again by other means brings back no old notice", async () => {
  const { context, local, list } = await tokenKeptPage({ box_claude_token_kept: "the store is unreadable" }, (call) => (call.cmd === "list_accounts" ? [claude, cursor] : null));
  await context.loadAccountList();
  assert.deepEqual(local.accounts.map((a) => a.id), ["claude", "cursor"]);
  assert.equal(context.ui({}).tokenKept, null);
  local.accounts = [claude];
  context.actions["cancel-remove-account"]();
  assert.doesNotMatch(list.innerHTML, /token-kept|retry-remove-account-token/);
});

test("the page leaving a machine that went offline starts afresh on the one it shows, so nothing of the other machine's is sent there", async () => {
  const { context, calls, hubCalls } = page((call) => (call.cmd === "list_accounts" ? [claude] : null), { signedIn: true });
  const work = { id: "work", name: "Work", why: "the store is unreadable", have: [], unanswered: [] };
  context.ui({ machine: "mini", removing: "cursor", error: "cursor is used by: project app.", tokenKept: work, retryingToken: true });
  context.machines.get("mini").view.online = false;
  context.showAccountsPage();
  assert.deepEqual({ ...context.ui({}) }, { machine: "local", removing: null, sending: false, replacing: null, error: "", tokenKept: null, retryingToken: false });
  await context.actions["confirm-remove-account-token"]();
  assert.equal(removals(hubCalls, calls), 0, "Mac mini's token is never deleted from this computer");
});

test("a token another machine still needs is kept with no way to delete it from here", async () => {
  const have = { box_claude_token_kept: "Mac mini still has the account cursor; the hub cannot tell whether iMac still has the account cursor: it did not answer", machines: ["Mac mini", "iMac"], have: ["Mac mini"], unanswered: ["iMac"] };
  // A hub before `have` and `unanswered` names only `machines`, every one of which may have it.
  const older = { box_claude_token_kept: "Mac mini still has the account cursor", machines: ["Mac mini"] };
  for (const [kept, why] of [[have, have.box_claude_token_kept], [older, older.box_claude_token_kept]]) {
    const { context, calls, hubCalls, local, list } = await tokenKeptPage(kept);
    assert.deepEqual(local.accounts.map((a) => a.id), ["claude"]);
    assert.equal(plain(list.innerHTML).split("Sign in again ")[1], `Cursor is removed from this computer. The hub keeps its box Claude token: ${why}. Removed from this computer. Add one back to use it there again. Add back Codex Add back Cursor Add back Antigravity`);
    assert.doesNotMatch(list.innerHTML, /retry-remove-account-token|could not delete/);
    context.ui({ retryingToken: true });
    await context.actions["confirm-remove-account-token"]();
    assert.equal(removals(hubCalls, calls), 1);
  }
});

test("a token kept only for machines that did not answer names them and can be deleted again, which the hub checks again", async () => {
  const unanswered = (names) => ({ box_claude_token_kept: "the hub cannot tell…", machines: names, have: [], unanswered: names });
  const { context, calls, hubCalls, list } = await tokenKeptPage(unanswered(["Mac mini"]), () => unanswered(["Mac mini"]));
  assert.match(
    plain(list.innerHTML),
    /Cursor is removed from this computer\. The hub keeps its box Claude token for now: Mac mini did not answer, so it cannot tell whether it still has Cursor\. Delete the token again once it is online\. Delete the token again/,
  );
  await context.actions["retry-remove-account-token"]();
  assert.match(plain(list.innerHTML), /Delete the box Claude token kept for Cursor\? Boxes can no longer sign in as Cursor\. Delete token Cancel/);
  await context.actions["confirm-remove-account-token"]();
  const sent = [...hubCalls, ...calls].map(([, call]) => call).filter((call) => call.cmd === "remove_account");
  assert.deepEqual(JSON.parse(JSON.stringify(sent)), [{ cmd: "remove_account", account: "cursor" }, { cmd: "remove_account", account: "cursor", token_only: true }]);
  assert.match(plain(list.innerHTML), /Mac mini did not answer.* Delete the token again Removed from this computer/, "still unanswered, the notice stays for another try");

  const two = await tokenKeptPage(unanswered(["Mac mini", "iMac", "Studio"]));
  assert.match(plain(two.list.innerHTML), /for now: Mac mini, iMac and Studio did not answer, so it cannot tell whether they still have Cursor\. Delete the token again once they are online\./);
  await two.context.actions["retry-remove-account-token"]();
  await two.context.actions["confirm-remove-account-token"]();
  assert.equal(removals(two.hubCalls, two.calls), 2);
  assert.equal(two.context.ui({}).tokenKept, null, "once they answer without it, the token goes");
});

test("a token kept while a live box still signs in as it says so and can be deleted again", async () => {
  const liveBox = {
    box_claude_token_kept: "Box · Fix login still signs in as work, and a box reads the token when it boots and when it reconnects",
    machines: [],
    have: [],
    unanswered: [],
    boxes: ["Box · Fix login"],
  };
  const { context, calls, hubCalls, list } = await tokenKeptPage(liveBox);
  assert.match(list.innerHTML, /keeps its box Claude token for now/);
  assert.match(
    plain(list.innerHTML),
    /Cursor is removed from this computer\. The hub keeps its box Claude token for now: Box · Fix login still signs in as work, and a box reads the token when it boots and when it reconnects\. Delete the token again/,
  );
  assert.doesNotMatch(list.innerHTML, /could not delete/);
  assert.match(list.innerHTML, /data-action="retry-remove-account-token"/);
  await context.actions["retry-remove-account-token"]();
  await context.actions["confirm-remove-account-token"]();
  assert.equal(removals(hubCalls, calls), 2);
  assert.equal(context.ui({}).tokenKept, null);
});

test("on another machine the page names it, not this computer", () => {
  const { context } = page();
  context.ui({ machine: "mini", tokenKept: { id: "work", name: "Work", why: "the store is unreadable", have: [], unanswered: [] } });
  context.removing("cursor");
  const confirmation = plain(context.accountCardHtml(cursor));
  assert.match(confirmation, /Remove Cursor on Mac mini\? Boxes and your other computers keep their own accounts\./);
  assert.match(confirmation, /The Cursor CLI's own login stays on Mac mini, so adding it again finds it signed in\./);
  assert.equal(plain(context.removedBuiltinsHtml([claude, codex, antigravity])), "Removed from Mac mini. Add one back to use it there again. Add back Cursor");
  assert.match(plain(context.tokenKeptHtml([claude])), /^Work is removed from Mac mini, but the hub could not delete/);
  const go = { id: "go", provider: "claude", auth: "opencode-go", name: "Go", provider_name: "Claude Code", builtin: false, signed_in: true };
  context.removing("go");
  assert.match(plain(context.accountCardHtml(go)), /Its API key is deleted from Mac mini\./);
});

test("while the list is on its way the page says it is loading, not that it asks every CLI", () => {
  const { context, list } = page();
  context.showAccountsPage();
  assert.equal(list.innerHTML, `<p class="hint">Loading the accounts…</p>`);
});

test("a sign-in a machine's CLI reports later lists that machine again, and redraws the page only while it shows that machine", async () => {
  let signedIn = false;
  const { context, calls, list, local } = page((call) => (call.cmd === "list_accounts" ? [{ ...claude, signed_in: signedIn }] : null));
  signedIn = true;
  context.accountsChanged("mini");
  await new Promise((done) => setTimeout(done));
  assert.deepEqual(calls, [["mini", { cmd: "list_accounts" }]]);
  assert.equal(list.innerHTML, "", "the page shows this computer, not the mini");
  context.accountsChanged("local");
  await new Promise((done) => setTimeout(done));
  assert.deepEqual(calls.at(-1), ["local", { cmd: "list_accounts" }]);
  assert.equal(local.accounts[0].signed_in, true);
  assert.match(plain(list.innerHTML), /Signed in/);
  assert.doesNotMatch(plain(list.innerHTML), /Not signed in/);
});

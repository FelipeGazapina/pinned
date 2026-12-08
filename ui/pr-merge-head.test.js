import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const source = (file) => readFileSync(new URL(file, import.meta.url), "utf8");
const line = (src, from) => src.slice(src.indexOf(from), src.indexOf("\n", src.indexOf(from)));
const fn = (src, name) => {
  const at = src.search(new RegExp(`^(async )?function ${name}\\(`, "m"));
  assert.ok(at >= 0, `${name} is in the source`);
  return src.slice(at, src.indexOf("\n}\n", at) + 2);
};
const URL_12 = "https://github.com/acme/site/pull/12";
const SHOWN = { url: URL_12, headRefOid: "9f2c1ab" };

const TAB = { key: "m1:tab-1", machine: "m1", view: { id: "tab-1" } };

/** A browser-like context whose tab caches `data`, the pull request on screen, or nothing when
 * `data` is null, and keeps in `sent` each call it makes. */
function page(data, extra = {}) {
  const sent = [];
  const flashed = [];
  const context = {
    sent,
    flashed,
    active: TAB,
    prCache: new Map(data ? [[`m1:tab-1:${data.url}`, { data, busy: null, failed: null }]] : []),
    renderPanel() {},
    flash(text) {
      flashed.push(text);
    },
    async loadPr() {},
    setTimeout: () => 0,
    clearTimeout() {},
    async callOn(machine, call) {
      sent.push({ machine, ...call });
    },
    ...extra,
  };
  vm.createContext(context);
  return context;
}

/** Runs `code`'s `name` with a tab whose cache holds `data`, and answers what it sent. */
function sentBy(code, name, args, data) {
  const context = page(data);
  vm.runInContext(`${code}\nthis.run = ${name};`, context);
  return context.run(...args(TAB)).then(() => JSON.parse(JSON.stringify(context.sent)));
}

/** gui-panel.js's prAct and what it needs. */
function panelCode() {
  const panel = source("./gui-panel.js");
  return ["const MERGE_METHODS = ", "const AUTO = ", "const DONE = ", "const MERGES = "].map((from) => line(panel, from)).join("\n") + `\n${fn(panel, "prAct")}`;
}

/** gui-panel.js's prAct, behind the panel's merge button and the PR menu. */
function act(action, data = SHOWN) {
  return sentBy(panelCode(), "prAct", () => [{ url: URL_12 }, action], data);
}

/** gui-surfaces.js's quickPr, behind a linked pull request row's quick buttons. */
function quick(action, data = SHOWN) {
  return sentBy(fn(source("./gui-surfaces.js"), "quickPr"), "quickPr", (tab) => [tab, data.url, action], data);
}

/** gui-pulls.js's quickPull, behind a row's quick buttons on the Pull Requests page, whose list
 * holds `row`. */
async function quickRow(action, row = { url: URL_12, head_oid: "9f2c1ab", merge_methods: ["squash", "rebase"] }) {
  const pulls = source("./gui-pulls.js");
  const code = [line(pulls, "const QUICK_DONE = "), line(pulls, "const QUICK_FAILED = "), fn(pulls, "quickMergeMethod"), fn(pulls, "quickPull")].join("\n");
  const context = page(null, {
    pulls: { acting: new Map(), rows: [row] },
    pullTab: () => TAB,
    mergeMethod: () => "squash",
    renderPullsPage() {},
    overrideState() {},
    fetchPulls() {},
  });
  vm.runInContext(`${code}\nthis.run = quickPull;`, context);
  await context.run(row.url, action);
  return { sent: JSON.parse(JSON.stringify(context.sent)), flashed: context.flashed };
}

test("each merge button, now or auto, sends the head commit the panel shows", async () => {
  for (const action of ["merge", "squash", "rebase", "auto_merge", "auto_squash", "auto_rebase"]) {
    assert.deepEqual(await act(action), [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_12, action, head: "9f2c1ab" }], action);
  }
});

test("a row's quick merge sends the head commit the row shows", async () => {
  assert.deepEqual(await quick("merge"), [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_12, action: "merge", head: "9f2c1ab" }]);
});

test("close, ready and reopen send no head", async () => {
  for (const action of ["close", "ready", "reopen"]) {
    assert.deepEqual(await act(action), [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_12, action }], `panel ${action}`);
    assert.deepEqual(await quick(action), [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_12, action }], `row ${action}`);
  }
});

test("a merge on a pull request whose head the screen never read leaves the head for the machine to read", async () => {
  for (const action of ["squash", "auto_squash"]) {
    assert.deepEqual(await act(action, { url: URL_12 }), [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_12, action }], action);
  }
  assert.deepEqual(await quick("merge", { url: URL_12 }), [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_12, action: "merge" }]);
});

test("a quick merge on the Pull Requests page sends the head commit its row shows", async () => {
  assert.deepEqual((await quickRow("merge")).sent, [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_12, action: "squash", head: "9f2c1ab" }]);
  assert.deepEqual((await quickRow("close")).sent, [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_12, action: "close" }]);
  assert.deepEqual((await quickRow("merge", { url: URL_12, merge_methods: ["merge"] })).sent, [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_12, action: "merge" }], "a row from an older machine, with no head");
});

/** gui-panel.js's prPrimary, the panel's main button, on a page whose tab caches `prs` and shows
 * the one `shown()` answers. */
function primaryButton(prs, shown) {
  const context = page(null, { shownSurface: () => ({ url: shown() }), prPrimaryAction: () => ({ action: "squash", confirm: "Confirm merge?" }), askAgent() {} });
  for (const data of prs) context.prCache.set(`m1:tab-1:${data.url}`, { data, busy: null, failed: null });
  const panel = source("./gui-panel.js");
  vm.runInContext(`${panelCode()}\n${line(panel, "let prArmed = ")}\n${line(panel, "const prIsArmed = ")}\n${fn(panel, "prPrimary")}\nthis.run = prPrimary;\nthis.armed = (url, head) => prIsArmed(\`m1:tab-1:\${url}\`, "squash", head);`, context);
  const click = async () => {
    context.run();
    await new Promise((done) => setImmediate(done));
    return JSON.parse(JSON.stringify(context.sent.splice(0)));
  };
  return { click, armed: context.armed };
}

test("the panel's two-click merge sends the head both clicks saw, and a push between them asks again", async () => {
  const data = { ...SHOWN };
  const button = primaryButton([data], () => URL_12);
  assert.deepEqual(await button.click(), [], "the first click only asks to confirm");
  assert.ok(button.armed(URL_12, "9f2c1ab"));
  assert.deepEqual(await button.click(), [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_12, action: "squash", head: "9f2c1ab" }]);
  assert.deepEqual(await button.click(), [], "a merge sent disarms the button");
  data.headRefOid = "b3c4d5e";
  assert.ok(!button.armed(URL_12, "b3c4d5e"), "the button shows its label again after a push");
  assert.deepEqual(await button.click(), [], "the click after a push asks again");
  assert.deepEqual(await button.click(), [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_12, action: "squash", head: "b3c4d5e" }]);
});

test("a confirm armed on one pull request does not merge another", async () => {
  const URL_13 = "https://github.com/acme/site/pull/13";
  let shown = URL_12;
  const button = primaryButton([{ ...SHOWN }, { url: URL_13, headRefOid: "7e8f901" }], () => shown);
  assert.deepEqual(await button.click(), [], "armed on #12");
  shown = URL_13;
  assert.ok(!button.armed(URL_13, "7e8f901"), "#13's button shows its label, not the confirm");
  assert.deepEqual(await button.click(), [], "the first click on #13 only asks to confirm");
  assert.deepEqual(await button.click(), [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_13, action: "squash", head: "7e8f901" }], "#13 with its own head");
});

/** gui-pr.js's prMenu on the pull request `data`, with the merge method `method`: its items by label. */
function menu(data, method = "squash") {
  const panel = source("./gui-panel.js");
  const code = [panelCode(), line(panel, "const prState = "), fn(panel, "prPrimaryAction"), fn(source("./gui-pr.js"), "prMenu")].join("\n");
  const context = page(data, {
    mergeMethod: () => method,
    guides: new Map(),
    shellPage: () => "thread",
    linkedPrs: () => [],
    IS_MAC: true,
    bindingLabel: () => "",
  });
  vm.runInContext(`${code}\nthis.run = prMenu;`, context);
  const items = context.run({ url: data.url }).filter((item) => typeof item === "object");
  return { item: (label) => items.find((i) => i.label === label), sent: context.sent, cache: context.prCache };
}

test("the menu's Merge now and Enable auto-merge send the head the menu showed", async () => {
  const data = { ...SHOWN, state: "OPEN", mergeable: "MERGEABLE" };
  const open = menu(data);
  assert.equal(open.item("Merge now").confirm, "Confirm merge?");
  assert.equal(open.item("Enable auto-merge").confirm, "Confirm auto-merge?");
  open.cache.set(`m1:tab-1:${URL_12}`, { data: { ...data, headRefOid: "b3c4d5e" } });
  await open.item("Merge now").run();
  await open.item("Enable auto-merge").run();
  assert.deepEqual(JSON.parse(JSON.stringify(open.sent)), [
    { machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_12, action: "squash", head: "9f2c1ab" },
    { machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_12, action: "auto_squash", head: "9f2c1ab" },
  ], "a reload after a push, while the menu is open, does not move what it merges");
  const rebase = menu({ ...SHOWN, state: "OPEN" }, "rebase");
  await rebase.item("Merge now").run();
  assert.deepEqual(JSON.parse(JSON.stringify(rebase.sent)), [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_12, action: "rebase", head: "9f2c1ab" }]);
  const armed = menu({ ...SHOWN, state: "OPEN", autoMergeRequest: { mergeMethod: "SQUASH" } });
  assert.equal(armed.item("Enable auto-merge"), undefined);
  await armed.item("Disable auto-merge").run();
  assert.deepEqual(JSON.parse(JSON.stringify(armed.sent)), [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_12, action: "disable_auto" }]);
});

test("an action on a pull request the panel has not cached still runs, and a failure is told", async () => {
  assert.deepEqual(await sentBy(panelCode(), "prAct", () => [{ url: URL_12 }, "squash"], null), [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: URL_12, action: "squash" }]);
  const context = page(null, {
    callOn: () => Promise.reject("gh: the pull request is closed"),
  });
  vm.runInContext(`${panelCode()}\nthis.run = prAct;`, context);
  await context.run({ url: URL_12 }, "close");
  assert.deepEqual(context.flashed, ["the pull request is closed"]);
});

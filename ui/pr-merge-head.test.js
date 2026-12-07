import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const source = (file) => readFileSync(new URL(file, import.meta.url), "utf8");
const line = (src, from) => src.slice(src.indexOf(from), src.indexOf("\n", src.indexOf(from)));
const fn = (src, name) => {
  const at = src.search(new RegExp(`^async function ${name}\\(`, "m"));
  assert.ok(at >= 0, `${name} is in the source`);
  return src.slice(at, src.indexOf("\n}\n", at) + 2);
};
const URL_12 = "https://github.com/acme/site/pull/12";
const SHOWN = { url: URL_12, headRefOid: "9f2c1ab" };

/** Runs `code`'s `name` with a tab whose cache holds `data`, the pull request on screen, and answers what it sent. */
function sentBy(code, name, args, data) {
  const sent = [];
  const tab = { key: "m1:tab-1", machine: "m1", view: { id: "tab-1" } };
  const context = {
    active: tab,
    prCache: new Map([[`m1:tab-1:${data.url}`, { data, busy: null, failed: null }]]),
    renderPanel() {},
    flash() {},
    async loadPr() {},
    async callOn(machine, call) {
      sent.push({ machine, ...call });
    },
  };
  vm.createContext(context);
  vm.runInContext(`${code}\nthis.run = ${name};`, context);
  return context.run(...args(tab)).then(() => JSON.parse(JSON.stringify(sent)));
}

/** gui-panel.js's prAct, behind the panel's merge button and the PR menu. */
function act(action, data = SHOWN) {
  const panel = source("./gui-panel.js");
  const code = ["const MERGE_METHODS = ", "const AUTO = ", "const DONE = ", "const MERGES = "].map((from) => line(panel, from)).join("\n");
  return sentBy(`${code}\n${fn(panel, "prAct")}`, "prAct", () => [{ url: data.url }, action], data);
}

/** gui-surfaces.js's quickPr, behind a linked pull request row's quick buttons. */
function quick(action, data = SHOWN) {
  return sentBy(fn(source("./gui-surfaces.js"), "quickPr"), "quickPr", (tab) => [tab, data.url, action], data);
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

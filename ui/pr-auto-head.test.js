import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const panelSrc = readFileSync(new URL("./gui-panel.js", import.meta.url), "utf8");
const line = (from) => panelSrc.slice(panelSrc.indexOf(from), panelSrc.indexOf("\n", panelSrc.indexOf(from)));
const fn = (name) => {
  const at = panelSrc.search(new RegExp(`^async function ${name}\\(`, "m"));
  assert.ok(at >= 0, `${name} is in the source`);
  return panelSrc.slice(at, panelSrc.indexOf("\n}\n", at) + 2);
};

/** gui-panel.js's prAct with the pull request the panel shows, its head at 9f2c1ab. */
function act(action, data = { url: "https://github.com/acme/site/pull/12", headRefOid: "9f2c1ab" }) {
  const sent = [];
  const tab = { key: "m1:tab-1", machine: "m1", view: { id: "tab-1" } };
  const prCache = new Map([[`m1:tab-1:${data.url}`, { data, busy: null, failed: null }]]);
  const context = {
    active: tab,
    prCache,
    renderPanel() {},
    flash() {},
    async loadPr() {},
    async callOn(machine, call) {
      sent.push({ machine, ...call });
    },
  };
  vm.createContext(context);
  vm.runInContext(`${line("const AUTO = ")}\n${line("const DONE = ")}\n${fn("prAct")}\nthis.prAct = prAct;`, context);
  return context.prAct({ url: data.url }, action).then(() => JSON.parse(JSON.stringify(sent)));
}

test("each auto-merge button sends the head commit the panel shows", async () => {
  for (const action of ["auto_merge", "auto_squash", "auto_rebase"]) {
    assert.deepEqual(await act(action), [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: "https://github.com/acme/site/pull/12", action, head: "9f2c1ab" }], action);
  }
});

test("a merge now or a close sends no head", async () => {
  assert.deepEqual(await act("squash"), [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: "https://github.com/acme/site/pull/12", action: "squash" }]);
  assert.deepEqual(await act("close"), [{ machine: "m1", cmd: "pr_action", tab: "tab-1", pr: "https://github.com/acme/site/pull/12", action: "close" }]);
});

test("an auto-merge on a pull request whose head the panel never read leaves the head for the machine to read", async () => {
  assert.deepEqual(await act("auto_squash", { url: "https://github.com/acme/site/pull/12" }), [
    { machine: "m1", cmd: "pr_action", tab: "tab-1", pr: "https://github.com/acme/site/pull/12", action: "auto_squash" },
  ]);
});

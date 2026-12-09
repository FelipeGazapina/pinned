import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");

test("index.html loads gui-workflow-alerts.js", () => {
  assert.ok(read("index.html").includes('<script src="gui-workflow-alerts.js"></script>'));
});

const NOW = Date.parse("2026-12-09T13:00:00Z");
const failed = (run, minutesAgo, why = "opus is a high-tier model") => ({ run, workflow: "c1", workflow_name: "Resolve labeled GitHub issues", why, at: new Date(NOW - minutesAgo * 60000).toISOString() });

/** The script in the app, with a store kept across loads, and every notification it asks for. */
function app(store = new Map(), refuse = false) {
  const notified = [];
  const calls = [];
  let redraws = 0;
  const context = {
    console,
    JSON,
    Date,
    TAURI: {},
    invoke: async (cmd, args) => notified.push([cmd, args.title, args.body]),
    connectorCall: async (cmd, args) => {
      calls.push([cmd, args]);
      if (refuse) throw new Error("this run no longer waits for that approval");
    },
    modelChanged: () => redraws++,
    localStorage: { getItem: (k) => store.get(k) ?? null, setItem: (k, v) => store.set(k, v) },
  };
  vm.createContext(context);
  vm.runInContext(read("gui-workflow-alerts.js"), context);
  const run = (code, args = {}) => {
    context.args = args;
    const value = vm.runInContext(code, context);
    // Out of the script's realm, so deepEqual compares values.
    if (typeof value?.then === "function") return value;
    return value && typeof value === "object" ? JSON.parse(JSON.stringify(value)) : value;
  };
  return { run, notified, store, calls, redraws: () => redraws };
}

test("a run that just failed notifies once, with the workflow and why, and stays on Needs you until dismissed", () => {
  const { run, notified, store } = app();
  const check = { at: "", error: null, failed_runs: [failed("r1", 2)] };
  run("onWorkflowAlerts(args.check, args.now)", { check, now: NOW });
  run("onWorkflowAlerts(args.check, args.now)", { check, now: NOW });
  assert.deepEqual(notified, [["notify_os", "Workflow failed: Resolve labeled GitHub issues", "opus is a high-tier model"]], "the second check of the same run says nothing");
  assert.deepEqual(run("workflowAlertCards().map((c) => [c.key, c.kind, c.title, c.line])"), [["workflow:r1", "workflow", "Resolve labeled GitHub issues", "opus is a high-tier model"]]);

  run('dismissWorkflowAlert("r1")');
  assert.equal(run("workflowAlertCards().length"), 0);
  const again = app(store);
  again.run("onWorkflowAlerts(args.check, args.now)", { check, now: NOW });
  assert.deepEqual([again.notified, again.run("workflowAlertCards().length")], [[], 0], "a restart neither notifies nor shows a run it already did");
});

test("a run that failed long before this device heard of it gets a card but no notification, and a run no longer listed is forgotten", () => {
  const { run, notified, store } = app();
  run("onWorkflowAlerts(args.check, args.now)", { check: { failed_runs: [failed("old", 120)] }, now: NOW });
  assert.deepEqual([notified, run("workflowAlertCards().length")], [[], 1]);
  run("onWorkflowAlerts(args.check, args.now)", { check: { failed_runs: [] }, now: NOW });
  assert.deepEqual([run("workflowAlertCards().length"), store.get("pinned.workflow-alerts.seen")], [0, "[]"], "the seen ids never outgrow the check's list");
  run("onWorkflowAlerts(null, args.now)", { now: NOW });
  assert.equal(run("workflowAlertCards().length"), 0, "a store with no check yet has nothing to show");
});

test("a long reason is cut, and an empty one still says the run stopped", () => {
  const { run } = app();
  const long = run("workflowAlertText(args.f)", { f: failed("r", 0, "x".repeat(400)) });
  assert.equal(long.body.length, 240);
  assert.equal(run("workflowAlertText(args.f).body", { f: failed("r", 0, " ") }), "it stopped without saying why");
});

const approval = (run, minutesAgo) => ({ run, workflow: "c1", workflow_name: "Fix issues", node: "ok", name: "Merge?", text: "Merge acme/app#7?", asked_at: new Date(NOW - minutesAgo * 60000).toISOString(), expires_at: NOW / 1000 + 3600 });

test("an approval asks once with a notification, shows Approve on Needs you, and answering sends the run's step", async () => {
  const { run, notified, calls } = app();
  const check = { failed_runs: [failed("r0", 1)], approvals: [approval("r1", 1)] };
  run("onWorkflowAlerts(args.check, args.now)", { check, now: NOW });
  run("onWorkflowAlerts(args.check, args.now)", { check, now: NOW });
  assert.deepEqual(notified.map(([, title, body]) => [title, body]), [["Workflow failed: Resolve labeled GitHub issues", "opus is a high-tier model"], ["Approve? Fix issues", "Merge acme/app#7?"]]);
  const cards = run("workflowAlertCards().map((c) => [c.kind, c.title, c.where])");
  assert.deepEqual(cards, [["workflow-approval", "Merge acme/app#7?", "Fix issues"], ["workflow", "Resolve labeled GitHub issues", "Workflow"]], "the ask before the failure");

  await run("decideWorkflowApproval(workflowAlertCards()[0], true)");
  assert.deepEqual(JSON.parse(JSON.stringify(calls)), [["decide_workflow_approval", { run: "r1", node: "ok", asked_at: check.approvals[0].asked_at, approve: true }]], "the answer names the request it answers");
  assert.deepEqual(run("workflowAlertCards().map((c) => c.kind)"), ["workflow"], "the answered card goes at once");
  run("onWorkflowAlerts(args.check, args.now)", { check: { failed_runs: check.failed_runs, approvals: [] }, now: NOW });
  assert.equal(run("workflowAnswered.size"), 0, "the next check that no longer lists it forgets the answer");
});

test("an answer the hub refuses brings the card back", async () => {
  const { run } = app(new Map(), true);
  run("onWorkflowAlerts(args.check, args.now)", { check: { approvals: [approval("r1", 1)] }, now: NOW });
  await run("decideWorkflowApproval(workflowAlertCards()[0], false)");
  assert.deepEqual(run("workflowAlertCards().map((c) => c.kind)"), ["workflow-approval"]);
});

test("an approval card's key survives an HTML attribute, and signing out forgets the last account's cards", () => {
  const { run } = app();
  run("onWorkflowAlerts(args.check, args.now)", { check: { failed_runs: [failed("r0", 1)], approvals: [approval("r1", 1)] }, now: NOW });
  const key = run("workflowAlertCards()[0].key");
  assert.doesNotMatch(key, /[\u0000-\u001f]/, "no control character, which an HTML parser would replace");
  run("resetWorkflowAlerts()");
  assert.equal(run("workflowAlertCards().length"), 0);
});

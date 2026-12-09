/** request-state: what this surface shows, and when. */
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");

const source = read("gui-request-state.js");
const pure = () => {
  const context = {};
  vm.createContext(context);
  const code = source.slice(source.indexOf("const STUCK_AFTER_SECONDS"), source.indexOf("/* pure start */")) + source.slice(source.indexOf("/* pure start */"), source.indexOf("/* pure end */"));
  vm.runInContext(`${code}\nthis.api = { STUCK_AFTER_SECONDS, REQUEST_STATES, requestStateOf, stepsLabel, stepsFinished, requestLine };`, context);
  return context.api;
};
const facts = (over) => ({ phase: "done", role: undefined, limited: false, idle: 0, proof: false, markedAt: 0, activeAt: 100, ...over });

test("index.html loads gui-request-state.js and its styles", () => {
  const html = read("index.html");
  assert.ok(html.includes('<script src="gui-request-state.js"></script>'));
  assert.ok(html.includes('<link rel="stylesheet" href="gui-request-state.css">'));
});

test("a turn that runs is working until it has been quiet for ten minutes, then stuck", () => {
  const { requestStateOf, STUCK_AFTER_SECONDS } = pure();
  assert.equal(requestStateOf(facts({ phase: "working", idle: 30 })), "working");
  assert.equal(requestStateOf(facts({ phase: "working", idle: STUCK_AFTER_SECONDS - 1 })), "working");
  assert.equal(requestStateOf(facts({ phase: "working", idle: STUCK_AFTER_SECONDS })), "stuck");
  assert.equal(requestStateOf(facts({ phase: "working", idle: 0 })), "working", "a thread whose steps are not loaded never reads as stuck");
});

test("a question or an approval needs you, a failure is stuck, and a usage limit or a running worker is a wait", () => {
  const { requestStateOf } = pure();
  assert.equal(requestStateOf(facts({ phase: "asking" })), "needs");
  assert.equal(requestStateOf(facts({ phase: "input" })), "needs");
  assert.equal(requestStateOf(facts({ phase: "failed" })), "stuck");
  assert.equal(requestStateOf(facts({ phase: "failed", limited: true })), "waiting");
  assert.equal(requestStateOf(facts({ phase: "delegating" })), "waiting");
});

test("a finished turn is ready to review only with proof, and a worker is never asked to be marked", () => {
  const { requestStateOf } = pure();
  assert.equal(requestStateOf(facts({ proof: false })), null, "a plain answer has no request to review");
  assert.equal(requestStateOf(facts({ proof: true })), "review");
  assert.equal(requestStateOf(facts({ proof: true, role: "orchestrator" })), "review");
  assert.equal(requestStateOf(facts({ proof: true, role: "worker" })), null);
  assert.equal(requestStateOf(facts({ phase: "idle", proof: true })), null);
});

test("a mark makes the request done until the thread moves again", () => {
  const { requestStateOf } = pure();
  assert.equal(requestStateOf(facts({ proof: true, markedAt: 150, activeAt: 100 })), "done");
  assert.equal(requestStateOf(facts({ proof: true, markedAt: 150, activeAt: 150 })), "done");
  assert.equal(requestStateOf(facts({ proof: true, markedAt: 150, activeAt: 200 })), "review", "new activity after the mark reopens it");
  assert.equal(requestStateOf(facts({ phase: "working", markedAt: 150, activeAt: 200 })), "working");
});

test("steps read as 3 of 5 and finish when every step is completed", () => {
  const { stepsLabel, stepsFinished } = pure();
  const steps = [{ status: "completed" }, { status: "completed" }, { status: "completed" }, { status: "in_progress" }, { status: "pending" }];
  assert.equal(stepsLabel(steps), "3 of 5");
  assert.equal(stepsLabel([]), "");
  assert.equal(stepsLabel(undefined), "");
  assert.equal(stepsFinished(steps), false);
  assert.equal(stepsFinished(steps.map(() => ({ status: "completed" }))), true);
  assert.equal(stepsFinished([]), false);
});

test("a card's line says how long it is stuck and what the proof is", () => {
  const { requestLine } = pure();
  const steps = [{ status: "completed" }, { status: "pending" }];
  assert.equal(requestLine({ state: "stuck", idle: 18 * 60 + 5, steps }), "Stuck for 18m");
  assert.equal(requestLine({ state: "stuck", idle: 0, steps }), "Stopped");
  assert.equal(requestLine({ state: "review", pr: 409, steps }), "PR #409 ready to review");
  assert.equal(requestLine({ state: "review", pr: null, steps: [{ status: "completed" }, { status: "completed" }] }), "2 of 2 steps done, ready to review");
  assert.equal(requestLine({ state: "done", steps }), "Done");
  assert.equal(requestLine({ state: "working", steps }), "1 of 2");
  assert.equal(requestLine({ state: "working", steps: [] }), "");
});

test("only a thread that is not a worker can be marked done", () => {
  assert.ok(source.includes('const canMarkDone = (tab) => tab.view.role !== "worker";'));
  assert.ok(source.includes('if (!canMarkDone(tab) || requestState(tab) !== "review") return;'));
});

test("the sidebar, the pill and the alerts read the request state", () => {
  const sidebar = read("gui-sidebar.js");
  assert.ok(sidebar.includes('request === "stuck" && phase === "working"'));
  assert.ok(sidebar.includes("done: markDone"));
  const main = read("main.js");
  assert.ok(main.includes("requestCounts(shown)"));
  assert.ok(main.includes("function alertStuck(tab)"));
  assert.ok(read("gui-request-state.js").includes("alertStuck(tab)"));
});

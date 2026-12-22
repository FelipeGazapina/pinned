import assert from "node:assert/strict";
import test from "node:test";
import {
  addTrigger,
  append,
  collisions,
  connect,
  disconnect,
  ERROR,
  groups,
  isAllLinearJoin,
  joinInputs,
  joinProblem,
  layout,
  legacyThreadSteps,
  missingSubjectSource,
  move,
  newNode,
  nextCaseId,
  nodeCapabilities,
  orTargets,
  PICKER_TYPES,
  ports,
  remove,
  resetIds,
  splice,
  startingGraph,
  triggersOf,
  watchOf,
  triggerFromWatch,
  validate,
  approveProblem,
  branchOnOutcomes,
  switchProblem,
  COL,
  OUT,
  ROW,
} from "./graph.js";

test("ports on classify branches", () => {
  const node = {
    type: "classify",
    branchOn: "kind",
    questions: [{ name: "kind", ask: "?", choices: [{ id: "a", label: "A" }, { id: "b", label: "B" }] }],
    fallback: { kind: "extra" },
    gate: { kind: "decide" },
  };
  assert.deepEqual(
    ports(node).map((p) => p.id),
    ["a", "b", "fallback", "nowhere"],
  );
});

test("splice inserts node and shifts right column", () => {
  resetIds(0);
  const graph = {
    nodes: [
      { id: "trigger-1", name: "T", position: [0, 0], type: "trigger", watch: { kind: "called" } },
      { id: "talk-2", name: "A", position: [COL, 0], type: "talk", prompt: "" },
      { id: "talk-3", name: "B", position: [COL * 2, 0], type: "talk", prompt: "" },
    ],
    edges: [
      { from: "trigger-1", port: OUT, to: "talk-2" },
      { from: "talk-2", port: OUT, to: "talk-3" },
    ],
  };
  const inserted = newNode("talk", graph);
  inserted.id = "talk-4";
  const after = splice(graph, { from: "trigger-1", port: OUT, to: "talk-2" }, inserted);
  assert.deepEqual(after, {
    nodes: [
      { id: "trigger-1", name: "T", position: [0, 0], type: "trigger", watch: { kind: "called" } },
      { id: "talk-4", name: "talk", position: [COL, 0], type: "talk", prompt: "" },
      { id: "talk-2", name: "A", position: [COL * 2, 0], type: "talk", prompt: "" },
      { id: "talk-3", name: "B", position: [COL * 3, 0], type: "talk", prompt: "" },
    ],
    edges: [
      { from: "trigger-1", port: OUT, to: "talk-4" },
      { from: "talk-4", port: OUT, to: "talk-2" },
      { from: "talk-2", port: OUT, to: "talk-3" },
    ],
  });
});

test("append and connect", () => {
  resetIds(10);
  let graph = {
    nodes: [{ id: "trigger-11", name: "T", position: [0, 0], type: "trigger", watch: { kind: "called" } }],
    edges: [],
  };
  const stop = newNode("stop", graph);
  graph = append(graph, "trigger-11", OUT, stop);
  assert.equal(graph.edges.length, 1);
  graph = connect(graph, "trigger-11", OUT, stop.id);
  assert.equal(graph.edges.length, 1);
  const stop2 = newNode("stop", graph);
  graph = { ...graph, nodes: [...graph.nodes, stop2] };
  graph = connect(graph, "trigger-11", OUT, stop2.id);
  assert.equal(graph.edges.length, 2);
  graph = disconnect(graph, graph.edges[1]);
  assert.equal(graph.edges.length, 1);
});

test("remove bridges single-out node", () => {
  const graph = {
    nodes: [
      { id: "a", name: "a", position: [0, 0], type: "talk", prompt: "" },
      { id: "b", name: "b", position: [COL, 0], type: "talk", prompt: "" },
      { id: "c", name: "c", position: [COL * 2, 0], type: "talk", prompt: "" },
    ],
    edges: [
      { from: "a", port: OUT, to: "b" },
      { from: "b", port: OUT, to: "c" },
    ],
  };
  const after = remove(graph, "b");
  assert.deepEqual(after.edges, [{ from: "a", port: OUT, to: "c" }]);
  assert.deepEqual(
    after.nodes.map((n) => n.id),
    ["a", "c"],
  );
});

test("move and validate", () => {
  const graph = {
    nodes: [
      { id: "t", name: "T", position: [0, 0], type: "trigger", watch: { kind: "called" } },
      { id: "x", name: "X", position: [COL, 0], type: "stop" },
    ],
    edges: [{ from: "t", port: OUT, to: "x" }],
  };
  const moved = move(graph, "x", [400, 50]);
  assert.deepEqual(moved.nodes[1].position, [400, 50]);
  assert.equal(validate(moved, () => true), null);
  assert.match(validate({ nodes: [], edges: [] }, () => true), /trigger/);
});

test("an approve step has approved, rejected and expired ports, waits a day by default, and at most a week", () => {
  resetIds();
  const approve = newNode("approve", { nodes: [], edges: [] });
  assert.deepEqual([approve.type, approve.name, approve.text, approve.timeoutMinutes], ["approve", "Approve", "", 1440]);
  assert.deepEqual(ports(approve).map((p) => [p.id, p.label]), [["out", "approved"], ["rejected", "rejected"], ["expired", "expired"]]);
  assert.ok(PICKER_TYPES.includes("approve"));
  const graph = (minutes) => ({
    nodes: [{ id: "t", name: "T", position: [0, 0], type: "trigger", watch: { kind: "called" } }, { ...approve, timeoutMinutes: minutes }],
    edges: [{ from: "t", port: OUT, to: approve.id }],
  });
  assert.equal(validate(graph(60), () => true), null);
  for (const bad of [0, 10081, 1.5, Number.NaN]) assert.match(validate(graph(bad), () => true), /between 1 minute and a week/, String(bad));
  assert.equal(approveProblem({ type: "stop" }), null);
});

function branchFixture() {
  const ids = ["a", "b", "c", "d"];
  const ys = [-1.5, -0.5, 0.5, 1.5].map((row) => row * ROW);
  return {
    nodes: [
      { id: "trigger-1", name: "Trigger", position: [0, 0], type: "trigger", watch: { kind: "slack-mention", channel: "ops" } },
      {
        id: "classify-1",
        name: "Sort",
        position: [COL, 0],
        type: "classify",
        branchOn: "kind",
        questions: [{ name: "kind", ask: "?", choices: ids.map((id) => ({ id, label: id.toUpperCase() })) }],
        gate: { kind: "direct" },
        fallback: { kind: "none" },
      },
      ...ids.map((id, i) => ({ id: `talk-${id}`, name: id.toUpperCase(), position: [COL * 2, ys[i]], type: "talk", prompt: id })),
    ],
    edges: [
      { from: "trigger-1", port: OUT, to: "classify-1" },
      ...ids.map((id) => ({ from: "classify-1", port: id, to: `talk-${id}` })),
    ],
  };
}

test("layout boxes do not intersect on the branch fixture, after splice, or after append", () => {
  resetIds(0);
  let graph = branchFixture();
  assert.deepEqual(collisions(layout(graph)), []);
  const inserted = newNode("talk", graph);
  graph = splice(graph, { from: "trigger-1", port: OUT, to: "classify-1" }, inserted);
  assert.deepEqual(
    graph.nodes.map((n) => [n.id, n.position]),
    [
      ["trigger-1", [0, 0]],
      [inserted.id, [COL, 0]],
      ["classify-1", [COL * 2, 0]],
      ["talk-a", [COL * 3, -225]],
      ["talk-b", [COL * 3, -75]],
      ["talk-c", [COL * 3, 75]],
      ["talk-d", [COL * 3, 225]],
    ],
  );
  assert.deepEqual(collisions(layout(graph)), []);
  graph = disconnect(graph, graph.edges.find((e) => e.to === "talk-d"));
  const stop = newNode("stop", graph);
  graph = append(graph, "classify-1", "d", stop);
  assert.equal(graph.edges.find((e) => e.port === "d").to, stop.id);
  assert.deepEqual(collisions(layout(graph)), []);
});

test("ports on a switch are its cases, then otherwise", () => {
  const node = {
    type: "switch",
    cases: [
      { id: "no", equals: "no" },
      { id: "later", equals: "later" },
    ],
  };
  assert.deepEqual(ports(node), [
    { id: "no", label: "no" },
    { id: "later", label: "later" },
    { id: OUT, label: "otherwise" },
  ]);
});

test("picker offers switch after classify", () => {
  assert.equal(PICKER_TYPES[PICKER_TYPES.indexOf("classify") + 1], "switch");
});

test("a new Read Convex data step has no connection yet, reads every table and continues on out", () => {
  resetIds(0);
  const graph = { nodes: [{ id: "trigger-1", name: "T", position: [0, 0], type: "trigger", watch: { kind: "called" } }], edges: [] };
  const step = newNode("convex-data", graph, "trigger-1");
  assert.deepEqual(step, { id: "convex-data-1", name: "convex-data", position: [0, 0], type: "convex-data", connection: "", tables: null });
  assert.deepEqual(ports(step), [{ id: OUT, label: "" }]);
  assert.ok(PICKER_TYPES.includes("convex-data"), "the add-step menu offers it");
});

test("a typed case equals becomes its port id", () => {
  assert.equal(nextCaseId([], "no"), "no");
  assert.equal(nextCaseId([{ id: "no", equals: "no" }], "no"), "no-1");
  assert.equal(nextCaseId([], ""), "case-1");
  assert.equal(nextCaseId([], "out"), "out-1");
  assert.equal(nextCaseId([], "not sure"), "case-1");
});

test("a new switch follows the nearest upstream classify and its first question", () => {
  resetIds(0);
  const graph = {
    nodes: [
      { id: "trigger-1", name: "Trigger", position: [0, 0], type: "trigger", watch: { kind: "called" } },
      { id: "early", name: "Early", position: [COL, 0], type: "classify", questions: [{ name: "kind", ask: "?", choices: [] }] },
      {
        id: "late",
        name: "Late",
        position: [COL * 2, 40],
        type: "classify",
        questions: [
          { name: "agent", ask: "?", choices: [{ id: "no", label: "no" }] },
          { name: "kind", ask: "?", choices: [] },
        ],
      },
      { id: "talk-1", name: "Talk", position: [COL * 3, 40], type: "talk", prompt: "" },
    ],
    edges: [
      { from: "trigger-1", port: OUT, to: "early" },
      { from: "early", port: OUT, to: "late" },
      { from: "late", port: OUT, to: "talk-1" },
    ],
  };
  const fromTalk = newNode("switch", graph, "talk-1");
  assert.equal(fromTalk.classify, "late");
  assert.equal(fromTalk.question, "agent");
  assert.deepEqual(fromTalk.cases, []);
  assert.equal(fromTalk.name, "Stops on agent");
  assert.deepEqual(ports(fromTalk), [{ id: OUT, label: "otherwise" }]);

  const fromEarly = newNode("switch", graph, "early");
  assert.equal(fromEarly.classify, "early");
  assert.equal(fromEarly.question, "kind");
  assert.equal(fromEarly.name, "Stops on kind");

  const rightmost = newNode("switch", graph);
  assert.equal(rightmost.classify, "late");
  assert.equal(rightmost.question, "agent");

  const blank = newNode("switch", { nodes: [{ id: "t", name: "T", position: [0, 0], type: "trigger", watch: { kind: "called" } }], edges: [] }, "t");
  assert.equal(blank.classify, "");
  assert.equal(blank.question, "");
  assert.equal(blank.name, "switch");
  assert.deepEqual(blank.cases, []);
});

test("validate requires a switch to name a classify question", () => {
  const graph = {
    nodes: [
      { id: "t", name: "T", position: [0, 0], type: "trigger", watch: { kind: "called" } },
      { id: "c", name: "Sort", position: [COL, 0], type: "classify", questions: [{ name: "agent", ask: "?", choices: [] }] },
      { id: "s", name: "Stops when agent is no", position: [COL * 2, 0], type: "switch", classify: "missing", question: "agent", cases: [{ id: "no", equals: "no" }] },
    ],
    edges: [
      { from: "t", port: OUT, to: "c" },
      { from: "c", port: OUT, to: "s" },
    ],
  };
  assert.match(validate(graph, () => true), /classify/);
  graph.nodes[2].classify = "talk";
  graph.nodes.push({ id: "talk", name: "Talk", position: [COL * 3, 0], type: "talk", prompt: "" });
  assert.match(validate(graph, () => true), /classify/);
  graph.nodes[2].classify = "c";
  graph.nodes[2].question = "kind";
  assert.match(validate(graph, () => true), /question/);
  graph.nodes[2].question = "agent";
  assert.equal(validate(graph, () => true), null);
  graph.nodes[2].cases = [{ id: "out", equals: "no" }];
  assert.match(validate(graph, () => true), /otherwise/);
  graph.nodes[2].cases = [{ id: "no", equals: "no" }, { id: "no", equals: "NO" }];
  assert.match(validate(graph, () => true), /repeats the port “no”/);
});

test("a switch with three cases stays clear after splice", () => {
  resetIds(0);
  const cases = [
    { id: "no", equals: "no" },
    { id: "later", equals: "later" },
    { id: "never", equals: "never" },
  ];
  const portIds = [...cases.map((item) => item.id), OUT];
  const ys = portIds.map((_, idx) => (idx - (portIds.length - 1) / 2) * ROW);
  let graph = {
    nodes: [
      { id: "trigger-1", name: "Trigger", position: [0, 0], type: "trigger", watch: { kind: "called" } },
      {
        id: "ask",
        name: "Ask",
        position: [COL, 0],
        type: "classify",
        questions: [{ name: "agent", ask: "?", choices: cases.map((item) => ({ id: item.id, label: item.equals })) }],
      },
      {
        id: "s1",
        name: "Stops when agent is no",
        position: [COL * 2, 0],
        type: "switch",
        classify: "ask",
        question: "agent",
        cases,
      },
      ...portIds.map((id, i) => ({
        id: `tail-${id}`,
        name: id,
        position: [COL * 3, ys[i]],
        type: id === OUT ? "talk" : "stop",
        ...(id === OUT ? { prompt: "" } : {}),
      })),
    ],
    edges: [
      { from: "trigger-1", port: OUT, to: "ask" },
      { from: "ask", port: OUT, to: "s1" },
      ...portIds.map((id) => ({ from: "s1", port: id, to: `tail-${id}` })),
    ],
  };
  assert.deepEqual(
    ports(graph.nodes.find((n) => n.id === "s1")).map((p) => p.label),
    ["no", "later", "never", "otherwise"],
  );
  assert.deepEqual(collisions(layout(graph)), []);
  const inserted = newNode("talk", graph);
  graph = splice(graph, { from: "ask", port: OUT, to: "s1" }, inserted);
  assert.deepEqual(graph.nodes.find((n) => n.id === "s1").position, [COL * 3, 0]);
  assert.deepEqual(graph.nodes.find((n) => n.id === "tail-no").position, [COL * 4, -225]);
  assert.deepEqual(graph.nodes.find((n) => n.id === "tail-later").position, [COL * 4, -75]);
  assert.deepEqual(graph.nodes.find((n) => n.id === "tail-never").position, [COL * 4, 75]);
  assert.deepEqual(graph.nodes.find((n) => n.id === "tail-out").position, [COL * 4, 225]);
  assert.deepEqual(collisions(layout(graph)), []);
});

test("a migrated classify then a switch per stopping question does not overlap", () => {
  resetIds(0);
  let graph = {
    nodes: [{ id: "trigger", name: "Trigger", position: [0, 0], type: "trigger", watch: { kind: "called" } }],
    edges: [],
  };
  const classify = {
    id: "ask",
    name: "Ask",
    position: [0, 0],
    type: "classify",
    model: "typesafe-ai/jev",
    instructions: "Sort",
    questions: [
      { name: "kind", ask: "What does it ask for?", choices: [{ id: "bug", label: "bug" }, { id: "critique", label: "critique" }] },
      { name: "agent", ask: "Can a coding agent handle it?", choices: [{ id: "yes", label: "yes" }, { id: "no", label: "no" }] },
    ],
    branchOn: null,
    gate: { kind: "direct" },
    fallback: { kind: "none" },
  };
  graph = append(graph, "trigger", OUT, classify);
  graph = append(graph, "ask", OUT, {
    id: "sw-kind",
    name: "Stops on kind",
    position: [0, 0],
    type: "switch",
    classify: "ask",
    question: "kind",
    cases: [{ id: "critique", equals: "critique" }],
  });
  graph = append(graph, "sw-kind", OUT, {
    id: "sw-agent",
    name: "Stops when agent is no",
    position: [0, 0],
    type: "switch",
    classify: "ask",
    question: "agent",
    cases: [{ id: "no", equals: "no" }],
  });
  graph = append(graph, "sw-kind", "critique", { id: "stop-critique", name: "critique", position: [0, 0], type: "stop" });
  graph = append(graph, "sw-agent", "no", { id: "stop-no", name: "no", position: [0, 0], type: "stop" });
  graph = append(graph, "sw-agent", OUT, { id: "talk", name: "Talk", position: [0, 0], type: "talk", prompt: "" });
  assert.deepEqual(ports(graph.nodes.find((n) => n.id === "ask")), [{ id: OUT, label: "" }]);
  assert.equal(validate(graph, () => true), null);
  assert.deepEqual(collisions(layout(graph)), []);
  assert.deepEqual(
    graph.nodes.map((n) => [n.id, n.position]),
    [
      ["trigger", [0, 0]],
      ["ask", [COL, 0]],
      ["sw-kind", [COL * 2, 0]],
      ["sw-agent", [COL * 3, 75]],
      ["stop-critique", [COL * 3, -75]],
      ["stop-no", [COL * 4, 0]],
      ["talk", [COL * 4, 150]],
    ],
  );
});

test("newNode skips an id the graph already uses", () => {
  resetIds(0);
  const graph = {
    nodes: [{ id: "talk-1", name: "talk", position: [0, 0], type: "talk", prompt: "" }],
    edges: [],
  };
  assert.equal(newNode("talk", graph).id, "talk-2");
});

test("starting graph is a trigger and a session, with no migrated classify", () => {
  const graph = startingGraph({
    folder: "/repo",
    model: "sonnet",
    trigger: {
      kind: "slack-message",
      channel: "ops",
      decide: { model: "typesafe-ai/jev", instructions: "Sort", categories: [{ name: "bug" }, { name: "question" }], fallback: null },
    },
  });
  assert.deepEqual(
    graph.nodes.map((n) => n.type),
    ["trigger", "session"],
  );
  assert.deepEqual(graph.nodes[0].watch, { kind: "slack-message", channel: "ops" });
  assert.deepEqual(graph.edges, [{ from: "trigger-1", port: OUT, to: "session-2" }]);
  assert.equal(graph.nodes[1].folder, "/repo");
  assert.equal(graph.nodes[1].model, "sonnet");
});

test("a linear change trigger round-trips through the graph watch", () => {
  const status = { kind: "linear-status", from: "Todo", to: "Done", scope: { team: "ENG", project: "Hub" }, by: "not-me" };
  assert.deepEqual(watchOf(status), status);
  assert.deepEqual(triggerFromWatch(watchOf(status)), status);
  const assigned = { kind: "linear-assigned", to: { kind: "user", id: "u-ana", name: "Ana" }, scope: { team: "", project: "" }, by: "anyone" };
  assert.deepEqual(triggerFromWatch(watchOf(assigned)), assigned);
  assert.deepEqual(watchOf({ kind: "linear-assigned", to: { kind: "me", id: "stale" } }).to, { kind: "me" });
});

test("an observability trigger round-trips through the graph watch with its source", () => {
  const observes = { kind: "observability", source: { kind: "posthog" } };
  assert.deepEqual(watchOf(observes), observes);
  assert.deepEqual(triggerFromWatch(observes), observes);
  assert.deepEqual(triggerFromWatch(watchOf(observes)), observes);
});

test("manual and schedule triggers round-trip through the graph watch", () => {
  const manual = { kind: "manual" };
  assert.deepEqual(watchOf(manual), manual);
  assert.deepEqual(triggerFromWatch(watchOf(manual)), manual);

  const scheduled = { kind: "schedule", schedule: { kind: "cron", expr: "0 9 * * 1-5" }, tz: "America/Sao_Paulo" };
  assert.deepEqual(watchOf(scheduled), scheduled);
  assert.deepEqual(triggerFromWatch(watchOf(scheduled)), scheduled);
});

test("a github-issue trigger round-trips through the graph watch and startingGraph, with and without a label, preserving null placeholders", () => {
  const labeled = { kind: "github-issue", repo: "acme/app", label: "claude" };
  assert.deepEqual(watchOf(labeled), labeled);
  assert.deepEqual(triggerFromWatch(watchOf(labeled)), labeled);
  const anyIssue = { kind: "github-issue", repo: "acme/app", label: "" };
  assert.deepEqual(watchOf({ kind: "github-issue", repo: "acme/app" }), anyIssue);
  assert.deepEqual(triggerFromWatch(watchOf(anyIssue)), anyIssue);
  const imported = { kind: "github-issue", repo: null, label: null };
  assert.deepEqual(watchOf(imported), imported);
  assert.deepEqual(triggerFromWatch(watchOf(imported)), imported);
  const graph = startingGraph({ trigger: labeled, repo: "acme/app" });
  assert.deepEqual(graph.nodes[0].watch, labeled);
  assert.equal(graph.nodes[1].repo, "acme/app");
});

test("a github-pr trigger round-trips through the graph watch and startingGraph with drafts, forks, and null placeholders", () => {
  const full = { kind: "github-pr", repo: "acme/app", on: "checks-failed", base: "main", label: "ci", drafts: true, forks: true };
  assert.deepEqual(watchOf(full), full);
  assert.deepEqual(triggerFromWatch(watchOf(full)), full);

  const minimal = { kind: "github-pr", repo: "acme/app", on: "opened", base: "", label: "" };
  assert.deepEqual(watchOf({ kind: "github-pr", repo: "acme/app", drafts: false, forks: false }), minimal);
  assert.deepEqual(triggerFromWatch(watchOf(minimal)), minimal);
  assert.equal("forks" in watchOf({ kind: "github-pr", repo: "acme/app", forks: false }), false);
  assert.equal("forks" in triggerFromWatch({ kind: "github-pr", repo: "acme/app", forks: false }), false);

  const imported = { kind: "github-pr", repo: null, on: "changes-requested", base: null, label: null };
  assert.deepEqual(watchOf(imported), imported);
  assert.deepEqual(triggerFromWatch(watchOf(imported)), imported);

  const graph = startingGraph({ trigger: full, repo: "acme/app" });
  assert.deepEqual(graph.nodes[0].watch, full);
  assert.equal(graph.nodes[1].repo, "acme/app");
});

test("starting graph keeps a linear status watch", () => {
  const graph = startingGraph({ trigger: { kind: "linear-status", from: "", to: "Ready", scope: { team: "ENG", project: "" }, by: "anyone" } });
  assert.deepEqual(graph.nodes[0].watch, { kind: "linear-status", from: "", to: "Ready", scope: { team: "ENG", project: "" }, by: "anyone" });
});

test("talk and session steps wire an error port", () => {
  assert.deepEqual(ports({ type: "talk", prompt: "" }), [{ id: OUT, label: "" }, { id: ERROR, label: "error" }]);
  assert.deepEqual(ports({ type: "session" }).map((p) => p.id), [OUT, ERROR]);
  assert.deepEqual(ports({ type: "reply", text: "" }).map((p) => p.id), [OUT]);
});

test("post-in-channel is a picker step with one out port that validate accepts under every trigger that starts a run by message or event", () => {
  resetIds(0);
  const trigger = (id, watch) => ({ id, name: "Trigger", position: [0, 0], type: "trigger", watch });
  const linear = trigger("t-lin", { kind: "linear-label", label: "claude" });
  const node = newNode("post-in-channel", { nodes: [linear], edges: [] }, "t-lin");
  assert.deepEqual(node, { id: "post-in-channel-1", name: "Post in a channel", position: [0, 0], type: "post-in-channel", channel: "", text: "" });
  assert.deepEqual(ports(node), [{ id: OUT, label: "" }]);
  assert.equal(PICKER_TYPES[PICKER_TYPES.indexOf("reply") + 1], "post-in-channel");
  assert.equal(newNode("post-in-channel", { nodes: [linear, node], edges: [] }, "t-lin").name, "Post in a channel 2");

  const filled = { ...node, channel: "engg-chat", text: "hi" };
  for (const watch of [
    { kind: "observability", source: { kind: "posthog" } },
    { kind: "github-issue", repo: "acme/app", label: "" },
    { kind: "linear-label", label: "claude" },
    { kind: "slack-mention", channel: "support" },
  ]) {
    const graph = { nodes: [trigger("t", watch), filled], edges: [{ from: "t", port: OUT, to: filled.id }] };
    assert.equal(validate(graph, () => true), null, watch.kind);
  }
});

test("groups box the named steps", () => {
  resetIds(0);
  const graph = {
    nodes: [
      { id: "trigger-1", name: "Trigger", position: [0, 0], type: "trigger", watch: { kind: "called" } },
      { id: "session-2", name: "Run", position: [COL, 0], type: "session", group_name: "Triage" },
      { id: "reply-3", name: "Reply", position: [COL * 2, 0], type: "reply", group_name: "Triage" },
      { id: "stop-4", name: "Stop", position: [COL * 3, 0], type: "stop", group_name: "" },
    ],
    edges: [],
  };
  const [box] = groups(graph);
  assert.equal(box.name, "Triage");
  assert.ok(box.left <= COL - 99 && box.right > COL * 2 && box.top < 0, JSON.stringify(box));
  assert.deepEqual(groups({ nodes: [], edges: [] }), []);
});

test("join node defaults, ports, picker inclusion, and helpers", () => {
  resetIds(0);
  const graph = startingGraph({ trigger: { kind: "linear-status", from: "", to: "Ready", scope: { team: "", project: "" }, by: "anyone" } });
  const join = newNode("join", graph);
  assert.deepEqual(join, { id: "join-3", name: "Join", position: [0, 0], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 });
  assert.deepEqual(ports(join), [{ id: OUT, label: "" }]);
  assert.ok(PICKER_TYPES.includes("join"));
  assert.equal(triggersOf(graph).length, 1);
});

test("addTrigger AND creates a join, shifts downstream right, rewires edges, and adds a 3rd trigger to the same join", () => {
  resetIds(0);
  let graph = startingGraph({
    trigger: { kind: "linear-status", from: "", to: "Ready to Review", scope: { team: "", project: "" }, by: "anyone" },
  });
  const firstId = graph.nodes[0].id;
  const sessionId = graph.nodes[1].id;

  const second = addTrigger(
    graph,
    { kind: "linear-assigned", to: { kind: "user", id: "u-1", name: "Alice" }, scope: { team: "", project: "" }, by: "anyone" },
    { mode: "and", withTriggerId: firstId },
  );
  graph = second.graph;
  assert.ok(second.joinId, "creates a join node");
  assert.equal(triggersOf(graph).length, 2);
  assert.deepEqual(
    joinInputs(graph, second.joinId).map((n) => n.id),
    [firstId, second.triggerId],
  );
  assert.equal(isAllLinearJoin(graph, second.joinId), true);
  assert.equal(graph.nodes.find((n) => n.id === sessionId).position[0], COL * 2, "downstream shifts right by COL");
  assert.deepEqual(graph.edges, [
    { from: firstId, port: OUT, to: second.joinId },
    { from: second.triggerId, port: OUT, to: second.joinId },
    { from: second.joinId, port: OUT, to: sessionId },
  ]);
  assert.equal(validate(graph, () => true), null);
  assert.deepEqual(collisions(layout(graph)), []);

  const third = addTrigger(
    graph,
    { kind: "slack-mention", channel: "qa" },
    { mode: "and", withTriggerId: firstId },
  );
  graph = third.graph;
  assert.equal(third.joinId, second.joinId, "reuses the existing join node");
  assert.equal(triggersOf(graph).length, 3);
  assert.equal(joinInputs(graph, third.joinId).length, 3);
  assert.equal(isAllLinearJoin(graph, third.joinId), false, "mixed Linear + Slack is no longer all-Linear");
  assert.equal(validate(graph, () => true), null);
  assert.deepEqual(collisions(layout(graph)), []);
});

test("addTrigger OR wires directly into target and hybrid (A AND B) OR C validates cleanly", () => {
  resetIds(0);
  let graph = startingGraph({ trigger: { kind: "linear-status", from: "", to: "Ready", scope: { team: "", project: "" }, by: "anyone" } });
  const t1 = graph.nodes[0].id;
  const session = graph.nodes[1].id;

  const andRes = addTrigger(graph, { kind: "linear-label", label: "urgent" }, { mode: "and", withTriggerId: t1 });
  graph = andRes.graph;

  const orRes = addTrigger(graph, { kind: "slack-mention", channel: "incidents" }, { mode: "or", connectTo: session });
  graph = orRes.graph;
  assert.equal(orRes.joinId, null);
  assert.equal(triggersOf(graph).length, 3);
  assert.ok(graph.edges.some((e) => e.from === orRes.triggerId && e.to === session));
  assert.equal(validate(graph, () => true), null);
  assert.deepEqual(collisions(layout(graph)), []);
});

test("validate catches all multi-trigger and join invalid graphs", () => {
  const baseLinear = (id, label = "bug") => ({ id, name: id, position: [0, 0], type: "trigger", watch: { kind: "linear-label", label } });
  const join = (id, extra = {}) => ({ id, name: id, position: [COL, 0], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60, ...extra });
  const stop = (id) => ({ id, name: id, position: [COL * 2, 0], type: "stop" });

  assert.equal(validate({ nodes: [stop("s")], edges: [] }, () => true), "Add a trigger node.");

  assert.match(
    validate(
      {
        nodes: [baseLinear("t1"), baseLinear("t2"), stop("s")],
        edges: [
          { from: "t1", port: OUT, to: "s" },
          { from: "s", port: OUT, to: "t2" },
        ],
      },
      () => true,
    ),
    /Nothing may connect into a trigger/,
  );

  assert.match(
    validate(
      {
        nodes: [baseLinear("t1"), { id: "t2", name: "Manual", position: [0, ROW], type: "trigger", watch: { kind: "manual" } }],
        edges: [],
      },
      () => true,
    ),
    /cannot be combined with other triggers/,
  );

  assert.match(
    validate(
      {
        nodes: [baseLinear("t1"), { id: "t2", name: "Called", position: [0, ROW], type: "trigger", watch: { kind: "called" } }],
        edges: [],
      },
      () => true,
    ),
    /cannot be combined with other triggers/,
  );

  assert.match(
    validate({ nodes: [baseLinear("t1"), join("j1")], edges: [{ from: "t1", port: OUT, to: "j1" }] }, () => true),
    /at least two triggers/,
  );

  assert.match(
    validate(
      {
        nodes: [baseLinear("t1"), { id: "k", name: "Talk", position: [COL, 0], type: "talk", prompt: "" }, join("j1")],
        edges: [
          { from: "t1", port: OUT, to: "j1" },
          { from: "k", port: OUT, to: "j1" },
        ],
      },
      () => true,
    ),
    /can only join triggers/,
  );

  assert.match(
    validate(
      {
        nodes: [baseLinear("t1"), join("j1")],
        edges: [
          { from: "t1", port: OUT, to: "j1" },
          { from: "t1", port: OUT, to: "j1" },
        ],
      },
      () => true,
    ),
    /duplicate edge/,
  );

  assert.match(
    validate(
      {
        nodes: [
          baseLinear("t1"),
          { id: "t2", name: "Cron", position: [0, ROW], type: "trigger", watch: { kind: "schedule", schedule: { kind: "cron", expr: "0 9 * * *" }, tz: "UTC" } },
          join("j1"),
        ],
        edges: [
          { from: "t1", port: OUT, to: "j1" },
          { from: "t2", port: OUT, to: "j1" },
        ],
      },
      () => true,
    ),
    /cannot join trigger/,
  );

  for (const badWindow of [0, -5, 10081, 1.5, Number.NaN]) {
    const g = {
      nodes: [baseLinear("t1"), baseLinear("t2"), join("j1", { windowMinutes: badWindow })],
      edges: [
        { from: "t1", port: OUT, to: "j1" },
        { from: "t2", port: OUT, to: "j1" },
      ],
    };
    assert.match(validate(g, () => true), /between 1 and 10080/, `window=${badWindow}`);
    assert.match(joinProblem(g, g.nodes[2]), /between 1 and 10080/, `joinProblem window=${badWindow}`);
  }

  assert.match(
    validate(
      {
        nodes: [
          baseLinear("t1"),
          baseLinear("t2"),
          { id: "a", name: "A", position: [COL, 0], type: "talk", prompt: "" },
          { id: "b", name: "B", position: [COL * 2, 0], type: "talk", prompt: "" },
        ],
        edges: [
          { from: "t1", port: OUT, to: "a" },
          { from: "t2", port: OUT, to: "b" },
          { from: "b", port: OUT, to: "a" },
          { from: "a", port: OUT, to: "b" },
        ],
      },
      () => true,
    ),
    /cycle/,
  );
});

test("validate and nodeCapabilities compute union of capabilities through a join", () => {
  const obs = { id: "t-obs", name: "PostHog", position: [0, 0], type: "trigger", watch: { kind: "observability", source: { kind: "posthog" } } };
  const lin = { id: "t-lin", name: "Linear", position: [0, ROW], type: "trigger", watch: { kind: "linear-label", label: "bug" } };
  const slk = { id: "t-slk", name: "Slack", position: [0, ROW * 2], type: "trigger", watch: { kind: "slack-mention", channel: "ops" } };
  const j = { id: "j1", name: "Join", position: [COL, 0], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 };
  const moveCol = { id: "m1", name: "Move", position: [COL * 2, 0], type: "move-column", column: "In Dev" };
  const reply = { id: "r1", name: "Reply", position: [COL * 2, 0], type: "reply", text: "On it" };

  const obsOnly = { nodes: [obs, moveCol], edges: [{ from: "t-obs", port: OUT, to: "m1" }] };
  assert.match(validate(obsOnly, () => true), /observability trigger does not give it/);
  assert.equal(nodeCapabilities(obsOnly, "m1").lacksSubject, true);

  const obsPlusLinear = {
    nodes: [obs, lin, j, moveCol],
    edges: [
      { from: "t-obs", port: OUT, to: "j1" },
      { from: "t-lin", port: OUT, to: "j1" },
      { from: "j1", port: OUT, to: "m1" },
    ],
  };
  assert.equal(validate(obsPlusLinear, () => true), null);
  assert.deepEqual(nodeCapabilities(obsPlusLinear, "m1"), { hasThread: false, hasIssue: true, lacksSubject: false, lacksThread: true });

  const obsPlusSlack = {
    nodes: [obs, slk, j, reply],
    edges: [
      { from: "t-obs", port: OUT, to: "j1" },
      { from: "t-slk", port: OUT, to: "j1" },
      { from: "j1", port: OUT, to: "r1" },
    ],
  };
  assert.equal(validate(obsPlusSlack, () => true), null);
  assert.deepEqual(nodeCapabilities(obsPlusSlack, "r1"), { hasThread: true, hasIssue: false, lacksSubject: false, lacksThread: false });
});

test("addTrigger OR from a trigger feeding a Join wires to the Join's downstream target instead of the Join", () => {
  resetIds(0);
  let graph = startingGraph({ trigger: { kind: "linear-status", from: "", to: "Ready", scope: { team: "", project: "" }, by: "anyone" } });
  const a = graph.nodes[0].id;
  const session = graph.nodes[1].id;

  const andRes = addTrigger(graph, { kind: "linear-label", label: "urgent" }, { mode: "and", withTriggerId: a });
  graph = andRes.graph;
  const joinId = andRes.joinId;

  assert.deepEqual(orTargets(graph, a), [session]);

  const orRes = addTrigger(graph, { kind: "slack-mention", channel: "incidents" }, { mode: "or", fromTriggerId: a });
  graph = orRes.graph;
  const c = orRes.triggerId;

  assert.equal(orRes.joinId, null);
  assert.ok(graph.edges.some((e) => e.from === c && e.port === OUT && e.to === session));
  assert.equal(graph.edges.some((e) => e.from === c && e.to === joinId), false);
  assert.equal(validate(graph, () => true), null);
  assert.deepEqual(collisions(layout(graph)), []);

  const multiOr = addTrigger(graph, { kind: "linear-label", label: "sev0" }, { mode: "or", connectTo: [session, session] });
  assert.equal(multiOr.graph.edges.filter((e) => e.from === multiOr.triggerId && e.to === session).length, 1);
});

test("remove deduplicates bridged edges when deleting a Join whose trigger also feeds the step, and connect skips duplicates", () => {
  const a = { id: "t1", name: "A", position: [0, 0], type: "trigger", watch: { kind: "linear-label", label: "bug" } };
  const b = { id: "t2", name: "B", position: [0, ROW], type: "trigger", watch: { kind: "slack-mention", channel: "ops" } };
  const join = { id: "j1", name: "Join", position: [COL, 0], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 };
  const step = { id: "s1", name: "Run", position: [COL * 2, 0], type: "session", prompt: "" };
  let graph = {
    nodes: [a, b, join, step],
    edges: [
      { from: a.id, port: OUT, to: join.id },
      { from: b.id, port: OUT, to: join.id },
      { from: join.id, port: OUT, to: step.id },
      { from: a.id, port: OUT, to: step.id },
    ],
  };

  const reconnected = connect(graph, a.id, OUT, step.id);
  assert.equal(reconnected.edges.filter((e) => e.from === a.id && e.to === step.id).length, 1);

  const after = remove(graph, join.id);
  assert.equal(after.edges.filter((e) => e.from === a.id && e.port === OUT && e.to === step.id).length, 1);
  assert.equal(after.edges.filter((e) => e.from === b.id && e.port === OUT && e.to === step.id).length, 1);
  assert.equal(after.edges.length, 2);
});

test("validate and nodeCapabilities require a Slack thread on every path into reply, page, file-issue, and take-issue", () => {
  const slk = { id: "t-slk", name: "Slack", position: [0, 0], type: "trigger", watch: { kind: "slack-mention", channel: "ops" } };
  const lin = { id: "t-lin", name: "Linear", position: [0, ROW], type: "trigger", watch: { kind: "linear-label", label: "bug" } };
  const manual = { id: "t-man", name: "Manual", position: [0, 0], type: "trigger", watch: { kind: "manual" } };
  const sched = { id: "t-sch", name: "Cron", position: [0, 0], type: "trigger", watch: { kind: "schedule", schedule: { kind: "cron", expr: "0 9 * * *" }, tz: "UTC" } };
  const j = { id: "j1", name: "Join", position: [COL, 0], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 };

  const threadSteps = [
    { id: "n1", name: "Reply", position: [COL * 2, 0], type: "reply", text: "On it" },
    { id: "n1", name: "Page", position: [COL * 2, 0], type: "page", group: "@oncall" },
    { id: "n1", name: "File", position: [COL * 2, 0], type: "file-issue", team: "ENG", label: "", assignee: "", title: "Bug", description: "" },
    { id: "n1", name: "Take", position: [COL * 2, 0], type: "take-issue", issue: "" },
  ];

  for (const step of threadSteps) {
    const slackOrLinear = {
      nodes: [slk, lin, step],
      edges: [
        { from: slk.id, port: OUT, to: step.id },
        { from: lin.id, port: OUT, to: step.id },
      ],
    };
    assert.deepEqual(nodeCapabilities(slackOrLinear, step.id), { hasThread: true, hasIssue: true, lacksSubject: false, lacksThread: true }, step.type);
    assert.match(validate(slackOrLinear, () => true), /needs a Slack thread on every path into it/, step.type);

    const joined = {
      nodes: [slk, lin, j, step],
      edges: [
        { from: slk.id, port: OUT, to: j.id },
        { from: lin.id, port: OUT, to: j.id },
        { from: j.id, port: OUT, to: step.id },
      ],
    };
    assert.deepEqual(nodeCapabilities(joined, step.id), { hasThread: true, hasIssue: true, lacksSubject: false, lacksThread: false }, `join ${step.type}`);
    assert.equal(validate(joined, () => true), null, `join ${step.type}`);

    const byHand = { nodes: [manual, step], edges: [{ from: manual.id, port: OUT, to: step.id }] };
    assert.equal(validate(byHand, () => true), null, `manual -> ${step.type}`);
    assert.equal(nodeCapabilities(byHand, step.id).lacksThread, false, `manual -> ${step.type}`);

    const scheduled = { nodes: [sched, step], edges: [{ from: sched.id, port: OUT, to: step.id }] };
    assert.equal(validate(scheduled, () => true), `“${step.name}” needs a Slack thread or a Linear issue, which a schedule trigger does not give it.`);
    assert.deepEqual(nodeCapabilities(scheduled, step.id), { hasThread: false, hasIssue: false, lacksSubject: true, lacksThread: true }, `schedule -> ${step.type}`);
  }
});

test("a schedule reaches a session and a channel post, alone or beside another trigger, and a missing subject names it", () => {
  const sched = { id: "t-sch", name: "Cron", position: [0, 0], type: "trigger", watch: { kind: "schedule", schedule: { kind: "cron", expr: "0 9 * * *" }, tz: "UTC" } };
  const issue = { id: "t-gh", name: "GitHub", position: [0, ROW], type: "trigger", watch: { kind: "github-issue", repo: "acme/app", label: "claude" } };
  const session = { id: "s1", name: "Run session", position: [COL, 0], type: "session", prompt: "" };
  const post = { id: "p1", name: "Post", position: [COL * 2, 0], type: "post-in-channel", channel: "eng", text: "Done" };
  const move = { id: "m1", name: "Move", position: [COL * 2, 0], type: "move-column", column: "Done" };
  const into = (triggers, last) => ({ nodes: [...triggers, session, last], edges: [...triggers.map((t) => ({ from: t.id, port: OUT, to: "s1" })), { from: "s1", port: OUT, to: last.id }] });
  assert.equal(validate(into([sched], post), () => true), null);
  assert.equal(validate(into([sched, issue], post), () => true), null);
  assert.equal(missingSubjectSource(into([sched], move), "m1"), "a schedule trigger");
  assert.equal(missingSubjectSource(into([sched, issue], move), "m1"), "a GitHub, observability or schedule trigger");
});

test("orTargets and addTrigger OR on a trigger feeding both a direct step and a Join connect to both targets", () => {
  resetIds(0);
  const a = { id: "t1", name: "A", position: [0, 0], type: "trigger", watch: { kind: "linear-label", label: "bug" } };
  const b = { id: "t2", name: "B", position: [0, ROW], type: "trigger", watch: { kind: "linear-status", from: "", to: "Ready", scope: { team: "", project: "" }, by: "anyone" } };
  const join = { id: "j1", name: "Join", position: [COL, ROW], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 };
  const review = { id: "s-review", name: "Review", position: [COL, 0], type: "session", prompt: "Review" };
  const deploy = { id: "s-deploy", name: "Deploy", position: [COL * 2, ROW], type: "session", prompt: "Deploy" };
  const graph = {
    nodes: [a, b, join, review, deploy],
    edges: [
      { from: a.id, port: OUT, to: review.id },
      { from: a.id, port: OUT, to: join.id },
      { from: b.id, port: OUT, to: join.id },
      { from: join.id, port: OUT, to: deploy.id },
    ],
  };

  assert.deepEqual(orTargets(graph, a.id), [review.id, deploy.id]);

  const withDup = { ...graph, edges: [...graph.edges, { from: join.id, port: OUT, to: review.id }] };
  assert.deepEqual(orTargets(withDup, a.id), [review.id, deploy.id]);

  const res = addTrigger(graph, { kind: "slack-mention", channel: "incidents" }, { mode: "or", fromTriggerId: a.id });
  assert.equal(res.joinId, null);
  assert.ok(res.graph.edges.some((e) => e.from === res.triggerId && e.to === review.id));
  assert.ok(res.graph.edges.some((e) => e.from === res.triggerId && e.to === deploy.id));
  assert.equal(res.graph.edges.some((e) => e.from === res.triggerId && e.to === join.id), false);
  assert.equal(validate(res.graph, () => true), null);
  assert.deepEqual(collisions(layout(res.graph)), []);
});

test("addTrigger AND on a trigger feeding both a direct step and a Join guards both paths", () => {
  resetIds(0);
  const a = { id: "t1", name: "A", position: [0, 0], type: "trigger", watch: { kind: "linear-label", label: "bug" } };
  const b = { id: "t2", name: "B", position: [0, ROW], type: "trigger", watch: { kind: "linear-status", from: "", to: "Ready", scope: { team: "", project: "" }, by: "anyone" } };
  const join = { id: "j1", name: "Join", position: [COL, ROW], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 };
  const review = { id: "s-review", name: "Review", position: [COL, 0], type: "session", prompt: "Review" };
  const deploy = { id: "s-deploy", name: "Deploy", position: [COL * 2, ROW], type: "session", prompt: "Deploy" };
  const graph = {
    nodes: [a, b, join, review, deploy],
    edges: [
      { from: a.id, port: OUT, to: review.id },
      { from: a.id, port: OUT, to: join.id },
      { from: b.id, port: OUT, to: join.id },
      { from: join.id, port: OUT, to: deploy.id },
    ],
  };

  const res = addTrigger(graph, { kind: "slack-mention", channel: "qa" }, { mode: "and", withTriggerId: a.id });
  const cId = res.triggerId;
  const newJoinId = res.joinId;

  assert.ok(newJoinId && newJoinId !== join.id, "creates a new Join for the direct path");
  assert.equal(res.graph.edges.some((e) => e.from === a.id && e.to === review.id), false, "no unguarded direct edge from A to Review");
  assert.deepEqual(
    joinInputs(res.graph, join.id).map((n) => n.id),
    [a.id, b.id, cId],
    "existing Deploy Join now requires the new trigger too",
  );
  assert.deepEqual(
    joinInputs(res.graph, newJoinId).map((n) => n.id),
    [a.id, cId],
    "new Review Join requires both A and the new trigger",
  );
  assert.ok(res.graph.edges.some((e) => e.from === newJoinId && e.to === review.id));
  assert.ok(res.graph.edges.some((e) => e.from === join.id && e.to === deploy.id));
  assert.equal(validate(res.graph, () => true), null);
  assert.deepEqual(collisions(layout(res.graph)), []);
});

test("legacyThreadSteps and validate allow stored Linear + Page by (id, kind) while rejecting kind swaps and observability", () => {
  const lin = { id: "t1", name: "Bug", position: [0, 0], type: "trigger", watch: { kind: "linear-label", label: "bug" } };
  const obs = { id: "t1", name: "PostHog", position: [0, 0], type: "trigger", watch: { kind: "observability", source: { kind: "posthog" } } };
  const page = { id: "p1", name: "Page team", position: [COL, 0], type: "page", group: "@oncall" };
  const stored = { nodes: [lin, page], edges: [{ from: "t1", port: OUT, to: "p1" }] };

  const legacy = legacyThreadSteps(stored);
  assert.deepEqual([...legacy], ["p1\0page"]);
  assert.equal(validate(stored, () => true, legacy), null, "stored Linear + Page validates with legacy set");
  assert.match(validate(stored, () => true), /needs a Slack thread on every path into it/, "new Linear + Page still fails");

  const swappedKind = {
    nodes: [lin, { id: "p1", name: "Reply", position: [COL, 0], type: "reply", text: "hi" }],
    edges: [{ from: "t1", port: OUT, to: "p1" }],
  };
  assert.match(validate(swappedKind, () => true, legacy), /needs a Slack thread on every path into it/, "changing step kind under same id is rejected");

  const switchedToObs = { nodes: [obs, page], edges: [{ from: "t1", port: OUT, to: "p1" }] };
  assert.match(validate(switchedToObs, () => true, legacy), /observability trigger does not give it/, "observability + Page is still rejected");
});

test("validate allows Join(github-pr, linear) -> move-column and Join(github-issue, slack) -> reply while rejecting unjoined OR paths", () => {
  const pr = { id: "t-pr", name: "PR", position: [0, 0], type: "trigger", watch: { kind: "github-pr", repo: "acme/app", on: "approved", base: "", label: "" } };
  const iss = { id: "t-iss", name: "Issue", position: [0, 0], type: "trigger", watch: { kind: "github-issue", repo: "acme/app", label: "bug" } };
  const lin = { id: "t-lin", name: "Linear", position: [0, ROW], type: "trigger", watch: { kind: "linear-label", label: "bug" } };
  const slk = { id: "t-slk", name: "Slack", position: [0, ROW], type: "trigger", watch: { kind: "slack-mention", channel: "ops" } };
  const j = { id: "j1", name: "Join", position: [COL, 0], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 };
  const mv = { id: "m1", name: "Move", position: [COL * 2, 0], type: "move-column", column: "Done" };
  const rep = { id: "r1", name: "Reply", position: [COL * 2, 0], type: "reply", text: "Done" };

  assert.equal(
    validate({ nodes: [pr, lin, j, mv], edges: [{ from: pr.id, port: OUT, to: j.id }, { from: lin.id, port: OUT, to: j.id }, { from: j.id, port: OUT, to: mv.id }] }, () => true),
    null,
  );
  assert.match(
    validate({ nodes: [pr, lin, mv], edges: [{ from: pr.id, port: OUT, to: mv.id }, { from: lin.id, port: OUT, to: mv.id }] }, () => true),
    /which a GitHub pull request trigger does not give it/,
  );
  assert.equal(
    validate({ nodes: [iss, slk, j, rep], edges: [{ from: iss.id, port: OUT, to: j.id }, { from: slk.id, port: OUT, to: j.id }, { from: j.id, port: OUT, to: rep.id }] }, () => true),
    null,
  );
  assert.match(
    validate({ nodes: [iss, slk, rep], edges: [{ from: iss.id, port: OUT, to: rep.id }, { from: slk.id, port: OUT, to: rep.id }] }, () => true),
    /which a GitHub issue trigger does not give it/,
  );
});

test("branch on outcomes puts a switch on vars.outcome after the session, with a case per outcome and the old next step on otherwise", () => {
  resetIds(40);
  let graph = {
    nodes: [
      { id: "trigger-1", name: "T", position: [0, 0], type: "trigger", watch: { kind: "called" } },
      { id: "session-1", name: "Fix", position: [1, 0], type: "session", outcomes: ["fixed", " blocked ", "fixed", ""] },
      { id: "stop-1", name: "Stop", position: [2, 0], type: "stop" },
    ],
    edges: [
      { from: "trigger-1", port: OUT, to: "session-1" },
      { from: "session-1", port: OUT, to: "stop-1" },
    ],
  };
  const made = branchOnOutcomes(graph, "session-1");
  const sw = made.graph.nodes.find((n) => n.id === made.switchId);
  assert.equal(sw.value, "vars.outcome");
  assert.deepEqual(sw.cases.map((c) => [c.id, c.equals]), [["fixed", "fixed"], ["blocked", "blocked"]]);
  const from = (id) => made.graph.edges.filter((e) => e.from === id).map((e) => [e.port, e.to]);
  assert.deepEqual(from("session-1"), [[OUT, made.switchId]]);
  assert.deepEqual(from(made.switchId), [[OUT, "stop-1"]]);
  assert.equal(switchProblem(made.graph, sw), null);
  graph = { ...graph, nodes: graph.nodes.map((n) => (n.id === "session-1" ? { ...n, outcomes: [] } : n)) };
  assert.equal(branchOnOutcomes(graph, "session-1"), null);
});

test("a switch on a run value needs a known root and no classify", () => {
  const graph = { nodes: [], edges: [] };
  const sw = { id: "switch-1", name: "Route", type: "switch", value: "vars.outcome", cases: [{ id: "done", equals: "done" }] };
  assert.equal(switchProblem(graph, sw), null);
  assert.match(switchProblem(graph, { ...sw, value: "outcome" }), /must read a value under/);
  assert.match(switchProblem(graph, { ...sw, value: "env.outcome" }), /must read a value under/);
  assert.match(switchProblem(graph, { ...sw, value: "" }), /must follow a classify node/);
  assert.match(switchProblem(graph, { ...sw, cases: [{ id: "x" }, { id: "x" }] }), /repeats the port/);
});

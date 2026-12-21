import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import * as PinnedGraph from "./graph.js";
import * as PinnedSchedule from "./schedule-rule.js";
import * as transfer from "./workflow-transfer.js";
import "./workflow-transfer-load.js";

const {
  WORKFLOW_EXPORT_KIND,
  WORKFLOW_EXPORT_VERSION,
  MAX_WORKFLOW_FILE_BYTES,
  workflowFileName,
  exportWorkflow,
  formatWorkflowExport,
  parseWorkflowImport,
  toPersonalDraft,
  toTeamWizardDraft,
} = transfer;

const guiTransferSrc = readFileSync(new URL("./gui-workflow-transfer.js", import.meta.url), "utf8");
const settingsSrc = ["settings", "gui-workflow-runs", "gui-workflow-list"].map((name) => readFileSync(new URL(`./${name}.js`, import.meta.url), "utf8")).join("\n");
const teamsBotsSrc = readFileSync(new URL("./gui-teams-bots.js", import.meta.url), "utf8");
const teamStoreSrc = readFileSync(new URL("./gui-team-store.js", import.meta.url), "utf8");
const teamNavSrc = readFileSync(new URL("./gui-team-nav.js", import.meta.url), "utf8");
const indexHtml = readFileSync(new URL("./index.html", import.meta.url), "utf8");

const flush = async () => {
  for (let i = 0; i < 6; i++) await new Promise((resolve) => setImmediate(resolve));
};
const plain = (v) => JSON.parse(JSON.stringify(v));

test("workflow-transfer-load attaches codec on globalThis and index.html wires all workflow-transfer assets", () => {
  assert.equal(globalThis.PinnedWorkflowTransfer.WORKFLOW_EXPORT_KIND, "pinned-workflow");
  assert.match(indexHtml, /<script type="module" src="workflow-transfer-load\.js"><\/script>/);
  assert.match(indexHtml, /<script src="gui-workflow-transfer\.js"><\/script>/);
  assert.match(indexHtml, /<link rel="stylesheet" href="gui-workflow-transfer\.css">/);
});

test("workflowFileName slugs names into kebab-case .workflow.json and caps length", () => {
  assert.equal(workflowFileName("PR Reviewer — Acme!"), "pr-reviewer-acme.workflow.json");
  assert.equal(workflowFileName("Revisão Rápida"), "revisao-rapida.workflow.json");
  assert.equal(workflowFileName("   !!!  "), "workflow.json");
  assert.equal(workflowFileName(""), "workflow.json");
  const longName = "a".repeat(80);
  assert.equal(workflowFileName(longName), `${"a".repeat(64)}.workflow.json`);
});

test("exportWorkflow strips all connector, account, machine, repo, team, and runtime fields", () => {
  const dirtyConnector = {
    id: "c-secret-123",
    name: "  Bug Triage  ",
    enabled: true,
    since: "2026-01-01T00:00:00Z",
    handled: ["ISS-1"],
    created: { "C1:1": { issue: "ISS-2" } },
    followed: { "C1:1": { ts: "1" } },
    paged: { "C1:1": { at: 10 } },
    folder: "/Users/alice/secret-repo",
    repo: "github.com/acme/private-repo",
    machine: "mac-mini-01",
    account: "acct-work",
    slackBot: "UB999",
    columns: { picked: "Analyzing", coding: "In Dev", review: "Ready" },
    team: "ENG",
    label: "urgent",
    model: "sonnet",
    effort: "medium",
    permissionMode: "acceptEdits",
    worktree: true,
    proof: false,
    fix: "ask",
    instructions: "Check tests first.",
    trigger: {
      kind: "slack-message",
      channel: "ops-alerts",
      apps: true,
      decide: {
        model: "typesafe-ai/jev",
        instructions: "Sort incoming alerts.",
        fallback: "question",
        categories: [
          { name: "bug", description: "Broken behavior", workflow: "c-target-1", mention: "@oncall" },
          { name: "question", description: "Needs answer", workflow: "c-target-2", mention: "eng" },
        ],
      },
    },
    ask: {
      model: "typesafe-ai/jev",
      instructions: "Classify item",
      questions: [{ name: "kind", ask: "Bug or question?", choices: ["bug", "question"], stopOn: ["question"] }],
    },
    graph: { nodes: [{ id: "t", name: "Trigger", position: [0, 0], type: "trigger", watch: { kind: "slack-message", channel: "ops-alerts" } }], edges: [] },
  };
  const dirtyBot = {
    workflow: "c-secret-123",
    name: "Fallback Bot Name",
    owner: "acct-owner",
    calls: {
      before_irreversible: { kind: "group", handle: "deploy" },
      in_doubt: { kind: "person", account: "acct-bob" },
      on_limit: { kind: "owner" },
      on_failure: { kind: "owner" },
    },
    on: true,
    on_by: "acct-owner",
    off_note: "Paused by admin",
    skipped: [{ reason: "off", count: 3 }],
    once: true,
    limits: { usd: 12.5, minutes: 45 },
  };

  const exported = exportWorkflow(dirtyConnector, dirtyBot);
  assert.deepEqual(exported, {
    kind: WORKFLOW_EXPORT_KIND,
    version: WORKFLOW_EXPORT_VERSION,
    name: "Bug Triage",
    model: "sonnet",
    effort: "medium",
    permissionMode: "acceptEdits",
    worktree: true,
    proof: false,
    fix: "ask",
    instructions: "Check tests first.",
    trigger: {
      kind: "slack-message",
      apps: true,
      decide: {
        model: "typesafe-ai/jev",
        instructions: "Sort incoming alerts.",
        categories: [
          { name: "bug", description: "Broken behavior" },
          { name: "question", description: "Needs answer" },
        ],
        fallback: "question",
      },
    },
    ask: {
      model: "typesafe-ai/jev",
      instructions: "Classify item",
      questions: [{ name: "kind", ask: "Bug or question?", choices: ["bug", "question"], stopOn: ["question"] }],
    },
    graph: { nodes: [{ id: "t", name: "Trigger", position: [0, 0], type: "trigger" }], edges: [] },
    bot: {
      once: true,
      limits: { usd: 12.5, minutes: 45 },
    },
  });

  const serialized = formatWorkflowExport(dirtyConnector, dirtyBot);
  assert.ok(serialized.endsWith("\n"));
  for (const forbidden of [
    "c-secret-123",
    "secret-repo",
    "private-repo",
    "mac-mini-01",
    "acct-work",
    "UB999",
    "ops-alerts",
    "c-target-1",
    "@oncall",
    "acct-owner",
    "acct-bob",
    "Paused by admin",
    "Analyzing",
  ]) {
    assert.ok(!serialized.includes(forbidden), `exported JSON must not leak ${forbidden}`);
  }
});

test("exportWorkflow sanitizes every trigger kind and omits invalid bot limits", () => {
  assert.deepEqual(exportWorkflow({ name: "L", trigger: { kind: "linear-label", label: "secret" } }).trigger, { kind: "linear-label" });
  assert.deepEqual(
    exportWorkflow({ name: "S", trigger: { kind: "linear-status", from: "Todo", to: "Done", scope: { team: "ENG", project: "Core" }, by: "not-me" } }).trigger,
    { kind: "linear-status", from: null, to: null, scope: { team: null, project: null }, by: "not-me" },
  );
  assert.deepEqual(
    exportWorkflow({ name: "S2", trigger: { kind: "linear-status", from: "", to: " Done ", scope: { team: "", project: " " }, by: "anyone" } }).trigger,
    { kind: "linear-status", from: "", to: null, scope: { team: "", project: "" }, by: "anyone" },
  );
  assert.deepEqual(
    exportWorkflow({ name: "A", trigger: { kind: "linear-assigned", to: { kind: "user", id: "u1", name: "Ada" }, scope: { team: "ENG" }, by: "me" } }).trigger,
    { kind: "linear-assigned", to: { kind: "user" }, scope: { team: null, project: "" }, by: "me" },
  );
  assert.deepEqual(
    exportWorkflow({ name: "A2", trigger: { kind: "linear-assigned", to: { kind: "nobody" }, by: "anyone" } }).trigger,
    { kind: "linear-assigned", to: { kind: "nobody" }, scope: { team: "", project: "" }, by: "anyone" },
  );
  assert.deepEqual(exportWorkflow({ name: "SM", trigger: { kind: "slack-mention", channel: "#ops" } }).trigger, { kind: "slack-mention" });
  assert.deepEqual(exportWorkflow({ name: "C", trigger: { kind: "called" } }).trigger, { kind: "called" });
  assert.deepEqual(
    exportWorkflow({ name: "O", trigger: { kind: "observability", source: { kind: "posthog", project: "12345" } } }).trigger,
    { kind: "observability", source: { kind: "posthog", project: null } },
  );
  assert.deepEqual(exportWorkflow({ name: "O2", trigger: { kind: "observability", source: { kind: "posthog" } } }).trigger, { kind: "observability", source: { kind: "posthog" } });
  assert.deepEqual(
    exportWorkflow({ name: "CR", trigger: { kind: "schedule", schedule: { kind: "cron", expr: "0 9 * * 1-5" }, tz: "UTC" } }).trigger,
    { kind: "schedule", schedule: { kind: "cron", expr: "0 9 * * 1-5" }, tz: "UTC" },
  );
  assert.deepEqual(exportWorkflow({ name: "B", trigger: { kind: "manual" } }, { once: false, limits: { usd: 0, minutes: 10 } }).bot, { once: false });
  assert.deepEqual(exportWorkflow({ name: "B2", trigger: { kind: "manual" } }, { once: false, limits: { usd: 5, minutes: 0.5 } }).bot, { once: false });
});

test("exportWorkflow and parseWorkflowImport sanitize all 15 graph node types strictly", () => {
  const fullGraph = {
    nodes: [
      { id: "n-trig", name: "Start", position: [0.4, 0.6], type: "trigger", watch: { kind: "slack-mention", channel: "#secret" } },
      {
        id: "n-cls",
        name: "Sort",
        position: [230, 0],
        group_name: "Triage",
        type: "classify",
        model: "typesafe-ai/jev",
        instructions: "Sort it",
        questions: [{ name: "kind", ask: "What?", choices: [{ id: "bug", label: "Bug", description: "A bug" }] }],
        branchOn: "kind",
        gate: { kind: "decide", unsureBelow: 0.55, pageAt: 0.9 },
        fallback: { kind: "existing", port: "bug" },
      },
      { id: "n-sw", name: "Check", position: [460, 0], type: "switch", classify: "n-cls", question: "kind", cases: [{ id: "bug", equals: "bug" }] },
      { id: "n-talk", name: "Talk", position: [690, 0], type: "talk", prompt: "Explain the fix" },
      {
        id: "n-sess",
        name: "Session",
        position: [920, 0],
        type: "session",
        prompt: "Fix bug",
        folder: "/secret/dir",
        repo: "github.com/acme/priv",
        account: "acct-1",
        model: "opus",
        effort: "xhigh",
        permission: "auto",
        worktree: true,
        instructions: "Run tests",
      },
      { id: "n-page", name: "oncall", position: [1150, 0], type: "page", group: "oncall" },
      { id: "n-sp", name: "Picked", position: [1380, 0], type: "stage-picked" },
      { id: "n-rep", name: "Reply", position: [1610, 0], type: "reply", text: "On it!" },
      { id: "n-file", name: "File", position: [1840, 0], type: "file-issue", team: "ENG", label: "bug", assignee: "ada", title: "Crash", description: "Details" },
      { id: "n-take", name: "Take", position: [2070, 0], type: "take-issue", issue: "ENG-42" },
      { id: "n-move", name: "Move", position: [2300, 0], type: "move-column", column: "In Progress" },
      { id: "n-proof", name: "Proof", position: [2530, 0], type: "proof" },
      { id: "n-conv", name: "Convex", position: [2760, 0], type: "convex-data", connection: "prod-db", tables: ["users"] },
      { id: "n-bunny", name: "Bunny", position: [2875, 0], type: "bunny-storage", zone: "media-prod", prefix: "workflows/reels/", mode: "full" },
      { id: "n-call", name: "Call", position: [2990, 0], type: "call", workflow: "c-other" },
      { id: "n-stop", name: "Stop", position: [3220, 0], type: "stop" },
    ],
    edges: [
      { from: "n-trig", port: "out", to: "n-cls" },
      { from: "n-cls", port: "bug", to: "n-sw" },
      { from: "n-sw", port: "bug", to: "n-sess" },
      { from: "n-sess", port: "out", to: "n-stop" },
    ],
  };

  const exported = exportWorkflow({ name: "All Nodes", trigger: { kind: "slack-mention", channel: "#secret" }, graph: fullGraph });
  const byId = Object.fromEntries(exported.graph.nodes.map((n) => [n.id, n]));

  assert.deepEqual(byId["n-trig"], { id: "n-trig", name: "Start", position: [0, 1], type: "trigger" });
  assert.equal(byId["n-cls"].group_name, "Triage");
  assert.deepEqual(byId["n-cls"].gate, { kind: "decide", unsureBelow: 0.55, pageAt: 0.9 });
  assert.deepEqual(byId["n-cls"].fallback, { kind: "existing", port: "bug" });
  assert.deepEqual(byId["n-sess"], {
    id: "n-sess",
    name: "Session",
    position: [920, 0],
    type: "session",
    prompt: "Fix bug",
    model: "opus",
    effort: "xhigh",
    permission: "auto",
    worktree: true,
    instructions: "Run tests",
  });
  assert.deepEqual(byId["n-page"], { id: "n-page", name: "Page a group", position: [1150, 0], type: "page" });
  assert.deepEqual(byId["n-file"], { id: "n-file", name: "File", position: [1840, 0], type: "file-issue", title: "Crash", description: "Details" });
  assert.deepEqual(byId["n-take"], { id: "n-take", name: "Take", position: [2070, 0], type: "take-issue" });
  assert.deepEqual(byId["n-move"], { id: "n-move", name: "Move", position: [2300, 0], type: "move-column" });
  assert.deepEqual(byId["n-conv"], { id: "n-conv", name: "Convex", position: [2760, 0], type: "convex-data", tables: [] });
  assert.deepEqual(byId["n-bunny"], { id: "n-bunny", name: "Bunny", position: [2875, 0], type: "bunny-storage", zone: null, prefix: null, mode: "full" });
  assert.deepEqual(byId["n-call"], { id: "n-call", name: "Call", position: [2990, 0], type: "call" });

  const reparsed = parseWorkflowImport(JSON.stringify(exported));
  assert.deepEqual(reparsed, exported);

  const personal = toPersonalDraft(reparsed);
  const pById = Object.fromEntries(personal.graph.nodes.map((n) => [n.id, n]));
  assert.deepEqual(pById["n-trig"].watch, { kind: "slack-mention", channel: "" });
  assert.equal(pById["n-sess"].folder, "");
  assert.equal(pById["n-sess"].repo, "");
  assert.equal(pById["n-sess"].account, "");
  assert.equal(pById["n-page"].group, "");
  assert.equal(pById["n-file"].team, "");
  assert.equal(pById["n-file"].label, "");
  assert.equal(pById["n-file"].assignee, "");
  assert.equal(pById["n-take"].issue, "");
  assert.equal(pById["n-move"].column, "");
  assert.equal(pById["n-conv"].connection, "");
  assert.deepEqual(pById["n-conv"].tables, [], "a step limited to some tables never opens to all of them");
  assert.equal(pById["n-bunny"].zone, null, "a step pinned to a zone never falls back to account default on import");
  assert.equal(pById["n-bunny"].prefix, null, "a step confined to a folder never opens to zone root on import");
  assert.equal(pById["n-bunny"].mode, "full");
  assert.equal(pById["n-call"].workflow, "");
});

test("post-in-channel exports its message and never its channel; an import gives the step an empty channel and the same text", () => {
  const text = "{{vars.slack_message}} for {{trigger.title}}";
  const trigger = { kind: "observability", source: { kind: "posthog", project: "" } };
  const graph = {
    nodes: [
      { id: "t", name: "Start", position: [0, 0], type: "trigger", watch: trigger },
      { id: "p", name: "Tell the team", position: [230, 0], type: "post-in-channel", channel: "#ops-private", text },
    ],
    edges: [{ from: "t", port: "out", to: "p" }],
  };
  const exported = exportWorkflow({ name: "Post", trigger, graph });
  assert.deepEqual(exported.graph.nodes[1], { id: "p", name: "Tell the team", position: [230, 0], type: "post-in-channel", text });
  assert.doesNotMatch(JSON.stringify(exported), /ops-private/);

  const personal = toPersonalDraft(parseWorkflowImport(JSON.stringify(exported)));
  assert.deepEqual(personal.graph.nodes[1], { id: "p", name: "Tell the team", position: [230, 0], type: "post-in-channel", channel: "", text });
});

test("a workflow this app can't carry whole is refused, never exported or imported as something else", () => {
  const graph = (...nodes) => ({ nodes: [{ id: "t", name: "T", position: [0, 0], type: "trigger", watch: { kind: "manual" } }, ...nodes], edges: [] });
  const flow = (over) => ({ name: "Flow", trigger: { kind: "manual" }, ...over });
  const refused = [
    [{ trigger: { kind: "a-newer-trigger" } }, /Unsupported trigger kind "a-newer-trigger"/],
    [{ trigger: { kind: "schedule", schedule: { kind: "once", at: "2026-12-01T09:00" }, tz: "UTC" } }, /repeating cron/],
    [{ graph: graph({ id: "n", name: "N", position: [0, 0], type: "a-newer-step" }) }, /Unsupported graph node type "a-newer-step"/],
    [{ permissionMode: "Plan" }, /Unsupported permission mode "Plan"/],
    [{ graph: graph({ id: "s", name: "S", position: [0, 0], type: "session", prompt: "go", permission: "Plan" }) }, /Unsupported permission mode "Plan"/],
    [{ model: "--danger" }, /cannot start with "-"/],
    [{ effort: "huge" }, /Unsupported effort "huge"/],
    [{ fix: "always" }, /Unsupported fix setting "always"/],
    [{ trigger: { kind: "linear-status", from: "", to: "", by: "not-bots" } }, /Unsupported trigger author "not-bots"/],
    [{ trigger: { kind: "linear-assigned", to: { kind: "me" }, by: "Me" } }, /Unsupported trigger author "Me"/],
    [{ trigger: { kind: "linear-assigned", to: { kind: "team" } } }, /Unsupported assignee "team"/],
    [{ trigger: { kind: "observability", source: { kind: "sentry" } } }, /Unsupported error source "sentry"/],
    [{ graph: graph({ id: "c", name: "C", position: [0, 0], type: "classify", questions: [], gate: { kind: "vote" } }) }, /Unsupported classify gate "vote"/],
    [{ graph: graph({ id: "c", name: "C", position: [0, 0], type: "classify", questions: [], fallback: { kind: "retry" } }) }, /Unsupported classify fallback "retry"/],
    [{ graph: graph({ id: "b", name: "B", position: [0, 0], type: "bunny-storage", zone: "", prefix: "", mode: "admin" }) }, /Unsupported Bunny Storage mode "admin"/],
    [{ ask: { model: "m", questions: [{ name: "kind", ask: "Bug?", choices: ["bug", "other"], stopOn: ["other"] }] } }, /no steps that ask it/],
    [{ trigger: { kind: "slack-message", channel: "", decide: { model: "m", categories: [{ name: "bug" }] } } }, /no steps that ask it/],
  ];
  for (const [over, why] of refused) {
    assert.throws(() => exportWorkflow(flow(over)), why);
    assert.throws(() => parseWorkflowImport({ ...exportWorkflow(flow({})), ...over }), why);
  }
  const effortOf = (effort) => exportWorkflow(flow({ graph: graph({ id: "s", name: "S", position: [0, 0], type: "session", prompt: "go", effort }) })).graph.nodes[1].effort;
  assert.deepEqual([" High ", "ultra", ""].map(effortOf), ["high", "", ""], "a step's effort is read as the hub reads it");
  const all = graph({ id: "c", name: "C", position: [0, 0], type: "convex-data", connection: "dep", tables: null });
  assert.equal(toPersonalDraft(exportWorkflow(flow({ graph: all }))).graph.nodes[1].tables, null);
  const bunnyOpen = graph({ id: "b", name: "B", position: [0, 0], type: "bunny-storage", zone: "", prefix: "", mode: "read_only" });
  const bunnyOpenOut = exportWorkflow(flow({ graph: bunnyOpen }));
  assert.deepEqual(bunnyOpenOut.graph.nodes[1], { id: "b", name: "B", position: [0, 0], type: "bunny-storage", zone: "", prefix: "", mode: "read_only" });
  assert.deepEqual(toPersonalDraft(parseWorkflowImport(JSON.stringify(bunnyOpenOut))).graph.nodes[1], {
    id: "b",
    name: "B",
    position: [0, 0],
    type: "bunny-storage",
    zone: "",
    prefix: "",
    mode: "read_only",
  });
});

test("parseWorkflowImport rejects malformed payloads and strips injected non-portable fields", () => {
  const valid = {
    kind: WORKFLOW_EXPORT_KIND,
    version: WORKFLOW_EXPORT_VERSION,
    name: "Clean",
    trigger: { kind: "manual" },
  };

  assert.throws(() => parseWorkflowImport("x".repeat(MAX_WORKFLOW_FILE_BYTES + 1)), /too large/i);
  assert.throws(() => parseWorkflowImport("{"), /Invalid JSON/);
  assert.throws(() => parseWorkflowImport("[]"), /JSON object/);
  assert.throws(() => parseWorkflowImport({ ...valid, kind: "other" }), /Unsupported workflow file kind/);
  assert.throws(() => parseWorkflowImport({ ...valid, version: 2 }), /Unsupported workflow version/);
  assert.throws(() => parseWorkflowImport({ ...valid, name: "   " }), /non-empty name/);
  assert.throws(() => parseWorkflowImport({ ...valid, model: "-evil" }), /cannot start with "-"/);
  assert.throws(() => parseWorkflowImport({ ...valid, trigger: { kind: "unknown" } }), /Unsupported trigger kind/);
  assert.throws(() => parseWorkflowImport({ ...valid, trigger: { kind: "schedule", schedule: { kind: "once", at: "2026-12-01T09:00" }, tz: "UTC" } }), /cron/);
  assert.throws(() => parseWorkflowImport({ ...valid, trigger: { kind: "schedule", schedule: { kind: "cron", expr: "0 9 * * *" }, tz: "" } }), /timezone/);

  assert.throws(() => parseWorkflowImport({ ...valid, graph: { nodes: [], edges: [] } }), /must contain a trigger/);
  assert.throws(
    () =>
      parseWorkflowImport({
        ...valid,
        graph: {
          nodes: [
            { id: "t1", name: "T1", position: [0, 0], type: "trigger", watch: { kind: "manual" } },
            { id: "t2", name: "T2", position: [0, 0], type: "trigger", watch: { kind: "manual" } },
          ],
          edges: [],
        },
      }),
    /cannot be combined with other triggers/,
  );
  assert.throws(
    () =>
      parseWorkflowImport({
        ...valid,
        graph: {
          nodes: [
            { id: "t1", name: "T", position: [0, 0], type: "trigger", watch: { kind: "manual" } },
            { id: "t1", name: "Dup", position: [230, 0], type: "stop" },
          ],
          edges: [],
        },
      }),
    /Duplicate node id/,
  );
  assert.throws(
    () =>
      parseWorkflowImport({
        ...valid,
        graph: {
          nodes: [
            { id: "t1", name: "T", position: [0, 0], type: "trigger", watch: { kind: "manual" } },
            { id: "s1", name: "S", position: [230, 0], type: "session", model: "--bad" },
          ],
          edges: [{ from: "t1", port: "out", to: "s1" }],
        },
      }),
    /cannot start with "-"/,
  );
  assert.throws(
    () =>
      parseWorkflowImport({
        ...valid,
        graph: {
          nodes: [
            { id: "t1", name: "T", position: [0, 0], type: "trigger", watch: { kind: "manual" } },
            { id: "s1", name: "S", position: [230, 0], type: "stop" },
          ],
          edges: [{ from: "s1", port: "out", to: "t1" }],
        },
      }),
    /connect into the trigger/,
  );
  assert.throws(
    () =>
      parseWorkflowImport({
        ...valid,
        graph: {
          nodes: [
            { id: "t1", name: "T", position: [0, 0], type: "trigger", watch: { kind: "manual" } },
            { id: "sw1", name: "Sw", position: [230, 0], type: "switch", classify: "missing", question: "kind", cases: [] },
          ],
          edges: [],
        },
      }),
    /existing classify node/,
  );

  const injected = parseWorkflowImport({
    ...valid,
    id: "c-injected",
    enabled: true,
    folder: "/etc/passwd",
    repo: "github.com/evil/repo",
    machine: "m-9",
    account: "acct-9",
    slackBot: "UB1",
    team: "ENG",
    label: "hotfix",
    columns: { picked: "X" },
    trigger: { kind: "linear-label", label: "injected-label" },
    bot: { once: true, limits: { usd: 4, minutes: 20 }, owner: "u-9", on: true, calls: { in_doubt: { kind: "group", handle: "ops" } } },
  });
  assert.equal("id" in injected, false);
  assert.equal("folder" in injected, false);
  assert.equal("label" in injected.trigger, false);
  assert.deepEqual(injected.bot, { once: true, limits: { usd: 4, minutes: 20 } });
});

test("toPersonalDraft builds a clean unsaved Connector draft with startingGraph fallback", () => {
  const portable = parseWorkflowImport({
    kind: WORKFLOW_EXPORT_KIND,
    version: WORKFLOW_EXPORT_VERSION,
    name: "Release helper",
    model: "opus",
    effort: "high",
    permissionMode: "auto",
    worktree: true,
    proof: false,
    fix: "off",
    instructions: "Check changelog.",
    trigger: { kind: "manual" },
  });

  const withGraphHelper = toPersonalDraft(portable, { startingGraph: PinnedGraph.startingGraph });
  assert.equal(withGraphHelper.id, "");
  assert.equal(withGraphHelper.enabled, false);
  assert.equal(withGraphHelper.folder, "");
  assert.equal(withGraphHelper.repo, "");
  assert.equal(withGraphHelper.machine, "");
  assert.equal(withGraphHelper.account, "");
  assert.deepEqual(withGraphHelper.trigger, { kind: "manual" });
  assert.deepEqual(withGraphHelper.graph.nodes[0].watch, { kind: "manual" });
  assert.equal(withGraphHelper.graph.nodes[1].model, "opus");

  const withoutHelper = toPersonalDraft(portable);
  assert.equal(withoutHelper.graph.nodes.length, 2);
  assert.equal(withoutHelper.graph.nodes[0].type, "trigger");
  assert.equal(withoutHelper.graph.nodes[1].type, "session");
});

test("toTeamWizardDraft extracts steps, clamps limits by role, preserves portable config, and flags adjustments", () => {
  const portable = exportWorkflow(
    {
      name: "Nightly Audit",
      model: "sonnet",
      effort: "medium",
      permissionMode: "acceptEdits",
      worktree: true,
      proof: true,
      instructions: "Fallback instruction",
      trigger: { kind: "linear-status", from: "Todo", to: "Done", by: "anyone" },
      graph: {
        nodes: [
          { id: "t1", name: "T", position: [0, 0], type: "trigger", watch: { kind: "linear-status", by: "anyone" } },
          { id: "c1", name: "C", position: [230, 0], type: "classify", model: "typesafe-ai/jev", instructions: "Sort", questions: [] },
          { id: "s1", name: "S", position: [460, 0], type: "session", prompt: "1. Run unit tests.\n2. Report failures.", model: "opus", effort: "xhigh", permission: "plan", worktree: true, instructions: "Be strict." },
        ],
        edges: [
          { from: "t1", port: "out", to: "c1" },
          { from: "c1", port: "out", to: "s1" },
        ],
      },
    },
    { once: true, limits: { usd: 50, minutes: 200 } },
  );

  const asMember = toTeamWizardDraft(portable, { policy: { usd: 5, minutes: 30 }, ceilingTimes: 4, isOwner: false });
  assert.equal(asMember.name, "Nightly Audit");
  assert.deepEqual(asMember.steps, ["Run unit tests.", "Report failures."]);
  assert.equal(asMember.trigger, "manual");
  assert.equal(asMember.triggerAdjusted, true);
  assert.equal(asMember.once, true);
  assert.deepEqual(asMember.limits, { usd: 5, minutes: 30 });
  assert.equal(asMember.hasNonLinearGraph, true);
  assert.deepEqual(asMember.connectorConfig, {
    model: "opus",
    effort: "xhigh",
    permissionMode: "plan",
    worktree: true,
    proof: true,
    instructions: "Be strict.",
  });

  const asOwner = toTeamWizardDraft(portable, { policy: { usd: 5, minutes: 30 }, ceilingTimes: 4, isOwner: true });
  assert.deepEqual(asOwner.limits, { usd: 20, minutes: 120 });
});

function createFakeElement(tag = "div") {
  const el = {
    tagName: tag.toUpperCase(),
    id: "",
    className: "",
    innerHTML: "",
    textContent: "",
    value: "",
    disabled: false,
    hidden: false,
    dataset: {},
    attrs: {},
    listeners: {},
    children: [],
    classList: {
      set: new Set(),
      toggle(cls, on) {
        if (on === undefined) this.set.has(cls) ? this.set.delete(cls) : this.set.add(cls);
        else if (on) this.set.add(cls);
        else this.set.delete(cls);
      },
      contains(cls) {
        return this.set.has(cls);
      },
    },
    addEventListener(type, fn) {
      (this.listeners[type] ??= []).push(fn);
    },
    scrollIntoView() {},
    emit(type, event = {}) {
      for (const fn of this.listeners[type] ?? []) fn(event);
    },
    hasAttribute(name) {
      return name in this.attrs;
    },
    setAttribute(name, val) {
      this.attrs[name] = val;
    },
    focus() {},
    click() {
      this.clicked = (this.clicked ?? 0) + 1;
    },
    remove() {
      this.removed = true;
    },
    append(...items) {
      this.children.push(...items);
    },
    contains(other) {
      return other === this;
    },
    closest() {
      return null;
    },
    matches() {
      return false;
    },
  };
  return el;
}

test("gui-workflow-transfer downloads exports via saveCapture in Tauri and blob link in browser", async () => {
  const saved = [];
  const tauriCtx = {
    TAURI: true,
    Blob,
    PinnedWorkflowTransfer: transfer,
    saveCapture: async (name, blob, kind) => {
      saved.push({ name, text: await blob.text(), kind });
    },
  };
  tauriCtx.globalThis = tauriCtx;
  vm.runInNewContext(guiTransferSrc, tauriCtx);
  await tauriCtx.downloadWorkflowExport({ name: "My Flow", trigger: { kind: "manual" } });
  assert.equal(saved.length, 1);
  assert.equal(saved[0].name, "my-flow.workflow.json");
  assert.equal(saved[0].kind, "Workflow");
  assert.equal(JSON.parse(saved[0].text).name, "My Flow");

  const links = [];
  const revoked = [];
  const webCtx = {
    TAURI: false,
    Blob,
    URL: { createObjectURL: () => "blob:test-1", revokeObjectURL: (u) => revoked.push(u) },
    setTimeout: (fn) => fn(),
    document: {
      createElement: (tag) => {
        const a = createFakeElement(tag);
        links.push(a);
        return a;
      },
      body: { append() {} },
    },
    PinnedWorkflowTransfer: transfer,
  };
  webCtx.globalThis = webCtx;
  vm.runInNewContext(guiTransferSrc, webCtx);
  webCtx.downloadWorkflowExport({ name: "Web Flow", trigger: { kind: "manual" } });
  assert.equal(links.length, 1);
  assert.equal(links[0].download, "web-flow.workflow.json");
  assert.equal(links[0].clicked, 1);
  assert.equal(links[0].removed, true);
  assert.deepEqual(revoked, ["blob:test-1"]);
});

test("openWorkflowImportDialog validates live, supports file/paste/Tauri drop, cleans up unlisten, and imports", async () => {
  const body = createFakeElement("div");
  const foot = createFakeElement("div");
  const dropZone = createFakeElement("div");
  const fileNameEl = createFakeElement("p");
  const chooseBtn = createFakeElement("button");
  const fileInput = createFakeElement("input");
  const area = createFakeElement("textarea");
  area.id = "wf-import-json";
  const previewSlot = createFakeElement("div");
  const errEl = createFakeElement("div");
  const importBtn = createFakeElement("button");
  importBtn.attrs["data-wf-import"] = "";
  importBtn.disabled = true;
  const closeBtn = createFakeElement("button");
  const backdrop = createFakeElement("div");

  body.querySelector = (sel) =>
    ({
      ".wf-import-drop": dropZone,
      ".wf-import-file-name": fileNameEl,
      "[data-wf-choose]": chooseBtn,
      'input[type="file"]': fileInput,
      "#wf-import-json": area,
      ".wf-import-preview-slot": previewSlot,
      ".wf-import-error": errEl,
    })[sel] ?? null;

  const shellDialog = {
    innerHTML: "",
    querySelector: (sel) =>
      ({
        ".wf-import": body,
        ".dialog-foot": foot,
        ".close": closeBtn,
        ".backdrop": backdrop,
        "[data-wf-import]": importBtn,
      })[sel] ?? null,
  };

  let dropCallback = null;
  let unlistened = 0;
  let closedCount = 0;
  const imported = [];

  const ctx = {
    console,
    File,
    TextEncoder,
    PinnedWorkflowTransfer: transfer,
    shellDialog,
    showDialog(html) {
      shellDialog.innerHTML = html;
      body.listeners = {};
      foot.listeners = {};
      area.value = "";
    },
    closeDialog() {
      closedCount += 1;
    },
    TAURI: {
      webview: {
        getCurrentWebview: () => ({
          onDragDropEvent: async (fn) => {
            dropCallback = fn;
            return () => {
              unlistened += 1;
            };
          },
        }),
      },
    },
    invoke: async (cmd, args) => {
      assert.equal(cmd, "read_dropped");
      assert.equal(args.path, "/tmp/team-bot.workflow.json");
      return new TextEncoder().encode(
        formatWorkflowExport({ name: "Dropped Bot", trigger: { kind: "manual" } }, { once: true, limits: { usd: 8, minutes: 25 } }),
      );
    },
    document: { elementFromPoint: () => ({ closest: () => dropZone }) },
    PERMISSIONS: { auto: "Auto", plan: "Plan only", bypassPermissions: "Bypass all checks" },
  };
  ctx.globalThis = ctx;
  vm.runInNewContext(guiTransferSrc, ctx);

  ctx.openWorkflowImportDialog({ target: "team", onImport: (parsed) => imported.push(parsed) });
  await flush();
  assert.match(shellDialog.innerHTML, /Import bot workflow/);
  assert.equal(importBtn.disabled, true);

  area.value = '{"kind":"wrong","version":1}';
  body.emit("input", { target: area });
  assert.match(errEl.innerHTML, /Unsupported workflow file kind/);
  assert.equal(importBtn.disabled, true);

  await dropCallback({ payload: { type: "drop", position: { x: 10, y: 10 }, paths: ["/tmp/team-bot.workflow.json"] } });
  await flush();
  assert.equal(errEl.innerHTML, "");
  assert.match(previewSlot.innerHTML, /Dropped Bot/);
  assert.match(previewSlot.innerHTML, /up to 25 min/);
  assert.equal(importBtn.disabled, false);

  const session = (id, permission) => ({ id, type: "session", name: id, position: [0, 0], prompt: "go", permission });
  area.value = formatWorkflowExport({
    name: "Shared",
    permissionMode: "plan",
    trigger: { kind: "manual" },
    graph: { nodes: [{ id: "t", type: "trigger", watch: { kind: "manual" } }, session("a", ""), session("b", "bypassPermissions")], edges: [] },
  });
  body.emit("input", { target: area });
  assert.match(previewSlot.innerHTML, /Permissions<\/span><span class="wf-import-v">Plan only · Bypass all checks</);

  await dropCallback({ payload: { type: "drop", position: { x: 10, y: 10 }, paths: ["/tmp/team-bot.workflow.json"] } });
  await flush();
  foot.emit("click", { target: { closest: () => importBtn } });
  assert.equal(closedCount, 1);
  assert.equal(unlistened, 1);
  assert.equal(imported.length, 1);
  assert.equal(imported[0].name, "Dropped Bot");
  assert.deepEqual(imported[0].bot, { once: true, limits: { usd: 8, minutes: 25 } });

  const named = (name) => formatWorkflowExport({ name, trigger: { kind: "manual" } });
  const slowFile = (name) => {
    let finish;
    const text = new Promise((resolve) => (finish = () => resolve(named(name))));
    return { file: { name: `${name}.json`, size: 10, text: () => text }, finish };
  };
  const choose = (file) => body.emit("change", { target: { matches: () => true, files: [file], value: "" } });

  ctx.openWorkflowImportDialog({ target: "team", onImport: (parsed) => imported.push(parsed) });
  const beforeBig = slowFile("Before big");
  choose(beforeBig.file);
  choose({ name: "big.json", size: MAX_WORKFLOW_FILE_BYTES + 1, text: async () => "" });
  await flush();
  beforeBig.finish();
  await flush();
  assert.match(errEl.innerHTML, /too large/, "a slow earlier file does not replace the refused one");
  assert.equal(importBtn.disabled, true);
  assert.equal(chooseBtn.disabled, false);

  const beforeTyping = slowFile("Before typing");
  choose(beforeTyping.file);
  area.value = named("Typed");
  body.emit("input", { target: area });
  assert.equal(importBtn.disabled, false);
  beforeTyping.finish();
  await flush();
  assert.match(previewSlot.innerHTML, /Typed/, "a slow earlier file does not replace what was typed");

  let dropped;
  ctx.invoke = () => new Promise((resolve) => (dropped = resolve));
  const drop = dropCallback({ payload: { type: "drop", position: { x: 10, y: 10 }, paths: ["/tmp/late.json"] } });
  ctx.openWorkflowImportDialog({ target: "team", onImport: (parsed) => imported.push(parsed) });
  dropped(new TextEncoder().encode(named("Late drop")));
  await drop;
  assert.equal(area.value, "", "a drop on a closed dialog does not land in the next one");
  assert.equal(importBtn.disabled, true);

  const previewFor = (target, bot) => {
    ctx.openWorkflowImportDialog({ target, onImport() {} });
    area.value = formatWorkflowExport({ name: "Bot", trigger: { kind: "manual" } }, bot);
    body.emit("input", { target: area });
    return [...previewSlot.innerHTML.matchAll(/wf-import-k">([^<]*)<\/span><span class="wf-import-v">([^<]*)</g)].map(([, k, v]) => [k, v]).slice(5);
  };
  const capped = { once: true, limits: { usd: 5, minutes: 30 } };
  assert.deepEqual(previewFor("team", capped), [["Bot settings", "up to 30 min · $5 · Runs once, then discarded"]]);
  assert.deepEqual(previewFor("personal", capped), [["Not imported", "up to 30 min · $5 · Runs once, then discarded (only bots have this)"]]);
  assert.deepEqual(previewFor("personal", { once: false }), []);
});

test("a file dropped in a browser dialog is not also attached to the open thread", () => {
  const main = readFileSync(new URL("./main.js", import.meta.url), "utf8");
  const start = main.indexOf("// The app gets drops from Tauri above");
  const listeners = {};
  const attached = [];
  let open = false;
  const active = {};
  vm.runInNewContext(main.slice(start, main.indexOf('document.addEventListener("paste"', start)), {
    TAURI: undefined,
    terms: { dataset: {} },
    active,
    addEventListener: (type, fn) => (listeners[type] = fn),
    dialogOpen: () => open,
    attachFiles: (tab, files) => attached.push([tab, files.length]),
  });
  const drop = () => listeners.drop({ preventDefault() {}, dataTransfer: { types: ["Files"], files: [{}] } });
  open = true;
  drop();
  assert.equal(attached.length, 0);
  open = false;
  drop();
  assert.equal(attached.length, 1);
  assert.equal(attached[0][0], active);
});

test("personal Workflows UI supports manual triggers, export/import controls, and opens imported draft unsaved", async () => {
  const elements = new Map();
  const byId = (id) => {
    if (!elements.has(id)) {
      const el = createFakeElement("div");
      el.id = id;
      el.querySelector = () => createFakeElement("div");
      el.querySelectorAll = () => [];
      elements.set(id, el);
    }
    return elements.get(id);
  };
  const exports = [];
  const saves = [];
  let importOpts = null;

  const ctx = {
    visibleInterval: () => 0,
    console,
    addEventListener() {},
    setTimeout() {},
    TAURI: false,
    active: null,
    accountsOf: async () => [],
    LOCAL: "local",
    account: { email: "test@example.test" },
    hubUp: () => true,
    hub: {
      async hub(call) {
        if (call.cmd !== "save_connector") return [];
        saves.push(call);
        return { ...call.connector, id: "c-saved" };
      },
    },
    machines: new Map([["local", { view: { online: true }, projects: [] }]]),
    load: () => null,
    save() {},
    listen() {},
    tilde: (p) => p,
    agentApproval: () => null,
    agentAsking: () => null,
    agentAskingHtml: () => "",
    agentConsentHtml: () => "",
    externalAgentsCardHtml: () => "",
    convexCardHtml: () => "",
    bunnyCardHtml: () => "",
    loadConvexProjects() {},
    loadExternalAgents() {},
    icon: (name) => `<svg data-icon="${name}"></svg>`,
    PinnedGraph,
    PinnedSchedule,
    PinnedWorkflowTransfer: transfer,
    downloadWorkflowExport: (connector) => exports.push(plain(connector)),
    openWorkflowImportDialog: (opts) => {
      importOpts = opts;
    },
    projectPathOf: (tab) => tab.view.cwd,
    async openSettings() {},
    document: { body: { dataset: { page: "settings" } }, getElementById: byId, querySelector: () => createFakeElement(), querySelectorAll: () => [] },
  };
  ctx.globalThis = ctx;
  vm.runInNewContext(
    `${settingsSrc}\nglobalThis.__actions = actions; globalThis.__state = () => ({ page, view }); globalThis.__setSettings = (next) => { settings = next; }; globalThis.__connectorsHtml = connectorsHtml; globalThis.__tidy = tidy;`,
    ctx,
  );

  ctx.__setSettings({ linear: null, slack: null, slack_bots: [], connectors: [], checked: null });
  const emptyHtml = ctx.__connectorsHtml();
  assert.match(emptyHtml, /data-action="new-connector">New workflow/);
  assert.match(emptyHtml, /data-action="import-connector">Import workflow/);

  ctx.__actions["import-connector"]();
  assert.equal(importOpts.target, "personal");
  const portable = exportWorkflow(
    { name: "Team Release Bot", model: "opus", effort: "high", permissionMode: "auto", instructions: "Ship safely.", trigger: { kind: "manual" } },
    { once: false, limits: { usd: 10, minutes: 45 } },
  );
  importOpts.onImport(portable);

  const st = ctx.__state();
  assert.equal(st.view.name, "edit");
  assert.equal(st.view.original, "");
  assert.equal(st.view.draft.id, "");
  assert.equal(st.view.draft.name, "Team Release Bot");
  assert.deepEqual(plain(st.view.draft.trigger), { kind: "manual" });

  const editorHtml = ctx.__connectorsHtml();
  assert.match(editorHtml, /data-action="export-connector"/);
  ctx.__actions["export-connector"]({ closest: () => null });
  assert.equal(exports.length, 1);
  assert.equal(exports[0].name, "Team Release Bot");

  const savedManual = ctx.__tidy(st.view.draft);
  savedManual.id = "c-manual-1";
  ctx.__setSettings({ linear: null, slack: null, slack_bots: [], connectors: [savedManual], checked: null });
  vm.runInContext('view = { name: "list" };', ctx);
  const listHtml = ctx.__connectorsHtml();
  assert.match(listHtml, /Team Release Bot/);
  assert.match(listHtml, /data-action="run-now"/);
  assert.doesNotMatch(listHtml, /Repair its trigger first/);
  assert.match(listHtml, /data-action="import-connector"/);
  const row = { closest: () => ({ dataset: { workflow: "c-manual-1" } }) };
  ctx.__actions["workflow-menu"](row);
  assert.match(ctx.__connectorsHtml(), /data-action="export-connector"/);

  ctx.__actions["export-connector"](row);
  assert.equal(exports.length, 2);
  assert.equal(exports[1].id, "c-manual-1");

  ctx.__setSettings({ linear: { key: "set" }, slack: null, slack_bots: [], connectors: [], checked: null });
  const saveImported = async (trigger, fill) => {
    importOpts.onImport(parseWorkflowImport(formatWorkflowExport({ name: "Linear Flow", trigger })));
    const { draft } = ctx.__state().view;
    draft.repo = "github.com/acme/site";
    const asked = [];
    for (const [path, value] of [...fill, [null]]) {
      saves.length = 0;
      byId("editor-error").textContent = "";
      await ctx.__actions["save-connector"]();
      asked.push(saves.length ? plain(saves[0].connector.graph.nodes[0].watch) : byId("editor-error").textContent);
      if (path) for (const type of ["input", "change"]) byId("settings-page").emit(type, { target: { dataset: { bind: path }, type: "text", value, closest: () => null } });
    }
    return asked;
  };
  assert.deepEqual(
    await saveImported({ kind: "linear-status", from: "Todo", to: "In Dev", scope: { team: "ENG", project: "Core" }, by: "anyone" }, [
      ["graph.nodes.0.watch.from", "Backlog"],
      ["graph.nodes.0.watch.to", "Doing"],
      ["graph.nodes.0.watch.scope.team", "OPS"],
      ["graph.nodes.0.watch.scope.project", ""],
    ]),
    [
      "Name the status the issue leaves.",
      "Name the status the issue moves to.",
      "Name the Linear team.",
      "Name the Linear project.",
      { kind: "linear-status", from: "Backlog", to: "Doing", scope: { team: "OPS", project: "" }, by: "anyone" },
    ],
  );
  const anyStatus = { kind: "linear-status", from: "", to: "", scope: { team: "", project: "" }, by: "anyone" };
  assert.deepEqual(await saveImported(anyStatus, []), [anyStatus]);
  assert.deepEqual(
    await saveImported({ kind: "linear-assigned", to: { kind: "user", id: "u1", name: "Ada" }, scope: { team: "", project: "" }, by: "anyone" }, [["graph.nodes.0.watch.to.kind", "me"]]),
    ["Name the person.", { kind: "linear-assigned", to: { kind: "me" }, scope: { team: "", project: "" }, by: "anyone" }],
  );

  const errors = (project) => ({ kind: "observability", source: { kind: "posthog", ...(project ? { project } : {}) } });
  const posthog_projects = ["11", "22"].map((project) => ({ project, project_name: `App ${project}`, host: "https://us.posthog.com" }));
  ctx.__setSettings({ linear: null, slack: null, slack_bots: [], posthog_projects, connectors: [], checked: null });
  assert.deepEqual(await saveImported(errors("22"), [["graph.nodes.0.watch.source.project", "22"]]), ["Pick a PostHog project.", errors("22")]);
  assert.deepEqual(await saveImported(errors(), []), [errors("11")]);
  importOpts.onImport(parseWorkflowImport(formatWorkflowExport({ name: "Errors", trigger: errors("22") })));
  assert.match(ctx.__connectorsHtml(), /data-bind="graph\.nodes\.0\.watch\.source\.project"><option value="" disabled selected>Pick a project<\/option><option value="11">/);

  ctx.__setSettings({ linear: null, slack: null, slack_bots: [], github: { login: "octocat" }, connectors: [], checked: null });
  assert.deepEqual(
    await saveImported({ kind: "github-issue", repo: "acme/site", label: "claude" }, [
      ["graph.nodes.0.watch.repo", "acme/new"],
      ["graph.nodes.0.watch.label", "triage"],
    ]),
    [
      "Pick a GitHub repository (owner/repo).",
      "Name the GitHub label.",
      { kind: "github-issue", repo: "acme/new", label: "triage" },
    ],
  );
  assert.deepEqual(
    await saveImported({ kind: "github-issue", repo: "acme/site", label: "" }, [["graph.nodes.0.watch.repo", "acme/new"]]),
    ["Pick a GitHub repository (owner/repo).", { kind: "github-issue", repo: "acme/new", label: "" }],
  );
  assert.deepEqual(
    await saveImported({ kind: "github-pr", repo: "acme/site", on: "checks-failed", base: "main", label: "ci", drafts: true }, [
      ["graph.nodes.0.watch.repo", "acme/new"],
      ["graph.nodes.0.watch.base", "develop"],
      ["graph.nodes.0.watch.label", ""],
    ]),
    [
      "Pick a GitHub repository (owner/repo).",
      "Name the base branch.",
      "Name the GitHub label.",
      { kind: "github-pr", repo: "acme/new", on: "checks-failed", base: "develop", label: "", drafts: true },
    ],
  );
});

test("Team workspace exports bots, imports via wizard and sidebar, preserves portable config/limits, and updates Step 4", async () => {
  const ANA = { account: "a1", email: "ana.prado@acme.dev", role: "owner", groups: ["publish"] };
  const PROJECTS = [{ key: "github.com/acme/site", name: "site", repo: "github.com/acme/site", member: "a1" }];
  const TEAM = { id: "t1", name: "Acme", role: "owner", credential: { upstash: true, claude: true, github: true, slack: false } };
  const BOT = { workflow: "c1", name: "Deploy Bot", owner: "a1", calls: { before_irreversible: { kind: "owner" }, in_doubt: { kind: "owner" }, on_limit: { kind: "owner" }, on_failure: { kind: "owner" } }, limits: { usd: 15, minutes: 60 }, on: false, on_by: null, once: true };
  const WF = { id: "c1", name: "Deploy Bot", trigger: { kind: "manual" }, model: "sonnet", effort: "medium", permissionMode: "acceptEdits", worktree: true, proof: true, instructions: "Deploy carefully.", repo: "github.com/acme/site", graph: { nodes: [{ id: "trigger-1", name: "Trigger", position: [0, 0], type: "trigger", watch: { kind: "manual" } }, { id: "session-1", name: "Run session", position: [230, 0], type: "session", prompt: "1. Run tests\n2. Deploy", repo: "github.com/acme/site" }], edges: [{ from: "trigger-1", port: "out", to: "session-1" }] } };

  const frames = [];
  const exports = [];
  const navs = [];
  const pageListeners = {};
  const docListeners = {};
  let pageHtml = "";
  let importOpts = null;
  let hubDown = false;
  let slowSave = null;

  const ctx = {
    console,
    Date,
    crypto: globalThis.crypto,
    PinnedWorkflowTransfer: transfer,
    downloadWorkflowExport: (wf, bot) => exports.push({ wf: plain(wf), bot: plain(bot) }),
    openWorkflowImportDialog: (opts) => {
      importOpts = opts;
    },
    document: {
      body: { dataset: { page: "" } },
      addEventListener: (type, fn) => {
        (docListeners[type] ??= []).push(fn);
      },
      getElementById: () => ({ before() {} }),
      createElement: () => {
        const nav = { dataset: {}, innerHTML: "", setAttribute() {}, remove() {} };
        navs.push(nav);
        return nav;
      },
    },
    SHELL_PAGES: { "team-calls": { show() {} } },
    pageView: { addEventListener: (type, fn) => (pageListeners[type] = fn), querySelector: () => null },
    shellPage: () => ctx.document.body.dataset.page || null,
    setPage: (html) => {
      pageHtml = html;
    },
    headHtml: (title) => `<header><h1>${title}</h1></header>`,
    esc: (v) => String(v ?? "").replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`),
    account: { email: "ana.prado@acme.dev" },
    openPage: (name) => {
      ctx.document.body.dataset.page = name;
      ctx.SHELL_PAGES[name]?.show?.();
    },
    closePage() {},
    openTeamConnect() {},
    openTeamRun() {},
    teamsCurrent: () => TEAM,
    teamCall: async (op) => {
      frames.push(plain(op));
      if (hubDown) throw new Error("the hub is down");
      if (op.op === "bots") return [BOT];
      if (op.op === "members") return [ANA];
      if (op.op === "groups") return [];
      if (op.op === "projects") return PROJECTS;
      if (op.op === "runs" || op.op === "calls") return [];
      if (op.op === "bot_workflow") return WF;
      if (op.op === "save_bot") {
        await slowSave;
        return { workflow: op.bot.workflow };
      }
      return null;
    },
  };
  ctx.globalThis = ctx;
  vm.createContext(ctx);
  vm.runInContext(teamStoreSrc, ctx);
  vm.runInContext(teamNavSrc, ctx);
  vm.runInContext(teamsBotsSrc, ctx);

  vm.runInContext("tcNavDraw()", ctx);
  await flush();
  const navHtml = navs.at(-1).innerHTML;
  assert.ok(navHtml.includes('data-tc-nav="team-bot-import"'), navHtml);
  assert.ok(navHtml.indexOf("Create a bot") < navHtml.indexOf("Import a bot"));

  ctx.openTeamBot("c1");
  await flush();
  assert.match(pageHtml, /data-tb="export"/);
  pageListeners.click({ target: { closest: (sel) => (sel === "[data-tb]" ? { dataset: { tb: "export" }, disabled: false } : null) } });
  assert.equal(exports.length, 1);
  assert.equal(exports[0].wf.name, "Deploy Bot");
  assert.equal(exports[0].bot.once, true);

  const portable = parseWorkflowImport(formatWorkflowExport(exports[0].wf, exports[0].bot));
  for (const fn of docListeners.click ?? []) {
    fn({ target: { closest: (sel) => (sel === "#team-nav [data-tc-nav]" ? { dataset: { tcNav: "team-bot-import" } } : null) } });
  }
  assert.equal(importOpts.target, "team");
  importOpts.onImport(portable);
  await flush();

  assert.match(pageHtml, /Step 2 of 4/);
  assert.match(pageHtml, /Deploy Bot/);
  assert.match(pageHtml, /Imported basic workflow settings/);

  const clickTb = async (tb) => {
    pageListeners.click({ target: { closest: (sel) => (sel === "[data-tb]" ? { dataset: { tb }, disabled: false } : null) } });
    await flush();
  };
  await clickTb("next");
  assert.match(pageHtml, /Step 3 of 4/);
  await clickTb("next");
  assert.match(pageHtml, /Step 4 of 4/);
  assert.match(pageHtml, /up to 60 minutes/);
  frames.length = 0;
  await clickTb("next");

  const saved = frames.find((f) => f.op === "save_bot");
  assert.ok(saved, "save_bot was sent");
  assert.equal(saved.bot.once, true);
  assert.deepEqual(saved.bot.limits, { usd: 15, minutes: 60 });
  assert.equal(saved.connector.model, "sonnet");
  assert.equal(saved.connector.effort, "medium");
  assert.equal(saved.connector.permissionMode, "acceptEdits");
  assert.equal(saved.connector.worktree, true);
  assert.equal(saved.connector.proof, true);
  assert.equal(saved.connector.instructions, "Deploy carefully.");

  assert.match(pageHtml, /Deploy Bot/);
  const importFromSidebar = () => {
    for (const fn of docListeners.click ?? []) {
      fn({ target: { closest: (sel) => (sel === "#team-nav [data-tc-nav]" ? { dataset: { tcNav: "team-bot-import" } } : null) } });
    }
  };
  importFromSidebar();
  importOpts.onImport(exportWorkflow({ name: "Second Bot", trigger: { kind: "manual" }, instructions: "Check the docs" }, { limits: { usd: 9, minutes: 45 } }));
  for (const _ of [2, 3, 4]) await clickTb("next");
  const saves = frames.filter((f) => f.op === "save_bot");
  assert.deepEqual(saves.map((f) => f.bot.name), ["Deploy Bot", "Second Bot"]);
  assert.notEqual(saves[1].bot.workflow, saves[0].bot.workflow, "the second import does not save over the first bot");

  ctx.openTeamBotNew();
  await flush();
  await clickTb("import");
  importOpts.onImport(exportWorkflow({ name: "Strict", model: "sonnet", trigger: { kind: "manual" }, instructions: "Check the docs" }, { limits: { usd: 9, minutes: 45 } }));
  await clickTb("prev");
  pageListeners.input({ target: { value: "Check the docs", dataset: { tbInput: "desc" } } });
  frames.length = 0;
  for (const _ of [1, 2, 3, 4]) await clickTb("next");
  const described = frames.find((f) => f.op === "save_bot");
  assert.deepEqual(described.bot.limits, { usd: 5, minutes: 30 }, "a typed description drops the imported limits");
  assert.equal(described.connector.model, "opus");

  ctx.openTeamBotNew();
  await flush();
  await clickTb("import");
  importOpts.onImport(exportWorkflow({ name: "Back And On", model: "sonnet", trigger: { kind: "manual" }, instructions: "Check the docs" }));
  pageListeners.input({ target: { value: "Edited step", dataset: { tbInput: "step", i: "0" } } });
  await clickTb("prev");
  assert.match(pageHtml, /Step 1 of 4/);
  await clickTb("next");
  assert.match(pageHtml, /Step 2 of 4/);
  assert.match(pageHtml, /Edited step/, "Back and Continue keep the import and its edits");

  await clickTb("next");
  await clickTb("next");
  let answer;
  slowSave = new Promise((resolve) => (answer = resolve));
  await clickTb("next");
  importFromSidebar();
  importOpts.onImport(exportWorkflow({ name: "While Saving", trigger: { kind: "manual" }, instructions: "Check the docs" }));
  answer();
  slowSave = null;
  await flush();
  assert.match(pageHtml, /Step 2 of 4/);
  assert.match(pageHtml, /While Saving/, "the first bot's answer leaves the import on the page");

  hubDown = true;
  ctx.document.body.dataset.page = "";
  importFromSidebar();
  importOpts.onImport(exportWorkflow({ name: "Kept Import", trigger: { kind: "manual" }, instructions: "Check the docs" }));
  await flush();
  assert.match(pageHtml, /data-tb="reload"/);
  hubDown = false;
  await clickTb("reload");
  assert.match(pageHtml, /Step 2 of 4/);
  assert.match(pageHtml, /Kept Import/, "an import outlives a failed load");

  ctx.openTeamBotNew();
  await flush();
  assert.match(pageHtml, /Step 1 of 4/);
  assert.match(pageHtml, /data-tb="import"/);
  await clickTb("import");
  assert.equal(importOpts.target, "team");
  const fromPersonal = exportWorkflow({
    name: "Personal PR Checker",
    trigger: { kind: "linear-status", by: "anyone" },
    instructions: "Check PRs\nLeave comments",
  });
  importOpts.onImport(fromPersonal);
  assert.match(pageHtml, /Step 2 of 4/);
  assert.match(pageHtml, /Personal PR Checker/);
  assert.match(pageHtml, /Trigger switched to manual/);

  await clickTb("import");
  const githubPrFlow = exportWorkflow({
    name: "CI Fixer Bot",
    trigger: { kind: "github-pr", repo: "acme/private", on: "checks-failed", base: "main", label: "ci", drafts: true, forks: true },
    instructions: "Inspect failing CI\nPush fix",
  });
  importOpts.onImport(githubPrFlow);
  assert.match(pageHtml, /Step 2 of 4/);
  assert.match(pageHtml, /CI Fixer Bot/);
  assert.doesNotMatch(pageHtml, /Trigger switched to manual/);
  assert.match(pageHtml, /<option value="checks-failed" selected>/);
  assert.match(pageHtml, /data-tb="clear-base"/);
  assert.match(pageHtml, /data-tb="clear-label"/);
  await clickTb("next");
  assert.match(pageHtml, /Step 2 of 4/, "Continue is blocked while imported base/label filters are null");
  await clickTb("clear-base");
  await clickTb("clear-label");
  frames.length = 0;
  for (const _ of [2, 3, 4]) await clickTb("next");
  const savedPr = frames.find((f) => f.op === "save_bot");
  assert.deepEqual(savedPr.connector.trigger, { kind: "github-pr", repo: "acme/site", on: "checks-failed", base: "", label: "", drafts: true, forks: true });
});

test("Team bot page disables Export when bot workflow fails to load", async () => {
  const ANA = { account: "a1", email: "ana.prado@acme.dev", role: "owner", groups: [] };
  const TEAM = { id: "t1", name: "Acme", role: "owner", credential: { upstash: true, claude: true, github: true, slack: false } };
  const BOT = { workflow: "c1", name: "Broken Bot", owner: "a1", calls: { before_irreversible: { kind: "owner" }, in_doubt: { kind: "owner" }, on_limit: { kind: "owner" }, on_failure: { kind: "owner" } }, limits: { usd: 5, minutes: 30 }, on: false, on_by: null, once: false };
  let pageHtml = "";
  const ctx = {
    console,
    Date,
    crypto: globalThis.crypto,
    document: { body: { dataset: { page: "" } }, addEventListener() {} },
    SHELL_PAGES: {},
    pageView: { addEventListener() {}, querySelector: () => null },
    shellPage: () => ctx.document.body.dataset.page || null,
    setPage: (html) => { pageHtml = html; },
    headHtml: (t) => `<h1>${t}</h1>`,
    esc: (v) => String(v ?? ""),
    account: { email: "ana.prado@acme.dev" },
    openPage: (name) => {
      ctx.document.body.dataset.page = name;
      ctx.SHELL_PAGES[name]?.show?.();
    },
    teamsCurrent: () => TEAM,
    teamCall: async (op) => {
      if (op.op === "bots") return [BOT];
      if (op.op === "members") return [ANA];
      if (op.op === "groups" || op.op === "projects" || op.op === "runs" || op.op === "calls") return [];
      if (op.op === "bot_workflow") throw new Error("not found");
      return null;
    },
  };
  ctx.globalThis = ctx;
  vm.createContext(ctx);
  vm.runInContext(teamsBotsSrc, ctx);
  ctx.openTeamBot("c1");
  await flush();
  const m = /<button[^>]*data-tb="export"[^>]*>/.exec(pageHtml);
  assert.ok(m, "Export button is rendered");
  assert.match(m[0], /\sdisabled(\s|>|=)/, "Export is disabled when workflow failed to load");
});

test("review edge cases: graph trigger fallback, switch case port validation, and instructions dedup on team import", () => {
  const fromGraphOnly = exportWorkflow({
    name: "Graph Watch Only",
    graph: {
      nodes: [
        { id: "t1", name: "Trigger", position: [0, 0], type: "trigger", watch: { kind: "linear-label", label: "secret-label" } },
        { id: "s1", name: "Run", position: [230, 0], type: "session", prompt: "Do work" },
      ],
      edges: [{ from: "t1", port: "out", to: "s1" }],
    },
  });
  assert.deepEqual(fromGraphOnly.trigger, { kind: "linear-label" });

  const baseSwitch = (cases) => ({
    kind: WORKFLOW_EXPORT_KIND,
    version: WORKFLOW_EXPORT_VERSION,
    name: "Bad switch",
    trigger: { kind: "manual" },
    graph: {
      nodes: [
        { id: "t1", name: "Trigger", position: [0, 0], type: "trigger", watch: { kind: "manual" } },
        { id: "c1", name: "Classify", position: [230, 0], type: "classify", model: "m", instructions: "", questions: [{ name: "kind", ask: "?", choices: [{ id: "bug", label: "bug" }] }] },
        { id: "sw1", name: "Switch", position: [460, 0], type: "switch", classify: "c1", question: "kind", cases },
      ],
      edges: [
        { from: "t1", port: "out", to: "c1" },
        { from: "c1", port: "out", to: "sw1" },
      ],
    },
  });
  assert.throws(() => parseWorkflowImport(baseSwitch([{ id: "out", equals: "bug" }])), /other than "out"/);
  assert.throws(() => parseWorkflowImport(baseSwitch([{ id: "a", equals: "bug" }, { id: "a", equals: "doc" }])), /repeats case port "a"/);

  const instructionsOnly = exportWorkflow({
    name: "Instructions Only",
    trigger: { kind: "manual" },
    instructions: "Check tests\nVerify types",
  });
  const wiz = toTeamWizardDraft(instructionsOnly);
  assert.deepEqual(wiz.steps, ["Check tests", "Verify types"]);
  assert.equal(wiz.connectorConfig.instructions, "");
});

test("an export that an import would refuse is not written, and the person sees why", async () => {
  assert.throws(() => formatWorkflowExport({ name: "  ", trigger: { kind: "manual" } }), /non-empty name/);
  const sized = (length) => formatWorkflowExport({ name: "Long", trigger: { kind: "manual" }, instructions: "x".repeat(length) });
  const room = MAX_WORKFLOW_FILE_BYTES - sized(0).length;
  assert.equal(parseWorkflowImport(sized(room)).instructions.length, room);
  assert.throws(() => sized(room + 1), /too large/);

  const notes = [];
  const ctx = { PinnedWorkflowTransfer: transfer, Blob, TAURI: {}, saveCapture: async () => { throw "disk full"; }, flash: (text) => notes.push(text) };
  ctx.globalThis = ctx;
  vm.runInNewContext(guiTransferSrc, ctx);
  await ctx.downloadWorkflowExport({ name: "", trigger: { kind: "manual" } });
  await ctx.downloadWorkflowExport({ name: "Flow", trigger: { kind: "manual" } });
  assert.deepEqual(notes, ["Couldn't export: Workflow must have a non-empty name.", "Couldn't export: disk full"]);
});

test("the import preview says a schedule in words, and its zone when it is not this device's", () => {
  const ctx = { PinnedSchedule, PinnedGraph, window: {}, document: { body: { dataset: {} }, getElementById: createFakeElement, querySelector: createFakeElement, querySelectorAll: () => [] }, addEventListener() {}, visibleInterval() {}, load: () => null, listen() {}, icon: () => "" };
  ctx.globalThis = ctx;
  vm.runInNewContext(`${settingsSrc}\n${guiTransferSrc}`, ctx);
  const said = (expr, tz) => ctx.wfTransferTriggerSummary({ kind: "schedule", schedule: { kind: "cron", expr }, tz });
  const here = Intl.DateTimeFormat().resolvedOptions().timeZone;
  assert.equal(said("0 9 * * 1-5", here), "Schedule: Weekdays at 09:00");
  assert.equal(said("0 9 * * 1-5", "Pacific/Chatham"), "Schedule: Weekdays at 09:00 (Pacific/Chatham time)");
  assert.equal(said("*/7 3 * * *", here), "Schedule: Custom schedule (*/7 3 * * *)");
});

test("an imported file has one trigger, and its choice ports match its edges", () => {
  const file = exportWorkflow({
    name: "Sorter",
    trigger: { kind: "manual" },
    graph: {
      nodes: [
        { id: "t", name: "T", position: [0, 0], type: "trigger", watch: { kind: "manual" } },
        { id: "c", name: "C", position: [0, 0], type: "classify", model: "m", instructions: "", branchOn: "kind", questions: [{ name: "kind", ask: "?", choices: [{ id: " bug ", label: "Bug" }] }] },
        { id: "s", name: "S", position: [0, 0], type: "switch", classify: "c", question: "kind", cases: [{ id: " bug ", equals: "bug" }] },
        { id: "x", name: "X", position: [0, 0], type: "stop" },
      ],
      edges: [
        { from: "t", port: "out", to: "c" },
        { from: "c", port: " bug ", to: "s" },
        { from: "s", port: " bug ", to: "x" },
      ],
    },
  });
  file.graph.nodes[0].watch = { kind: "schedule", schedule: { kind: "cron", expr: "0 9 * * *" }, tz: "UTC" };
  const { trigger, graph } = toPersonalDraft(file);
  assert.deepEqual(trigger, { kind: "manual" });
  assert.deepEqual(graph.nodes[0].watch, { kind: "manual" });
  assert.equal(graph.nodes[1].questions[0].choices[0].id, "bug");
  assert.equal(graph.nodes[2].cases[0].id, "bug");
  assert.deepEqual(graph.edges.map((e) => e.port), ["out", "bug", "bug"]);
});

test("a team import takes its steps in the order they run and keeps a session's instructions", () => {
  const session = (id, prompt, instructions = "") => ({ id, name: id, position: [0, 0], type: "session", prompt, instructions });
  const draft = (sessions, edges) =>
    toTeamWizardDraft(
      exportWorkflow({
        name: "Ship",
        trigger: { kind: "manual" },
        graph: { nodes: [{ id: "t", name: "T", position: [0, 0], type: "trigger", watch: { kind: "manual" } }, ...sessions], edges: edges.map(([from, to, port = "out"]) => ({ from, port, to })) },
      }),
    );
  const deploy = session("deploy", "Deploy", "Deploy rules");
  const tests = session("tests", "1. Run tests\n3.11 is the minimum supported version", "Test rules");

  const line = draft([deploy, tests], [["tests", "deploy"], ["t", "tests"]]);
  assert.deepEqual(line.steps, ["Run tests", "3.11 is the minimum supported version", "Deploy"]);
  assert.equal(line.connectorConfig.instructions, "Test rules");
  assert.equal(line.hasNonLinearGraph, false);

  const notOneLine = {
    branch: [["t", "deploy"], ["t", "tests"]],
    "error path": [["t", "tests"], ["tests", "deploy", "error"]],
    loop: [["t", "tests"], ["tests", "deploy"], ["deploy", "tests"]],
    "step nothing leads to": [["t", "tests"]],
    "step that only leads to itself": [["t", "tests"], ["deploy", "deploy"]],
  };
  for (const [shape, edges] of Object.entries(notOneLine)) assert.equal(draft([deploy, tests], edges).hasNonLinearGraph, true, shape);

  const talk = { id: "talk", name: "talk", position: [0, 0], type: "talk", prompt: "Look first" };
  const bypass = { ...session("later", "Deploy", "Deploy rules"), model: "sonnet", permission: "bypassPermissions" };
  const opensWithTalk = draft([talk, bypass], [["t", "talk"], ["talk", "later"]]).connectorConfig;
  assert.deepEqual([opensWithTalk.model, opensWithTalk.permissionMode, opensWithTalk.instructions], ["", "auto", ""], "a later step's setup never opens the session");

  const look = { ...session("look", "Look only"), permission: "plan" };
  assert.equal(draft([bypass, look], [["t", "later"], ["later", "look"]]).connectorConfig.permissionMode, "bypassPermissions", "a later narrower step does not open the session");
  const stop = { id: "stop", name: "Stop", position: [0, 0], type: "stop" };
  const withStop = draft([bypass, look, stop], [["t", "look"], ["look", "stop", "error"], ["look", "later"]]);
  assert.deepEqual([withStop.steps, withStop.connectorConfig.permissionMode, withStop.hasNonLinearGraph], [["Look only", "Deploy"], "plan", true], "an error path does not change which step opens");
  const [build, lint, notify] = ["Build", "Lint", "Notify"].map((name) => session(name, name));
  const branched = draft([build, notify, lint, deploy], [["t", "Build"], ["Build", "Lint"], ["Build", "Notify", "error"], ["Lint", "deploy"]]);
  assert.deepEqual(branched.steps, ["Build", "Lint", "Deploy", "Notify"], "a branch is listed to its end before the next one");
  const classify = { id: "c", name: "C", position: [0, 0], type: "classify", model: "m", questions: [] };
  const branches = draft([classify, bypass, look], [["t", "c"], ["c", "later", "bug"], ["c", "look", "question"]]);
  assert.equal(branches.connectorConfig.permissionMode, "plan", "a bot takes the narrowest step a branch can open with");
  assert.deepEqual(draft([bypass, look], [["t", "look"]]).steps, ["Look only"], "a step nothing leads to never runs");

  const noPrompt = draft([session("s", "", "Check the changelog")], [["t", "s"]]);
  assert.deepEqual(noPrompt.steps, ["Check the changelog"]);
  assert.equal(noPrompt.connectorConfig.instructions, "");
});

test("multi-trigger AND workflows (Linear+Linear and Linear+Slack) scrub secrets on export, validate joins, and round-trip into drafts", () => {
  const linearAndLinear = {
    name: "Review Alice's ready issues",
    model: "opus",
    effort: "high",
    permissionMode: "auto",
    instructions: "Review carefully.",
    trigger: { kind: "linear-status", from: "In Dev", to: "Ready to Review", scope: { team: "ENG", project: "Core" }, by: "not-me" },
    graph: {
      nodes: [
        { id: "t1", name: "Ready to review", position: [0, 0], type: "trigger", watch: { kind: "linear-status", from: "In Dev", to: "Ready to Review", scope: { team: "ENG", project: "Core" }, by: "not-me" } },
        { id: "t2", name: "Assigned to Alice", position: [0, 150], type: "trigger", watch: { kind: "linear-assigned", to: { kind: "user", id: "u-alice-secret", name: "Alice Secret" }, scope: { team: "ENG", project: "" }, by: "anyone" } },
        { id: "j1", name: "Join", position: [230, 75], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 },
        { id: "s1", name: "Run", position: [460, 0], type: "session", prompt: "Review it", folder: "/secret/path", repo: "github.com/acme/priv" },
      ],
      edges: [
        { from: "t1", port: "out", to: "j1" },
        { from: "t2", port: "out", to: "j1" },
        { from: "j1", port: "out", to: "s1" },
      ],
    },
  };

  const json = formatWorkflowExport(linearAndLinear);
  for (const secret of ["In Dev", "Ready to Review", "ENG", "Core", "u-alice-secret", "Alice Secret", "/secret/path", "github.com/acme/priv"]) {
    assert.ok(!json.includes(secret), `exported multi-trigger JSON must not leak ${secret}`);
  }
  const parsed = parseWorkflowImport(json);
  assert.deepEqual(parsed.graph.nodes[0].watch, { kind: "linear-status", from: null, to: null, scope: { team: null, project: null }, by: "not-me" });
  assert.deepEqual(parsed.graph.nodes[1].watch, { kind: "linear-assigned", to: { kind: "user" }, scope: { team: null, project: "" }, by: "anyone" });
  assert.deepEqual(parsed.graph.nodes[2], { id: "j1", name: "Join", position: [230, 75], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 });

  const personal = toPersonalDraft(parsed);
  assert.equal(personal.graph.nodes.length, 4);
  assert.deepEqual(personal.graph.nodes[0].watch, { kind: "linear-status", from: null, to: null, scope: { team: null, project: null }, by: "not-me" });
  assert.deepEqual(personal.graph.nodes[1].watch, { kind: "linear-assigned", to: { kind: "user", id: "", name: "" }, scope: { team: null, project: "" }, by: "anyone" });
  assert.deepEqual(personal.graph.nodes[2], { id: "j1", name: "Join", position: [230, 75], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 });
  assert.equal(PinnedGraph.validate(personal.graph, () => true), null);

  const crossConnector = {
    name: "Linear + Slack QA",
    trigger: { kind: "linear-label", label: "qa-secret" },
    graph: {
      nodes: [
        { id: "t1", name: "QA label", position: [0, 0], type: "trigger", watch: { kind: "linear-label", label: "qa-secret" } },
        { id: "t2", name: "QA ping", position: [0, 150], type: "trigger", watch: { kind: "slack-mention", channel: "qa-private" } },
        { id: "j1", name: "Join", position: [230, 75], type: "join", matchBy: { kind: "any-in-window" }, windowMinutes: 120 },
        { id: "s1", name: "Run", position: [460, 0], type: "session", prompt: "Verify" },
      ],
      edges: [
        { from: "t1", port: "out", to: "j1" },
        { from: "t2", port: "out", to: "j1" },
        { from: "j1", port: "out", to: "s1" },
      ],
    },
  };
  const crossJson = formatWorkflowExport(crossConnector);
  assert.ok(!crossJson.includes("qa-secret") && !crossJson.includes("qa-private"));
  const crossDraft = toPersonalDraft(parseWorkflowImport(crossJson));
  assert.deepEqual(crossDraft.graph.nodes[0].watch, { kind: "linear-label", label: "" });
  assert.deepEqual(crossDraft.graph.nodes[1].watch, { kind: "slack-mention", channel: "" });
  assert.deepEqual(crossDraft.graph.nodes[2].matchBy, { kind: "any-in-window" });
  assert.equal(crossDraft.graph.nodes[2].windowMinutes, 120);

  const teamDraft = toTeamWizardDraft(parseWorkflowImport(crossJson));
  assert.equal(teamDraft.triggerAdjusted, true);
  assert.equal(teamDraft.trigger, "manual");
  assert.equal(teamDraft.hasNonLinearGraph, true);

  // Invalid joins are rejected on both export and import.
  const badJoin = (nodes, edges) => ({
    kind: WORKFLOW_EXPORT_KIND,
    version: WORKFLOW_EXPORT_VERSION,
    name: "Bad join",
    trigger: { kind: "linear-label" },
    graph: { nodes, edges },
  });
  const t1 = { id: "t1", name: "T1", position: [0, 0], type: "trigger", watch: { kind: "linear-label" } };
  const t2 = { id: "t2", name: "T2", position: [0, 150], type: "trigger", watch: { kind: "slack-mention" } };
  const j = (extra = {}) => ({ id: "j1", name: "Join", position: [230, 0], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60, ...extra });

  assert.throws(() => parseWorkflowImport(badJoin([t1, t2, j({ matchBy: { kind: "fuzzy" } })], [{ from: "t1", port: "out", to: "j1" }, { from: "t2", port: "out", to: "j1" }])), /Unsupported join match mode/);
  assert.throws(() => parseWorkflowImport(badJoin([t1, t2, j({ windowMinutes: 0 })], [{ from: "t1", port: "out", to: "j1" }, { from: "t2", port: "out", to: "j1" }])), /between 1 and 10080/);
  assert.throws(() => parseWorkflowImport(badJoin([t1, t2, j({ windowMinutes: 20000 })], [{ from: "t1", port: "out", to: "j1" }, { from: "t2", port: "out", to: "j1" }])), /between 1 and 10080/);
  assert.throws(() => parseWorkflowImport(badJoin([t1, j()], [{ from: "t1", port: "out", to: "j1" }])), /at least two triggers/);
  assert.throws(() => parseWorkflowImport(badJoin([t1, t2, j()], [{ from: "t1", port: "out", to: "j1" }, { from: "t1", port: "out", to: "j1" }])), /duplicate edge/);
  assert.throws(() => parseWorkflowImport(badJoin([t1, { id: "s1", name: "S", position: [0, 150], type: "stop" }, j()], [{ from: "t1", port: "out", to: "j1" }, { from: "s1", port: "out", to: "j1" }])), /can only join triggers/);
  assert.throws(
    () =>
      parseWorkflowImport(
        badJoin(
          [t1, { id: "t2", name: "Cron", position: [0, 150], type: "trigger", watch: { kind: "schedule", schedule: { kind: "cron", expr: "0 9 * * *" }, tz: "UTC" } }, j()],
          [{ from: "t1", port: "out", to: "j1" }, { from: "t2", port: "out", to: "j1" }],
        ),
      ),
    /cannot join trigger/,
  );
});

test("team workspace import flags Linear status/assignee triggers and joins with clear notices in preview and wizard", async () => {
  const joinedLinear = exportWorkflow({
    name: "Ready + Assigned",
    trigger: { kind: "linear-status", from: "", to: "Ready", by: "anyone" },
    graph: {
      nodes: [
        { id: "t1", name: "Status", position: [0, 0], type: "trigger", watch: { kind: "linear-status", from: "", to: "Ready", by: "anyone" } },
        { id: "t2", name: "Assigned", position: [0, 150], type: "trigger", watch: { kind: "linear-assigned", to: { kind: "me" }, by: "anyone" } },
        { id: "j1", name: "Join", position: [230, 75], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 },
        { id: "s1", name: "Run", position: [460, 0], type: "session", prompt: "Review PR" },
      ],
      edges: [
        { from: "t1", port: "out", to: "j1" },
        { from: "t2", port: "out", to: "j1" },
        { from: "j1", port: "out", to: "s1" },
      ],
    },
  });
  const joinDraft = toTeamWizardDraft(joinedLinear);
  assert.equal(joinDraft.trigger, "manual");
  assert.equal(joinDraft.triggerAdjusted, true);
  assert.equal(joinDraft.hasLinearChangeTrigger, true);
  assert.equal(joinDraft.hasLinearChangeJoin, true);

  const singleStatus = exportWorkflow({
    name: "Status Watcher",
    trigger: { kind: "linear-status", from: "", to: "Ready", by: "anyone" },
    instructions: "Check status",
  });
  const singleDraft = toTeamWizardDraft(singleStatus);
  assert.equal(singleDraft.hasLinearChangeTrigger, true);
  assert.equal(singleDraft.hasLinearChangeJoin, false);

  const body = createFakeElement("div");
  const foot = createFakeElement("div");
  const area = createFakeElement("textarea");
  area.id = "wf-import-json";
  const previewSlot = createFakeElement("div");
  const errEl = createFakeElement("div");
  const importBtn = createFakeElement("button");
  importBtn.attrs["data-wf-import"] = "";
  body.querySelector = (sel) => ({ "#wf-import-json": area, ".wf-import-preview-slot": previewSlot, ".wf-import-error": errEl })[sel] ?? null;
  const dialog = {
    querySelector: (sel) => ({ ".wf-import": body, ".dialog-foot": foot, "[data-wf-import]": importBtn, ".close": createFakeElement(), ".backdrop": createFakeElement() })[sel] ?? null,
  };
  const previewCtx = {
    console,
    PinnedWorkflowTransfer: transfer,
    shellDialog: dialog,
    showDialog() {},
    closeDialog() {},
    PERMISSIONS: { auto: "Auto", plan: "Plan only", bypassPermissions: "Bypass all checks" },
  };
  previewCtx.globalThis = previewCtx;
  vm.runInNewContext(guiTransferSrc, previewCtx);

  previewCtx.openWorkflowImportDialog({ target: "team", onImport() {} });
  area.value = JSON.stringify(joinedLinear);
  body.emit("input", { target: area });
  assert.match(previewSlot.innerHTML, /A team bot can&#39;t join on Linear status or assignee triggers yet/);

  area.value = JSON.stringify(singleStatus);
  body.emit("input", { target: area });
  assert.match(previewSlot.innerHTML, /Linear status and assignee triggers are not active on team workspaces yet/);

  let pageHtml = "";
  let currentPage = "";
  const pageView = { addEventListener() {}, querySelector: () => null };
  const teamCtx = {
    console,
    Date,
    crypto: globalThis.crypto,
    PinnedWorkflowTransfer: transfer,
    document: { body: { dataset: { page: "" } }, addEventListener() {}, getElementById: () => null, querySelectorAll: () => [] },
    pageView,
    SHELL_PAGES: {},
    headHtml: (t) => `<head>${t}</head>`,
    setPage: (html) => {
      pageHtml = html;
    },
    shellPage: () => currentPage,
    openPage: (name) => {
      currentPage = name;
      teamCtx.SHELL_PAGES[name]?.show?.();
    },
    teamsCurrent: () => ({ id: "t1", name: "Acme", role: "owner", me: "a1", credential: { upstash: true, claude: true, linear: true, slack: true } }),
    teamCall: async (op) => (op.op === "members" ? [{ account: "a1", email: "ana@acme.dev", role: "owner", groups: [] }] : []),
  };
  teamCtx.globalThis = teamCtx;
  vm.createContext(teamCtx);
  vm.runInContext(teamsBotsSrc, teamCtx);

  teamCtx.openTeamBotNew();
  await flush();
  teamCtx.tbApplyImported(joinedLinear);
  assert.match(pageHtml, /a team bot can&#39;t join on Linear status or assignee triggers yet/);
  assert.match(pageHtml, /Trigger switched to manual/);

  teamCtx.tbApplyImported(singleStatus);
  assert.match(pageHtml, /Linear status and assignee triggers are not active on team workspaces yet/);
  assert.match(pageHtml, /Trigger switched to manual/);
});

test("exportWorkflow and parseWorkflowImport sanitize github-issue and github-pr triggers without leaking repo, base, or label", () => {
  const issueExport = exportWorkflow({
    name: "GH Issues",
    trigger: { kind: "github-issue", repo: "acme/secret-repo", label: "secret-label" },
  });
  assert.deepEqual(issueExport.trigger, { kind: "github-issue", repo: null, label: null });
  const issueJson = formatWorkflowExport({
    name: "GH Issues",
    trigger: { kind: "github-issue", repo: "acme/secret-repo", label: "secret-label" },
  });
  assert.ok(!issueJson.includes("secret-repo"));
  assert.ok(!issueJson.includes("secret-label"));

  const anyIssueExport = exportWorkflow({
    name: "Any GH Issue",
    trigger: { kind: "github-issue", repo: "acme/secret-repo", label: "" },
  });
  assert.deepEqual(anyIssueExport.trigger, { kind: "github-issue", repo: null, label: "" });
  const issueDraft = toPersonalDraft(parseWorkflowImport(issueJson), { startingGraph: PinnedGraph.startingGraph });
  assert.deepEqual(issueDraft.trigger, { kind: "github-issue", repo: null, label: null });
  assert.deepEqual(issueDraft.graph.nodes[0].watch, { kind: "github-issue", repo: null, label: null });
  const issueTeam = toTeamWizardDraft(parseWorkflowImport(issueJson));
  assert.equal(issueTeam.trigger, "github-issue");
  assert.equal(issueTeam.triggerAdjusted, false);
  assert.equal(issueTeam.label, null);

  const anyIssueTeam = toTeamWizardDraft(anyIssueExport);
  assert.equal(anyIssueTeam.trigger, "github-issue");
  assert.equal(anyIssueTeam.label, "");

  const prExport = exportWorkflow({
    name: "Fix CI",
    trigger: { kind: "github-pr", repo: "acme/private-app", on: "checks-failed", base: "release-2026", label: "hotfix", drafts: true, forks: true },
  });
  assert.deepEqual(prExport.trigger, { kind: "github-pr", on: "checks-failed", repo: null, base: null, label: null, drafts: true, forks: true });
  const prJson = formatWorkflowExport({
    name: "Fix CI",
    trigger: { kind: "github-pr", repo: "acme/private-app", on: "checks-failed", base: "release-2026", label: "hotfix", drafts: true, forks: true },
  });
  for (const secret of ["private-app", "release-2026", "hotfix"]) {
    assert.ok(!prJson.includes(secret), `exported JSON must not leak ${secret}`);
  }

  const prUnfiltered = exportWorkflow({
    name: "Review PRs",
    trigger: { kind: "github-pr", repo: "acme/private-app", on: "opened", base: "", label: "", drafts: false, forks: false },
  });
  assert.deepEqual(prUnfiltered.trigger, { kind: "github-pr", on: "opened", repo: null, base: "", label: "" });
  assert.equal("forks" in prUnfiltered.trigger, false);

  const prDraft = toPersonalDraft(parseWorkflowImport(prJson), { startingGraph: PinnedGraph.startingGraph });
  assert.deepEqual(prDraft.trigger, { kind: "github-pr", on: "checks-failed", repo: null, base: null, label: null, drafts: true, forks: true });
  assert.deepEqual(prDraft.graph.nodes[0].watch, { kind: "github-pr", repo: null, on: "checks-failed", base: null, label: null, drafts: true, forks: true });

  const prUnfilteredDraft = toPersonalDraft(prUnfiltered, { startingGraph: PinnedGraph.startingGraph });
  assert.equal("forks" in prUnfilteredDraft.trigger, false);
  assert.equal("forks" in prUnfilteredDraft.graph.nodes[0].watch, false);

  const prTeam = toTeamWizardDraft(parseWorkflowImport(prJson));
  assert.equal(prTeam.trigger, "github-pr");
  assert.equal(prTeam.triggerAdjusted, false);
  assert.equal(prTeam.prEvent, "checks-failed");
  assert.equal(prTeam.base, null);
  assert.equal(prTeam.label, null);
  assert.equal(prTeam.drafts, true);
  assert.equal(prTeam.forks, true);

  const prUnfilteredTeam = toTeamWizardDraft(prUnfiltered);
  assert.equal(prUnfilteredTeam.base, "");
  assert.equal(prUnfilteredTeam.label, "");
  assert.equal(prUnfilteredTeam.drafts, false);
  assert.equal(prUnfilteredTeam.forks, false);

  assert.throws(
    () => exportWorkflow({ name: "Bad PR", trigger: { kind: "github-pr", repo: "acme/app", on: "force-pushed" } }),
    /Unsupported GitHub PR event "force-pushed"/,
  );
  assert.throws(
    () => parseWorkflowImport({ kind: WORKFLOW_EXPORT_KIND, version: WORKFLOW_EXPORT_VERSION, name: "Bad PR", trigger: { kind: "github-pr", on: "force-pushed" } }),
    /Unsupported GitHub PR event "force-pushed"/,
  );
});

test("wfTransferTriggerSummary labels github-issue and every github-pr event", () => {
  const ctx = { PinnedWorkflowTransfer: transfer };
  ctx.globalThis = ctx;
  vm.runInNewContext(guiTransferSrc, ctx);
  assert.equal(ctx.wfTransferTriggerSummary({ kind: "github-issue", repo: null, label: "" }), "GitHub issue");
  assert.equal(ctx.wfTransferTriggerSummary({ kind: "github-pr", on: "opened" }), "GitHub pull request: PR opened");
  assert.equal(ctx.wfTransferTriggerSummary({ kind: "github-pr", on: "checks-passed" }), "GitHub pull request: all checks passed");
  assert.equal(ctx.wfTransferTriggerSummary({ kind: "github-pr", on: "checks-failed" }), "GitHub pull request: checks failed");
  assert.equal(ctx.wfTransferTriggerSummary({ kind: "github-pr", on: "changes-requested" }), "GitHub pull request: changes requested");
  assert.equal(ctx.wfTransferTriggerSummary({ kind: "github-pr", on: "approved" }), "GitHub pull request: approved");
  assert.equal(ctx.wfTransferTriggerSummary({ kind: "github-pr", on: "merged" }), "GitHub pull request: merged");
});

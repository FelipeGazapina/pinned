import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import * as PinnedGraph from "./graph.js";
import * as PinnedSchedule from "./schedule-rule.js";

const src = ["settings", "gui-workflow-runs", "gui-workflow-list"].map((name) => readFileSync(new URL(`./${name}.js`, import.meta.url), "utf8")).join("\n");
const LISTS = new Set(["vercel_models", "github_repos"]);
const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

/** The Workflows page as index.html loads it, on `connectors`, with the hub played by `answer`. */
function listPage(connectors, { runs = [], answer = async () => ({}), linear = { name: "Ada" }, schedules = true } = {}) {
  const calls = [];
  const listeners = {};
  const windowListeners = {};
  const elements = new Map();
  const byId = (id) => {
    if (!elements.has(id)) {
      elements.set(id, {
        id,
        dataset: {},
        innerHTML: "",
        textContent: "",
        value: "",
        classList: { contains: () => false, add() {}, remove() {}, toggle() {} },
        addEventListener: (type, fn) => id === "settings-page" && (listeners[type] ??= []).push(fn),
        querySelector: () => null,
        querySelectorAll: () => [],
        focus() {},
      });
    }
    return elements.get(id);
  };
  const context = {
    console,
    addEventListener: (type, fn) => (windowListeners[type] ??= []).push(fn),
    setTimeout() {},
    visibleInterval: () => 0,
    TAURI: {},
    LOCAL: "local",
    account: null,
    hub: { hub: (call) => (calls.push(call), call.cmd === "workflow_runs" ? Promise.resolve(runs) : LISTS.has(call.cmd) ? Promise.resolve([]) : answer(call)) },
    hubUp: () => true,
    invoke: async () => null,
    agentApproval: () => null,
    agentAsking: () => null,
    agentAskingHtml: () => "",
    agentConsentHtml: () => "",
    externalAgentsCardHtml: () => "",
    convexCardHtml: () => "",
    bunnyCardHtml: () => "",
    loadConvexProjects() {},
    loadExternalAgents() {},
    isOlderPinned: () => false,
    machines: new Map([["local", { view: { online: true }, projects: [] }]]),
    onlineMachines: () => [],
    machineName: () => "?",
    accountName: () => null,
    accountsOf: async () => [],
    ago: () => "5m",
    icon: (name) => `<svg data-icon="${name}"></svg>`,
    PinnedGraph,
    PinnedSchedule,
    APP_LOCALE: "en-US",
    CSS: { escape: String },
    load: () => null,
    save() {},
    listen() {},
    document: { body: { dataset: { page: "settings" } }, getElementById: byId, querySelector: () => byId("nav"), querySelectorAll: () => [] },
  };
  context.globalThis = context;
  vm.createContext(context);
  vm.runInContext(src, context);
  vm.runInContext(`settings = ${JSON.stringify({ linear, slack: null, slack_bots: [], connectors, checked: { at: new Date().toISOString(), error: null }, schedule_triggers: schedules })}`, context);
  const html = () => byId("settings-page").innerHTML;
  return {
    context,
    calls,
    html,
    byId,
    windowListeners,
    state: (name) => vm.runInContext(name, context),
    async open() {
      context.showPage("connectors");
      await flush();
    },
    /** Clicks `action` on the row of workflow `id`, or on the page. */
    click: (action, { id, ...dataset } = {}) => context.runAction(action, { dataset, textContent: "", closest: (selector) => (selector === "[data-workflow]" && id ? { dataset: { workflow: id } } : null) }),
    fire: (type, target) => Promise.all(listeners[type].map((fn) => fn({ target: Object.assign(target, { closest: target.closest ?? (() => null) }) }))),
    /** The names of the rows drawn, in order. */
    names: (from = html()) => [...from.matchAll(/class="workflow-open"[^>]*><b>([^<]*)</g)].map(([, name]) => name),
    row: (id) => html().split('role="row" data-workflow="').find((part) => part.startsWith(`${id}"`)),
  };
}
const listWorld = (connectors) => listPage(connectors).context;

const slackMessage = () => ({
  id: "c1",
  name: "Triage and routing back to Slack",
  enabled: true,
  trigger: { kind: "slack-message", channel: "ops-product-triage", decide: { model: "", instructions: "", categories: [], fallback: null } },
  folder: "/repo",
  machine: "",
  columns: {},
});

test("a slack-message workflow renders its row", () => {
  const context = listWorld([slackMessage()]);
  const html = context.connectorsHtml();
  assert.match(html, /Triage and routing back to Slack/);
  assert.match(html, /data-toggle="enabled"/, "the switch stays reachable");
});

test("an unknown trigger still renders a row instead of blanking the page", () => {
  const context = listWorld([{ id: "c9", name: "Future thing", enabled: true, trigger: { kind: "cron" }, folder: "/repo", machine: "", columns: {} }]);
  const html = context.connectorsHtml();
  assert.match(html, /Future thing/);
  assert.match(html, /repair its trigger/);
  assert.match(html, /data-toggle="enabled"/);
});

test("a linear status workflow names the move on its row", () => {
  const context = listWorld([
    {
      id: "c3",
      name: "Ready for dev",
      enabled: true,
      trigger: { kind: "linear-status", from: "", to: "Ready to Dev", scope: { team: "", project: "" }, by: "anyone" },
      folder: "/repo",
      machine: "",
      model: "",
      effort: "high",
      permissionMode: "auto",
      worktree: false,
      instructions: "Pick it up.",
      fix: "off",
      proof: false,
      columns: { picked: "", coding: "", review: "" },
    },
  ]);
  const html = context.connectorsHtml();
  assert.match(html, /Ready for dev/);
  assert.match(html, /moves to “Ready to Dev”/);
});

test("a github-issue workflow renders its row with and without a label", () => {
  const base = {
    id: "c4",
    name: "Resolve GitHub bugs",
    enabled: true,
    folder: "/repo",
    machine: "",
    model: "",
    effort: "high",
    permissionMode: "auto",
    worktree: true,
    instructions: "Fix it.",
    fix: "off",
    proof: true,
    columns: { picked: "", coding: "", review: "" },
  };
  const labeled = listWorld([{ ...base, trigger: { kind: "github-issue", repo: "acme/app", label: "claude" } }]).connectorsHtml();
  assert.match(labeled, /Resolve GitHub bugs/);
  assert.match(labeled, /data-logo="github"/);
  assert.match(labeled, /When an issue in acme\/app gets the label “claude”, Claude picks it up in repo\./);

  const unlabeled = listWorld([{ ...base, trigger: { kind: "github-issue", repo: "acme/app", label: "" } }]).connectorsHtml();
  assert.match(unlabeled, /When an issue is opened in acme\/app, Claude picks it up in repo\./);
});

test("a github-pr workflow renders its row across every PR event with optional base and label", () => {
  const base = {
    id: "c5",
    name: "PR workflow",
    enabled: true,
    folder: "/repo",
    machine: "",
    model: "",
    effort: "high",
    permissionMode: "auto",
    worktree: true,
    instructions: "Act.",
    fix: "off",
    proof: true,
    columns: { picked: "", coding: "", review: "" },
  };
  const cases = [
    [{ on: "opened", base: "", label: "" }, /When a pull request is opened in acme\/app, Claude picks it up in repo\./],
    [{ on: "checks-passed", base: "main", label: "automerge" }, /When all CI checks pass on a pull request in acme\/app \(targeting main, with label “automerge”\), Claude picks it up in repo\./],
    [{ on: "checks-failed", base: "main", label: "" }, /When CI checks fail on a pull request in acme\/app \(targeting main\), Claude picks it up in repo\./],
    [{ on: "changes-requested", base: "", label: "" }, /When changes are requested on a pull request in acme\/app, Claude picks it up in repo\./],
    [{ on: "approved", base: "", label: "ready" }, /When a pull request is approved in acme\/app \(with label “ready”\), Claude picks it up in repo\./],
    [{ on: "merged", base: "main", label: "" }, /When a pull request is merged in acme\/app \(targeting main\), Claude picks it up in repo\./],
  ];
  for (const [over, want] of cases) {
    const html = listWorld([{ ...base, trigger: { kind: "github-pr", repo: "acme/app", ...over } }]).connectorsHtml();
    assert.match(html, /data-logo="github"/, over.on);
    assert.match(html, want, over.on);
  }
});

test("a connector without a trigger still renders a row", () => {
  const context = listWorld([{ id: "c0", name: "Old thing", enabled: false, folder: "/repo", machine: "", columns: {} }]);
  const html = context.connectorsHtml();
  assert.match(html, /Old thing/);
  assert.match(html, /data-toggle="enabled"/);
});

const mention = () => ({
  id: "c2",
  name: "Nightly checks",
  enabled: true,
  trigger: { kind: "linear-label", label: "nightly" },
  folder: "/repo",
  machine: "",
  model: "",
  effort: "high",
  permissionMode: "auto",
  worktree: false,
  instructions: "Check the build.",
  fix: "off",
  proof: false,
  columns: { picked: "", coding: "", review: "" },
});

// The list with `connector` after the workflow's last Run now went as `last`, if any.
function runNowRow(connector, last) {
  const context = listWorld([connector]);
  if (last) vm.runInContext(`runNow.set(${JSON.stringify(connector.id)}, ${JSON.stringify(last)})`, context);
  return context.connectorsHtml();
}

test("a workflow's row offers Run now, with nothing under it before a run", () => {
  const html = runNowRow(mention());
  assert.match(html, /<button class="secondary run-now" data-action="run-now"[^>]*>Run now<\/button>/);
  assert.doesNotMatch(html, /run-now-outcome/);
});

test("Run now turns into Starting… while the run starts, and a second press starts nothing", async () => {
  let started;
  const page = listPage([mention()], { answer: () => new Promise((resolve) => (started = resolve)) });
  await page.open();
  const first = page.click("run-now", { id: "c2" });
  await flush();
  assert.match(page.html(), /<button class="secondary run-now" data-action="run-now" aria-disabled="true" aria-busy="true">Starting…<\/button>/);
  await page.click("run-now", { id: "c2" });
  started({ workflow: "c2", machine: "m-1", machine_name: "Mac mini", tab: "tab-9" });
  await first;
  assert.deepEqual(page.calls.filter((call) => call.cmd === "run_workflow").map((call) => call.id), ["c2"]);
  assert.match(page.html(), /Started on Mac mini\./);
});

test("a started run names its machine and opens its session", () => {
  const html = runNowRow(mention(), { state: "started", workflow: "c2", machine: "m-1", machine_name: "Mac mini", tab: "tab-9" });
  assert.match(html, /Started on Mac mini\. <button class="link" data-action="run-now-open" data-machine="m-1" data-tab="tab-9">Open session<\/button>/);
  assert.match(html, /data-action="run-now"/, "it can run again");
});

test("a run the limits refused says why in plain words", () => {
  const error = "1 worker already runs in this project, the most it allows at once. Wait for one to finish, or raise Workers at once in Settings › Way of working.";
  const html = runNowRow(mention(), { state: "refused", error });
  assert.match(html, /<p class="run-now-outcome refused" role="alert">Didn't start: 1 worker already runs in this project, the most it allows at once\./);
  assert.ok(runNowRow(mention(), { state: "refused", error: "<b>x</b>" }).includes("Didn't start: &#60;b&#62;x&#60;/b&#62;"), "the error is text, not markup");
});

test("a workflow with no session of its own shows Run now disabled with the reason", () => {
  const html = runNowRow(slackMessage());
  assert.match(html, /<button class="secondary run-now" disabled title="It sorts Slack messages into other workflows and has no session of its own\.">Run now<\/button>/);
  const called = listWorld([]).runNowHtml({ ...mention(), trigger: { kind: "called" } });
  assert.equal(called.button, '<button class="secondary run-now" disabled title="It answers only the Slack threads another workflow hands it.">Run now</button>');
});

test("a multi-trigger workflow whose first trigger is slack-message allows Run now when it has a session step, while routers stay blocked", () => {
  const multiWithSession = {
    ...mention(),
    id: "c-multi-slack",
    name: "Slack + Linear session",
    trigger: { kind: "slack-message", channel: "incidents" },
    graph: {
      nodes: [
        { id: "t1", name: "Slack", position: [0, 0], type: "trigger", watch: { kind: "slack-message", channel: "incidents" } },
        { id: "t2", name: "Linear", position: [0, 150], type: "trigger", watch: { kind: "linear-label", label: "bug" } },
        { id: "j1", name: "Join", position: [230, 75], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 },
        { id: "s1", name: "Run session", position: [460, 0], type: "session", prompt: "Fix it" },
      ],
      edges: [
        { from: "t1", port: "out", to: "j1" },
        { from: "t2", port: "out", to: "j1" },
        { from: "j1", port: "out", to: "s1" },
      ],
    },
  };
  const enabledHtml = runNowRow(multiWithSession);
  assert.match(enabledHtml, /<button class="secondary run-now" data-action="run-now"[^>]*>Run now<\/button>/);

  const multiRouter = {
    ...multiWithSession,
    id: "c-multi-router",
    graph: {
      nodes: [
        { id: "t1", name: "Slack", position: [0, 0], type: "trigger", watch: { kind: "slack-message", channel: "incidents" } },
        { id: "t2", name: "Mention", position: [0, 150], type: "trigger", watch: { kind: "slack-mention", channel: "incidents" } },
        { id: "c1", name: "Classify", position: [230, 0], type: "classify", model: "typesafe-ai/jev", questions: [] },
      ],
      edges: [
        { from: "t1", port: "out", to: "c1" },
        { from: "t2", port: "out", to: "c1" },
      ],
    },
  };
  const blockedHtml = runNowRow(multiRouter);
  assert.match(blockedHtml, /<button class="secondary run-now" disabled title="It sorts Slack messages into other workflows and has no session of its own\.">Run now<\/button>/);
});

const NOON = new Date(2026, 11, 21, 12).getTime();
const workflow = (id, name, more = {}) => ({ ...mention(), id, name, ...more });
/** A workflow on a schedule, with the graph the hub stores, its session in `folder`. */
const scheduled = (id, name, expr, folder, more = {}) => {
  const trigger = { kind: "schedule", schedule: { kind: "cron", expr }, tz: Intl.DateTimeFormat().resolvedOptions().timeZone };
  const graph = {
    nodes: [
      { id: "t", name: "Trigger", position: [0, 0], type: "trigger", watch: trigger },
      { id: "s", name: "Run session", position: [230, 0], type: "session", prompt: "", folder, repo: "", instructions: "Write it." },
    ],
    edges: [{ from: "t", port: "out", to: "s" }],
  };
  return workflow(id, name, { trigger, folder, graph, ...more });
};
const run = (id, workflowId, daysAgo, status = "done") => ({
  id, workflow: workflowId, workflow_name: "x", status, started_at: new Date(NOON - daysAgo * 86400000).toISOString(), trigger: null, subject: {}, classified: [], session: { state: "none" }, steps: [],
});
const text = (html) => html.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim();
/** The list opened at noon on Monday 21 December 2026. */
async function opened(connectors, options) {
  const page = listPage(connectors, options);
  vm.runInContext(`Date.now = () => ${NOON}`, page.context);
  await page.open();
  return page;
}
const cards = (page) => page.html().match(/<div class="workflow-cards">[\s\S]*?\n {4}<\/div>/)[0];

test("the tabs count the workflows and hold All, On or Paused, and the choice outlives a settings push", async () => {
  const page = await opened([workflow("a", "Alpha"), workflow("b", "Beta", { enabled: false }), workflow("c", "Gamma")]);
  assert.equal(text(page.html().match(/<nav class="page-tabs"[\s\S]*?<\/nav>/)[0]), "All 3 On 2 Paused 1");
  await page.click("workflow-tab", { tab: "paused" });
  assert.deepEqual(page.names(), ["Beta"]);
  page.context.onHubSettings({ ...page.state("settings"), connectors: [workflow("a", "Alpha", { enabled: false }), workflow("b", "Beta", { enabled: false })] });
  assert.deepEqual(page.names(), ["Alpha", "Beta"]);
  await page.click("workflow-tab", { tab: "on" });
  assert.match(page.html(), /No workflow is on\./);
});

test("the search finds a workflow by name, by what starts it and by folder, and outlives a settings push", async () => {
  const page = await opened([scheduled("a", "Standup", "0 9 * * 1-5", "/code/api"), scheduled("b", "Digest", "0 8 * * *", "/code/web"), workflow("c", "Labels", { folder: "/code/web" })]);
  const search = async (value) => {
    await page.fire("input", { id: "workflow-search", value, dataset: {} });
    return page.names(page.byId("workflow-rows").innerHTML);
  };
  assert.deepEqual(await search("stand"), ["Standup"]);
  assert.deepEqual(await search("weekdays"), ["Standup"]);
  assert.deepEqual(await search("nightly"), ["Labels"]);
  assert.deepEqual(await search("web"), ["Digest", "Labels"]);
  assert.deepEqual(await search("<b>zz"), []);
  assert.match(page.byId("workflow-rows").innerHTML, /No workflow matches “&#60;b&#62;zz”\./);
  await search("web");
  page.context.onHubSettings(page.state("settings"));
  assert.deepEqual(page.names(), ["Digest", "Labels"]);
  assert.match(page.html(), /id="workflow-search"[^>]*value="web"/);
});

test("rows group by folder with No folder last, a closed group stays closed, and a search looks inside it", async () => {
  const none = workflow("c", "Loose", { folder: "" });
  const page = await opened([none, workflow("b", "Site", { folder: "/code/web" }), workflow("a", "Build", { folder: "/code/api" })]);
  const groups = () => [...page.html().matchAll(/data-group="([^"]*)" aria-expanded="([^"]*)"/g)].map(([, name, open]) => [name, open]);
  assert.deepEqual(groups(), [["api", "true"], ["web", "true"], ["", "true"]]);
  assert.match(page.html(), /<span>No folder<\/span>/);
  await page.click("workflow-group", { group: "api" });
  page.context.onHubSettings(page.state("settings"));
  assert.deepEqual(groups()[0], ["api", "false"]);
  assert.deepEqual(page.names(), ["Site", "Loose"]);
  await page.fire("input", { id: "workflow-search", value: "build", dataset: {} });
  assert.deepEqual(page.names(page.byId("workflow-rows").innerHTML), ["Build"]);

  const one = await opened([workflow("a", "Build"), workflow("b", "Site")]);
  assert.doesNotMatch(one.html(), /data-group/, "one group needs no header");
});

test("a row says when it starts, that it is on and its next run, or that it is paused", async () => {
  const page = await opened([scheduled("a", "Standup", "0 9 * * 1-5", "/code/api"), scheduled("b", "Digest", "0 8 * * *", "/code/api", { enabled: false })]);
  assert.match(page.row("a"), /<div class="workflow-starts"[^>]*>Weekdays at 09:00<\/div>/);
  assert.match(text(page.row("a")), /On Next run tomorrow 09:00/);
  assert.match(text(page.row("b")), /Paused/);
  assert.doesNotMatch(page.row("b"), /Next run/);
});

test("a workflow that is on but can't start says why instead of its next run", async () => {
  const lost = scheduled("a", "Standup", "0 9 * * 1-5", "");
  const page = await opened([lost, workflow("b", "Labels"), workflow("c", "Future", { trigger: { kind: "tarot" } }), { ...lost, id: "d", enabled: false }], { linear: null });
  assert.match(text(page.row("a")), /Can't start Choose the folder or the repository/);
  assert.doesNotMatch(page.row("a"), /Next run/);
  assert.match(text(page.row("b")), /Can't start Connect Linear/);
  assert.match(text(page.row("c")), /Can't start This pinned doesn&#39;t know its trigger\. Update pinned, or pick another trigger\./);
  assert.match(page.row("c"), /data-action="edit-connector"/);
  assert.doesNotMatch(page.row("d"), /Can't start/, "a paused workflow is only paused");
});

test("a workflow that another trigger can still start is on, and says which one can't", async () => {
  const label = { id: "l", name: "Label", position: [0, 150], type: "trigger", watch: { kind: "linear-label", label: "bug" } };
  const either = scheduled("a", "Standup", "0 9 * * 1-5", "/code/api");
  either.graph.nodes.push(label);
  either.graph.edges.push({ from: "l", port: "out", to: "s" });
  const page = await opened([either], { linear: null });
  assert.match(text(page.row("a")), /On Next run tomorrow 09:00 One trigger can&#39;t start it\. Connect Linear under Connectors\./);
  assert.doesNotMatch(page.row("a"), /Can't start/);

  const mention = { ...label, id: "m", watch: { kind: "slack-mention", channel: "support" } };
  const both = scheduled("b", "Both", "0 9 * * 1-5", "/code/api");
  both.graph.nodes = [label, mention, { id: "j", name: "Join", position: [100, 0], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 }, both.graph.nodes[1]];
  both.graph.edges = [{ from: "l", port: "out", to: "j" }, { from: "m", port: "out", to: "j" }, { from: "j", port: "out", to: "s" }];
  assert.match(text((await opened([both])).row("b")), /Can't start Connect Slack under Connectors\./, "a join needs all of its triggers");
});

test("a run that is not over holds the next one back, and the row says so", async () => {
  const live = (status) => ({ ...run("r1", "a", 0, status), subject: { kind: "linear-issue", issue: "schedule:t:1797850800" } });
  for (const [status, said] of [["running", true], ["waiting", true], ["done", false]]) {
    const page = await opened([scheduled("a", "Standup", "0 9 * * 1-5", "/code/api")], { runs: [live(status)] });
    assert.equal(/Next run tomorrow 09:00, once the last one ends/.test(text(page.row("a"))), said, status);
  }
});

test("on a hub from before schedules, a schedule can't start and says to update the hub", async () => {
  const page = await opened([scheduled("a", "Standup", "0 9 * * 1-5", "/code/api")], { schedules: false });
  assert.match(text(page.row("a")), /Can't start Update pinned on the hub to start workflows on a schedule\./);
});

test("the switch saves the workflow, and a save that fails puts it back and says why", async () => {
  let fails = false;
  const page = await opened([workflow("a", "Alpha")], { answer: async (call) => (fails ? Promise.reject("The hub said no.") : call.connector) });
  const flip = (checked) => ({ checked, dataset: { toggle: "enabled" }, closest: () => ({ dataset: { workflow: "a" } }) });
  await page.fire("change", flip(false));
  assert.deepEqual(page.calls.filter((call) => call.cmd === "save_connector").map((call) => call.connector.enabled), [false]);
  assert.match(text(page.row("a")), /Paused/);
  fails = true;
  const target = flip(true);
  await page.fire("change", target);
  assert.equal(page.state("settings").connectors[0].enabled, false);
  assert.equal(target.checked, false);
  assert.equal(page.byId("checked").textContent, "The hub said no.");
});

test("the last run shows its status in words and its age, and opens that run", async () => {
  const page = await opened([workflow("a", "Alpha"), workflow("b", "Beta")], { runs: [run("r2", "a", 0, "failed"), run("r1", "a", 1)] });
  assert.match(page.row("a"), /data-action="show-runs" data-run="r2"[^>]*><i class="run-dot" data-status="failed"><\/i><span class="sr-only">Failed, <\/span>5m ago/);
  assert.match(text(page.row("b")), /No run yet/);
  await page.click("show-runs", { run: "r2" });
  assert.equal(page.state("page"), "workflow-runs");
  assert.match(page.html(), /<details class="workflow-run"[^>]* open>/);
});

test("the More menu holds Edit, Run history, Export and Delete, outlives a settings push, and closes on Escape, on a press outside and on a choice", async () => {
  const page = await opened([workflow("a", "Alpha"), workflow("b", "Beta")]);
  assert.doesNotMatch(page.html(), /class="workflow-menu"/);
  await page.click("workflow-menu", { id: "b" });
  page.context.onHubSettings(page.state("settings"));
  assert.equal(text(page.row("b").match(/<span class="workflow-menu">[\s\S]*?<\/button><\/span>/)[0]), "Edit Run history Export Delete");
  assert.match(page.row("b"), /aria-label="More actions for Beta" aria-expanded="true"/);
  assert.doesNotMatch(page.row("a"), /class="workflow-menu"/);

  const stopped = [];
  const escape = { key: "Escape", preventDefault: () => stopped.push("default"), stopPropagation: () => stopped.push("spread") };
  page.windowListeners.keydown.forEach((fn) => fn(escape));
  assert.deepEqual(stopped, ["default", "spread"], "Settings does not close with it");
  page.context.redraw();
  assert.doesNotMatch(page.html(), /class="workflow-menu"/);
  page.windowListeners.keydown.forEach((fn) => fn(escape));
  assert.equal(stopped.length, 2, "with no menu open, Escape is Settings' own");

  await page.click("workflow-menu", { id: "a" });
  page.windowListeners.mousedown.forEach((fn) => fn({ target: { closest: () => null } }));
  page.context.redraw();
  assert.doesNotMatch(page.html(), /class="workflow-menu"/);

  await page.click("workflow-menu", { id: "a" });
  page.windowListeners.click.forEach((fn) => fn({ target: { closest: () => ({}) } }));
  await flush();
  page.context.redraw();
  assert.doesNotMatch(page.html(), /class="workflow-menu"/, "choosing an item closes it");
});

test("Delete asks for a second click, then deletes that workflow and draws the list without it", async () => {
  const page = await opened([workflow("a", "Alpha"), workflow("b", "Beta")]);
  const button = { dataset: {}, textContent: "Delete", closest: () => ({ dataset: { workflow: "a" } }) };
  await page.context.runAction("delete-workflow", button);
  assert.equal(button.textContent, "Click again to delete");
  assert.ok(!page.calls.some((call) => call.cmd === "delete_connector"));
  await page.context.runAction("delete-workflow", button);
  assert.deepEqual(page.calls.filter((call) => call.cmd === "delete_connector").map((call) => call.id), ["a"]);
  assert.deepEqual(page.names(), ["Beta"]);
});

test("the cards count the last seven days and open the runs on their tab", async () => {
  const runs = [run("r1", "a", 0), run("r2", "a", 0, "failed"), run("r3", "a", 0, "waiting"), run("r4", "a", 2), run("r5", "a", 2), run("r6", "a", 6), run("r7", "a", 7), run("r8", "a", 9, "failed")];
  const page = await opened([workflow("a", "Alpha"), workflow("b", "Beta", { enabled: false })], { runs });
  assert.equal(text(cards(page)), "Workflows 2 1 on Succeeded 7d 4 Failed 7d 1 Waiting 1 Run history View all");
  const bars = cards(page).match(/<span class="workflow-spark"[\s\S]*?<\/span>/)[0];
  assert.deepEqual([...bars.matchAll(/<i title="[^"]*: (\d+)"( style="height:(\d+)%")?>/g)].map(([, n, , height]) => [+n, height]), [[1, "50"], [0, undefined], [0, undefined], [0, undefined], [2, "100"], [0, undefined], [1, "50"]]);
  for (const tab of ["failed", "waiting", "all"]) assert.match(cards(page), new RegExp(`data-action="show-runs" data-tab="${tab}"`));
  await page.click("show-runs", { tab: "failed" });
  assert.match(page.html(), /data-tab="failed" aria-current="page"/);
});

test("when the hub's 200 runs don't reach back a week, the cards say since when they count", async () => {
  const busy = Array.from({ length: 200 }, (_, i) => run(`r${i}`, "a", i / 100, i % 4 ? "done" : "failed"));
  const page = await opened([workflow("a", "Alpha")], { runs: busy });
  assert.match(text(cards(page)), /Succeeded since 19 Dec 12:14 150 Failed since 19 Dec 12:14 50/);
  assert.doesNotMatch(cards(page), /7d/);
  assert.equal(cards(page).match(/<i title=/g).length, 3, "a bar only for the days the runs cover");

  const rare = [run("w1", "b", 6), run("w2", "b", 1), run("live", "a", 5, "running")];
  const mixed = await opened([workflow("a", "Alpha"), workflow("b", "Beta")], { runs: [...busy.slice(0, 198), ...rare] });
  assert.match(text(cards(mixed)), /Succeeded since 19 Dec 12:43 149 /, "the busy workflow's runs are the ones the hub dropped");

  const week = Array.from({ length: 200 }, (_, i) => run(`r${i}`, "a", i / 20));
  assert.match(text(cards(await opened([workflow("a", "Alpha")], { runs: week }))), /Succeeded 7d/);
});

test("without the runs the cards show no number, and the list still works", async () => {
  const page = listPage([workflow("a", "Alpha")]);
  page.context.hub.hub = (call) => (call.cmd === "workflow_runs" ? Promise.reject("The hub is busy <b>") : Promise.resolve([]));
  await page.open();
  assert.match(text(cards(page)), /Succeeded 7d – Failed 7d – Waiting –/);
  assert.match(page.html(), /The hub is busy &#60;b&#62;/);
  assert.deepEqual(page.names(), ["Alpha"]);
});

test("first use asks what should run on its own, with the suggestions and a way to Connectors", async () => {
  const page = await opened([]);
  assert.match(page.html(), /data-icon="clock"[\s\S]*What should run on its own\?/);
  assert.match(page.html(), /data-action="new-connector">New workflow[\s\S]*data-action="import-connector">Import workflow/);
  assert.match(page.html(), /<h3>Suggestions<\/h3>[\s\S]*data-template="fix-ci"/);
  assert.doesNotMatch(page.html(), /workflow-cards|workflow-search|offline-runner/);
  await page.click("open-connectors");
  assert.equal(page.state("page"), "integrations");
});

test("a workflow's name, folder and schedule reach the page as text", async () => {
  const page = await opened([workflow("a", "<img src=x>", { folder: "/code/<u>" }), workflow("b", "Beta", { trigger: { kind: "linear-label", label: "<i>" } })]);
  assert.doesNotMatch(page.html(), /<img|<u>|<i>/);
});

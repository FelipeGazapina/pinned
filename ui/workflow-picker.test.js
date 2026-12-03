import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import * as PinnedGraph from "./graph.js";

const settingsSrc = readFileSync(new URL("./settings.js", import.meta.url), "utf8");
const styleCss = readFileSync(new URL("./style.css", import.meta.url), "utf8");
const guiSettingsCss = readFileSync(new URL("./gui-settings.css", import.meta.url), "utf8");

const element = (id) => ({
  id,
  listeners: {},
  addEventListener(type, fn) {
    (this.listeners[type] ??= []).push(fn);
  },
  dataset: {},
  hidden: false,
  innerHTML: "",
  textContent: "",
  value: "",
  classList: { contains: () => false, add() {}, remove() {}, toggle() {} },
  focus() {},
  scrollIntoView() {},
  querySelector: () => element("any"),
  querySelectorAll: () => [],
});

const LINEAR = { name: "Ada Example", email: "ada@example.test", organization: "Example Co" };
const BOT = { id: "UB1", teamId: "T1", team: "Acme", userId: "UB1", name: "pinned-support", appId: "A1", keyHint: "xoxb-…0001" };

/** settings.js alone, on the Workflows page, with the hub's answers scripted per command. */
const LISTS = new Set(["vercel_models", "github_repos", "slack_suggestions", "linear_suggestions"]);

function load({ linear = null, bots = [], reply = () => ({}) } = {}) {
  const elements = new Map();
  const byId = (id) => {
    if (!elements.has(id)) elements.set(id, element(id));
    return elements.get(id);
  };
  const calls = [];
  const context = {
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
        calls.push(call);
        if (call.cmd === "linear_suggestions") return { labels: [], columns: [], teams: [] };
        if (LISTS.has(call.cmd)) return [];
        const got = reply(call);
        return call.cmd === "get_settings" && !got?.connectors ? context.__settings() : got;
      },
    },
    machines: new Map([["local", { view: { online: true }, projects: [] }]]),
    load: () => null,
    save() {},
    listen() {},
    tilde: (path) => path,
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
    projectPathOf: (tab) => tab.view.cwd,
    async openSettings() {},
    document: { body: { dataset: { page: "settings" } }, getElementById: byId, querySelector: () => element(), querySelectorAll: () => [] },
  };
  context.globalThis = context;
  vm.runInNewContext(
    `${settingsSrc}\nglobalThis.__actions = actions; globalThis.__steps = STEPS; globalThis.__tidy = tidy; globalThis.__state = () => ({ page, view }); globalThis.__setSettings = (next) => { settings = next; }; globalThis.__settings = () => settings; globalThis.__sections = settingsSections;`,
    context,
  );
  context.__setSettings({ linear, slack: bots[0] ?? null, slack_bots: bots, connectors: [], checked: null });
  const html = () => byId("settings-page").innerHTML;
  /** The picker's button for `kind`, as `{ action, hint }`. */
  const option = (kind) => {
    const at = html().indexOf(`data-kind="${kind}"`);
    assert.ok(at >= 0, `the picker lists ${kind}`);
    const open = html().lastIndexOf("<button", at);
    const close = html().indexOf("</button>", at);
    const button = html().slice(open, close);
    return { action: button.match(/data-action="([^"]+)"/)[1], text: button.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim() };
  };
  /** Clicks the picker's option for `kind`, as the page's click handler would. */
  const click = (kind) => context.__actions[option(kind).action]({ dataset: { kind }, closest: () => null });
  return { context, calls, html, option, click, state: () => context.__state() };
}

/** Opens Settings › Workflows › New workflow. */
async function openPicker(env) {
  await env.context.__actions["new-connector"]();
  assert.equal(env.state().view.name, "pick");
}

test("with Linear connected, clicking the Linear option opens the new workflow, not Connectors", async () => {
  const env = load({ linear: LINEAR });
  await openPicker(env);
  assert.equal(env.option("linear-label").action, "pick-trigger");
  assert.doesNotMatch(env.option("linear-label").text, /Connect .* first/);
  await env.click("linear-label");
  assert.notEqual(env.state().page, "integrations");
  assert.equal(env.state().view.name, "edit");
  assert.equal(env.state().view.draft.trigger.kind, "linear-label");
});

test("with Linear connected, every Linear option opens a workflow on that same connector", async () => {
  for (const kind of ["linear-label", "linear-status", "linear-assigned"]) {
    const env = load({ linear: LINEAR });
    await openPicker(env);
    assert.equal(env.option(kind).action, "pick-trigger", kind);
    assert.doesNotMatch(env.option(kind).text, /Connect .* first/);
    await env.click(kind);
    assert.equal(env.state().view.name, "edit", kind);
    assert.equal(env.state().view.draft.trigger.kind, kind);
    assert.equal(env.state().view.draft.graph.nodes[0].watch.kind, kind);
  }
});

test("a linear status draft keeps its columns on the graph the hub stores", async () => {
  const env = load({ linear: LINEAR });
  await openPicker(env);
  await env.click("linear-status");
  const draft = env.state().view.draft;
  draft.trigger.from = "Todo";
  draft.trigger.to = " Ready to Dev ";
  draft.trigger.scope = { team: " ENG ", project: "" };
  draft.trigger.by = "not-me";
  const saved = env.context.__tidy(draft);
  // tidy runs in the settings vm, so compare the JSON, not the vm's objects.
  const plain = (value) => JSON.parse(JSON.stringify(value));
  assert.deepEqual(plain(saved.trigger), {
    kind: "linear-status",
    from: "Todo",
    to: "Ready to Dev",
    scope: { team: "ENG", project: "" },
    by: "not-me",
  });
  assert.deepEqual(plain(saved.graph.nodes[0].watch), plain(saved.trigger));
});

test("with Slack connected, every Slack option opens the new workflow with its own trigger", async () => {
  for (const kind of ["slack-mention", "slack-message", "called"]) {
    const env = load({ bots: [BOT] });
    await openPicker(env);
    assert.equal(env.option(kind).action, "pick-trigger", kind);
    await env.click(kind);
    assert.equal(env.state().view.name, "edit", kind);
    assert.equal(env.state().view.draft.trigger.kind, kind);
  }
});

test("a bot in slack_bots alone, without the legacy slack field, counts as Slack connected", async () => {
  const env = load({ bots: [BOT] });
  env.context.__setSettings({ ...env.context.__settings(), slack: null });
  await openPicker(env);
  assert.equal(env.option("slack-mention").action, "pick-trigger");
});

test("an option names the connector it is missing: Slack options say Slack, Linear says Linear", async () => {
  const env = load({ linear: LINEAR });
  await openPicker(env);
  assert.match(env.option("slack-mention").text, /Connect Slack/);
  assert.doesNotMatch(env.option("slack-mention").text, /Linear under/);
});

test("without Linear, the Linear option says why, and Connectors explains the detour and returns to the new workflow once connected", async () => {
  const env = load({ reply: (call) => (call.cmd === "connect_linear" ? LINEAR : {}) });
  await openPicker(env);
  assert.match(env.option("linear-label").text, /Connect Linear under Connectors first/);
  await env.click("linear-label");
  assert.equal(env.state().page, "integrations");
  assert.match(env.html(), /creating the workflow/i);
  assert.match(env.html(), /A Linear issue gets a label/);
  assert.match(env.html(), /Connect Linear below/);
  env.context.document.getElementById("linear-key").value = "lin_api_fake";
  await env.context.__actions["connect-linear"]();
  assert.equal(env.state().page, "connectors");
  assert.equal(env.state().view.name, "edit");
  assert.equal(env.state().view.draft.trigger.kind, "linear-label");
});

test("without Slack, a Slack option returns to the new workflow once a bot is connected", async () => {
  let bots = [];
  const env = load({ reply: (call) => (call.cmd === "connect_slack" ? ((bots = [BOT]), { name: "pinned-support", team: "Acme", added: true }) : call.cmd === "get_settings" ? { linear: null, slack: bots[0] ?? null, slack_bots: bots, connectors: [], checked: null } : {}) });
  await openPicker(env);
  await env.click("slack-mention");
  assert.equal(env.state().page, "integrations");
  assert.match(env.html(), /Connect Slack below/);
  env.context.document.getElementById("slack-token").value = "xoxb-fake";
  await env.context.__actions["connect-slack"]();
  assert.equal(env.state().page, "connectors");
  assert.equal(env.state().view.draft.trigger.kind, "slack-mention");
});

test("an unfinished draft is kept: going to Connectors and back resumes it as it was", async () => {
  const env = load({ bots: [BOT], reply: (call) => (call.cmd === "connect_linear" ? LINEAR : {}) });
  await openPicker(env);
  await env.click("slack-mention");
  const draft = env.state().view.draft;
  draft.name = "My half-done workflow";
  await env.context.__actions["connect-for-trigger"]({ dataset: { kind: "linear-label" }, closest: () => null });
  assert.equal(env.state().page, "integrations");
  await env.context.__actions["resume-workflow"]();
  assert.equal(env.state().page, "connectors");
  assert.equal(env.state().view.draft, draft);
  assert.equal(env.state().view.draft.name, "My half-done workflow");
});

test("leaving the detour drops the note: Connectors opened on its own shows no workflow banner", async () => {
  const env = load({});
  await openPicker(env);
  await env.click("linear-label");
  await env.context.__actions["forget-pending-workflow"]();
  assert.doesNotMatch(env.html(), /creating the workflow/i);
});

test("Linear connected elsewhere while the note is up: the note says so and Back opens the new workflow", async () => {
  const env = load({});
  await openPicker(env);
  await env.click("linear-label");
  assert.match(env.context.pendingWorkflowHtml(), /Connect Linear below/);
  env.context.onHubSettings({ ...env.context.__settings(), linear: LINEAR });
  assert.match(env.context.pendingWorkflowHtml(), /Linear is connected now/);
  await env.context.__actions["resume-workflow"]();
  assert.equal(env.state().page, "connectors");
  assert.equal(env.state().view.draft.trigger.kind, "linear-label");
});

test("Back to the workflow reads settings again, so Linear connected in another window counts", async () => {
  let linear = null;
  const env = load({ reply: (call) => (call.cmd === "get_settings" ? { linear, slack: null, slack_bots: [], connectors: [], checked: null } : {}) });
  await openPicker(env);
  await env.click("linear-label");
  linear = LINEAR;
  await env.context.__actions["resume-workflow"]();
  assert.equal(env.state().page, "connectors");
  assert.equal(env.state().view.name, "edit");
  assert.equal(env.state().view.draft.trigger.kind, "linear-label");
});

test("Back to the workflow while Linear is still missing returns to the picker, which still says why", async () => {
  const env = load({});
  await openPicker(env);
  await env.click("linear-label");
  await env.context.__actions["resume-workflow"]();
  assert.equal(env.state().page, "connectors");
  assert.equal(env.state().view.name, "pick");
  assert.match(env.option("linear-label").text, /Connect Linear under Connectors first/);
});

const POSTHOG = { host: "https://us.posthog.com", project: "12345", project_name: "Web app", key_hint: "…k3y9" };

test("the picker lists the PostHog errors workflow, and without PostHog its detour names PostHog and comes back", async () => {
  let posthog = null;
  const env = load({
    linear: LINEAR,
    reply: (call) => {
      if (call.cmd === "connect_posthog") return (posthog = POSTHOG);
      if (call.cmd === "get_settings") return { linear: LINEAR, slack: null, slack_bots: [], posthog, connectors: [], checked: null };
      return {};
    },
  });
  await openPicker(env);
  assert.match(env.option("observability").text, /An error shows up in PostHog/);
  assert.equal(env.option("observability").action, "connect-for-trigger");
  assert.match(env.option("observability").text, /Connect PostHog under Connectors first/);
  await env.click("observability");
  assert.equal(env.state().page, "integrations");
  assert.match(env.html(), /An error shows up in PostHog/);
  assert.match(env.html(), /Connect PostHog below/);
  const byId = env.context.document.getElementById;
  byId("posthog-key").value = "phx_fake";
  byId("posthog-project").value = "12345";
  await env.context.__actions["connect-posthog"]();
  const sent = env.calls.find((call) => call.cmd === "connect_posthog");
  assert.deepEqual({ ...sent }, { cmd: "connect_posthog", key: "phx_fake", project: "12345", host: "us" });
  assert.equal(env.state().page, "connectors");
  assert.equal(env.state().view.name, "edit");
  assert.equal(env.state().view.draft.trigger.kind, "observability");
});

test("with PostHog connected, the new workflow watches PostHog errors, and its panels show the once-per-error hint and the ticket's team and label", async () => {
  const env = load({ linear: LINEAR });
  env.context.__setSettings({ ...env.context.__settings(), posthog: POSTHOG });
  await openPicker(env);
  assert.equal(env.option("observability").action, "pick-trigger");
  await env.click("observability");
  const draft = env.state().view.draft;
  const plain = (value) => JSON.parse(JSON.stringify(value));
  assert.deepEqual(plain(draft.trigger), { kind: "observability", source: { kind: "posthog" } });
  assert.deepEqual(plain(draft.graph.nodes[0].watch), { kind: "observability", source: { kind: "posthog" } });
  assert.match(draft.instructions, /pinned linear create/);
  draft.team = " ENG ";
  const saved = env.context.__tidy(draft);
  assert.deepEqual(plain(saved.trigger), { kind: "observability", source: { kind: "posthog" } }, "the source is saved");
  assert.equal(saved.team, "ENG");
  const trigger = env.context.__steps["observability-trigger"].fields(draft);
  assert.match(trigger, /every minute, only for errors first seen after the workflow is saved, turned on or moved to another project, and starts each error once/);
  assert.doesNotMatch(trigger, /data-bind="trigger.source.project"/, "with one project there is nothing to pick");
  assert.match(trigger, /Web app/);
  const ticket = env.context.__steps.ticket.fields(draft);
  assert.match(ticket, /Team <input data-bind="team"/);
  assert.match(ticket, /Label <input data-bind="label"/);
  assert.match(ticket, /at most one ticket per error with <code>pinned linear create<\/code>/);
  Object.assign(env.context, { machineName: () => "this Mac", accountOf: () => null, onlineMachines: () => [] });
  const session = env.context.sessionFields(draft);
  assert.match(session, /File a Linear ticket/);
  assert.doesNotMatch(session, /If it reports a bug|Issue columns/);
});

test("the ticket step says to connect Linear when Linear is missing", () => {
  const env = load({});
  const draft = env.context.blank("observability");
  assert.match(env.context.__steps.ticket.fields(draft), /Connect Linear under Connectors\./);
});

test("under an observability trigger, steps that need a thread or an issue say so", () => {
  const env = load({});
  const draft = env.context.blank("observability");
  draft.graph = env.context.PinnedGraph.startingGraph(draft);
  for (const type of ["reply", "page", "file-issue", "take-issue", "move-column", "stage-picked"]) {
    const issues = env.context.graphNodeIssues({ id: "n", type }, draft);
    assert.ok(issues.includes("This step needs a Slack thread or a Linear issue, which an observability trigger does not give it."), `${type}: ${issues}`);
  }
});

test("the PostHog card: not connected it asks for host, project and key; connected it shows the project and key hint, never the key", () => {
  const env = load({});
  const empty = env.context.posthogCardHtml();
  for (const want of [/US cloud/, /EU cloud/, /Self-hosted/, /id="posthog-host"/, /id="posthog-project"/, /id="posthog-key" type="password"/, /data-action="connect-posthog"/, /id="posthog-error"/]) {
    assert.match(empty, want);
  }
  assert.match(empty, /Not connected/);
  env.context.__setSettings({ ...env.context.__settings(), posthog: POSTHOG });
  const connected = env.context.posthogCardHtml();
  assert.match(connected, /Web app/);
  assert.match(connected, /12345/);
  assert.match(connected, /US cloud/);
  assert.match(connected, /…k3y9/);
  assert.match(connected, /data-action="disconnect-posthog"/);
  assert.doesNotMatch(connected, /posthog-key|phx_/, "no key field and no key");
});

const MOBILE = { host: "https://eu.posthog.com", project: "678", project_name: "Mobile", key_hint: "…2nd0" };

test("the PostHog card lists every project, the default first, each with its own Disconnect, and Add a project opens the form", async () => {
  const env = load({});
  const observes = (name, project) => ({ name, trigger: { kind: "observability", source: { kind: "posthog", ...(project ? { project } : {}) } } });
  env.context.__setSettings({ ...env.context.__settings(), posthog: POSTHOG, posthog_projects: [POSTHOG, MOBILE], connectors: [observes("Web errors"), observes("Mobile errors", "678")] });
  const card = env.context.posthogCardHtml();
  assert.match(card, /Web app<\/b> \(12345\) on US cloud <span class="badge" data-on="true">Default<\/span>/);
  assert.match(card, /Mobile<\/b> \(678\) on EU cloud/);
  assert.match(card, /Read by: Web errors/, "a workflow that names no project reads the default");
  assert.match(card, /Read by: Mobile errors/);
  assert.match(card, /data-action="disconnect-posthog" data-project="12345"/);
  assert.match(card, /data-action="disconnect-posthog" data-project="678"/);
  assert.match(card, /data-action="add-posthog-project"/);
  assert.doesNotMatch(card, /id="posthog-key"/, "the form waits for Add a project");
  env.context.__actions["add-posthog-project"]();
  assert.match(env.context.posthogCardHtml(), /id="posthog-key" type="password"/);
});

test("connecting a second PostHog project adds it after the default, the same id again replaces it, and Disconnect names its project", async () => {
  let answer = MOBILE;
  const env = load({ reply: (call) => (call.cmd === "connect_posthog" ? answer : {}) });
  env.context.__setSettings({ ...env.context.__settings(), posthog: POSTHOG });
  const byId = env.context.document.getElementById;
  const connect = async () => {
    byId("posthog-key").value = "phx_fake";
    byId("posthog-project").value = answer.project;
    await env.context.__actions["connect-posthog"]();
  };
  const ids = () => env.context.__settings().posthog_projects.map((p) => p.project).join(",");
  await connect();
  assert.equal(ids(), "12345,678");
  assert.equal(env.context.__settings().posthog.project, "12345", "the default stays");
  answer = { ...MOBILE, project_name: "Mobile app" };
  await connect();
  assert.equal(ids(), "12345,678");
  assert.equal(env.context.__settings().posthog_projects[1].project_name, "Mobile app");
  await env.context.__actions["disconnect-posthog"]({ dataset: { project: "12345" } });
  assert.deepEqual({ ...env.calls.findLast((call) => call.cmd === "disconnect_posthog") }, { cmd: "disconnect_posthog", project: "12345" });
  assert.equal(env.calls.at(-1).cmd, "get_settings", "the hub's pins on workflows are read back");
  assert.equal(ids(), "678");
  assert.equal(env.context.__settings().posthog.project, "678", "the next project becomes the default");
});

test("with two PostHog projects, an observability workflow picks its project, which is saved and kept on the graph", async () => {
  const env = load({ linear: LINEAR });
  env.context.__setSettings({ ...env.context.__settings(), posthog: POSTHOG, posthog_projects: [POSTHOG, MOBILE] });
  const draft = env.context.blank("observability");
  const step = env.context.__steps["observability-trigger"];
  const fields = step.fields(draft);
  assert.match(fields, /Project <select data-bind="trigger.source.project"><option value="12345" selected>Web app on US cloud \(default\)<\/option><option value="678">Mobile on EU cloud<\/option>/);
  assert.equal(draft.trigger.source.project, undefined, "showing the panel changes nothing");
  assert.equal(env.context.__tidy(draft).trigger.source.project, "12345", "the default is saved by its id, so removing it never moves the workflow");
  assert.equal(step.summary(draft), "in Web app");
  draft.trigger.source.project = "678";
  assert.equal(step.summary(draft), "in Mobile");
  assert.match(step.fields(draft), /Reads project <b>Mobile<\/b> \(678\) on EU cloud/);
  const plain = (value) => JSON.parse(JSON.stringify(value));
  assert.deepEqual(plain(env.context.__tidy(draft).trigger), { kind: "observability", source: { kind: "posthog", project: "678" } });
  const watch = PinnedGraph.watchOf(draft.trigger);
  assert.deepEqual(plain(watch), { kind: "observability", source: { kind: "posthog", project: "678" } });
  assert.deepEqual(plain(PinnedGraph.triggerFromWatch(watch)), plain(draft.trigger), "the graph keeps the project");
  draft.trigger.source.project = "999";
  assert.deepEqual([...step.issues(draft)], ["PostHog project 999 is not connected: pick another one."]);
  assert.match(step.fields(draft), /<option value="999" selected>Project 999 \(not connected\)<\/option>/);
  env.context.__setSettings({ ...env.context.__settings(), posthog_projects: [POSTHOG] });
  const single = env.context.blank("observability");
  assert.doesNotMatch(step.fields(single), /trigger.source.project/, "one project: nothing to pick");
  assert.deepEqual(plain(env.context.__tidy(single).trigger), { kind: "observability", source: { kind: "posthog" } }, "and it saves as before");
});

test("Connect on the PostHog card names the first empty field and sends nothing", async () => {
  const env = load({});
  const byId = env.context.document.getElementById;
  const focused = [];
  for (const id of ["posthog-host", "posthog-project", "posthog-key"]) byId(id).focus = () => focused.push(id);
  await env.context.__actions["connect-posthog"]();
  assert.equal(byId("posthog-error").textContent, "Enter the project id.");
  byId("posthog-project").value = "12345";
  await env.context.__actions["connect-posthog"]();
  assert.equal(byId("posthog-error").textContent, "Paste the key.");
  assert.deepEqual(focused, ["posthog-project", "posthog-key"]);
  assert.ok(!env.calls.some((call) => call.cmd === "connect_posthog"), "nothing reaches the hub");
  const card = env.context.posthogCardHtml();
  for (const label of ["PostHog host address", "PostHog project id", "PostHog personal API key"]) assert.match(card, new RegExp(`aria-label="${label}"`));
});

test("with PostHog as the only connector, Workflows offers a new workflow, and with none connected it names PostHog", () => {
  const env = load({});
  assert.match(env.context.connectorsHtml(), /Connect Linear, Slack, GitHub or PostHog first\./);
  assert.doesNotMatch(env.context.connectorsHtml(), /data-action="new-connector"/);
  env.context.__setSettings({ ...env.context.__settings(), posthog: POSTHOG });
  const list = env.context.connectorsHtml();
  assert.match(list, /data-action="new-connector">＋ New workflow/);
  assert.doesNotMatch(list, /Connect Linear, Slack, GitHub or PostHog first/);
});

test("the detour to connect PostHog brings its card into view; a Linear detour leaves the page at the top", async () => {
  const env = load({ linear: LINEAR });
  const scrolled = [];
  env.context.document.getElementById("posthog-card").scrollIntoView = (how) => scrolled.push({ ...how });
  await openPicker(env);
  await env.click("observability");
  assert.equal(env.state().page, "integrations");
  assert.match(env.html(), /<div class="card" id="posthog-card">/);
  assert.deepEqual(scrolled, [{ block: "center" }]);

  const bare = load({});
  const none = [];
  bare.context.document.getElementById("posthog-card").scrollIntoView = (how) => none.push(how);
  await openPicker(bare);
  await bare.click("linear-label");
  assert.equal(bare.state().page, "integrations");
  assert.deepEqual(none, []);
});

test("the connected PostHog card keeps the key hint on one line", () => {
  const env = load({});
  env.context.__setSettings({ ...env.context.__settings(), posthog: POSTHOG });
  assert.match(env.context.posthogCardHtml(), /<span class="key-hint">key <b>…k3y9<\/b><\/span>/);
  assert.match(styleCss, /\n\.key-hint \{ white-space: nowrap; \}/);
});

test("the PostHog host choice keeps room for its arrow, past the field rule that pads every settings input", () => {
  // The field rule's `:is(input:not([type="checkbox"]), ...)` outweighs `#settings select`, so the select's own 32px is lost.
  assert.match(guiSettingsCss, /body\[data-mode="gui"\] #settings :is\(input:not\(\[type="checkbox"\]\), select, textarea\) \{ min-height: 32px; padding: 6px 10px;/);
  const rule = /body\[data-mode="gui"\] #settings #posthog-host-choice \{([^}]*)\}/.exec(guiSettingsCss);
  assert.ok(rule, "a rule with an id outweighs the field rule");
  assert.match(rule[1], /padding-right: 32px/);
  assert.ok(guiSettingsCss.indexOf(rule[0]) > guiSettingsCss.indexOf("background-position: right 10px center"), "it follows the select rule it restores");
});

test("Settings search finds Workflows by posthog, error and observability", () => {
  const env = load({});
  const workflows = env.context.__sections.find((s) => s.page === "connectors").search.find((item) => item.title === "Workflows");
  for (const word of ["posthog", "error", "observability"]) assert.ok(workflows.terms.join(" ").split(" ").includes(word), word);
});

/** The Workflows page beside a project that runs on an Antigravity account. `late` gives the machine's
 * accounts only once the page asks for them. */
function antigravityProject({ late = false } = {}) {
  const env = load({ linear: LINEAR });
  const local = env.context.machines.get("local");
  const accounts = [{ id: "claude", name: "Claude Code", provider: "claude" }, { id: "google", name: "Google", provider: "antigravity", models: [{ slug: "gemini-3.1-pro" }, { slug: "gemini-3.8-flash" }] }];
  Object.assign(local, { accounts: late ? undefined : accounts, projects: [{ path: "/code/app", account: "google" }] });
  const account = (id) => local.accounts?.find((a) => a.id === id);
  Object.assign(env.context, {
    active: { view: { cwd: "/code/app" } },
    HARNESS: new Set(["claude", "antigravity"]),
    DEFAULT_ACCOUNT: "claude",
    machineName: () => "this Mac",
    onlineMachines: () => ["local"],
    accountsOf: async () => (local.accounts = accounts),
    accountOf: (_machine, id) => account(id),
    accountName: (_machine, id) => account(id)?.name ?? id,
  });
  return env;
}

test("a workflow of an Antigravity project offers its account's models in every model field and names Antigravity", async () => {
  const env = antigravityProject();
  const values = (html) => [...html.matchAll(/value="([^"]+)"/g)].map((m) => m[1]);
  const offered = (list) => values(env.html().match(new RegExp(`<datalist id="${list}">(.*?)</datalist>`))[1]);
  const modelField = (bind) => env.html().match(new RegExp(`<input data-bind="${bind}"[^>]*>`))[0];
  const sends = (type, bind, value) => env.context.document.getElementById("settings-page").listeners[type].forEach((run) => run({ target: { id: "", dataset: { bind }, value } }));
  const GEMINI = ["gemini-3.1-pro", "gemini-3.8-flash"];
  const CLAUDE = ["opus", "sonnet", "haiku", "fable"];
  await openPicker(env);
  await env.click("linear-label");
  const draft = () => env.state().view.draft;
  assert.equal(draft().model, "", "a new workflow starts on the account's default, not on a Claude alias");
  assert.equal(draft().graph.nodes[1].model, "");
  assert.equal(env.context.who(draft()), "Antigravity");

  env.context.__actions["graph-open-node"]({ dataset: { node: draft().graph.nodes[1].id } });
  assert.deepEqual([offered("models"), offered("step-models")], [GEMINI, GEMINI]);
  assert.match(modelField("graph.nodes.1.model"), /list="step-models" placeholder="Antigravity&#39;s default"/);
  assert.match(env.html(), /<svg data-icon="antigravity"><\/svg><\/span><span class="text"><span class="app">Antigravity<\/span>/);

  env.context.__actions["graph-open-session"]();
  assert.match(modelField("model"), /placeholder="Antigravity's default"/);
  draft().model = draft().graph.nodes[1].model = "gemini-3.1-pro";
  sends("change", "account", "claude");
  assert.deepEqual([draft().account, draft().model, draft().graph.nodes[1].model], ["claude", "", ""], "Claude has no such model");
  assert.deepEqual(offered("models"), CLAUDE);
  assert.match(modelField("model"), /placeholder="claude's default"/);
  assert.equal(env.context.who(draft()), "Claude");

  env.context.__actions["graph-open-node"]({ dataset: { node: draft().graph.nodes[1].id } });
  assert.deepEqual(offered("step-models"), CLAUDE);
  sends("input", "graph.nodes.1.account", "google");
  assert.deepEqual(values(env.context.document.getElementById("step-models").innerHTML), GEMINI, "a step typed onto an account of its own");

  const step = draft().graph.nodes[1];
  const placed = (account, models) => {
    [draft().model, step.model] = models;
    sends("input", "graph.nodes.1.account", account);
    sends("change", "graph.nodes.1.account", account);
    return step.model;
  };
  assert.equal(placed("google", ["", "opus"]), "", "Antigravity has no such model");
  assert.equal(placed("google", ["opus", "opus"]), "gemini-3.1-pro", "an empty model would be the workflow's, which Antigravity has not");
  assert.match(modelField("graph.nodes.1.model"), /value="gemini-3.1-pro"/);
  assert.equal(placed("google", ["opus", "gemini-3.8-flash"]), "gemini-3.8-flash");
  assert.equal(placed("claude", ["opus", "gemini-3.8-flash"]), "");
  assert.equal(placed("claude", ["", "claude-opus-5-5"]), "claude-opus-5-5", "Claude takes a model pinned does not list");
  env.context.accountOf("local", "google").models = [];
  assert.equal(placed("google", ["", "gemini-3.1-pro"]), "gemini-3.1-pro", "an account that never signed in does not say what it has");
  assert.equal(placed("google", ["", "opus"]), "");
});

test("a new workflow gives up its Claude model once the machine's accounts show that Antigravity runs it", async () => {
  const env = antigravityProject({ late: true });
  await openPicker(env);
  await env.click("linear-label");
  env.context.document.getElementById("settings-page").listeners.change.forEach((run) => run({ target: { id: "", dataset: { bind: "fix" }, value: "auto" } }));
  await new Promise((r) => setImmediate(r));
  const { draft } = env.state().view;
  assert.equal(draft.fix, "auto", "what was changed meanwhile stays");
  assert.deepEqual([draft.model, draft.graph.nodes[1].model], ["", ""]);
  assert.equal(env.context.who(draft), "Antigravity");
});

const GITHUB = { login: "octocat", name: "The Octocat" };

test("with GitHub as the only connector, Workflows offers a new workflow", () => {
  const env = load({});
  env.context.__setSettings({ ...env.context.__settings(), github: GITHUB });
  const list = env.context.connectorsHtml();
  assert.match(list, /data-action="new-connector">＋ New workflow/);
  assert.doesNotMatch(list, /Connect Linear, Slack, GitHub or PostHog first/);
});

test("the picker lists the GitHub issue workflow, and without GitHub its detour scrolls to GitHub and returns once connected", async () => {
  let github = null;
  const env = load({
    linear: LINEAR,
    reply: (call) => {
      if (call.cmd === "connect_github") return (github = GITHUB);
      if (call.cmd === "get_settings") return { linear: LINEAR, slack: null, slack_bots: [], github, connectors: [], checked: null };
      return {};
    },
  });
  const scrolled = [];
  env.context.document.getElementById("github-card").scrollIntoView = (how) => scrolled.push({ ...how });
  await openPicker(env);
  assert.match(env.option("github-issue").text, /A GitHub issue gets a label/);
  assert.equal(env.option("github-issue").action, "connect-for-trigger");
  assert.match(env.option("github-issue").text, /Connect GitHub under Connectors first/);
  await env.click("github-issue");
  assert.equal(env.state().page, "integrations");
  assert.match(env.html(), /<div class="card" id="github-card">/);
  assert.match(env.html(), /Connect GitHub below/);
  assert.deepEqual(scrolled, [{ block: "center" }]);
  env.context.document.getElementById("github-token").value = "ghp_fake";
  for (const fn of env.context.document.getElementById("settings-page").listeners.keydown ?? []) {
    fn({ key: "Enter", target: { id: "github-token" } });
  }
  await new Promise((resolve) => setTimeout(resolve, 0));
  const sent = env.calls.find((call) => call.cmd === "connect_github");
  assert.deepEqual({ ...sent }, { cmd: "connect_github", token: "ghp_fake" });
  assert.equal(env.state().page, "connectors");
  assert.equal(env.state().view.name, "edit");
  assert.equal(env.state().view.draft.trigger.kind, "github-issue");
});

test("with GitHub connected, a github-issue workflow keeps repo and label through tidy and syncs the graph watch", async () => {
  const env = load({});
  env.context.__setSettings({ ...env.context.__settings(), github: GITHUB });
  await openPicker(env);
  assert.equal(env.option("github-issue").action, "pick-trigger");
  await env.click("github-issue");
  const draft = env.state().view.draft;
  const plain = (value) => JSON.parse(JSON.stringify(value));
  assert.equal(draft.trigger.kind, "github-issue");
  assert.deepEqual(plain(draft.columns), { picked: "", coding: "", review: "" });
  const step = env.context.__steps["github-trigger"];
  assert.deepEqual([...step.issues(draft)], ["Pick a GitHub repository (owner/repo)."]);
  draft.trigger.repo = "  acme/app  ";
  draft.trigger.label = "  bug  ";
  assert.deepEqual([...step.issues(draft)], []);
  assert.equal(step.summary(draft), "acme/app · “bug”");
  const saved = env.context.__tidy(draft);
  assert.deepEqual(plain(saved.trigger), { kind: "github-issue", repo: "acme/app", label: "bug" });
  assert.deepEqual(plain(saved.graph.nodes[0].watch), { kind: "github-issue", repo: "acme/app", label: "bug" });
  draft.trigger.label = "";
  assert.equal(step.summary(draft), "acme/app · any new issue");
  Object.assign(env.context, { machineName: () => "this Mac", accountOf: () => null, onlineMachines: () => [] });
  const session = env.context.sessionFields(draft);
  assert.match(session, /Proof video/);
  assert.doesNotMatch(session, /If it reports a bug|Issue columns/);

  // Switching an existing Linear workflow to github-issue clears stale Linear columns and syncs the watch.
  env.context.__setSettings({ ...env.context.__settings(), linear: LINEAR, github: GITHUB });
  await openPicker(env);
  await env.click("linear-label");
  assert.equal(env.state().view.draft.columns.picked, "Analyzing");
  for (const fn of env.context.document.getElementById("settings-page").listeners.change ?? []) {
    await fn({ target: { dataset: { bind: "trigger.kind" }, value: "github-issue" } });
  }
  assert.equal(env.state().view.draft.trigger.kind, "github-issue");
  assert.deepEqual(plain(env.state().view.draft.columns), { picked: "", coding: "", review: "" });
  assert.equal(env.state().view.draft.graph.nodes[0].watch.kind, "github-issue");
});

test("under a github-issue trigger, steps that need a thread or a Linear issue say so", () => {
  const env = load({});
  const draft = env.context.blank("github-issue");
  draft.graph = env.context.PinnedGraph.startingGraph(draft);
  for (const type of ["reply", "page", "file-issue", "take-issue", "move-column", "stage-picked"]) {
    const issues = env.context.graphNodeIssues({ id: "n", type }, draft);
    assert.ok(issues.includes("This step needs a Slack thread or a Linear issue, which a GitHub issue trigger does not give it."), `${type}: ${issues}`);
  }
});

test("Settings search finds Workflows by github, issue, pr, checks, review and merge", () => {
  const env = load({});
  const workflows = env.context.__sections.find((s) => s.page === "connectors").search.find((item) => item.title === "Workflows");
  for (const word of ["github", "issue", "pr", "checks", "review", "merge"]) assert.ok(workflows.terms.join(" ").split(" ").includes(word), word);
});

test("the picker lists the GitHub pull request workflow, swaps untouched defaults on trigger.on change, preserves fields and null placeholders through tidy, and hides Linear/Slack session fields", async () => {
  const env = load({});
  env.context.__setSettings({ ...env.context.__settings(), github: GITHUB });
  await openPicker(env);
  assert.match(env.option("github-pr").text, /A GitHub pull request event/);
  assert.equal(env.option("github-pr").action, "pick-trigger");
  await env.click("github-pr");

  const plain = (value) => JSON.parse(JSON.stringify(value));
  assert.equal(env.state().view.draft.trigger.kind, "github-pr");
  assert.equal(env.state().view.draft.trigger.on, "opened");
  assert.equal(env.state().view.draft.name, "Review GitHub pull requests");
  assert.match(env.state().view.draft.instructions, /gh pr review/);
  assert.deepEqual(plain(env.state().view.draft.columns), { picked: "", coding: "", review: "" });

  const step = env.context.__steps["github-pr-trigger"];
  const openedFields = step.fields(env.state().view.draft);
  assert.match(openedFields, /data-bind="trigger\.on"/);
  assert.match(openedFields, /data-bind="trigger\.drafts"/);
  assert.match(openedFields, /<input type="checkbox" data-bind="trigger\.forks"> Include pull requests from forks/);
  assert.match(openedFields, /Off by default so pull requests from outside forks do not run untrusted code\./);
  assert.equal(env.state().view.draft.trigger.forks, undefined);

  // Toggling trigger.forks syncs to tidy() and graph watch, and toggling off omits it.
  for (const fn of env.context.document.getElementById("settings-page").listeners.input ?? []) {
    fn({ target: { dataset: { bind: "trigger.forks" }, type: "checkbox", checked: true } });
  }
  assert.equal(env.state().view.draft.trigger.forks, true);
  assert.equal(env.state().view.draft.graph.nodes[0].watch.forks, true);
  assert.equal(env.context.__tidy(env.state().view.draft).trigger.forks, true);
  assert.match(step.fields(env.state().view.draft), /<input type="checkbox" data-bind="trigger\.forks" checked>/);

  // Switching trigger.on updates untouched name & instructions and syncs the watch.
  for (const fn of env.context.document.getElementById("settings-page").listeners.change ?? []) {
    await fn({ target: { dataset: { bind: "trigger.on" }, value: "checks-failed" } });
  }
  assert.equal(env.state().view.draft.trigger.on, "checks-failed");
  assert.equal(env.state().view.draft.name, "Fix failing GitHub CI");
  assert.match(env.state().view.draft.instructions, /gh pr checks/);
  assert.match(env.state().view.draft.graph.nodes[1].instructions, /^CI checks failed on the GitHub pull request below/);
  assert.equal(env.state().view.draft.graph.nodes[0].watch.on, "checks-failed");
  assert.equal(env.state().view.draft.graph.nodes[0].watch.forks, true);

  // Custom name and step text stay untouched across event changes; merged drops drafts and hides checkbox, while keeping forks visible.
  env.state().view.draft.name = "My custom PR bot";
  env.state().view.draft.graph.nodes[1].instructions = "Do it my way.";
  env.state().view.draft.trigger.drafts = true;
  for (const fn of env.context.document.getElementById("settings-page").listeners.change ?? []) {
    await fn({ target: { dataset: { bind: "trigger.on" }, value: "merged" } });
  }
  assert.equal(env.state().view.draft.name, "My custom PR bot");
  assert.equal(env.state().view.draft.graph.nodes[1].instructions, "Do it my way.");
  assert.equal(env.state().view.draft.trigger.drafts, undefined);
  assert.equal(env.state().view.draft.trigger.forks, true);
  assert.doesNotMatch(step.fields(env.state().view.draft), /data-bind="trigger\.drafts"/);
  assert.match(step.fields(env.state().view.draft), /<input type="checkbox" data-bind="trigger\.forks" checked>/);

  for (const fn of env.context.document.getElementById("settings-page").listeners.input ?? []) {
    fn({ target: { dataset: { bind: "trigger.forks" }, type: "checkbox", checked: false } });
  }
  assert.equal("forks" in env.context.__tidy(env.state().view.draft).trigger, false);
  assert.equal("forks" in env.state().view.draft.graph.nodes[0].watch, false);

  // Tidy trims strings, keeps drafts and forks on non-merged events, and preserves null placeholders.
  const draft = env.state().view.draft;
  draft.trigger = { kind: "github-pr", repo: "  acme/app  ", on: "checks-passed", base: "  main  ", label: "  ship  ", drafts: true, forks: true };
  assert.equal(step.summary(draft), "acme/app · CI passed · base main · “ship”");
  assert.deepEqual([...step.issues(draft)], []);
  const saved = env.context.__tidy(draft);
  assert.deepEqual(plain(saved.trigger), { kind: "github-pr", on: "checks-passed", repo: "acme/app", base: "main", label: "ship", drafts: true, forks: true });
  assert.deepEqual(plain(saved.graph.nodes[0].watch), { kind: "github-pr", repo: "acme/app", on: "checks-passed", base: "main", label: "ship", drafts: true, forks: true });

  const importedPr = { ...draft, trigger: { kind: "github-pr", on: "approved", repo: null, base: null, label: null } };
  assert.deepEqual(plain(env.context.__tidy(importedPr).trigger), { kind: "github-pr", on: "approved", repo: null, base: null, label: null });
  assert.deepEqual([...step.issues(importedPr)], ["Pick a GitHub repository (owner/repo).", "Name the base branch.", "Name the GitHub label."]);

  const importedIssue = { ...env.context.blank("github-issue"), trigger: { kind: "github-issue", repo: null, label: null } };
  assert.deepEqual(plain(env.context.__tidy(importedIssue).trigger), { kind: "github-issue", repo: null, label: null });
  assert.deepEqual([...env.context.__steps["github-trigger"].issues(importedIssue)], ["Pick a GitHub repository (owner/repo).", "Name the GitHub label."]);

  Object.assign(env.context, { machineName: () => "this Mac", accountOf: () => null, onlineMachines: () => [] });
  const session = env.context.sessionFields(draft);
  assert.match(session, /Separate git worktree per pull request/);
  assert.match(session, /Proof video/);
  assert.doesNotMatch(session, /If it reports a bug|Issue columns/);
});

test("under a github-pr trigger, steps that need a thread or a Linear issue say so", () => {
  const env = load({});
  const draft = env.context.blank("github-pr");
  draft.graph = env.context.PinnedGraph.startingGraph(draft);
  for (const type of ["reply", "page", "file-issue", "take-issue", "move-column", "stage-picked"]) {
    const issues = env.context.graphNodeIssues({ id: "n", type }, draft);
    assert.ok(issues.includes("This step needs a Slack thread or a Linear issue, which a GitHub pull request trigger does not give it."), `${type}: ${issues}`);
  }
});

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import * as PinnedGraph from "./graph.js";
import * as PinnedSchedule from "./schedule-rule.js";

const settingsSrc = ["settings", "gui-workflow-runs", "gui-workflow-list"].map((name) => readFileSync(new URL(`./${name}.js`, import.meta.url), "utf8")).join("\n");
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

function load({ linear = null, bots = [], linearSuggestions = null, reply = () => ({}) } = {}) {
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
        if (call.cmd === "linear_suggestions") return linearSuggestions ?? { labels: [], columns: [], teams: [] };
        if (LISTS.has(call.cmd) || (call.cmd === "workflow_runs" && !call.workflow)) return [];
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
    PinnedSchedule,
    APP_LOCALE: "en-US",
    projectPathOf: (tab) => tab.view.cwd,
    async openSettings() {},
    document: { body: { dataset: { page: "settings" } }, getElementById: byId, querySelector: () => element(), querySelectorAll: () => [] },
  };
  context.globalThis = context;
  vm.runInNewContext(
    `${settingsSrc}\nglobalThis.__actions = actions; globalThis.__steps = STEPS; globalThis.__tidy = tidy; globalThis.__state = () => ({ page, view }); globalThis.__setSettings = (next) => { settings = next; }; globalThis.__settings = () => settings; globalThis.__sections = settingsSections;`,
    context,
  );
  context.__setSettings({ linear, slack: bots[0] ?? null, slack_bots: bots, connectors: [], checked: null, schedule_triggers: true });
  const html = () => byId("settings-page").innerHTML;
  const fire = (type, target) => {
    for (const fn of byId("settings-page").listeners[type] ?? []) fn({ target: { closest: () => null, ...target } });
  };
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
  return { context, calls, html, option, click, fire, byId, state: () => context.__state() };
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

const POSTHOG_WATCH = { kind: "observability", source: { kind: "posthog", project: "" } };
const MANUAL_WATCH = { kind: "manual" };
const SCHEDULE_WATCH = { kind: "schedule", schedule: { kind: "cron", expr: "0 9 * * *" }, tz: "UTC" };
const BY_HAND = "Run now opens only the first session, so this step would never post. Start the workflow from a schedule, Slack, Linear, GitHub or PostHog.";
const postStep = (fields = {}) => ({ id: "post-1", name: "Post in a channel", position: [0, 0], type: "post-in-channel", channel: "engg-chat", text: "Checkout is down", ...fields });
/** A workflow whose only trigger watches `watch` and whose graph is `step` after it. */
const postingWorkflow = (watch, step) => ({ trigger: watch, graph: { nodes: [{ id: "t", name: "Trigger", position: [0, 0], type: "trigger", watch }, step], edges: [] } });

test("post-in-channel says what is missing, in order, and that Run now never reaches it", () => {
  const none = load({});
  assert.deepEqual(plain(none.context.graphNodeIssues(postStep(), postingWorkflow(POSTHOG_WATCH, postStep()))), ["Connect Slack under Connectors."]);

  const slack = load({ bots: [BOT] });
  const issues = (step, watch = POSTHOG_WATCH) => plain(slack.context.graphNodeIssues(step, postingWorkflow(watch, step)));
  assert.deepEqual(issues(postStep()), [], "a complete step under a PostHog trigger has no issue");
  assert.deepEqual(issues(postStep({ channel: "", text: "" })), ["Name the channel to post in.", "Write the message."]);
  assert.deepEqual(issues(postStep({ channel: " # ", text: " " })), ["Name the channel to post in.", "Write the message."], "only spaces or # is empty");
  assert.deepEqual(issues(postStep({ channel: "#" })), ["Name the channel to post in."]);
  assert.deepEqual(issues(postStep({ text: "" }), MANUAL_WATCH), ["Write the message.", BY_HAND]);
  assert.deepEqual(issues(postStep(), MANUAL_WATCH), [BY_HAND]);
  assert.deepEqual(issues(postStep(), SCHEDULE_WATCH), [], "a schedule posts to a channel it names");
  assert.deepEqual(issues(postStep({ channel: "", text: "" }), SCHEDULE_WATCH), ["Name the channel to post in.", "Write the message."]);

  const mixed = { trigger: POSTHOG_WATCH, graph: { nodes: [{ id: "t", name: "Trigger", position: [0, 0], type: "trigger", watch: MANUAL_WATCH }, { id: "t2", name: "Trigger 2", position: [0, 0], type: "trigger", watch: POSTHOG_WATCH }, postStep()], edges: [] } };
  assert.deepEqual(plain(slack.context.graphNodeIssues(postStep(), mixed)), [], "one trigger that is not run now is enough");
});

test("post-in-channel's summary names its channel, shows a channel id without the #, and says what is missing", () => {
  const env = load({ bots: [BOT] });
  const summary = (fields) => env.context.graphNodeSummary(postStep(fields), postingWorkflow(POSTHOG_WATCH, postStep(fields)));
  assert.equal(summary({ channel: "" }), "Name a channel");
  assert.equal(summary({ text: " " }), "Write the message");
  assert.equal(summary({}), "Post in #engg-chat");
  assert.equal(summary({ channel: " #engg-chat " }), "Post in #engg-chat");
  assert.equal(summary({ channel: "C0ENGG0001" }), "Post in C0ENGG0001");
  assert.equal(summary({ channel: "G0ENGG0001" }), "Post in G0ENGG0001");
  assert.deepEqual(plain(env.context.graphNodeUi(postStep(), postingWorkflow(POSTHOG_WATCH, postStep()))), {
    tone: "slack",
    icon: "#",
    app: "Slack",
    title: "Post in a channel",
    about: "Posts a new message in a Slack channel, whatever started the run.",
  });
});

test("the post-in-channel panel binds channel and message, shows the bot list with two bots only, and escapes what is typed", () => {
  const hostile = `"><img src=x onerror=alert(1)>`;
  const escaped = "&#34;&#62;&#60;img src=x onerror=alert(1)&#62;";
  const step = postStep({ channel: hostile, text: hostile });
  const trigger = { id: "t", name: "Trigger", position: [0, 0], type: "trigger", watch: POSTHOG_WATCH };
  const panelFor = (bots) => {
    const env = load({ bots });
    const draft = { ...env.context.blank("observability"), graph: { nodes: [trigger, step], edges: [] } };
    Object.assign(env.state().view, { name: "edit", draft, open: step.id, graphPick: null });
    return env.context.graphNodePanel(draft);
  };

  const two = panelFor([BOT, { ...BOT, id: "UB2", name: "pinned-ops" }]);
  assert.match(two, /<select data-bind="slackBot"/, "with two bots the step names one");
  assert.match(two, /<input data-bind="graph\.nodes\.1\.channel" value="&#34;&#62;&#60;img src=x onerror=alert\(1\)&#62;" list="slack-channels" placeholder="engg-chat" spellcheck="false">/);
  assert.match(two, /<textarea data-bind="graph\.nodes\.1\.text" rows="4" placeholder="What the workflow posts in the channel">&#34;&#62;&#60;img src=x onerror=alert\(1\)&#62;<\/textarea>/);
  assert.ok(two.includes(escaped));
  assert.doesNotMatch(two, /<img src=x/, "typed text never becomes markup");
  assert.match(two, /<p class="hint">Fill values from the run with \{\{trigger\.title\}\}, \{\{trigger\.url\}\}, \{\{trigger\.text\}\}, \{\{answers\.&lt;question&gt;\}\}, \{\{issue\.url\}\} and \{\{vars\.&lt;name&gt;\}\}\./);
  assert.match(two, /<code>pinned run set name "value"<\/code>/);
  assert.match(two, /The step posts nothing when a value is empty or missing, and the run fails and says which\./);
  assert.match(two, /<code>\/invite @your-bot<\/code>/);
  assert.match(two, /A filled value never mentions anyone: only what you type in this step can\./);

  assert.doesNotMatch(panelFor([BOT]), /data-bind="slackBot"/, "with one bot there is nothing to choose");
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

test("the PostHog card opens the project's settings and a new key's form on the site its form names", () => {
  const env = load({});
  const opened = [];
  env.context.openOutside = (url) => opened.push(url);
  const card = env.context.posthogCardHtml();
  assert.ok(card.indexOf('id="posthog-host-choice"') < card.indexOf('data-action="open-posthog-project"'), "the site is picked before a link goes there");
  const open = () => {
    opened.length = 0;
    for (const action of ["open-posthog-project", "open-posthog-keys"]) {
      assert.match(card, new RegExp(`data-action="${action}"`));
      env.context.__actions[action]();
    }
    return opened;
  };
  const pages = (site) => [`${site}/settings/project#variables`, `${site}/settings/user-api-keys?preset=analytics`];
  assert.deepEqual(open(), pages("https://us.posthog.com"));
  env.fire("change", { id: "posthog-host-choice", value: "eu", dataset: {} });
  assert.deepEqual(open(), pages("https://eu.posthog.com"));

  env.fire("change", { id: "posthog-host-choice", value: "self", dataset: {} });
  const host = env.byId("posthog-host");
  let focused = 0;
  host.focus = () => focused++;
  const said = () => env.byId("posthog-error").textContent;
  assert.deepEqual(open(), []);
  assert.equal(said(), "Enter the self-hosted address.");
  for (const value of ["posthog.example.com", "http://posthog.example.com", "javascript:alert(1)", "https://"]) {
    host.value = value;
    assert.deepEqual(open(), [], value);
    assert.equal(said(), "The self-hosted address starts with https://.", value);
  }
  assert.equal(focused, 10);
  host.value = " https://posthog.example.com/ ";
  assert.deepEqual(open(), pages("https://posthog.example.com"));
  assert.equal(said(), "");
});

test("Workflows offers a new workflow with no connector at all, since a schedule needs none", () => {
  const env = load({});
  assert.match(env.context.connectorsHtml(), /data-action="new-connector">New workflow/);
  assert.doesNotMatch(env.context.connectorsHtml(), /Connect Linear/);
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

test("the Join panel names a trigger that has no name of its own by what it watches", async () => {
  const env = load({ linear: LINEAR });
  await openPicker(env);
  await env.click("linear-label");
  const { draft } = env.state().view;
  draft.graph.nodes[0].name = "";
  draft.graph.nodes.push({ id: "j1", name: "Join", position: [230, 75], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 });
  draft.graph.edges.push({ from: draft.graph.nodes[0].id, port: "out", to: "j1" });
  env.context.__actions["graph-open-node"]({ dataset: { node: "j1" } });
  assert.match(env.html(), /<ul class="join-trigger-list"><li><button [^>]*>Issue gets a label<\/button>/);
});

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));
const plain = (value) => JSON.parse(JSON.stringify(value));

test("Linear user picker loads users from linear_suggestions, deduplicates saved users, and saves { kind: 'user', id, name }", async () => {
  const env = load({
    linear: LINEAR,
    linearSuggestions: {
      labels: ["claude"],
      columns: ["Ready to Review"],
      teams: ["ENG"],
      users: [
        { id: "u-alice", name: "Alice" },
        { id: "u-bob", name: "Bob" },
      ],
    },
  });
  env.context.showPage("connectors");
  await flush();

  await openPicker(env);
  await env.click("linear-assigned");
  const panel = env.html();
  assert.match(panel, /data-bind="graph\.nodes\.0\.watch\.to\.kind"/);
  assert.match(panel, /<optgroup label="Linear users"><option value="user:u-alice">Alice<\/option><option value="user:u-bob">Bob<\/option><\/optgroup>/);

  env.fire("change", { dataset: { bind: "graph.nodes.0.watch.to.kind" }, value: "user:u-alice" });
  const draft = env.state().view.draft;
  assert.deepEqual(plain(draft.graph.nodes[0].watch.to), { kind: "user", id: "u-alice", name: "Alice" });
  assert.deepEqual(plain(draft.trigger.to), { kind: "user", id: "u-alice", name: "Alice" });
  assert.equal((env.html().match(/value="user:u-alice"/g) ?? []).length, 1, "saved user is not duplicated in optgroup");
});

test("multi-trigger AND + OR editor flow edits 2nd trigger without clobbering 1st, configures Join inspector, summarizes on card, and saves cleanly", async () => {
  const saved = [];
  const env = load({
    linear: LINEAR,
    bots: [BOT],
    linearSuggestions: { labels: ["bug"], columns: ["Ready to Review"], teams: ["ENG"], users: [{ id: "u-alice", name: "Alice" }] },
    reply: (call) => {
      if (call.cmd !== "save_connector") return {};
      saved.push(plain(call.connector));
      return { ...call.connector, id: "c-multi-1" };
    },
  });
  env.context.showPage("connectors");
  await flush();

  await openPicker(env);
  await env.click("linear-status");
  const draft0 = env.state().view.draft;
  draft0.folder = "/repo";
  assert.doesNotMatch(env.html(), /data-action="graph-delete-node"/, "single trigger cannot be deleted");

  env.fire("input", { dataset: { bind: "graph.nodes.0.watch.to" }, type: "text", value: " Ready to Review " });
  assert.equal(env.state().view.draft.graph.nodes[0].watch.to, " Ready to Review ");

  // Add a 2nd trigger with AND -> opens inline picker -> pick linear-assigned
  env.context.__actions["add-trigger-and"]({ dataset: { node: env.state().view.draft.graph.nodes[0].id } });
  assert.match(env.html(), /class="trigger-add-picker"/);
  env.context.__actions["pick-add-trigger"]({ dataset: { kind: "linear-assigned" } });

  const afterAnd = env.state().view.draft;
  const triggers = PinnedGraph.triggersOf(afterAnd.graph);
  assert.equal(triggers.length, 2);
  const t2Idx = afterAnd.graph.nodes.findIndex((n) => n.id === triggers[1].id);
  const joinNode = afterAnd.graph.nodes.find((n) => n.type === "join");
  assert.ok(joinNode, "Join node created");
  assert.equal(env.state().view.open, triggers[1].id, "newly added trigger is selected immediately");
  assert.match(env.html(), /data-action="graph-delete-node"/, "trigger is removable once there are 2+ triggers");

  // Edit 2nd trigger to Assigned to Alice — must NOT clobber 1st trigger!
  env.fire("change", { dataset: { bind: `graph.nodes.${t2Idx}.watch.to.kind` }, value: "user:u-alice" });
  env.fire("input", { dataset: { bind: `graph.nodes.${t2Idx}.watch.scope.team` }, type: "text", value: " ENG " });

  const afterEdit2 = env.state().view.draft;
  assert.equal(afterEdit2.graph.nodes[0].watch.kind, "linear-status", "1st trigger stays linear-status");
  assert.equal(afterEdit2.graph.nodes[0].watch.to, " Ready to Review ", "1st trigger column untouched");
  assert.deepEqual(plain(afterEdit2.graph.nodes[t2Idx].watch.to), { kind: "user", id: "u-alice", name: "Alice" });

  // Open Join inspector: all-Linear exposes Match by, hides Window while auto, and reveals Window on any-in-window
  const linJoinIdx = afterEdit2.graph.nodes.findIndex((n) => n.id === joinNode.id);
  env.context.__actions["graph-open-node"]({ dataset: { node: joinNode.id } });
  const linearJoinPanel = env.html();
  assert.match(linearJoinPanel, /Connected triggers \(2\)/);
  assert.match(linearJoinPanel, new RegExp(`data-bind="graph\\.nodes\\.${linJoinIdx}\\.matchBy\\.kind"`));
  assert.match(linearJoinPanel, /Same Linear issue/);
  assert.match(linearJoinPanel, /Any arrival within window/);
  assert.match(linearJoinPanel, /Runs when one Linear issue matches every trigger\./);
  assert.doesNotMatch(linearJoinPanel, /windowMinutes/, "all-Linear join hides window control while matchBy is auto");
  assert.equal(env.context.graphNodeSummary(joinNode, afterEdit2), "All match (same issue)");

  env.fire("input", { dataset: { bind: `graph.nodes.${linJoinIdx}.matchBy.kind` }, type: "select-one", value: "any-in-window" });
  const linearAnyPanel = env.html();
  assert.match(linearAnyPanel, new RegExp(`data-bind="graph\\.nodes\\.${linJoinIdx}\\.windowMinutes"`), "switching all-Linear join to any-in-window reveals Window");
  assert.equal(env.context.graphNodeSummary(env.state().view.draft.graph.nodes[linJoinIdx], env.state().view.draft), "All match · any · 60m");

  env.fire("input", { dataset: { bind: `graph.nodes.${linJoinIdx}.matchBy.kind` }, type: "select-one", value: "auto" });
  assert.doesNotMatch(env.html(), /windowMinutes/, "switching back to auto hides Window again");
  assert.equal(env.context.graphNodeSummary(env.state().view.draft.graph.nodes[linJoinIdx], env.state().view.draft), "All match (same issue)");

  // Add a 3rd Slack trigger directly into the Join -> becomes cross-connector and shows Match by + Window
  env.context.__actions["add-trigger-to-join"]({ dataset: { node: joinNode.id } });
  env.context.__actions["pick-add-trigger"]({ dataset: { kind: "slack-mention" } });
  const afterCross = env.state().view.draft;
  const t3Id = env.state().view.open;
  const t3Idx = afterCross.graph.nodes.findIndex((n) => n.id === t3Id);
  env.fire("input", { dataset: { bind: `graph.nodes.${t3Idx}.watch.channel` }, type: "text", value: " qa " });

  const joinIdx = afterCross.graph.nodes.findIndex((n) => n.id === joinNode.id);
  env.context.__actions["graph-open-node"]({ dataset: { node: joinNode.id } });
  const crossJoinPanel = env.html();
  assert.match(crossJoinPanel, /Connected triggers \(3\)/);
  assert.match(crossJoinPanel, new RegExp(`data-bind="graph\\.nodes\\.${joinIdx}\\.matchBy\\.kind"`));
  assert.match(crossJoinPanel, new RegExp(`data-bind="graph\\.nodes\\.${joinIdx}\\.windowMinutes"`));
  assert.equal(env.context.graphNodeSummary(afterCross.graph.nodes[joinIdx], afterCross), "All match · auto · 60m");

  env.fire("input", { dataset: { bind: `graph.nodes.${joinIdx}.matchBy.kind` }, type: "select-one", value: "any-in-window" });
  env.fire("input", { dataset: { bind: `graph.nodes.${joinIdx}.windowMinutes` }, type: "number", value: "120" });
  assert.equal(env.context.graphNodeSummary(env.state().view.draft.graph.nodes[joinIdx], env.state().view.draft), "All match · any · 120m");

  // Save multi-trigger workflow and check trimmed payload + card summary
  await env.context.__actions["save-connector"]();
  assert.equal(saved.length, 1, `save error: ${env.byId("editor-error").textContent}`);
  assert.equal(saved[0].graph.nodes[0].watch.to, "Ready to Review");
  assert.deepEqual(saved[0].graph.nodes[t2Idx].watch.to, { kind: "user", id: "u-alice", name: "Alice" });
  assert.equal(saved[0].graph.nodes[t2Idx].watch.scope.team, "ENG");
  assert.equal(saved[0].graph.nodes[t3Idx].watch.channel, "qa");
  assert.equal(saved[0].graph.nodes[joinIdx].windowMinutes, 120);
  assert.deepEqual(saved[0].graph.nodes[joinIdx].matchBy, { kind: "any-in-window" });

  // The list's row names the joined triggers clearly
  assert.match(env.context.workflowRowHtml(saved[0]), /“Ready to Review” AND Assigned to Alice AND @mention in #qa/);

  // Multi-trigger template hint mentions {{triggers.<name>.text}}
  const sessionId = saved[0].graph.nodes.find((n) => n.type === "session").id;
  env.context.__actions["graph-open-node"]({ dataset: { node: sessionId } });
  assert.match(env.html(), /\{\{triggers\.&lt;name&gt;\.text\}\}/);
});

test("multi-trigger OR and joined capabilities validate properly in graphNodeIssues and posthogProjectUsers", async () => {
  const env = load({ linear: LINEAR, bots: [BOT] });
  env.context.__setSettings({ ...env.context.__settings(), posthog: POSTHOG, posthog_projects: [POSTHOG] });

  const obsPlusLinear = {
    name: "PostHog + Linear",
    folder: "/repo",
    columns: { picked: "", coding: "", review: "" },
    trigger: { kind: "observability", source: { kind: "posthog" } },
    graph: {
      nodes: [
        { id: "t1", name: "Errors", position: [0, 0], type: "trigger", watch: { kind: "observability", source: { kind: "posthog" } } },
        { id: "t2", name: "Labeled", position: [0, 150], type: "trigger", watch: { kind: "linear-label", label: "bug" } },
        { id: "j1", name: "Join", position: [230, 75], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 },
        { id: "m1", name: "Move", position: [460, 0], type: "move-column", column: "In Dev" },
      ],
      edges: [
        { from: "t1", port: "out", to: "j1" },
        { from: "t2", port: "out", to: "j1" },
        { from: "j1", port: "out", to: "m1" },
      ],
    },
  };
  assert.deepEqual([...env.context.graphNodeIssues(obsPlusLinear.graph.nodes[3], obsPlusLinear)], [], "Linear in join provides issue for move-column");

  const linearPlusPosthog = {
    ...obsPlusLinear,
    name: "Linear + PostHog",
    trigger: { kind: "linear-label", label: "bug" },
    graph: {
      ...obsPlusLinear.graph,
      nodes: [obsPlusLinear.graph.nodes[1], obsPlusLinear.graph.nodes[0], obsPlusLinear.graph.nodes[2], obsPlusLinear.graph.nodes[3]],
    },
  };
  env.context.__setSettings({ ...env.context.__settings(), connectors: [linearPlusPosthog] });
  assert.match(env.context.posthogCardHtml(), /Read by: Linear \+ PostHog/, "PostHog on trigger 2 is still listed under Read by");

  // OR trigger button adds a 2nd trigger wired directly to the downstream step without creating a Join
  await openPicker(env);
  await env.click("linear-label");
  const firstId = env.state().view.draft.graph.nodes[0].id;
  const sessionId = env.state().view.draft.graph.nodes[1].id;
  env.context.__actions["add-trigger-or"]({ dataset: { node: firstId } });
  env.context.__actions["pick-add-trigger"]({ dataset: { kind: "slack-message" } });
  const orDraft = env.state().view.draft;
  assert.equal(PinnedGraph.triggersOf(orDraft.graph).length, 2);
  assert.equal(orDraft.graph.nodes.some((n) => n.type === "join"), false);
  const t2Id = PinnedGraph.triggersOf(orDraft.graph)[1].id;
  assert.ok(orDraft.graph.edges.some((e) => e.from === t2Id && e.to === sessionId), "OR trigger wires to downstream session");
  orDraft.graph.nodes.find((n) => n.id === t2Id).watch.channel = "incidents";
  assert.match(env.context.workflowRowHtml(orDraft), /Label “claude” OR #incidents/);
});

test("clicking + Also trigger on (OR) on a trigger feeding a Join produces (A AND B) OR C", async () => {
  const env = load({ linear: LINEAR, bots: [BOT] });
  env.context.showPage("connectors");
  await flush();

  await openPicker(env);
  await env.click("linear-label");
  const triggerA = env.state().view.draft.graph.nodes[0].id;
  const sessionId = env.state().view.draft.graph.nodes[1].id;

  env.context.__actions["add-trigger-and"]({ dataset: { node: triggerA } });
  env.context.__actions["pick-add-trigger"]({ dataset: { kind: "linear-status" } });

  const afterAnd = env.state().view.draft;
  const triggerB = PinnedGraph.triggersOf(afterAnd.graph)[1].id;
  const joinId = afterAnd.graph.nodes.find((n) => n.type === "join").id;
  afterAnd.graph.nodes.find((n) => n.id === triggerB).watch.to = "Ready";

  env.context.__actions["graph-open-node"]({ dataset: { node: triggerA } });
  env.context.__actions["add-trigger-or"]({ dataset: { node: triggerA } });
  env.context.__actions["pick-add-trigger"]({ dataset: { kind: "slack-mention" } });

  const finalDraft = env.state().view.draft;
  const triggers = PinnedGraph.triggersOf(finalDraft.graph);
  assert.equal(triggers.length, 3);
  const triggerC = triggers[2].id;
  finalDraft.graph.nodes.find((n) => n.id === triggerC).watch.channel = "incidents";

  const edges = plain(finalDraft.graph.edges);
  assert.ok(edges.some((e) => e.from === triggerA && e.to === joinId));
  assert.ok(edges.some((e) => e.from === triggerB && e.to === joinId));
  assert.ok(edges.some((e) => e.from === joinId && e.to === sessionId));
  assert.ok(edges.some((e) => e.from === triggerC && e.to === sessionId));
  assert.equal(edges.some((e) => e.from === triggerC && e.to === joinId), false);
  assert.equal(PinnedGraph.validate(finalDraft.graph, () => true), null);
  assert.match(env.context.workflowRowHtml(finalDraft), /\(Label “claude” AND “Ready”\) OR @mention in #incidents/);
});

test("Slack OR Linear into reply, page, file-issue, or take-issue is flagged by graphNodeIssues and blocked on save, while Join(Slack, Linear) succeeds", async () => {
  const saved = [];
  const env = load({
    linear: LINEAR,
    bots: [BOT],
    reply: (call) => {
      if (call.cmd !== "save_connector") return {};
      saved.push(plain(call.connector));
      return { ...call.connector, id: `c-cap-${saved.length}` };
    },
  });
  env.context.showPage("connectors");
  await flush();

  const slk = { id: "t-slk", name: "Slack", position: [0, 0], type: "trigger", watch: { kind: "slack-mention", channel: "ops" } };
  const lin = { id: "t-lin", name: "Linear", position: [0, 150], type: "trigger", watch: { kind: "linear-label", label: "bug" } };
  const join = { id: "j1", name: "Join", position: [230, 75], type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 };
  const steps = [
    { id: "s1", name: "Reply", position: [460, 0], type: "reply", text: "On it" },
    { id: "s1", name: "Page", position: [460, 0], type: "page", group: "@oncall" },
    { id: "s1", name: "File", position: [460, 0], type: "file-issue", team: "ENG", label: "", assignee: "", title: "Bug", description: "" },
    { id: "s1", name: "Take", position: [460, 0], type: "take-issue", issue: "" },
  ];

  const makeDraft = (graph) => ({
    ...env.context.blank("slack-mention"),
    name: "Capability check",
    folder: "/repo",
    trigger: { kind: "slack-mention", channel: "ops" },
    graph,
  });

  for (const step of steps) {
    const orDraft = makeDraft({
      nodes: [slk, lin, step],
      edges: [
        { from: slk.id, port: "out", to: step.id },
        { from: lin.id, port: "out", to: step.id },
      ],
    });
    const orIssues = [...env.context.graphNodeIssues(step, orDraft)];
    assert.ok(
      orIssues.some((msg) => /needs a Slack thread on every path into it/.test(msg)),
      `OR ${step.type} issues: ${JSON.stringify(orIssues)}`,
    );

    saved.length = 0;
    env.context.__setSettings({ ...env.context.__settings(), connectors: [orDraft] });
    env.context.__actions["edit-connector"]({ closest: () => ({ dataset: { workflow: "" } }) });
    env.byId("editor-error").textContent = "";
    await env.context.__actions["save-connector"]();
    assert.equal(saved.length, 0, `OR ${step.type} must not save`);
    assert.match(env.byId("editor-error").textContent, /needs a Slack thread on every path into it/, `OR ${step.type} error`);

    const joinDraft = makeDraft({
      nodes: [slk, lin, join, step],
      edges: [
        { from: slk.id, port: "out", to: join.id },
        { from: lin.id, port: "out", to: join.id },
        { from: join.id, port: "out", to: step.id },
      ],
    });
    assert.deepEqual([...env.context.graphNodeIssues(step, joinDraft)], [], `Join ${step.type} has no issues`);

    saved.length = 0;
    env.context.__setSettings({ ...env.context.__settings(), connectors: [joinDraft] });
    env.context.__actions["edit-connector"]({ closest: () => ({ dataset: { workflow: "" } }) });
    env.byId("editor-error").textContent = "";
    await env.context.__actions["save-connector"]();
    assert.equal(saved.length, 1, `Join ${step.type} saves cleanly: ${env.byId("editor-error").textContent}`);
  }
});

test("stored Linear workflow with a legacy Page step saves in the editor, while a new Page step or kind swap is blocked", async () => {
  const saved = [];
  const env = load({
    linear: LINEAR,
    bots: [BOT],
    reply: (call) => {
      if (call.cmd !== "save_connector") return {};
      saved.push(plain(call.connector));
      return call.connector;
    },
  });
  env.context.showPage("connectors");
  await flush();

  const lin = { id: "t-lin", name: "Linear", position: [0, 0], type: "trigger", watch: { kind: "linear-label", label: "bug" } };
  const page = { id: "p1", name: "Page team", position: [230, 0], type: "page", group: "@oncall" };
  const stored = {
    ...env.context.blank("linear-label"),
    id: "wf-legacy-page",
    name: "Legacy Linear Page",
    folder: "/repo",
    trigger: { kind: "linear-label", label: "bug" },
    graph: { nodes: [lin, page], edges: [{ from: "t-lin", port: "out", to: "p1" }] },
  };
  env.context.__setSettings({ ...env.context.__settings(), connectors: [stored] });

  assert.deepEqual([...env.context.graphNodeIssues(page, stored)], [], "stored legacy Page step has no editor issue");
  env.context.__actions["edit-connector"]({ closest: () => ({ dataset: { workflow: "wf-legacy-page" } }) });
  env.byId("editor-error").textContent = "";
  await env.context.__actions["save-connector"]();
  assert.equal(saved.length, 1, `stored Linear + Page saves cleanly: ${env.byId("editor-error").textContent}`);

  // Replacing p1 with a Reply step keeping id p1 is still refused.
  const swapped = {
    ...stored,
    graph: {
      nodes: [lin, { id: "p1", name: "Reply", position: [230, 0], type: "reply", text: "hi" }],
      edges: [{ from: "t-lin", port: "out", to: "p1" }],
    },
  };
  const swapIssues = [...env.context.graphNodeIssues(swapped.graph.nodes[1], swapped)];
  assert.ok(swapIssues.some((m) => /needs a Slack thread on every path into it/.test(m)), `kind swap flagged: ${JSON.stringify(swapIssues)}`);

  // Adding a brand new Page step p2 to the stored workflow is still refused.
  const addedPage = { id: "p2", name: "Second page", position: [460, 0], type: "page", group: "@oncall" };
  const withNewPage = {
    ...stored,
    graph: {
      nodes: [lin, page, addedPage],
      edges: [
        { from: "t-lin", port: "out", to: "p1" },
        { from: "p1", port: "out", to: "p2" },
      ],
    },
  };
  const addedIssues = [...env.context.graphNodeIssues(addedPage, withNewPage)];
  assert.ok(addedIssues.some((m) => /needs a Slack thread on every path into it/.test(m)), `new Page step flagged: ${JSON.stringify(addedIssues)}`);
});

const GITHUB = { login: "octocat", name: "The Octocat" };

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
  assert.match(env.option("github-pr").text, /Pull request › Opened or ready/);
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

test("a GitHub issue trigger beside a Linear one warns about an empty label and keeps the Linear session fields", async () => {
  const env = load({ linear: LINEAR, github: GITHUB });
  env.context.showPage("connectors");
  await flush();
  const hint = element("hint");
  env.byId("settings-page").querySelector = (sel) => (sel === "[data-empty-label-hint]" ? hint : element("any"));

  await openPicker(env);
  await env.click("linear-label");
  const t0Id = env.state().view.draft.graph.nodes[0].id;
  env.context.__actions["add-trigger-or"]({ dataset: { node: t0Id } });
  env.context.__actions["pick-add-trigger"]({ dataset: { kind: "github-issue" } });
  const { draft, open } = env.state().view;
  const index = draft.graph.nodes.findIndex((n) => n.watch?.kind === "github-issue");
  assert.equal(open, draft.graph.nodes[index].id);
  env.fire("input", { dataset: { bind: `graph.nodes.${index}.watch.label` }, value: " " });
  assert.equal(hint.hidden, false);
  env.fire("input", { dataset: { bind: `graph.nodes.${index}.watch.label` }, value: "claude" });
  assert.equal(hint.hidden, true);

  Object.assign(env.context, { machineName: () => "this Mac", accountOf: () => null, onlineMachines: () => [] });
  const issue = { kind: "github-issue", repo: "acme/app", label: "claude" };
  const beside = { ...draft, trigger: issue, graph: { ...draft.graph, nodes: [...draft.graph.nodes].reverse() } };
  assert.match(env.context.sessionFields(beside), /Issue columns/);
});

test("multi-trigger editor supports adding a GitHub PR trigger, editing its watch fields independently, and Join(github-pr, linear) capabilities", async () => {
  const env = load({ linear: LINEAR, github: GITHUB });
  env.context.showPage("connectors");
  await flush();

  await openPicker(env);
  await env.click("linear-label");
  const t0Id = env.state().view.draft.graph.nodes[0].id;
  env.context.__actions["add-trigger-and"]({ dataset: { node: t0Id } });
  env.context.__actions["pick-add-trigger"]({ dataset: { kind: "github-pr" } });

  const afterAdd = env.state().view.draft;
  const prIdx = afterAdd.graph.nodes.findIndex((n) => n.type === "trigger" && n.watch?.kind === "github-pr");
  assert.ok(prIdx > 0, "added github-pr as second trigger");

  env.fire("change", { dataset: { bind: `graph.nodes.${prIdx}.watch.on` }, value: "checks-failed" });
  env.fire("input", { dataset: { bind: `graph.nodes.${prIdx}.watch.repo` }, value: "acme/app" });
  env.fire("input", { dataset: { bind: `graph.nodes.${prIdx}.watch.forks` }, type: "checkbox", checked: true });

  const draft = env.state().view.draft;
  assert.equal(draft.graph.nodes[0].watch.kind, "linear-label", "first trigger untouched");
  assert.equal(draft.graph.nodes[prIdx].watch.on, "checks-failed");
  assert.equal(draft.graph.nodes[prIdx].watch.repo, "acme/app");
  assert.equal(draft.graph.nodes[prIdx].watch.forks, true);

  // Move-column after Join(linear-label, github-pr) has zero capability issues.
  const joinId = draft.graph.nodes.find((n) => n.type === "join").id;
  const mv = { id: "mv-1", name: "Move", position: [460, 0], type: "move-column", column: "Done" };
  draft.graph.nodes.push(mv);
  draft.graph.edges.push({ from: joinId, port: "out", to: mv.id });
  assert.deepEqual([...env.context.graphNodeIssues(mv, draft)], []);
});

/** Monday 2026-12-21, 10:00 in São Paulo, which is also the browser's zone. */
const MONDAY = Date.parse("2026-12-21T13:00:00Z");
function atMonday(env) {
  vm.runInContext(`Date.now = () => ${MONDAY}; Intl.DateTimeFormat.prototype.resolvedOptions = () => ({ timeZone: "America/Sao_Paulo" });`, env.context);
  return env;
}

/** A new scheduled workflow, open in the editor on its trigger. */
async function newSchedule(options = {}) {
  const env = atMonday(load(options));
  await openPicker(env);
  await env.click("schedule");
  const watch = () => env.state().view.draft.graph.nodes[0].watch;
  const pick = (every) => env.fire("change", { dataset: { schedule: "every" }, value: every });
  const type = (schedule, value, limits = {}) => env.fire("input", { dataset: { schedule }, value, ...limits });
  const day = (n) => {
    const button = env.html().match(new RegExp(`<button[^>]*data-day="${n}"[^>]*>`))[0];
    return {
      name: button.match(/aria-label="([^"]+)"/)[1],
      pressed: button.match(/aria-pressed="([^"]+)"/)[1] === "true",
      off: /aria-disabled="true"/.test(button),
      click: () => env.context.__actions["toggle-day"]({ dataset: { day: String(n) }, getAttribute: (name) => button.match(new RegExp(`${name}="([^"]*)"`))?.[1] ?? null }),
    };
  };
  const next = () => env.html().match(/id="schedule-next"[^>]*>([^<]*)</)[1].replaceAll("&#34;", '"');
  return { ...env, watch, pick, type, day, next };
}

test("a schedule needs no connector, starts on weekdays at 09:00 in the browser's zone, and reaches the legacy trigger too", async () => {
  const env = await newSchedule();
  const want = { kind: "schedule", schedule: { kind: "cron", expr: "0 9 * * 1-5" }, tz: "America/Sao_Paulo" };
  assert.deepEqual(plain(env.watch()), want);
  assert.deepEqual(plain(env.state().view.draft.trigger), want);
  assert.equal(env.next(), "Next runs: tomorrow 09:00, Wed 09:00, Thu 09:00");
  assert.match(env.html(), /starts within a minute of its time\. If the last one is still running or waiting, it starts once that one ends, or is skipped when that takes over an hour\./);
});

test("on a hub from before schedules, a schedule says to update the hub instead of its next runs", async () => {
  const env = await newSchedule();
  const { schedule_triggers, ...older } = env.context.__settings();
  env.context.__setSettings(older);
  env.context.redraw();
  assert.equal(env.next(), "Update pinned on the hub to start workflows on a schedule.");
  assert.doesNotMatch(env.html(), /Next run/);
  Object.assign(env.state().view.draft, { name: "Standup", folder: "/code/api", instructions: "Write it." });
  await env.context.__actions["save-connector"]();
  assert.equal(env.calls.filter((call) => call.cmd === "save_connector").length, 0);
  assert.equal(env.byId("editor-error").textContent, "Update pinned on the hub to start workflows on a schedule.");
});

test("a schedule's card reads as a sentence", () => {
  const env = atMonday(load({}));
  Object.assign(env.context, { machineName: () => "MacBook", onlineMachines: () => [], accountOf: () => null });
  const c = { id: "s1", name: "Standup", enabled: true, trigger: SCHEDULE_WATCH, folder: "/code/api-server", machine: "m1", model: "", worktree: true };
  c.trigger = { ...SCHEDULE_WATCH, schedule: { kind: "cron", expr: "0 9 * * 1-5" } };
  assert.equal(env.context.sentence(c), "Weekdays at 09:00, Claude runs in api-server on MacBook with a new worktree.");
  assert.equal(env.context.sentence({ ...c, worktree: false }), "Weekdays at 09:00, Claude runs in api-server on MacBook.");
});

test("the seven day toggles take any combination, keep at least one day, and Weekdays picks Monday to Friday", async () => {
  const env = await newSchedule();
  assert.deepEqual([1, 2, 3, 4, 5, 6, 0].map((n) => [env.day(n).name, env.day(n).pressed]), [
    ["Monday", true], ["Tuesday", true], ["Wednesday", true], ["Thursday", true], ["Friday", true], ["Saturday", false], ["Sunday", false],
  ]);
  for (const n of [1, 3, 5]) await env.day(n).click();
  await env.day(0).click();
  assert.equal(env.watch().schedule.expr, "0 9 * * 0,2,4");
  assert.equal(env.state().view.draft.trigger.schedule.expr, "0 9 * * 0,2,4");
  for (const n of [0, 2]) await env.day(n).click();
  assert.equal(env.day(4).off, true, "the last day says it cannot be turned off");
  await env.day(4).click();
  assert.equal(env.watch().schedule.expr, "0 9 * * 4");
  await env.context.__actions["pick-weekdays"]();
  assert.equal(env.watch().schedule.expr, "0 9 * * 1-5");
});

test("Repeat keeps the time from one choice to the next, and a field out of range changes nothing", async () => {
  const env = await newSchedule();
  env.type("time", "16:30");
  env.pick("day");
  assert.equal(env.watch().schedule.expr, "30 16 * * *");
  env.pick("month");
  env.type("day", "31", { min: "1", max: "31" });
  assert.equal(env.watch().schedule.expr, "30 16 31 * *");
  for (const bad of ["", "0", "32", "1.5"]) env.type("day", bad, { min: "1", max: "31" });
  env.type("time", "");
  assert.equal(env.watch().schedule.expr, "30 16 31 * *");
  assert.match(env.html(), /A month without that day is skipped/);
  env.pick("hour");
  env.type("minute", "15", { min: "0", max: "59" });
  assert.equal(env.watch().schedule.expr, "15 * * * *");
});

test("a time cleared to be typed again is left alone until the field is left, and then goes back to the schedule's", async () => {
  const env = await newSchedule();
  const drawn = env.html();
  env.byId("settings-page").innerHTML = "typing";
  const field = { dataset: { schedule: "time" }, value: "" };
  env.fire("input", field);
  env.fire("change", field);
  assert.equal(env.html(), "typing", "a redraw would put the time back under the typing");
  const left = { ...field, closest: () => null };
  for (const fn of env.byId("settings-page").listeners.focusout) fn({ target: left });
  assert.equal(left.value, "09:00");
  assert.equal(env.watch().schedule.expr, "0 9 * * 1-5");
  env.context.redraw();
  assert.equal(env.html(), drawn);
});

test("the cron field shows only for Custom, stays while its text could be a simpler choice, and says what is wrong", async () => {
  const env = await newSchedule();
  const cronField = /data-bind="graph\.nodes\.0\.watch\.schedule\.expr"/;
  assert.doesNotMatch(env.html(), cronField);
  env.pick("custom");
  assert.match(env.html(), cronField);
  assert.equal(env.watch().schedule.expr, "0 9 * * 1-5");

  env.fire("input", { dataset: { bind: "graph.nodes.0.watch.schedule.expr" }, value: "61 * * * *" });
  env.context.redraw();
  assert.equal(env.next(), PinnedSchedule.cronProblem("61 * * * *"));
  assert.deepEqual(plain(env.context.graphNodeIssues(env.state().view.draft.graph.nodes[0], env.state().view.draft)), [PinnedSchedule.cronProblem("61 * * * *")]);

  env.fire("input", { dataset: { bind: "graph.nodes.0.watch.schedule.expr" }, value: "0 9 * * *" });
  env.context.redraw();
  assert.match(env.html(), cronField, "a daily rule typed by hand keeps the field");
  assert.equal(env.next(), "Next runs: tomorrow 09:00, Wed 09:00, Thu 09:00");
});

test("a schedule in another zone says so next to its times, and an unknown zone is refused", async () => {
  const env = await newSchedule();
  env.fire("input", { dataset: { bind: "graph.nodes.0.watch.tz" }, value: "Asia/Tokyo" });
  env.context.redraw();
  assert.equal(env.next(), "Next runs: tomorrow 09:00, Wed 09:00, Thu 09:00 (Asia/Tokyo time)");
  env.fire("input", { dataset: { bind: "graph.nodes.0.watch.tz" }, value: "Mars/Base" });
  env.context.redraw();
  assert.equal(env.next(), "Pick a time zone from the list.");
});

test("a scheduled session asks for its instructions, and shows no issue columns", async () => {
  const env = await newSchedule();
  Object.assign(env.context, { machineName: () => "this Mac", accountOf: () => null, onlineMachines: () => [] });
  const { draft } = env.state().view;
  draft.folder = "/code/api-server";
  const session = draft.graph.nodes.find((n) => n.type === "session");
  const issues = () => plain(env.context.graphNodeIssues(session, draft));
  assert.deepEqual(issues(), ["Write what the session does on each run."]);
  draft.instructions = "Update the changelog.";
  assert.deepEqual(issues(), []);
  assert.doesNotMatch(env.context.sessionFields(draft), /Issue columns|reports a bug/);
});

test("a schedule combines with other triggers by OR only", async () => {
  const env = await newSchedule({ linear: LINEAR });
  const node = env.state().view.draft.graph.nodes[0].id;
  assert.doesNotMatch(env.html(), /data-action="add-trigger-and"/);
  env.context.__actions["add-trigger-or"]({ dataset: { node } });
  assert.match(env.html(), /data-action="pick-add-trigger" data-kind="linear-label"/);
  env.context.__actions["pick-add-trigger"]({ dataset: { kind: "linear-label" } });
  const linear = env.state().view.draft.graph.nodes.find((n) => n.watch?.kind === "linear-label").id;
  env.context.__actions["add-trigger-and"]({ dataset: { node: linear } });
  assert.doesNotMatch(env.html(), /data-action="pick-add-trigger" data-kind="schedule"/, "a join cannot wait for a schedule");
  env.context.__actions["pick-add-trigger"]({ dataset: { kind: "linear-status" } });
  assert.doesNotMatch(env.html(), /<option value="schedule"/, "nor can a trigger inside a join become one");
});

/** The new-workflow page's rows as [action, title], in page order, as the last search left them. */
const rowsOf = (env, id = "trigger-results") =>
  [...(env.byId(id).innerHTML || env.html()).matchAll(/<button class="template" data-action="([^"]+)"[^>]*>[\s\S]*?<b>([^<]*)<\/b>/g)].map((m) => [m[1], m[2]]);
const search = (env, value) => {
  env.fire("input", { id: "trigger-search", value, dataset: {} });
  return rowsOf(env).map(([, title]) => title);
};

test("the new-workflow page groups triggers under their providers, with each pull request event on its own row", async () => {
  const env = load({ linear: LINEAR });
  await openPicker(env);
  assert.deepEqual([...env.html().matchAll(/<h3>([^<]+)<\/h3>/g)].map((m) => m[1]), ["Suggestions", "Schedule", "GitHub", "Linear", "Slack", "PostHog", "Workflow"]);
  const kinds = new Set([...env.html().matchAll(/data-kind="([^"]+)"/g)].map((m) => m[1]));
  const all = vm.runInContext("Object.keys(TRIGGERS)", env.context);
  assert.deepEqual([...kinds].sort(), [...all].sort(), "no trigger is left out of the groups");
  assert.deepEqual(rowsOf(env).filter(([, title]) => title.startsWith("Pull request")), [
    "Opened or ready", "CI checks pass", "CI checks fail", "Changes requested", "Approved", "Merged",
  ].map((event) => ["connect-for-trigger", `Pull request › ${event}`]));
});

test("search takes words in any order over the provider, the event and its detail, and redraws only the results", async () => {
  const env = load({ linear: LINEAR });
  await openPicker(env);
  const page = env.html();
  assert.deepEqual(search(env, "fail github"), ["Pull request › CI checks fail"]);
  assert.deepEqual(search(env, "APPROVED pr"), ["Pull request › Approved"]);
  assert.deepEqual(search(env, "status linear"), ["A Linear issue changes status"]);
  assert.deepEqual(search(env, "cron"), ["On a schedule"]);
  assert.deepEqual(search(env, "docs"), ["Keep the docs current"]);
  assert.equal(env.html(), page, "the page around the results, with the search field, is not drawn again");
  assert.deepEqual(search(env, "<b>nothing"), []);
  assert.match(env.byId("trigger-results").innerHTML, /No trigger matches “&#60;b&#62;nothing”/);
  assert.ok(search(env, " ").length > 10, "an empty search lists everything");
});

test("a settings push while searching keeps the words and the caret", async () => {
  const env = load({ linear: LINEAR });
  await openPicker(env);
  search(env, "linear label");
  const field = env.byId("trigger-search");
  const caret = holdFocus(env, field, "#trigger-search");
  field.selectionStart = 6;
  env.context.settingsOpen = () => true;
  env.context.showPage("connectors");
  await flush();
  assert.match(env.html(), /id="trigger-search"[^>]*value="linear label"/);
  assert.doesNotMatch(env.html(), /A Linear issue changes status/);
  assert.deepEqual(plain(caret.slice(0, 2)), ["focus", [6, 6]]);
});

/** Focuses `field`, one of the page's `alike` controls that `selector` finds, and records what is done to it. */
function holdFocus(env, field, selector, alike = [field]) {
  const done = [];
  Object.assign(field, { closest: () => field, focus: () => done.push("focus"), setSelectionRange: (...at) => done.push(at) });
  env.context.document.activeElement = field;
  env.byId("settings-page").querySelectorAll = (asked) => (asked === selector ? alike : []);
  return done;
}

test("the editor drawn again under someone typing keeps the field, the caret and the scroll", async () => {
  const env = await newSchedule();
  env.context.CSS = { escape: String };
  const other = { focus: () => assert.fail("the first control that looks alike is another one") };
  const field = { attributes: [{ name: "data-bind", value: "folder" }], selectionStart: 9 };
  const done = holdFocus(env, field, '[data-bind="folder"]', [other, field]);
  Object.assign(field, { closest: (selector) => (selector === "#settings-page" ? field : null) });
  scrolls(env).scrollTop = 640;
  env.context.redraw();
  assert.deepEqual(plain(done), ["focus", [9, 9]]);
  assert.equal(env.byId("settings-page").scrollTop, 640);
});

/** Makes the page lose its scroll when its content is replaced, as a browser does. */
function scrolls(env) {
  const page = env.byId("settings-page");
  let html = page.innerHTML;
  return Object.defineProperty(page, "innerHTML", { get: () => html, set: (next) => ((html = next), (page.scrollTop = 0)) });
}

test("a settings push leaves the page scrolled where it was, and another view opens at its top", async () => {
  const env = load();
  env.context.settingsOpen = () => true;
  env.context.showPage("connectors");
  await openPicker(env);
  const page = scrolls(env);
  page.scrollTop = 600;
  env.context.onHubSettings(env.context.__settings());
  assert.equal(page.scrollTop, 600);
  await env.click("schedule");
  assert.equal(env.state().view.name, "edit");
  assert.equal(page.scrollTop, 0);
});

test("a trigger this pinned doesn't know is named as unknown, and any trigger can be picked in its place", async () => {
  const env = await savedSchedule(() => ({}));
  env.state().view.draft.graph.nodes[0].watch = { kind: "carrier-pigeon" };
  env.context.redraw();
  const panel = env.html().slice(env.html().indexOf('class="node-panel"'));
  assert.match(panel, /Unknown trigger/);
  assert.match(panel, /<option value="" disabled selected>Pick a trigger<\/option>/);
  assert.equal(panel.match(/<option[^>]* selected/g).length, 1);
  assert.doesNotMatch(env.html(), /Called by another workflow<\/b>/);
  const { rows } = setupOf(env);
  assert.match(rows[0], /\[Unknown trigger\]/);
  assert.match(rows.at(-1), /This pinned doesn't know its trigger\. Update pinned, or pick another trigger\./);
  env.fire("change", { dataset: { bind: "graph.nodes.0.watch.kind" }, value: "schedule" });
  await flush();
  assert.equal(env.watch().kind, "schedule");
});

test("picking a pull request event opens a workflow on that event, also after the detour to connect GitHub", async () => {
  const connected = load({});
  connected.context.__setSettings({ ...connected.context.__settings(), github: GITHUB });
  await openPicker(connected);
  await connected.context.__actions["pick-trigger"]({ dataset: { kind: "github-pr", on: "checks-failed" } });
  assert.equal(connected.state().view.draft.graph.nodes[0].watch.on, "checks-failed");
  assert.equal(connected.state().view.draft.name, "Fix failing GitHub CI");
  assert.match(connected.state().view.draft.instructions, /^CI checks failed on the GitHub pull request below/);

  let github = null;
  const env = load({ reply: ({ cmd }) => (cmd === "get_settings" ? { ...env.context.__settings(), connectors: [], github } : (github = GITHUB)) });
  await openPicker(env);
  await env.context.__actions["connect-for-trigger"]({ dataset: { kind: "github-pr", on: "merged" } });
  env.byId("github-token").value = "ghp_x";
  await env.context.__actions["connect-github"]();
  assert.equal(env.state().view.name, "edit");
  assert.equal(env.state().view.draft.trigger.on, "merged");
});

test("a suggestion opens a filled-in, unsaved schedule that misses only its folder", async () => {
  const want = {
    "fix-ci": ["Fix CI failures", "0 8 * * *", "Every day at 08:00"],
    "triage-issues": ["Triage new issues", "0 9 * * 1-5", "Weekdays at 09:00"],
    "docs-current": ["Keep the docs current", "0 9 * * 3", "Every Wednesday at 09:00"],
    "release-notes": ["Weekly release notes", "0 16 * * 5", "Every Friday at 16:00"],
  };
  for (const [id, [name, expr, when]] of Object.entries(want)) {
    const env = atMonday(load({}));
    withMachines(env);
    await openPicker(env);
    const card = env.html().match(new RegExp(`<button class="template" data-action="use-template" data-template="${id}">[\\s\\S]*?</button>`))[0];
    assert.ok(card.includes(`<b>${name}</b>`) && card.includes(when), card);
    await env.context.__actions["use-template"]({ dataset: { template: id } });
    const { draft } = env.state().view;
    assert.deepEqual([draft.id, draft.name, draft.enabled, draft.worktree], ["", name, true, true]);
    assert.deepEqual(plain(draft.graph.nodes[0].watch), { kind: "schedule", schedule: { kind: "cron", expr }, tz: "America/Sao_Paulo" });
    assert.match(draft.instructions, /without waiting for me\.\n\n1\. /);
    assert.deepEqual(plain(draft.graph.nodes.flatMap((n) => env.context.graphNodeIssues(n, draft))), ["Choose the folder or the repository the session opens in."]);
    assert.equal(env.state().view.open, "session", "the panel with the folder is open");
  }
});

/** The setup sentence as its rows of words and [chip] texts, and a click on the chip that reads `text`. */
const setupOf = (env) => {
  env.context.refresh();
  const html = env.byId("workflow-setup").innerHTML;
  const read = (s) => s.replace(/<[^>]+>/g, "").replaceAll("&#39;", "'").replaceAll("&#34;", '"').trim();
  const rows = html.split('<div class="setup-row">').slice(1).map((row) =>
    [...row.matchAll(/<button[^>]*>([\s\S]*?)<\/button>|<span>([^<]*)<\/span>/g)].map((m) => (m[1] === undefined ? m[2] : `[${read(m[1])}]`)).join(" "),
  );
  const click = (text) => {
    const button = [...html.matchAll(/<button([^>]*)>([\s\S]*?)<\/button>/g)].find((m) => read(m[2]) === text);
    assert.ok(button, `${text} is in ${rows.join(" / ")}`);
    const data = Object.fromEntries([...button[1].matchAll(/data-(\w+)="([^"]*)"/g)].map((m) => [m[1], m[2]]));
    return env.context.__actions[data.action]({ dataset: data });
  };
  return { rows, click };
};
const withMachines = (env) => Object.assign(env.context, { machineName: () => "MacBook", accountOf: () => null, onlineMachines: () => [] });

test("the editor says in a sentence when a schedule runs next, where and with what, and follows the draft", async () => {
  const env = await newSchedule();
  withMachines(env);
  assert.deepEqual(setupOf(env).rows, [
    "[Weekdays at 09:00] [Next run tomorrow 09:00] [＋ Add trigger]",
    "on [any online machine] in [choose a folder] using [a new worktree] with [opus] [high effort]",
    "[Choose the folder or the repository the session opens in.] and 1 more",
  ]);
  env.type("time", "16:30");
  env.fire("input", { dataset: { bind: "folder" }, value: "/code/api-server" });
  env.fire("input", { dataset: { bind: "instructions" }, value: "Update the changelog." });
  env.fire("input", { dataset: { bind: "machine" }, value: "m1" });
  env.fire("change", { dataset: { bind: "machine" }, value: "m1" });
  env.fire("input", { dataset: { bind: "graph.nodes.1.model" }, value: "sonnet" });
  assert.deepEqual(setupOf(env).rows, [
    "[Weekdays at 16:30] [Next run today 16:30] [＋ Add trigger]",
    "on [MacBook] in [api-server] using [a new worktree] with [sonnet] [high effort]",
  ]);
  env.fire("input", { dataset: { bind: "enabled" }, type: "checkbox", checked: false });
  assert.equal(setupOf(env).rows[0], "[Weekdays at 16:30] [＋ Add trigger]", "a workflow that is off has no next run");
});

test("each chip opens the panel that holds the value in force", async () => {
  const env = await newSchedule();
  withMachines(env);
  const [trigger, session] = env.state().view.draft.graph.nodes.map((n) => n.id);
  const opens = async (text) => {
    await setupOf(env).click(text);
    return env.state().view.open;
  };
  assert.equal(await opens("choose a folder"), "session", "an inherited value lives in the session defaults");
  assert.equal(await opens("Weekdays at 09:00"), trigger);
  assert.equal(await opens("any online machine"), "session");
  assert.equal(await opens("opus"), session, "the step's own model wins over the default");
  assert.equal(await opens("＋ Add trigger"), trigger);
  assert.match(env.html(), /class="trigger-add-picker"/);
});

test("a lone session's worktree box and the default's are one switch, so the sentence and the run agree", async () => {
  const env = await newSchedule();
  withMachines(env);
  env.fire("input", { dataset: { bind: "graph.nodes.1.worktree" }, type: "checkbox", checked: false });
  assert.deepEqual([env.state().view.draft.worktree, env.state().view.draft.graph.nodes[1].worktree], [false, false]);
  assert.match(setupOf(env).rows[1], /using \[the folder itself\]/);
  env.fire("input", { dataset: { bind: "worktree" }, type: "checkbox", checked: true });
  assert.equal(env.state().view.draft.graph.nodes[1].worktree, true);
});

test("the sentence joins required triggers with and, the others with or, and escapes what they name", async () => {
  const env = await newSchedule({ linear: LINEAR });
  withMachines(env);
  const add = (mode, node, kind) => {
    env.context.__actions[`add-trigger-${mode}`]({ dataset: { node } });
    env.context.__actions["pick-add-trigger"]({ dataset: { kind } });
  };
  add("or", env.state().view.draft.graph.nodes[0].id, "linear-label");
  const linear = env.state().view.draft.graph.nodes.find((n) => n.watch?.kind === "linear-label");
  linear.watch.label = "<img src=x>";
  add("and", linear.id, "linear-status");
  const { rows } = setupOf(env);
  assert.deepEqual(rows.slice(0, 3).map((row) => row.split(" ")[0]), ["[Weekdays", "or", "and"]);
  assert.doesNotMatch(env.byId("workflow-setup").innerHTML, /<img/);
});

const RUN = { id: "r1", workflow: "w1", workflow_name: "Standup <b>", status: "failed", why: "The folder is gone.", started_at: "2026-12-21T12:00:00Z", last_step_at: "2026-12-21T12:00:00Z", trigger: { kind: "schedule", expr: "0 9 * * 1-5", tz: "UTC", due_at: "2026-12-21T12:00:00Z" }, subject: { issue: "schedule:t:1" }, session: { state: "none" }, classified: [], steps: [] };

/** A saved scheduled workflow, open in the editor. */
async function savedSchedule(reply) {
  const env = await newSchedule({ reply });
  withMachines(env);
  Object.assign(env.context, { ago: () => "1h", isOlderPinned: (e) => /unknown variant/.test(String(e)) });
  const connector = { ...plain(env.state().view.draft), id: "w1", name: "Standup", folder: "/code/api", instructions: "Write it." };
  env.context.__setSettings({ ...env.context.__settings(), connectors: [connector] });
  env.context.showPage("connectors");
  await flush();
  env.context.__actions["edit-connector"]({ closest: () => ({ dataset: { workflow: "w1" } }) });
  const tab = (name) => env.context.__actions["editor-tab"]({ dataset: { tab: name } });
  return { ...env, tab };
}

test("a saved workflow has a Run history tab with its own runs, and unsaved edits survive the switch", async () => {
  const env = await savedSchedule((call) => (call.cmd === "workflow_runs" ? [RUN] : {}));
  assert.match(env.html(), /data-tab="settings" aria-current="page">Settings/);
  env.fire("input", { dataset: { bind: "name" }, value: "Morning standup" });
  await env.tab("runs");
  assert.deepEqual(plain(env.calls.filter((call) => call.workflow)), [{ cmd: "workflow_runs", workflow: "w1" }]);
  assert.match(env.html(), /data-tab="runs" aria-current="page">Run history/);
  assert.match(env.html(), /Standup &#60;b&#62;/);
  assert.match(env.html(), /The run failed<\/b><p class="error">The folder is gone\./);
  assert.doesNotMatch(env.html(), /class="canvas"/);
  assert.equal(env.byId("save-connector").textContent, "Save");
  await env.tab("settings");
  assert.match(env.html(), /class="canvas"/);
  assert.equal(env.state().view.draft.name, "Morning standup");
});

test("Run history says when nothing ran and when the hub is too old, and drops an answer that comes after the editor closed", async () => {
  const none = await savedSchedule((call) => (call.cmd === "workflow_runs" ? [] : {}));
  await none.tab("runs");
  assert.match(none.html(), /Its trigger has not started a run yet\./);

  const old = await savedSchedule((call) => {
    if (call.cmd === "workflow_runs") throw new Error("unknown variant `workflow_runs`");
    return {};
  });
  await old.tab("runs");
  assert.match(old.html(), /Update pinned on the hub to see workflow runs\./);

  let answer;
  const late = await savedSchedule((call) => (call.cmd === "workflow_runs" ? new Promise((resolve) => (answer = resolve)) : {}));
  const loading = late.tab("runs");
  await flush();
  assert.match(late.html(), /Loading…/);
  await late.context.__actions["close-editor"]({ dataset: { armed: "" } });
  answer([RUN]);
  await loading;
  assert.equal(late.state().view.name, "list");
  assert.doesNotMatch(late.html(), /The folder is gone/);
});

test("a workflow that is not saved yet has no Run history tab, and saving from that tab shows the map again", async () => {
  const fresh = await newSchedule();
  assert.doesNotMatch(fresh.html(), /data-action="editor-tab"/);

  const env = await savedSchedule((call) => (call.cmd === "workflow_runs" ? [] : call.cmd === "save_connector" ? { ...call.connector } : {}));
  env.fire("input", { dataset: { bind: "name" }, value: "" });
  await env.tab("runs");
  await env.context.__actions["save-connector"]();
  assert.match(env.html(), /class="canvas"/);
  assert.equal(env.byId("editor-error").textContent, "Name the workflow.");
});

const MODELS = ["opus", "sonnet", "haiku", "fable"];
const EFFORTS = ["low", "medium", "high", "xhigh", "max"];
const PERMISSIONS = {
  manual: "Ask me",
  acceptEdits: "Accept edits",
  auto: "Auto",
  dontAsk: "Don't ask",
  bypassPermissions: "Bypass all checks",
  plan: "Plan only",
};
const DEFAULT_INSTRUCTIONS = `Resolve the Linear issue below in this repository, end to end, without waiting for me.

1. Read the issue and the code it touches. Create a branch named after the issue identifier.
2. Implement the change and run the project's existing tests and checks.
3. Commit, push and open a pull request with gh pr create. Put the issue identifier in the title and summarize the change.
4. If a Linear tool is available, comment the pull request link on the issue.`;
const GITHUB_ISSUE_INSTRUCTIONS = `Resolve the GitHub issue below in this repository, end to end, without waiting for me.

1. Read the issue and the code it touches. Create a branch named after the issue number.
2. Implement the change and run the project's existing tests and checks.
3. Commit, push and open a pull request with gh pr create. Reference the issue in the body and summarize the change.`;
const SLACK_INSTRUCTIONS = `Someone mentioned you in the Slack thread below. Triage it in this repository, without waiting for me.

- If it reports a bug, reproduce it or trace it through the code, and reply with your analysis: the cause, where it lives, and how to fix it.
- If existing behavior or a known fix already solves it, reply with that solution and stop.
- If it is a question, answer it from the code.

Never edit, commit or push code. Only read, run and reply.`;
const SLACK_FIX_INSTRUCTIONS = `Someone mentioned you in the Slack thread below. Handle it in this repository, without waiting for me.

- If it is a question, answer it from the code.
- If existing behavior or a known fix already solves it, reply with that solution.
- If it reports a bug, reproduce it or trace it through the code before you decide whether to fix it.
- When you fix a bug, create a branch named after the Linear issue identifier, run the project's existing tests and checks, then push and open a pull request with gh pr create. Put the issue identifier in the title and link the Slack thread in the body.`;
const OBSERVABILITY_INSTRUCTIONS = `A new error showed up in PostHog. Judge it in this repository, without waiting for me.

- Read the error and trace it through the code: is it a real, actionable bug in this project?
- If it is, file one Linear ticket for it with pinned linear create: a short title, and a description with the cause, where it lives and how to fix it. File at most one ticket.
- If it is noise (a browser extension, a flaky network, a bot, a known and harmless error), file nothing and stop.

Never edit, commit or push code.`;
/** How far a Slack connector's session goes with a bug, matching the backend's `Fix`. */
const FIXES = {
  off: "Only analyze and reply",
  ask: "Analyze, then ask me in the thread before filing",
  auto: "Fix obvious bugs on its own, ask for the rest",
};
const routedText = (text, how = "Another workflow routed the Slack thread below here.") => text.replace("Someone mentioned you in the Slack thread below.", how);
const DECISION_MODEL = "typesafe-ai/jev";
const DEFAULT_CATEGORIES = [
  { name: "error", description: "Someone reports a bug or an error", workflow: null, mention: null },
  { name: "doubt", description: "Someone asks a question", workflow: null, mention: null },
  {
    name: "escalation",
    description: "Production is down or customers are blocked right now and someone on support must act; not questions, bug reports or feature requests",
    workflow: null,
    mention: "prod-engg",
  },
  { name: "ignore", description: "Anything else", workflow: null, mention: null },
];
const sessionSteps = (c, event) => [["ask", event], ["agent", ""], ["reply", ""], ["bug", ""], ...(c.fix === "off" ? [] : [["coding", "starts the fix"], ["review", "pull request opened"], ["proof", ""]])];
const ISSUE_STEPS = () => [["ask", "new issue"], ["picked", ""], ["agent", ""], ["coding", "starts changing code"], ["review", "pull request opened"], ["proof", ""]];
const GITHUB_ISSUE_STEPS = () => [["ask", "new issue"], ["agent", ""], ["proof", ""]];
const GITHUB_PR_EVENTS = {
  opened: {
    label: "PR is opened or ready",
    event: "Opened or ready",
    short: "PR opened",
    name: "Review GitHub pull requests",
    when: (repo, filters) => `a pull request is opened in ${repo}${filters}`,
    instructions: `Review the GitHub pull request below in this repository, without waiting for me.

1. Read the pull request description and inspect its diff carefully.
2. Check for bugs, edge cases, missing tests, and unintended side effects.
3. Post clear, constructive review feedback on the pull request with gh pr review.`,
  },
  "checks-passed": {
    label: "All CI checks pass",
    event: "CI checks pass",
    short: "CI passed",
    name: "Act when GitHub CI passes",
    when: (repo, filters) => `all CI checks pass on a pull request in ${repo}${filters}`,
    instructions: `All CI checks passed on the GitHub pull request below in this repository. Handle the next steps without waiting for me.

1. Review the pull request state, commits, and passing checks.
2. Perform any final verification or follow-up actions needed for this pull request.
3. Summarize the outcome on the pull request.`,
  },
  "checks-failed": {
    label: "CI checks fail",
    event: "CI checks fail",
    short: "CI failed",
    name: "Fix failing GitHub CI",
    when: (repo, filters) => `CI checks fail on a pull request in ${repo}${filters}`,
    instructions: `CI checks failed on the GitHub pull request below in this repository. Fix the failure end to end, without waiting for me.

1. Inspect the failing checks with gh pr checks and read the failing logs with gh run view --log-failed.
2. Check out the pull request branch, reproduce the failure locally, and fix the root cause.
3. Run the relevant tests and checks locally, then commit and push the fix to the pull request branch.`,
  },
  "changes-requested": {
    label: "Changes requested on PR",
    event: "Changes requested",
    short: "changes requested",
    name: "Address GitHub PR review",
    when: (repo, filters) => `changes are requested on a pull request in ${repo}${filters}`,
    instructions: `A reviewer requested changes on the GitHub pull request below in this repository. Address the review end to end, without waiting for me.

1. Read the review summary and every inline review comment on the pull request.
2. Check out the pull request branch, implement the requested fixes, and run the project's tests and checks.
3. Commit and push your changes, and reply to the review summarizing what you fixed.`,
  },
  approved: {
    label: "PR is approved",
    event: "Approved",
    short: "PR approved",
    name: "Act on approved GitHub PRs",
    when: (repo, filters) => `a pull request is approved in ${repo}${filters}`,
    instructions: `The GitHub pull request below was approved in this repository. Handle the post-approval steps without waiting for me.

1. Check that the pull request is up to date, has passing checks, and has no unresolved review threads.
2. Perform any final pre-merge verification or merge steps appropriate for this repository.
3. Comment on the pull request with the result.`,
  },
  merged: {
    label: "PR is merged",
    event: "Merged",
    short: "PR merged",
    name: "Follow up on merged GitHub PRs",
    when: (repo, filters) => `a pull request is merged in ${repo}${filters}`,
    instructions: `The GitHub pull request below was merged in this repository. Handle the post-merge follow-up without waiting for me.

1. Review the merged changes and their impact on documentation, changelog, or release notes.
2. Run any post-merge verification steps needed for this repository.
3. Report what was verified or updated.`,
  },
};
const githubPrEvent = (trigger) => GITHUB_PR_EVENTS[trigger?.on] ?? GITHUB_PR_EVENTS.opened;
const LINEAR_SCOPE = () => ({ team: "", project: "" });
const CHANGED_BY = { anyone: "Anyone", me: "Me", "not-me": "Someone else" };
const statusMove = (trigger) => {
  const from = (trigger?.from ?? "").trim();
  const to = (trigger?.to ?? "").trim();
  if (from && to) return `moves from “${from}” to “${to}”`;
  if (to) return `moves to “${to}”`;
  if (from) return `leaves “${from}”`;
  return "changes status";
};
const assignedTo = (to) => {
  if (to?.kind === "anyone") return "anyone";
  if (to?.kind === "nobody") return "nobody";
  if (to?.kind === "user") return (to.name ?? "").trim() || "a person";
  return "you";
};
const scheduleApi = () => globalThis.PinnedSchedule;
const browserZone = () => Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
const TRIGGERS = {
  schedule: {
    text: "On a schedule",
    terms: "cron timer time hourly daily weekly monthly every weekday",
    pitch: "Claude runs at the times you set, such as weekdays at 09:00.",
    step: "schedule-trigger",
    steps: () => [["agent", "on schedule"]],
    subject: "run",
    name: "Scheduled workflow",
    defaults: { worktree: true, proof: false },
    trigger: (was) => ({ kind: "schedule", schedule: { kind: "cron", expr: was?.schedule?.expr ?? "0 9 * * 1-5" }, tz: was?.tz ?? browserZone() }),
    instructions: () => "",
    sentence: (c, where) => {
      const worktree = c.worktree ? `${connectorAccountName(c) ? " and" : " with"} a new worktree` : "";
      return `${scheduleApi().describeCron(c.trigger.schedule?.expr)}, ${who(c)} runs${where}${worktree}.`;
    },
  },
  "linear-label": {
    text: "A Linear issue gets a label",
    pitch: "Claude resolves the issue, opens a pull request and moves the issue through your columns.",
    needs: "linear",
    step: "linear-trigger",
    steps: ISSUE_STEPS,
    subject: "issue",
    name: "Resolve labeled Linear issues",
    defaults: { worktree: true, columns: { picked: "Analyzing", coding: "In Dev", review: "Ready to Review" } },
    trigger: () => ({ kind: "linear-label", label: "claude" }),
    instructions: () => DEFAULT_INSTRUCTIONS,
    sentence: (c, where) => `When an issue gets the label “${c.trigger.label ?? ""}”, ${who(c)} picks it up${where}.`,
  },
  "linear-status": {
    text: "A Linear issue changes status",
    pitch: "Claude picks up the issue when it moves between columns.",
    needs: "linear",
    step: "linear-status-trigger",
    steps: ISSUE_STEPS,
    subject: "issue",
    name: "Pick up moved Linear issues",
    defaults: { worktree: true },
    trigger: () => ({ kind: "linear-status", from: "", to: "", scope: LINEAR_SCOPE(), by: "anyone" }),
    instructions: () => DEFAULT_INSTRUCTIONS,
    sentence: (c, where) => `When an issue ${statusMove(c.trigger)}, ${who(c)} picks it up${where}.`,
  },
  "linear-assigned": {
    text: "A Linear issue is assigned",
    pitch: "Claude picks up the issue when it is assigned, or when its assignee is cleared.",
    needs: "linear",
    step: "linear-assigned-trigger",
    steps: ISSUE_STEPS,
    subject: "issue",
    name: "Pick up assigned Linear issues",
    defaults: { worktree: true },
    trigger: () => ({ kind: "linear-assigned", to: { kind: "me" }, scope: LINEAR_SCOPE(), by: "anyone" }),
    instructions: () => DEFAULT_INSTRUCTIONS,
    sentence: (c, where) => {
      const whoTo = c.trigger.to?.kind === "nobody" ? "is unassigned" : `is assigned to ${assignedTo(c.trigger.to)}`;
      return `When an issue ${whoTo}, ${who(c)} picks it up${where}.`;
    },
  },
  "slack-mention": {
    text: "The bot is @mentioned in Slack",
    pitch: "Claude answers in the thread, and can file a Linear issue and fix the bug.",
    needs: "slack",
    step: "slack-trigger",
    steps: (c) => sessionSteps(c, "new thread"),
    subject: "thread",
    name: "Triage Slack mentions",
    trigger: (was) => ({ kind: "slack-mention", channel: was?.channel ?? "" }),
    instructions: (c) => (c.fix === "off" ? SLACK_INSTRUCTIONS : SLACK_FIX_INSTRUCTIONS),
    sentence: (c, where, then) => `When the bot is mentioned in #${(c.trigger.channel ?? "").replace(/^#/, "")}, ${who(c)} ${then}${where}.`,
  },
  "slack-message": {
    text: "A Slack message, sorted by a decision model",
    pitch: "A model on the Vercel AI Gateway puts each new message in a category, and each category pings a group, runs its own workflow or stops.",
    needs: "slack",
    step: "message-trigger",
    steps: () => [["decide", "new message"]],
    subject: "thread",
    name: "Route Slack messages",
    trigger: (was) => ({
      kind: "slack-message",
      channel: was?.channel ?? "",
      decide: {
        model: DECISION_MODEL,
        instructions: "Categorize this Slack message. Choose escalation only for urgent production problems.",
        categories: clone(DEFAULT_CATEGORIES),
        fallback: null,
      },
    }),
    instructions: (c) => TRIGGERS["slack-mention"].instructions(c),
    sentence: (c) =>
      `When someone posts in #${(c.trigger.channel ?? "").replace(/^#/, "")}, a decision model sorts the message into ${orList((c.trigger.decide?.categories ?? []).map((cat) => cat.name))}.`,
  },
  called: {
    text: "Called by another workflow",
    pitch: "A Slack message workflow hands it the threads of one category, and Claude answers them as it does a mention.",
    needs: "slack",
    step: "called-trigger",
    steps: (c) => sessionSteps(c, "routed thread"),
    subject: "thread",
    name: "Answer routed Slack threads",
    trigger: () => ({ kind: "called" }),
    instructions: (c) => routedText(TRIGGERS["slack-mention"].instructions(c)),
    sentence: (c, where, then) => `When ${orList(routesTo(c).map((r) => `“${r.router}”`)) || "another workflow"} routes a Slack thread here, ${who(c)} ${then}${where}.`,
  },
  observability: {
    text: "An error shows up in PostHog",
    pitch: "Claude judges each new error PostHog tracks, and files a Linear ticket for the ones worth fixing.",
    needs: "posthog",
    step: "observability-trigger",
    steps: () => [["ask", "new error"], ["agent", ""], ["ticket", ""]],
    subject: "error",
    name: "Triage PostHog errors",
    defaults: { proof: false },
    trigger: () => ({ kind: "observability", source: { kind: "posthog" } }),
    instructions: () => OBSERVABILITY_INSTRUCTIONS,
    sentence: (c, where) =>
      `When a new error shows up in PostHog, ${who(c)} judges it${where}${c.team.trim() ? ` and files a ticket in ${c.team.trim()} when it is worth one` : ""}.`,
  },
  manual: {
    text: "Only when you run it",
    pitch: "Runs only when you click Run now.",
    step: "manual-trigger",
    steps: () => [["agent", "run now"]],
    subject: "run",
    name: "Manual workflow",
    trigger: () => ({ kind: "manual" }),
    instructions: () => "",
    sentence: (c, where) => `Runs only when you click Run now; ${who(c)} runs it${where}.`,
  },
  "github-issue": {
    text: "A GitHub issue gets a label",
    pitch: "Claude resolves the GitHub issue and opens a pull request.",
    needs: "github",
    step: "github-trigger",
    steps: GITHUB_ISSUE_STEPS,
    subject: "issue",
    name: "Resolve labeled GitHub issues",
    defaults: { worktree: true, columns: { picked: "", coding: "", review: "" } },
    trigger: (was) => ({ kind: "github-issue", repo: was?.repo ?? suggestions.repos[0] ?? "", label: was?.label ?? "claude" }),
    instructions: () => GITHUB_ISSUE_INSTRUCTIONS,
    sentence: (c, where) => {
      const repo = (c.trigger.repo ?? "").trim() || "a GitHub repo";
      const label = (c.trigger.label ?? "").trim();
      return label
        ? `When an issue in ${repo} gets the label “${label}”, ${who(c)} picks it up${where}.`
        : `When an issue is opened in ${repo}, ${who(c)} picks it up${where}.`;
    },
  },
  "github-pr": {
    text: "A GitHub pull request event",
    pitch: "Claude reacts when a PR opens, CI passes or fails, a review lands, or a PR merges.",
    needs: "github",
    step: "github-pr-trigger",
    steps: GITHUB_ISSUE_STEPS,
    subject: "pull request",
    name: GITHUB_PR_EVENTS.opened.name,
    defaults: { worktree: true, columns: { picked: "", coding: "", review: "" } },
    trigger: (was) => ({
      kind: "github-pr",
      repo: was?.repo ?? suggestions.repos[0] ?? "",
      on: was?.on ?? "opened",
      base: was?.base ?? "",
      label: was?.label ?? "",
      ...(was?.drafts ? { drafts: true } : {}),
      ...(was?.forks ? { forks: true } : {}),
    }),
    instructions: (c) => githubPrEvent(c?.trigger).instructions,
    sentence: (c, where) => {
      const repo = (c.trigger.repo ?? "").trim() || "a GitHub repo";
      const base = (c.trigger.base ?? "").trim();
      const label = (c.trigger.label ?? "").trim();
      const parts = [base && `targeting ${base}`, label && `with label “${label}”`].filter(Boolean);
      const filters = parts.length ? ` (${parts.join(", ")})` : "";
      return `When ${githubPrEvent(c.trigger).when(repo, filters)}, ${who(c)} picks it up${where}.`;
    },
  },
};
const orList = (names) => new Intl.ListFormat("en", { type: "disjunction" }).format(names);

const settingsPage = document.getElementById("settings-page");
const LINEAR_KEYS = "https://linear.app/settings/account/security";
const GITHUB_TOKENS = "https://github.com/settings/tokens/new?scopes=repo&description=pinned";
const UPSTASH_CONSOLE = "https://console.upstash.com/";
const VERCEL_KEYS = "https://vercel.com/d?to=%2F%5Bteam%5D%2F%7E%2Fai-gateway%2Fapi-keys";
const ELEVENLABS_KEYS = "https://elevenlabs.io/app/settings/api-keys";
/** Where PostHog shows the id of the project last opened there. */
const POSTHOG_PROJECT_PAGE = "/settings/project#variables";
/** The form of a new key with Query on Read. No preset of PostHog's has Project too and nothing else. */
const POSTHOG_KEYS_PAGE = "/settings/user-api-keys?preset=analytics";
const POSTHOG_HOSTS = { us: "US cloud", eu: "EU cloud", self: "Self-hosted" };
/** The Run on choice that gives each issue or thread its own Upstash Box, as the backend's `RunsOn::FreshBox` stores it. */
const BOX = "upstash-box";
const BOX_SIZES = { small: "Small", medium: "Medium", large: "Large" };

/** Mirrors the backend's `get_settings`. Unsaved connectors carry an empty id. */
let settings = { linear: null, slack: null, connectors: [], checked: null };
/** The settings sections in the nav's order, T3 Code's where it has the section. A file adds its own
 * with `settingsSection({ page, label, icon, show, search })`: `show` draws the page into settingsPage,
 * and `search` lists the settings it holds as `{ title, terms, id }`. A result scrolls to the element
 * `id`, or else to the heading or label on the page that reads `title`. */
const SETTINGS_ORDER = ["general", "appearance", "projects", "keybindings", "integrations", "accounts", "mcp-servers", "connectors", "workflow-runs", "account", "machines", "memory", "performance", "agent-activity", "archive"];
const settingsSections = [];
function settingsSection(section) {
  const rank = (p) => (SETTINGS_ORDER.includes(p) ? SETTINGS_ORDER.indexOf(p) : SETTINGS_ORDER.length - 1.5);
  const at = settingsSections.findIndex((s) => rank(s.page) > rank(section.page));
  settingsSections.splice(at < 0 ? settingsSections.length : at, 0, section);
}
const settingsSectionOf = (name) => settingsSections.find((s) => s.page === name);
let page = load("settings-page") || "general";
/** Names from the connected Linear workspace and Slack channels, for the connector form's suggestions. */
let suggestions = { labels: [], columns: [], teams: [], users: [], channels: [], folders: [], repos: [], models: [] };

const settingsOpen = () => document.body.dataset.page === "settings";

function plainHubNeed(error) {
  const text = String(error?.message ?? error);
  return text === "needs the hub" || text === "needs the hub, which is off" ? HUB_NEEDED : error;
}

/** Counts settings pushes and calls that may change settings, sent or answered. A `refreshChecked` reply
 * is dropped when this moved while it was in flight, as the settings it carries may be older. */
let settingsGen = 0;

function connectorCall(cmd, args = {}) {
  const call = { cmd, ...args };
  const changes = cmd !== "get_settings";
  if (changes) settingsGen++;
  const sent = agentApproval(call) ?? (hub && hubUp() ? hub.hub(call) : typeof TAURI !== "undefined" && TAURI ? invoke("local_call", { call }) : Promise.reject(HUB_NEEDED));
  const answer = Promise.resolve(sent).catch((error) => Promise.reject(plainHubNeed(error)));
  if (changes) answer.then(() => settingsGen++, () => settingsGen++);
  return answer;
}

let copyStatus = null;

async function refreshCopy() {
  if (typeof TAURI === "undefined" || !TAURI || !account || typeof invoke !== "function") return copyStatus;
  try {
    copyStatus = await invoke("account_copy");
  } catch {
    copyStatus = null;
  }
  return copyStatus;
}

let settingsHub = null;
function readOnlyWithoutHub(title, html) {
  if (!hub || hubUp() || (typeof TAURI !== "undefined" && TAURI)) return html;
  if (settingsHub !== hub) return `<h2>${title}</h2><div class="card"><p>${HUB_NEEDED}</p></div>`;
  const at = html.startsWith("<h2>") ? html.indexOf("</h2>") + 5 : 0;
  return `${html.slice(0, at)}<div class="card"><p>${HUB_NEEDED} These are the last settings it sent.</p></div><fieldset class="hub-out" disabled>${html.slice(at)}</fieldset>`;
}

async function pullSettings() {
  const latest = await connectorCall("get_settings");
  settings = latest;
  if (hub) settingsHub = hub;
  return latest;
}

async function toggleSettings() {
  if (settingsOpen()) {
    if (active) activate(active);
    else delete document.body.dataset.page;
    if (typeof readFollowedThreads === "function") readFollowedThreads();
    return;
  }
  document.body.dataset.page = "settings";
  if (typeof publishThreadWatch === "function") publishThreadWatch();
  picker.hidden = true;
  renderSettingsNav();
  try {
    await pullSettings();
  } catch (e) {
    console.warn("get_settings", e);
  }
  showPage(page);
}

function onHubSettings(latest) {
  settingsGen++;
  settings = latest;
  settingsHub = hub;
  if (typeof onWorkflowAlerts === "function") onWorkflowAlerts(latest?.checked);
  if (!settingsOpen()) return;
  if (page === "integrations") {
    const asks = document.getElementById("box-asks");
    if (asks) asks.innerHTML = boxAskRows();
    // Once the connector the note waits for is connected, the whole page shows it.
    if (pendingWorkflow && triggerReady(pendingWorkflow.kind)) return showPage("integrations");
    return;
  }
  if (page !== "connectors") return;
  if (view.name === "list" || view.name === "pick") return redraw();
  paintChecked();
}

function renderSettingsNav() {
  document.querySelector("#settings-nav .links").innerHTML = settingsSections
    .map((s) => `<button type="button" data-page="${s.page}"${s.page === page ? ' class="active" aria-current="page"' : ""}>${icon(s.icon)}<span>${esc(s.label)}</span></button>`)
    .join("");
}

function showPage(name) {
  const section = settingsSectionOf(name) ?? settingsSections[0];
  name = page = section.page;
  const nav = globalThis.pinnedPerf?.startNav(`settings:${name}`);
  document.body.dataset.settingsPage = name;
  save("settings-page", name);
  if (name === "connectors") pendingWorkflow = null;
  delete settingsPage.dataset.view;
  renderSettingsNav();
  if (name === "connectors" && settings.linear && !suggestions.labels.length && !suggestions.users.length) {
    connectorCall("linear_suggestions").then((found) => {
      Object.assign(suggestions, { labels: [], columns: [], teams: [], users: [], ...found });
      fillList("linear-labels", suggestions.labels);
      fillList("linear-columns", suggestions.columns);
      fillList("linear-teams", suggestions.teams);
      if (suggestions.users.length && view.name === "edit" && document.getElementById("save-connector")) redraw();
    }, console.warn);
  }
  if (name === "connectors" && hasSlack() && !suggestions.channels.length) loadSlackChannels("");
  if (name === "connectors" && settings.github && !suggestions.repos.length) {
    connectorCall("github_repos").then((repos) => {
      suggestions.repos = repos.map((r) => r.full_name);
      fillList("github-repos", suggestions.repos);
    }, console.warn);
  }
  if (name === "connectors" && !suggestions.models.length) {
    connectorCall("vercel_models").then((models) => {
      suggestions.models = models;
      fillVercelModels();
      if (view.name === "edit" && document.getElementById("save-connector")) refresh();
    }, console.warn);
  }
  settingsPage.scrollTop = 0;
  try {
    return section.show();
  } finally {
    nav?.syncDone();
  }
}

function fillList(id, names) {
  const list = document.getElementById(id);
  if (list) list.innerHTML = options(names);
}

function vercelModelOptions(models) {
  return models
    .map((model) => {
      const label = model.kind === "decision" ? `${model.id} · decision` : model.id;
      return `<option value="${esc(model.id)}">${esc(label)}</option>`;
    })
    .join("");
}

function fillVercelModels() {
  const list = document.getElementById("vercel-models");
  if (list) list.innerHTML = vercelModelOptions(suggestions.models);
}

const esc = (text) => String(text ?? "").replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
const options = (values, labelOf = (v) => v, selected) =>
  values.map((v) => `<option value="${esc(v)}"${v === selected ? " selected" : ""}>${esc(labelOf(v))}</option>`).join("");

/** A row of chips that picks one of the machines, for pages that show one machine at a time. */
function machineChipsHtml(current, action) {
  const listed = [...machines.entries()].filter(([, m]) => !m.view.upstash_box);
  if (listed.length < 2) return "";
  const chips = listed.map(([id, m]) =>
    `<button class="chip${id === current ? " active" : ""}" data-action="${action}" data-machine="${esc(id)}"${m.view.online ? "" : " disabled"}>${esc(machineName(id))}</button>`);
  return `<div class="chips">${chips.join("")}</div>`;
}

function integrationsHtml() {
  const account = settings.linear;
  const body = account && !agentAsking("connect_linear")
    ? `<p class="connected">Connected as <b>${esc(account.name)}</b> (${esc(account.email)}) in ${esc(account.organization)}.</p>
       <div class="actions"><button class="secondary" data-action="disconnect-linear">Disconnect</button></div>`
    : `${agentAskingHtml("connect_linear")}<ol class="steps">
         <li>Open Linear in your browser, where you're already signed in, and create a personal API key.
           <button class="secondary" data-action="open-linear-keys">Open Linear ↗</button></li>
         <li>Paste the key here.
           <div class="row"><input id="linear-key" type="password" placeholder="lin_api_…" autocomplete="off">
           <button class="primary" data-action="connect-linear">Connect</button></div></li>
       </ol>
       <p class="error" id="linear-error"></p>`;
  return `<h2>Connectors</h2>
    <p class="hint">Services the harness can read from and act on.</p>
    ${pendingWorkflowHtml()}
    ${agentConsentHtml()}
    <div class="card">
      <div class="card-head"><span class="logo" data-tone="linear" data-logo="linear">${LOGOS.linear}</span><div><b>Linear</b><div class="hint">Issues, labels and comments</div></div>
        <span class="badge" data-on="${!!account}">${account ? "Connected" : "Not connected"}</span></div>
      ${body}
    </div>
    ${slackCardHtml()}
    ${githubCardHtml()}
    ${vercelCardHtml()}
    ${posthogCardHtml()}
    ${elevenlabsCardHtml()}
    ${upstashCardHtml()}
    ${convexCardHtml()}
    ${bunnyCardHtml()}
    ${externalAgentsCardHtml()}`;
}

function upstashCardHtml() {
  const connected = settings.upstash;
  const body = !account
    ? `<p class="hint">Sign in to pinned to run sessions in Upstash Boxes.</p>`
    : connected && !agentAsking("connect_upstash")
      ? `<p class="connected">Box key <b>${esc(connected.key_hint)}</b>${connected.claude_hint ? ` · Claude token <b>${esc(connected.claude_hint)}</b>` : ""}</p>
         ${connected.claude_hint || Object.keys(settings.box_claude_tokens || {}).length ? "" : `<p class="hint box-no-token">No box can open yet: pick the Claude account your boxes sign in with, below.</p>`}
         ${boxLoginsHtml()}
         ${boxTokensHtml()}
         ${boxPermissionsHtml()}
         <div class="actions"><span class="hint">Deletes the boxes running now</span><button class="secondary" data-action="disconnect-upstash">Disconnect</button></div>
         <p class="error" id="upstash-error"></p>`
      : `${agentAskingHtml("connect_upstash")}<ol class="steps">
           <li>Create a Box API key in the Box tab of the Upstash console.
             <button class="secondary" data-action="open-upstash-console">Open Upstash ↗</button>
             <div class="row"><input id="upstash-key" type="password" placeholder="box_…" autocomplete="off">
             <button class="primary" data-action="connect-upstash">Connect</button></div></li>
           <li>Once connected, pick the Claude account your boxes sign in with.</li>
         </ol>
         <p class="error" id="upstash-error"></p>`;
  return `<div class="card">
      <div class="card-head"><span class="logo upstash">▢</span><div><b>Upstash Box</b><div class="hint">Cloud sandboxes for runs. Pick who may open one.</div></div>
        <span class="badge" data-on="${!!connected}">${connected ? "Connected" : "Not connected"}</span></div>
      ${body}
    </div>`;
}

/** The Claude accounts signed in on the account's machines, one row per account, read off each
 * online machine's `list_accounts`; `minting` is the row whose setup-token waits in a browser. */
const boxLogins = { rows: null, minting: null };

async function loadBoxLogins() {
  if (!account || !settings.upstash) return;
  const found = new Map();
  // This computer first, so the browser setup-token opens is the one in front of the user.
  const ids = onlineMachines().filter((id) => !machines.get(id)?.view.upstash_box).sort((a, b) => (b === LOCAL) - (a === LOCAL));
  for (const id of ids) {
    const listed = await accountsOf(id).catch(() => []);
    for (const a of listed ?? []) {
      if (a.provider !== "claude" || (a.auth ?? "login") !== "login" || !a.signed_in || found.has(a.id)) continue;
      found.set(a.id, { id: a.id, email: a.email ?? "", plan: a.plan ?? "", org: a.org ?? "", machine: hubIdOf(id), on: machineName(id) });
    }
  }
  boxLogins.rows = [...found.values()];
  redrawBoxLogins();
}

function redrawBoxLogins() {
  const box = document.getElementById("box-logins");
  if (box) box.innerHTML = boxLoginRows();
}

function boxLoginRows() {
  if (boxLogins.rows == null) return `<p class="hint">Looking for the Claude accounts signed in on your machines…</p>`;
  if (!boxLogins.rows.length) return `<p class="hint">No Claude account is signed in on an online machine.</p>`;
  const kept = settings.box_claude_tokens || {};
  return boxLogins.rows.map((row) => {
    const who = [row.email, row.plan, row.org].filter(Boolean).map(esc).join(" · ") || "signed in";
    const waiting = boxLogins.minting?.account === row.id;
    const action = waiting
      ? `<span class="hint">Approve in the browser on ${esc(row.on)}, signed in as ${esc(row.email || row.id)}</span>
         <button class="secondary" data-action="cancel-box-login" data-account="${esc(row.id)}" data-machine="${esc(row.machine)}">Cancel</button>`
      : `${kept[row.id] ? `<span class="hint">Used for boxes</span>` : ""}
         <button class="secondary" data-action="use-for-boxes" data-account="${esc(row.id)}" data-machine="${esc(row.machine)}"${boxLogins.minting ? " disabled" : ""}>${kept[row.id] ? "Renew" : "Use for boxes"}</button>`;
    return `<div class="row box-login"><span><b>${esc(row.id)}</b> ${who} · on ${esc(row.on)}</span>${action}</div>`;
  }).join("");
}

function boxLoginsHtml() {
  return `<div class="box-logins">
      <p class="hint">Claude accounts signed in on your machines. Use for boxes runs <code>claude setup-token</code> on that machine: approve it in the browser that opens there, signed in as the email shown, and boxes for that account's projects sign in with the token it makes.</p>
      <div id="box-logins">${boxLoginRows()}</div>
    </div>`;
}

/** The Claude token each pinned account signs a box in with: the one its project runs on, or the
 * one `delegate_task` names. The connection's own token, when it has one, is the claude account's. */
function boxTokensHtml() {
  const kept = Object.entries(settings.box_claude_tokens || {});
  const asked = agentAsking("set_box_claude_token")?.args.name;
  const rows = kept.map(([name, hint]) => `<div class="row box-token"><span><b>${esc(name)}</b> · token <b>${esc(hint)}</b></span>
      <button class="secondary" data-action="remove-box-token" data-name="${esc(name)}">Remove</button></div>`).join("");
  return `<div class="box-tokens">
      <p class="hint">Claude token per account. Every box signs in with the token of the account its project runs on, or of the one <code>delegate_task</code> names.${settings.upstash?.claude_hint ? " The token above is the claude account's." : ""} A box whose account has no token here doesn't open. To add one by hand, run <code>claude setup-token</code> where that account is signed in and paste the token it prints.</p>
      ${rows}
      ${agentAskingHtml("set_box_claude_token")}
      <div class="row"><input id="box-token-name" type="text" placeholder="Account, as work" autocomplete="off" spellcheck="false"${asked == null ? "" : ` value="${esc(asked)}" readonly`}>
        <input id="box-token" type="password" placeholder="sk-ant-oat01-…" autocomplete="off">
        <button class="secondary" data-action="add-box-token">Add</button></div>
    </div>`;
}

const BOX_MODES = [
  ["off", "Off"],
  ["fresh", "New box each time"],
  ["fixed", "One box, reused"],
  ["ask", "Ask first"],
];
const BOX_KINDS = [
  ["workflow", "Workflows", "Connector runs"],
  ["session", "Sessions", "Plain threads"],
  ["worker", "Workers", "Started by another thread"],
  ["orchestrator", "Captains", "The session that leads a project's workers"],
];

function boxAccess() {
  const stored = settings.boxes || {};
  const one = (kind, fallback) => {
    const mode = stored[kind]?.mode || fallback;
    const out = { mode };
    if (mode === "fixed" && stored[kind]?.row) out.row = stored[kind].row;
    return out;
  };
  return {
    workflow: one("workflow", "fresh"),
    session: one("session", "off"),
    worker: one("worker", "off"),
    orchestrator: one("orchestrator", "off"),
  };
}

function boxAskRows() {
  return (settings.box_asks || []).map((ask) => {
    const issue = ask.subject.issue;
    const what = ["delegate", "captain", "session"].includes(ask.connector) ? issue : issue ? `issue ${issue}` : `thread ${ask.subject.thread}`;
    return `<p class="hint">Allow a box for ${esc(what)}?
      <button class="primary" data-action="answer-box" data-id="${esc(ask.id)}" data-allow="yes">Yes</button>
      <button class="secondary" data-action="answer-box" data-id="${esc(ask.id)}" data-allow="no">No</button></p>`;
  }).join("");
}

function boxAsksHtml() {
  return `<div id="box-asks">${boxAskRows()}</div>`;
}

function boxPermissionsHtml() {
  const access = boxAccess();
  const rows = BOX_KINDS.map(([kind, label, hint]) => {
    const choices = BOX_MODES.map(([value, name]) => `<option value="${value}"${value === access[kind].mode ? " selected" : ""}>${name}</option>`).join("");
    return `<div class="look"><label for="box-${kind}">${label}</label><p class="meta">${hint}</p><select id="box-${kind}" data-box-kind="${kind}">${choices}</select></div>`;
  }).join("");
  return `<h2 class="looks-title">Who may use a box</h2>${rows}
    <p class="hint">Workflows, workers and Captains follow this. A session an agent opens follows Off and Ask first; one you open asks you its budget. A yes or no here needs no password.</p>
    ${boxAsksHtml()}`;
}

function githubCardHtml() {
  const account = settings.github;
  const body = account && !agentAsking("connect_github")
    ? `<p class="connected">Connected as <b>@${esc(account.login)}</b>${account.name ? ` (${esc(account.name)})` : ""}.</p>
       <div class="actions"><button class="secondary" data-action="disconnect-github">Disconnect</button></div>`
    : `${agentAskingHtml("connect_github")}<ol class="steps">
         <li>Create a classic personal access token with the <code>repo</code> scope.
           <button class="secondary" data-action="open-github-tokens">Open GitHub ↗</button></li>
         <li>Paste the token here.
           <div class="row"><input id="github-token" type="password" placeholder="ghp_…" autocomplete="off">
           <button class="primary" data-action="connect-github">Connect</button></div></li>
       </ol>
       <p class="error" id="github-error"></p>`;
  return `<div class="card" id="github-card">
      <div class="card-head"><span class="logo" data-logo="github">${LOGOS.github}</span><div><b>GitHub</b><div class="hint">Clones your repositories and starts workflows from GitHub issues and pull requests</div></div>
        <span class="badge" data-on="${!!account}">${account ? "Connected" : "Not connected"}</span></div>
      ${body}
    </div>`;
}

function vercelCardHtml() {
  const account = settings.vercel;
  const body = account && !agentAsking("connect_vercel")
    ? `<p class="connected">Key <b>${esc(account.key_hint)}</b></p>
       <div class="actions"><button class="secondary" data-action="disconnect-vercel">Disconnect</button></div>`
    : `${agentAskingHtml("connect_vercel")}<ol class="steps">
         <li>Create an AI Gateway API key in your Vercel team.
           <button class="secondary" data-action="open-vercel-keys">Open Vercel ↗</button></li>
         <li>Paste the key here.
           <div class="row"><input id="vercel-key" type="password" placeholder="vck_…" autocomplete="off">
           <button class="primary" data-action="connect-vercel">Connect</button></div></li>
       </ol>
       <p class="error" id="vercel-error"></p>`;
  return `<div class="card">
      <div class="card-head"><span class="logo" data-tone="vercel" data-logo="vercel">${LOGOS.vercel}</span><div><b>Vercel AI Gateway</b><div class="hint">Models that read, classify and sort what a workflow picks up</div></div>
        <span class="badge" data-on="${!!account}">${account ? "Connected" : "Not connected"}</span></div>
      ${body}
    </div>`;
}

/** The connected ElevenLabs account's voices, once the card asked for them. */
let elevenlabsVoices = null;

function elevenlabsCardHtml() {
  const account = settings.elevenlabs;
  if (account && !elevenlabsVoices) {
    elevenlabsVoices = [];
    connectorCall("elevenlabs_voices").then(
      (voices) => {
        elevenlabsVoices = voices;
        const pick = document.getElementById("elevenlabs-voice");
        if (pick) pick.outerHTML = elevenlabsVoiceHtml();
      },
      (e) => {
        elevenlabsVoices = null;
        const error = document.getElementById("elevenlabs-error");
        if (error) error.textContent = e;
      },
    );
  }
  const body = account
    ? `<p class="connected">Key <b>${esc(account.key_hint)}</b></p>
       <div class="row"><label for="elevenlabs-voice">Voice</label>${elevenlabsVoiceHtml()}</div>
       <p class="hint">A Listen button on Orchestrator answers and Captain reports reads them aloud when you press it.</p>
       <div class="actions"><button class="secondary" data-action="disconnect-elevenlabs">Disconnect</button></div>
       <p class="error" id="elevenlabs-error"></p>`
    : `<ol class="steps">
         <li>Create an API key in ElevenLabs. A restricted key needs Text to Speech and Voices read access.
           <button class="secondary" data-action="open-elevenlabs-keys">Open ElevenLabs ↗</button></li>
         <li>Paste the key here.
           <div class="row"><input id="elevenlabs-key" type="password" aria-label="ElevenLabs API key" placeholder="sk_…" autocomplete="off">
           <button class="primary" data-action="connect-elevenlabs">Connect</button></div></li>
       </ol>
       <p class="error" id="elevenlabs-error"></p>`;
  return `<div class="card" id="elevenlabs-card">
      <div class="card-head"><span class="logo elevenlabs" data-tone="elevenlabs">${icon("volume-2")}</span><div><b>ElevenLabs</b><div class="hint">Listen to Orchestrator and Captain messages</div></div>
        <span class="badge" data-on="${!!account}">${account ? "Connected" : "Not connected"}</span></div>
      ${body}
    </div>`;
}

/** The voice picker: the account's voices once they arrived, the chosen one alone before. */
function elevenlabsVoiceHtml() {
  const account = settings.elevenlabs;
  const voices = elevenlabsVoices?.length ? elevenlabsVoices : [{ id: account.voice, name: account.voice_name, about: "" }];
  const label = (v) => (v.about ? `${v.name} (${v.about})` : v.name);
  return `<select id="elevenlabs-voice" aria-label="ElevenLabs voice">${voices.map((v) => `<option value="${esc(v.id)}"${v.id === account.voice ? " selected" : ""}>${esc(label(v))}</option>`).join("")}</select>`;
}

/** The site a connected PostHog account reads, by the name the host choice gives it. */
const posthogHostName = (host) => ({ "https://us.posthog.com": POSTHOG_HOSTS.us, "https://eu.posthog.com": POSTHOG_HOSTS.eu })[host] ?? host;

/** The host choice the PostHog form shows; Self-hosted adds its address field. */
let posthogHost = "us";
const posthogHostTyped = () => (posthogHost === "self" ? document.getElementById("posthog-host").value.trim() : posthogHost);

/** Opens a page of the PostHog the form names. */
function openPosthog(path) {
  const host = posthogHostTyped();
  const site = posthogHost === "self" ? host.replace(/\/+$/, "") : `https://${host}.posthog.com`;
  const problem = !host ? "Enter the self-hosted address." : !/^https:\/\/[^/]/i.test(site) ? "The self-hosted address starts with https://." : "";
  document.getElementById("posthog-error").textContent = problem;
  if (problem) return document.getElementById("posthog-host").focus();
  openOutside(site + path);
}

/** Whether the PostHog card shows its form beside connected projects, after Add a project. */
let posthogAdding = false;

const nodeTypeOf = (node) => node?.type ?? node?.kind;
const graphTriggers = (c) => (c?.graph?.nodes ?? []).filter((n) => nodeTypeOf(n) === "trigger");
const connectorWatches = (c) => {
  const list = graphTriggers(c).map((n) => n.watch).filter(Boolean);
  return list.length ? list : c?.trigger ? [c.trigger] : [];
};
const COMBINABLE_TRIGGERS = Object.keys(TRIGGERS).filter((k) => k !== "called" && k !== "manual");
/** What a join takes: a schedule has no event for another trigger to match. */
const JOINABLE_TRIGGERS = COMBINABLE_TRIGGERS.filter((k) => k !== "schedule");

/** Every connected PostHog project, the default first. An older hub only answers the one `posthog`. */
const posthogProjects = () => (settings.posthog_projects?.length ? settings.posthog_projects : settings.posthog ? [settings.posthog] : []);
/** The project a PostHog watch reads: the one it names, or the default when it names none.
 * An imported file leaves the name out as null, which reads none until one is picked. */
const posthogProjectOfWatch = (watch) => {
  const id = watch?.source?.project;
  if (id === null) return undefined;
  return id ? posthogProjects().find((p) => p.project === id) : posthogProjects()[0];
};
const posthogProjectName = (p) => p.project_name || `project ${p.project}`;
/** The workflows that read a project; one that names none reads the default. */
const posthogProjectUsers = (project) =>
  (settings.connectors ?? [])
    .filter((c) => connectorWatches(c).some((w) => w?.kind === "observability" && posthogProjectOfWatch(w) === project))
    .map((c) => c.name);

function posthogProjectRow(project, isDefault) {
  const users = posthogProjectUsers(project);
  return `<div class="posthog-project" data-project="${esc(project.project)}">
      <div><b>${esc(project.project_name || project.project)}</b> (${esc(project.project)}) on ${esc(posthogHostName(project.host))}${isDefault ? ` <span class="badge" data-on="true">Default</span>` : ""}
        <span class="key-hint">key <b>${esc(project.key_hint)}</b></span></div>
      <div class="hint">${users.length ? `Read by: ${users.map(esc).join(", ")}` : "Not read by a workflow"}</div>
      <div class="actions"><button class="secondary" data-action="disconnect-posthog" data-project="${esc(project.project)}">Disconnect</button></div>
    </div>`;
}

function posthogCardHtml() {
  const projects = posthogProjects();
  const account = projects[0];
  const adding = !projects.length || posthogAdding || agentAsking("connect_posthog");
  const list = projects.map((p, i) => posthogProjectRow(p, i === 0)).join("");
  const body = `${list}${projects.length && !adding ? `<div class="actions"><button class="secondary" data-action="add-posthog-project">Add a project</button></div>` : ""}${adding
    ? `${agentAskingHtml("connect_posthog")}<ol class="steps">
         <li>Pick where your PostHog runs.
           <div class="row posthog-host"><select id="posthog-host-choice" aria-label="Where PostHog runs">${options(Object.keys(POSTHOG_HOSTS), (h) => POSTHOG_HOSTS[h], posthogHost)}</select>
           <input id="posthog-host" type="url" aria-label="PostHog host address" placeholder="https://posthog.example.com" autocomplete="off" spellcheck="false"${posthogHost === "self" ? "" : " hidden"}></div></li>
         <li>Copy the project id from the project's settings.
           <button class="secondary" data-action="open-posthog-project">Open project settings ↗</button>
           <div class="row"><input id="posthog-project" type="text" inputmode="numeric" aria-label="PostHog project id" placeholder="Project id, as 12345" autocomplete="off" spellcheck="false"></div></li>
         <li>Create a personal API key and paste it here. In PostHog's form, choose Projects and pick yours, then set Project to Read. Query is already on Read.
           <button class="secondary" data-action="open-posthog-keys">Open API keys ↗</button>
           <div class="row"><input id="posthog-key" type="password" aria-label="PostHog personal API key" placeholder="phx_…" autocomplete="off">
           <button class="primary" data-action="connect-posthog">Connect</button></div></li>
       </ol>
       <p class="error" id="posthog-error"></p>`
    : ""}`;
  return `<div class="card" id="posthog-card">
      <div class="card-head"><span class="logo posthog" data-tone="posthog">◆</span><div><b>PostHog</b><div class="hint">Errors that start an observability workflow</div></div>
        <span class="badge" data-on="${!!account}">${account ? "Connected" : "Not connected"}</span></div>
      ${body}
    </div>`;
}

/** Every connected Slack bot, the default first. An older hub only answers the one `slack`. */
const slackBots = () => settings.slack_bots ?? (settings.slack ? [settings.slack] : []);
const hasSlack = () => !!(settings.slack_bots?.length || settings.slack);

/** The connector each trigger's `needs` names, and whether it is connected now. */
const NEEDS = {
  linear: { name: "Linear", connected: () => !!settings.linear },
  slack: { name: "Slack", connected: () => hasSlack() },
  github: { name: "GitHub", connected: () => !!settings.github },
  posthog: { name: "PostHog", connected: () => posthogProjects().length > 0 },
};
const triggerReady = (kind) => NEEDS[TRIGGERS[kind]?.needs]?.connected() ?? true;
/** The workflow a missing connector sent the user away from, as `{ kind, on }`, until they connect it,
 * go back or dismiss the note. The draft itself stays in `view`. */
let pendingWorkflow = null;

/** The note on Connectors that says which workflow sent the user here and takes them back. */
function pendingWorkflowHtml() {
  if (!pendingWorkflow) return "";
  const { text, needs } = TRIGGERS[pendingWorkflow.kind];
  const name = NEEDS[needs].name;
  const back = view.name === "edit" ? "takes you back to it as you left it" : "takes you back to set it up";
  const now = triggerReady(pendingWorkflow.kind) ? `${name} is connected now.` : `Connect ${name} below, and pinned ${back}.`;
  return `<div class="card pending-workflow" id="pending-workflow" role="status">
      <p>You were creating the workflow “${esc(text)}”, which needs ${name}. ${now}</p>
      <div class="actions"><button class="primary" data-action="resume-workflow">Back to the workflow</button>
        <button class="secondary" data-action="forget-pending-workflow">Dismiss</button></div>
    </div>`;
}

/** In a trigger's panel, a way to Connectors that comes back to this draft. */
const connectForHtml = (kind) =>
  triggerReady(kind)
    ? ""
    : `<p class="hint">${NEEDS[TRIGGERS[kind].needs].name} isn't connected. Connect it and pinned brings you back to this workflow as you left it.</p>
       <div class="actions"><button class="secondary" data-action="connect-for-trigger" data-kind="${kind}">Connect ${NEEDS[TRIGGERS[kind].needs].name}</button></div>`;

/** Back to the workflow a missing connector interrupted: the draft as it was left, or a new one of
 * the picked kind once its connector is connected (the picker again while it is not). Settings are
 * read again first, since the connector may have been connected in another window. */
async function resumeWorkflow() {
  const { kind, on } = pendingWorkflow ?? {};
  pendingWorkflow = null;
  try {
    await pullSettings();
  } catch (e) {
    console.warn("get_settings", e);
  }
  if (view.name !== "edit") view = { name: "pick" };
  showPage("connectors");
  if (view.name === "pick" && kind && triggerReady(kind)) actions["pick-trigger"]({ dataset: { kind, on } });
}

/** The channels the editor suggests belong to one bot: the one the workflow picks, the default when it picks none. */
function loadSlackChannels(bot) {
  return connectorCall("slack_suggestions", { bot }).then((channels) => {
    suggestions.channels = channels;
    fillList("slack-channels", channels);
  }, console.warn);
}

/** A workflow holds the bot it watches Slack with, or posts through, unless only a call starts it. */
const holdsSlackBot = (c) =>
  [c.trigger?.kind, ...(c.graph?.nodes ?? []).map((n) => n.watch?.kind)].some((k) => k === "slack-mention" || k === "slack-message") ||
  ((c.graph?.nodes ?? []).some((n) => nodeTypeOf(n) === "post-in-channel") && connectorWatches(c).some((w) => w?.kind !== "called"));
/** The workflows that run through a bot; one with no bot of its own runs through the default. */
const slackBotUsers = (bot, isDefault) =>
  (settings.connectors ?? []).filter((c) => (c.slackBot ? c.slackBot === bot.id : isDefault && holdsSlackBot(c))).map((c) => c.name);

/** What the card says about the last connect, and why the last remove was refused, until the next one. */
let slackNote = "";
let slackRowErrors = {};
let slackAdding = false;

function slackBotRow(bot, isDefault) {
  const users = slackBotUsers(bot, isDefault);
  const error = slackRowErrors[bot.id];
  return `<div class="slack-bot" data-bot="${esc(bot.id)}">
      <div><b>@${esc(bot.name)}</b>${isDefault ? ` <span class="badge" data-on="true">Default</span>` : ""}
        <span class="hint">${esc(bot.keyHint)}</span></div>
      <div class="hint">${users.length ? `Used by: ${users.map(esc).join(", ")}` : "Not used by a workflow"}</div>
      <div class="actions"><button class="secondary" data-action="remove-slack-bot" data-bot="${esc(bot.id)}">Remove</button></div>
      ${error ? `<p class="error">${esc(error)}</p>` : ""}
    </div>`;
}

function slackBotsHtml() {
  const bots = slackBots();
  const teams = [...new Set(bots.map((b) => b.team))];
  return teams
    .map((team) => `<div class="slack-workspace"><h3>${esc(team)}</h3>${bots.filter((b) => b.team === team).map((b) => slackBotRow(b, b === bots[0])).join("")}</div>`)
    .join("");
}

function slackCardHtml() {
  const bots = slackBots();
  const adding = !bots.length || slackAdding || agentAsking("connect_slack");
  const note = slackNote ? `<p class="connected" id="slack-note">${esc(slackNote)}</p>` : "";
  const body = `${note}${bots.length ? slackBotsHtml() : ""}${bots.length && !adding ? `<div class="actions"><button class="secondary" data-action="add-slack-bot">Add a bot</button></div>` : ""}${adding
    ? `${agentAskingHtml("connect_slack")}<ol class="steps">
         <li>Create a Slack app at <code>api.slack.com/apps</code>. Under OAuth &amp; Permissions, give its bot the scopes
           <code>channels:history</code>, <code>groups:history</code>, <code>channels:read</code>, <code>groups:read</code>,
           <code>users:read</code>, <code>usergroups:read</code>, <code>chat:write</code> and <code>reactions:write</code>, then install it to your workspace.</li>
         <li>Invite the bot to the channel it should watch, with <code>/invite @your-bot</code>.</li>
         <li>Paste the Bot User OAuth Token here.
           <div class="row"><input id="slack-token" type="password" placeholder="xoxb-…" autocomplete="off">
           <button class="primary" data-action="connect-slack">${bots.length ? "Add" : "Connect"}</button></div></li>
       </ol>
       <p class="error" id="slack-error"></p>` : ""}`;
  return `<div class="card">
      <div class="card-head"><span class="logo" data-logo="slack">${LOGOS.slack}</span><div><b>Slack</b><div class="hint">Mentions of a bot, answered in their thread</div></div>
        <span class="badge" data-on="${!!bots.length}">${bots.length ? "Connected" : "Not connected"}</span></div>
      ${body}
    </div>`;
}


/** What the Workflows page shows: the list, the trigger choice for a new workflow, or the flow editor on a draft of one workflow. */
let view = { name: "list" };

const clone = (value) => JSON.parse(JSON.stringify(value));
const subject = (c) => TRIGGERS[c.trigger?.kind]?.subject ?? "thread";
const folderName = (path) => path.split(/[\\/]/).filter(Boolean).pop() ?? "";

const input = (path, value, attrs = "") => `<input data-bind="${path}" value="${esc(value)}" ${attrs}>`;
const select = (path, values, labelOf, selected) => `<select data-bind="${path}">${options(values, labelOf, selected)}</select>`;
const check = (path, on, text) => `<label class="toggle"><input type="checkbox" data-bind="${path}"${on ? " checked" : ""}> ${text}</label>`;
const switchHtml = (attrs, on) => `<label class="switch" title="On: the workflow watches and starts sessions"><input type="checkbox" ${attrs}${on ? " checked" : ""}><span></span></label>`;
const SLACK_MARK = [
  ["red", "M5.042 15.165a2.528 2.528 0 0 1-2.52 2.523A2.528 2.528 0 0 1 0 15.165a2.527 2.527 0 0 1 2.522-2.52h2.52v2.52zm1.271 0a2.527 2.527 0 0 1 2.521-2.52 2.527 2.527 0 0 1 2.521 2.52v6.313A2.528 2.528 0 0 1 8.834 24a2.528 2.528 0 0 1-2.521-2.522v-6.313z"],
  ["blue", "M8.834 5.042a2.528 2.528 0 0 1-2.521-2.52A2.528 2.528 0 0 1 8.834 0a2.528 2.528 0 0 1 2.521 2.522v2.52H8.834zm0 1.271a2.528 2.528 0 0 1 2.521 2.521 2.528 2.528 0 0 1-2.521 2.521H2.522A2.528 2.528 0 0 1 0 8.834a2.528 2.528 0 0 1 2.522-2.521h6.312z"],
  ["green", "M18.956 8.834a2.528 2.528 0 0 1 2.522-2.521A2.528 2.528 0 0 1 24 8.834a2.528 2.528 0 0 1-2.522 2.521h-2.522V8.834zm-1.268 0a2.528 2.528 0 0 1-2.523 2.521 2.527 2.527 0 0 1-2.52-2.521V2.522A2.527 2.527 0 0 1 15.165 0a2.528 2.528 0 0 1 2.523 2.522v6.312z"],
  ["yellow", "M15.165 18.956a2.528 2.528 0 0 1 2.523 2.522A2.528 2.528 0 0 1 15.165 24a2.527 2.527 0 0 1-2.52-2.522v-2.522h2.52zm0-1.268a2.527 2.527 0 0 1-2.52-2.523 2.526 2.526 0 0 1 2.52-2.52h6.313A2.527 2.527 0 0 1 24 15.165a2.528 2.528 0 0 1-2.522 2.523h-6.313z"],
];
const CLAUDE_RAYS = Array.from({ length: 12 }, (_, i) => {
  const a = (i * Math.PI) / 6 + 0.2;
  const r = i % 2 ? 8.5 : 11;
  return `M${(12 + 2.6 * Math.cos(a)).toFixed(2)} ${(12 + 2.6 * Math.sin(a)).toFixed(2)}L${(12 + r * Math.cos(a)).toFixed(2)} ${(12 + r * Math.sin(a)).toFixed(2)}`;
}).join("");
const LOGOS = {
  slack: `<svg viewBox="0 0 24 24">${SLACK_MARK.map(([part, d]) => `<path class="${part}" d="${d}"/>`).join("")}</svg>`,
  linear: `<svg viewBox="0 0 24 24"><path d="M2.886 4.18A11.982 11.982 0 0 1 11.99 0C18.624 0 24 5.376 24 12.009c0 3.64-1.62 6.903-4.18 9.105L2.887 4.18ZM1.817 5.626l16.556 16.556c-.524.33-1.075.62-1.65.866L.951 7.277c.247-.575.537-1.126.866-1.65ZM.322 9.163l14.515 14.515c-.71.172-1.443.282-2.195.322L0 11.358a12 12 0 0 1 .322-2.195Zm-.17 4.862 9.823 9.824a12.02 12.02 0 0 1-9.824-9.824Z"/></svg>`,
  vercel: `<svg viewBox="0 0 24 24"><path d="M12 2.5 23 21.5H1z"/></svg>`,
  claude: `<svg viewBox="0 0 24 24"><path d="${CLAUDE_RAYS}"/></svg>`,
  github: `<svg viewBox="0 0 24 24"><path d="M12 .3a12 12 0 0 0-3.8 23.4c.6.1.8-.3.8-.6v-2c-3.3.7-4-1.6-4-1.6-.6-1.4-1.4-1.8-1.4-1.8-1-.7.1-.7.1-.7 1.2.1 1.8 1.2 1.8 1.2 1 1.8 2.8 1.3 3.5 1 0-.8.4-1.3.7-1.6-2.7-.3-5.5-1.3-5.5-6 0-1.2.5-2.3 1.3-3.1-.2-.4-.6-1.6 0-3.2 0 0 1-.3 3.4 1.2a11.5 11.5 0 0 1 6 0c2.3-1.5 3.3-1.2 3.3-1.2.6 1.6.2 2.8 0 3.2.9.8 1.3 1.9 1.3 3.2 0 4.6-2.8 5.6-5.5 5.9.5.4.9 1 .9 2.2v3.3c0 .3.1.7.8.6A12 12 0 0 0 12 .3"/></svg>`,
};
const iconHtml = (step = {}) =>
  `<span class="icon" data-tone="${step.tone ?? ""}"${LOGOS[step.tone] ? ` data-logo="${step.tone}"` : ""} title="${esc(`${step.app ?? "Step"}: ${step.title ?? "Unknown step"}`)}">${LOGOS[step.tone] ?? step.icon ?? "?"}</span>`;
/** Which bot a workflow's Slack trigger listens through, with 2 or more bots. The default bot saves as an empty string. */
function slackBotSelect(c) {
  const bots = slackBots();
  if (bots.length < 2) return "";
  const ids = ["", ...bots.slice(1).map((b) => b.id)];
  const label = (id) => { const b = id ? bots.find((x) => x.id === id) : bots[0]; return `@${b.name} in ${b.team}${id ? "" : " (default)"}`; };
  const selected = c.slackBot === bots[0].id ? "" : (c.slackBot ?? "");
  return `<label>Bot ${select("slackBot", ids, label, selected)}</label>`;
}

/** With two projects or more, which one the workflow reads, saved by its id so that removing the
 * default never moves the workflow to another project. A workflow from before several projects
 * names none, and reads the default until it is saved here. */
function posthogProjectSelect(watch, prefix = "trigger") {
  const projects = posthogProjects();
  const unpicked = watch?.source?.project === null;
  const named = watch?.source?.project ?? "";
  if (projects.length < (unpicked ? 1 : 2) && !named) return "";
  const ids = projects.map((p) => p.project);
  if (named && !ids.includes(named)) ids.push(named);
  const label = (id) => {
    const p = projects.find((x) => x.project === id);
    if (!p) return `Project ${id} (not connected)`;
    return `${posthogProjectName(p)} on ${posthogHostName(p.host)}${p === projects[0] ? " (default)" : ""}`;
  };
  const ask = unpicked ? `<option value="" disabled selected>Pick a project</option>` : "";
  return `<label>Project <select data-bind="${esc(prefix)}.source.project">${ask}${options(ids, label, unpicked ? "" : named || projects[0].project)}</select></label>`;
}

/** `multi` is false for the only trigger, "join" for one that feeds a join, and true for the others. */
const kindHtml = (watch, prefix = "trigger", multi = false) => {
  const current = watch?.kind ?? "called";
  const kinds = multi ? [...new Set([current, ...(multi === "join" ? JOINABLE_TRIGGERS : COMBINABLE_TRIGGERS)])] : Object.keys(TRIGGERS);
  return `<label>Starts when ${select(`${prefix}.kind`, kinds, (t) => TRIGGERS[t]?.text ?? t, current)}</label>`;
};

/** A column the session moves the Linear issue to, matching the backend's `Stage`. The session
 * defaults panel edits the name; a move-column step in the map moves it hub-side. */
const moveStep = (stage) => ({
  tone: "linear",
  icon: "⇥",
  app: "Linear",
  title: "Move the issue",
  optional: true,
  on: (c) => !!c.columns[stage].trim(),
  fields: (c) => `<label>Column ${input(`columns.${stage}`, c.columns[stage], 'list="linear-columns" placeholder="In Dev"')}</label>
    <p class="hint">Matched by name, ignoring case, within the issue's team.${subject(c) === "thread" ? " A thread has no issue until the session files one, so this applies from then on." : ""}</p>`,
});

const linearScopeIssues = (watch) => [watch?.scope?.team === null && "Name the Linear team.", watch?.scope?.project === null && "Name the Linear project."];

const linearScopeFields = (watch, prefix = "trigger") => {
  const scope = watch?.scope ?? LINEAR_SCOPE();
  return `<div class="grid">
      <label>Team ${input(`${prefix}.scope.team`, scope.team ?? "", 'list="linear-teams" placeholder="Any team"')}</label>
      <label>Project ${input(`${prefix}.scope.project`, scope.project ?? "", 'placeholder="Any project"')}</label>
    </div>
    <label>Changed by ${select(`${prefix}.by`, Object.keys(CHANGED_BY), (k) => CHANGED_BY[k], watch?.by || "anyone")}</label>`;
};

/** Anyone, you, nobody, or a Linear workspace user. A person already saved stays selectable before suggestions load. */
function assignedToHtml(watch, prefix = "trigger") {
  const to = watch?.to ?? { kind: "me" };
  const builtIn = [
    ["anyone", "Anyone"],
    ["me", "Me"],
    ["nobody", "Nobody"],
  ];
  let selected = builtIn.some(([k]) => k === to.kind) ? to.kind : "me";
  const users = [...(suggestions.users ?? [])];
  if (to.kind === "user") {
    selected = `user:${to.id ?? ""}`;
    if (!users.some((u) => u.id === (to.id ?? ""))) {
      users.push({ id: to.id ?? "", name: (to.name ?? "").trim() || "A saved person" });
    }
  }
  const builtInHtml = builtIn.map(([val, label]) => `<option value="${esc(val)}"${val === selected ? " selected" : ""}>${esc(label)}</option>`).join("");
  const usersHtml = users.length
    ? `<optgroup label="Linear users">${users
        .map((u) => {
          const val = `user:${u.id}`;
          return `<option value="${esc(val)}"${val === selected ? " selected" : ""}>${esc(u.name || u.id || "A saved person")}</option>`;
        })
        .join("")}</optgroup>`
    : "";
  return `<label>Assigned to <select data-bind="${esc(prefix)}.to.kind">${builtInHtml}${usersHtml}</select></label>`;
}

const WEEK = [["Mon", "Monday", 1], ["Tue", "Tuesday", 2], ["Wed", "Wednesday", 3], ["Thu", "Thursday", 4], ["Fri", "Friday", 5], ["Sat", "Saturday", 6], ["Sun", "Sunday", 0]];
const WEEKDAYS = [1, 2, 3, 4, 5];
const REPEATS = { hour: "Every hour", day: "Every day", week: "Every week", month: "Every month", custom: "Custom" };
const cronText = (watch) => watch?.schedule?.expr ?? "";
const scheduleProblem = (watch) => scheduleApi().cronProblem(cronText(watch)) ?? scheduleApi().zoneProblem(watch?.tz);

/** The schedule's rule as its panel shows it. Custom stays picked while its text could also be one of the other choices. */
const scheduleRule = (watch) => (view.customSchedule && view.customSchedule === view.open ? { every: "custom", expr: cronText(watch) } : scheduleApi().parseCron(cronText(watch)));

/** The time zones to pick from, this device's first. A saved one the browser doesn't list stays. */
const timeZones = (current) => [...new Set([browserZone(), current, "UTC", ...Intl.supportedValuesOf("timeZone")])].filter(Boolean);

/** The next `count` runs in words, in the schedule's own zone. */
function nextRunTexts(watch, count) {
  const now = Date.now();
  const runs = [];
  for (let after = now; runs.length < count; ) {
    after = scheduleApi().nextRun(cronText(watch), watch.tz, after);
    if (after === null) break;
    runs.push(scheduleApi().whenText(after, now, watch.tz));
  }
  return runs;
}

/** What follows a run time that is not in this device's zone. */
const zoneNote = (watch) => (watch.tz === browserZone() ? "" : ` (${watch.tz} time)`);

/** The panel's live line: when the schedule runs next, or why it never does. */
function scheduleNextText(watch) {
  const problem = scheduleProblem(watch);
  if (problem) return problem;
  return `Next runs: ${nextRunTexts(watch, 3).join(", ")}${zoneNote(watch)}`;
}

function scheduleFields(watch, prefix) {
  const rule = scheduleRule(watch);
  const lastDay = rule.days?.length === 1;
  const days = () => `<div class="schedule-days" role="group" aria-label="Days">
      ${WEEK.map(([short, name, day]) => {
        const on = rule.days.includes(day);
        return `<button type="button" class="day" data-action="toggle-day" data-day="${day}" aria-label="${name}" aria-pressed="${on}"${on && lastDay ? ` aria-disabled="true" title="A weekly schedule needs at least one day"` : ""}>${short}</button>`;
      }).join("")}
      <button type="button" class="secondary" data-action="pick-weekdays">Weekdays</button>
    </div>`;
  const number = (key, min, max) => `<input type="number" inputmode="numeric" data-schedule="${key}" value="${rule[key]}" min="${min}" max="${max}" step="1">`;
  return `<label>Repeat <select data-schedule="every">${options(Object.keys(REPEATS), (k) => REPEATS[k], rule.every)}</select></label>
    ${rule.every === "week" ? days() : ""}
    ${rule.every === "month" ? `<label>Day of the month ${number("day", 1, 31)}</label><p class="hint">A month without that day is skipped.</p>` : ""}
    ${rule.every === "hour" ? `<label>Minutes past the hour ${number("minute", 0, 59)}</label>` : ""}
    ${rule.time ? `<label>Time <input type="time" data-schedule="time" value="${rule.time}"></label>` : ""}
    ${rule.every === "custom" ? `<label>Cron expression ${input(`${prefix}.schedule.expr`, rule.expr, 'placeholder="0 9 * * 1-5" aria-describedby="schedule-next" autocomplete="off" spellcheck="false"')}</label>
    <p class="hint">Five fields: minute, hour, day of the month, month and day of the week.</p>` : ""}
    <label>Time zone ${select(`${prefix}.tz`, timeZones(watch?.tz), (zone) => zone.replaceAll("_", " "), watch?.tz)}</label>
    <p class="${scheduleProblem(watch) ? "error" : ""}" id="schedule-next" aria-live="polite">${esc(scheduleNextText(watch))}</p>
    <p class="hint">Each run starts within a minute of its time.</p>`;
}

const openWatch = () => view.draft.graph?.nodes?.find((n) => n.id === view.open)?.watch;

/** Changes the open trigger's schedule. A rule read back from the cron text fills what `patch` leaves out. */
function patchSchedule(patch) {
  const watch = openWatch();
  if (patch.every) view.customSchedule = patch.every === "custom" ? view.open : null;
  const rule = { time: "09:00", minute: 0, day: 1, days: WEEKDAYS, ...scheduleApi().parseCron(cronText(watch)), expr: cronText(watch), ...patch };
  watch.schedule = { kind: "cron", expr: scheduleApi().cronOf(rule) };
  syncLegacyFromGraph(view.draft);
}

/** A redraw that hands the focus back to the control that asked for it. */
function redrawFocused(selector) {
  redraw();
  settingsPage.querySelector(selector)?.focus();
}

/** Every step a connector can run. `flowOf` puts them in order; the backend runs them. */
const STEPS = {
  "schedule-trigger": {
    tone: "schedule",
    // The icon set grows as later scripts load, so it is read when the step is drawn.
    get icon() {
      return icon("clock");
    },
    app: "Schedule",
    title: "On a schedule",
    trigger: true,
    summary: (c, watch = c.trigger) => scheduleApi().describeCron(cronText(watch)),
    issues: (c, watch = c.trigger) => [scheduleProblem(watch)].filter(Boolean),
    fields: (c, watch = c.trigger, prefix = "trigger", multi = false) => `${kindHtml(watch, prefix, multi)}${scheduleFields(watch, prefix)}`,
  },
  "linear-trigger": {
    tone: "linear",
    icon: "◐",
    app: "Linear",
    title: "Issue gets a label",
    trigger: true,
    summary: (c, watch = c.trigger) => ((watch?.label ?? "").trim() ? `Label “${watch.label.trim()}”` : "Name a label"),
    issues: (c, watch = c.trigger) => [!settings.linear && "Connect Linear under Connectors.", !(watch?.label ?? "").trim() && "Name the label that starts a session."].filter(Boolean),
    fields: (c, watch = c.trigger, prefix = "trigger", multi = false) => `${kindHtml(watch, prefix, multi)}${connectForHtml("linear-label")}
      <label>Label ${input(`${prefix}.label`, watch?.label ?? "", 'list="linear-labels" placeholder="claude"')}</label>
      <p class="hint">pinned checks Linear every minute, only for issues created after the workflow is saved, and starts each issue once.</p>`,
  },
  "linear-status-trigger": {
    tone: "linear",
    icon: "→",
    app: "Linear",
    title: "Issue changes status",
    trigger: true,
    summary: (c, watch = c.trigger) => {
      if (watch?.from === null || watch?.to === null) return "Name a status";
      const from = (watch?.from ?? "").trim();
      const to = (watch?.to ?? "").trim();
      if (from && to) return `From “${from}” to “${to}”`;
      if (to) return `To “${to}”`;
      if (from) return `Leaves “${from}”`;
      return "Any status change";
    },
    issues: (c, watch = c.trigger) =>
      [
        !settings.linear && "Connect Linear under Connectors.",
        watch?.from === null && "Name the status the issue leaves.",
        watch?.to === null && "Name the status the issue moves to.",
        ...linearScopeIssues(watch),
      ].filter(Boolean),
    fields: (c, watch = c.trigger, prefix = "trigger", multi = false) => `${kindHtml(watch, prefix, multi)}${connectForHtml("linear-status")}
      <div class="grid">
        <label>From ${input(`${prefix}.from`, watch?.from ?? "", 'list="linear-columns" placeholder="Any column"')}</label>
        <label>To ${input(`${prefix}.to`, watch?.to ?? "", 'list="linear-columns" placeholder="Any column"')}</label>
      </div>
      ${linearScopeFields(watch, prefix)}
      <p class="hint">pinned checks Linear every minute. Empty From or To means any column. Each matching change after the workflow is saved starts one session. With both empty, a column this workflow moves the issue to starts it again.</p>`,
  },
  "linear-assigned-trigger": {
    tone: "linear",
    icon: "◉",
    app: "Linear",
    title: "Issue is assigned",
    trigger: true,
    summary: (c, watch = c.trigger) => {
      const to = watch?.to ?? {};
      if (to.kind === "anyone") return "Assigned to anyone";
      if (to.kind === "nobody") return "Unassigned";
      if (to.kind === "user") return (to.name ?? "").trim() ? `Assigned to ${(to.name ?? "").trim()}` : "Assigned to a person";
      return "Assigned to me";
    },
    issues: (c, watch = c.trigger) =>
      [!settings.linear && "Connect Linear under Connectors.", watch?.to?.kind === "user" && !(watch.to.id ?? "").trim() && "Name the person.", ...linearScopeIssues(watch)].filter(Boolean),
    fields: (c, watch = c.trigger, prefix = "trigger", multi = false) => `${kindHtml(watch, prefix, multi)}${connectForHtml("linear-assigned")}
      ${assignedToHtml(watch, prefix)}
      ${linearScopeFields(watch, prefix)}
      <p class="hint">pinned checks Linear every minute. Me is the Linear user of the connected key. Each matching assignment after the workflow is saved starts one session.</p>`,
  },
  "slack-trigger": {
    tone: "slack",
    icon: "#",
    app: "Slack",
    title: "Bot is @mentioned",
    trigger: true,
    summary: (c, watch = c.trigger) => ((watch?.channel ?? "").trim() ? `in #${watch.channel.trim().replace(/^#/, "")}` : "Name a channel"),
    issues: (c, watch = c.trigger) => [!hasSlack() && "Connect Slack under Connectors.", !(watch?.channel ?? "").trim() && "Name the channel to watch."].filter(Boolean),
    fields: (c, watch = c.trigger, prefix = "trigger", multi = false) => `${kindHtml(watch, prefix, multi)}${connectForHtml(watch?.kind ?? "slack-mention")}
${slackBotSelect(c)}
      <label>Channel ${input(`${prefix}.channel`, watch?.channel ?? "", 'list="slack-channels" placeholder="support"')}</label>
      <p class="hint">Invite the bot with <code>/invite @your-bot</code>. Each new thread that mentions it starts one session, checked every minute.</p>`,
  },
  "message-trigger": {
    tone: "slack",
    icon: "#",
    app: "Slack",
    title: "Message in channel",
    trigger: true,
    summary: (c, watch = c.trigger) => ((watch?.channel ?? "").trim() ? `in #${watch.channel.trim().replace(/^#/, "")}` : "Name a channel"),
    issues: (c, watch = c.trigger) => [!hasSlack() && "Connect Slack under Connectors.", !(watch?.channel ?? "").trim() && "Name the channel to watch."].filter(Boolean),
    fields: (c, watch = c.trigger, prefix = "trigger", multi = false) => `${kindHtml(watch, prefix, multi)}${connectForHtml(watch?.kind ?? "slack-message")}
${slackBotSelect(c)}
      <label>Channel ${input(`${prefix}.channel`, watch?.channel ?? "", 'list="slack-channels" placeholder="support"')}</label>
      ${check(`${prefix}.apps`, !!watch?.apps, "Also read posts from apps and integrations")}
      <p class="hint">Invite the bot with <code>/invite @your-bot</code>. Every new message a person posts in the channel is sorted once, checked every minute. Thread replies are skipped, and so are apps and bots unless the box is ticked. Your own pinned bots are never read.</p>`,
  },
  "called-trigger": {
    tone: "called",
    icon: "↳",
    app: "Workflow",
    title: "Called by another workflow",
    trigger: true,
    summary: (c) => (routesTo(c).length ? `from ${[...new Set(routesTo(c).map((r) => r.router))].join(", ")}` : "No workflow routes here yet"),
    issues: () => [!hasSlack() && "Connect Slack under Connectors."].filter(Boolean),
    fields: (c, watch = c.trigger, prefix = "trigger", multi = false) => {
      const from = routesTo(c).map((r) => `“${esc(r.router)}” sorts a message into “${esc(r.category)}”`);
      return `${kindHtml(watch, prefix, multi)}${connectForHtml("called")}
        <p class="hint">${
          from.length
            ? `Runs when ${orList(from)}. Claude answers in that message's thread as it does a mention.`
            : "No workflow routes threads here yet. In a Slack message workflow, choose this one as a category's route."
        }</p>`;
    },
  },
  "manual-trigger": {
    tone: "called",
    icon: "▶",
    app: "Workflow",
    title: "Run manually",
    trigger: true,
    summary: () => "Only when you click Run now",
    issues: () => [],
    fields: (c, watch = c.trigger, prefix = "trigger", multi = false) => `${kindHtml(watch, prefix, multi)}
      <p class="hint">This workflow does not watch any integration. Start it whenever you want with Run now.</p>`,
  },
  "observability-trigger": {
    tone: "posthog",
    icon: "◆",
    app: "PostHog",
    title: "New error",
    trigger: true,
    summary: (c, watch = c.trigger) => {
      const project = posthogProjectOfWatch(watch);
      return project ? `in ${posthogProjectName(project)}` : posthogProjects().length ? "Pick a PostHog project" : "Connect PostHog";
    },
    issues: (c, watch = c.trigger) =>
      [
        !posthogProjects().length && "Connect PostHog under Connectors.",
        posthogProjects().length && !posthogProjectOfWatch(watch) && (watch?.source?.project === null ? "Pick a PostHog project." : `PostHog project ${watch?.source?.project} is not connected: pick another one.`),
      ].filter(Boolean),
    fields: (c, watch = c.trigger, prefix = "trigger", multi = false) => {
      const project = posthogProjectOfWatch(watch);
      return `${kindHtml(watch, prefix, multi)}${connectForHtml("observability")}
      ${posthogProjectSelect(watch, prefix)}
      ${project ? `<p class="hint">Reads project <b>${esc(project.project_name || project.project)}</b> (${esc(project.project)}) on ${esc(posthogHostName(project.host))}.</p>` : ""}
      <p class="hint">pinned checks PostHog every minute, only for errors first seen after the workflow is saved, turned on or moved to another project, and starts each error once. Resolved and suppressed errors start nothing.</p>`;
    },
  },
  "github-trigger": {
    tone: "github",
    icon: "◉",
    app: "GitHub",
    title: "Issue gets a label",
    trigger: true,
    summary: (c, watch = c.trigger) => {
      const repo = (watch.repo ?? "").trim();
      if (watch.repo === null || !repo) return "Pick a repository";
      if (watch.label === null) return "Name a label";
      const label = (watch.label ?? "").trim();
      return label ? `${repo} · “${label}”` : `${repo} · any new issue`;
    },
    issues: (c, watch = c.trigger) =>
      [
        !settings.github && "Connect GitHub under Connectors.",
        (watch.repo === null || !(watch.repo ?? "").trim()) && "Pick a GitHub repository (owner/repo).",
        watch.label === null && "Name the GitHub label.",
      ].filter(Boolean),
    fields: (c, watch = c.trigger, prefix = "trigger", multi = false) => `${kindHtml(watch, prefix, multi)}${connectForHtml("github-issue")}
      <label>Repository ${input(`${prefix}.repo`, watch.repo ?? "", 'list="github-repos" placeholder="owner/repo" autocomplete="off" spellcheck="false"')}</label>
      <label>Label ${input(`${prefix}.label`, watch.label ?? "", 'placeholder="claude (leave empty for any new issue)" autocomplete="off"')}</label>
      <p class="hint" data-empty-label-hint${startsOnAnyIssue(watch) ? "" : " hidden"}>With no label on a public repository, anyone who opens an issue can start a session.</p>
      <p class="hint">pinned checks GitHub every minute, only for open issues created or labeled after the workflow is saved, and starts each issue once.</p>`,
  },
  "github-pr-trigger": {
    tone: "github",
    icon: "",
    app: "GitHub",
    title: "Pull request event",
    trigger: true,
    summary: (c, watch = c.trigger) => {
      const repo = (watch.repo ?? "").trim();
      if (watch.repo === null || !repo) return "Pick a repository";
      if (watch.base === null) return "Name a base branch";
      if (watch.label === null) return "Name a label";
      const parts = [repo, githubPrEvent(watch).short];
      const base = (watch.base ?? "").trim();
      const label = (watch.label ?? "").trim();
      if (base) parts.push(`base ${base}`);
      if (label) parts.push(`“${label}”`);
      return parts.join(" · ");
    },
    issues: (c, watch = c.trigger) =>
      [
        !settings.github && "Connect GitHub under Connectors.",
        (watch.repo === null || !(watch.repo ?? "").trim()) && "Pick a GitHub repository (owner/repo).",
        watch.base === null && "Name the base branch.",
        watch.label === null && "Name the GitHub label.",
      ].filter(Boolean),
    fields: (c, watch = c.trigger, prefix = "trigger", multi = false) => `${kindHtml(watch, prefix, multi)}${connectForHtml("github-pr")}
      <label>Event ${select(`${prefix}.on`, Object.keys(GITHUB_PR_EVENTS), (k) => GITHUB_PR_EVENTS[k].label, watch.on || "opened")}</label>
      <label>Repository ${input(`${prefix}.repo`, watch.repo ?? "", 'list="github-repos" placeholder="owner/repo" autocomplete="off" spellcheck="false"')}</label>
      <label>Base branch ${input(`${prefix}.base`, watch.base ?? "", 'placeholder="Any branch (e.g. main)" autocomplete="off" spellcheck="false"')}</label>
      <label>Label ${input(`${prefix}.label`, watch.label ?? "", 'placeholder="Any label (optional)" autocomplete="off"')}</label>
      ${watch.on === "merged" ? "" : check(`${prefix}.drafts`, !!watch.drafts, "Include draft pull requests")}
      ${check(`${prefix}.forks`, !!watch.forks, "Include pull requests from forks")}
      <p class="hint">Off by default so pull requests from outside forks do not run untrusted code.</p>
      <p class="hint">pinned checks GitHub every minute and starts a session when a matching pull request event happens after the workflow is saved.</p>`,
  },
  join: {
    tone: "join",
    icon: "⋀",
    app: "Workflow",
    title: "Join triggers",
  },
  ticket: {
    tone: "linear",
    icon: "⚑",
    app: "Linear",
    title: "File a Linear ticket",
    summary: (c) => (c.team.trim() ? `In ${c.team.trim()}${c.label.trim() ? `, label ${c.label.trim()}` : ""}` : "No team: files nothing"),
    issues: (c) => [!settings.linear && "Connect Linear under Connectors."].filter(Boolean),
    fields: (c) => `${settings.linear ? "" : `<p class="hint">Connect Linear under Connectors.</p>`}
      <div class="grid">
        <label>Team ${input("team", c.team, 'list="linear-teams" placeholder="Engineering"')}</label>
        <label>Label ${input("label", c.label, 'list="linear-labels" placeholder="none"')}</label>
      </div>
      <p class="hint">When the session judges an error worth fixing, it files at most one ticket per error with <code>pinned linear create</code>, in this team with this label, linking back to PostHog. With no team, it files nothing.</p>`,
  },
  picked: moveStep("picked"),
  agent: {
    tone: "claude",
    icon: "✳",
    app: "Claude Code",
    title: "Run a session",
    fields: (c) => `${account || isBox(c) ? `<label>Run on ${runOnHtml(c)}</label>` : ""}
      ${
        isBox(c)
          ? `<label>Size ${select("machine.size", Object.keys(BOX_SIZES), (size) => BOX_SIZES[size], c.machine.size)}</label>`
          : `<label>Folder${account ? ` on ${esc(machineName(folderMachine(c)))}` : ""}
        <span class="row">${input("folder", c.folder, 'list="folders" placeholder="/path/to/repo" spellcheck="false"')}
        ${folderMachine(c) === LOCAL ? `<button class="secondary" data-action="pick-folder">Choose…</button>` : ""}</span></label>`
      }
      <label>Repository ${input("repo", c.repo, `list="github-repos" placeholder="${settings.github ? "owner/name, from your GitHub" : "git URL"}" spellcheck="false"`)}</label>
      <p class="hint" id="repo">${repoHint(c)}</p>
      <div class="grid">
        <label>Model ${input("model", c.model, `list="models" placeholder="${defaultModelHint(c)}"`)}</label>
        <label>Effort ${select("effort", EFFORTS, undefined, c.effort)}</label>
        <label>Permissions ${select("permissionMode", Object.keys(PERMISSIONS), (p) => PERMISSIONS[p], c.permissionMode)}</label>
        ${isBox(c) ? "" : `<label>Account ${accountSelectHtml(c)}</label>`}
      </div>
      ${check("worktree", c.worktree, `Separate git worktree per ${subject(c)}`)}
      <label>Instructions sent before the ${subject(c)}
        <textarea data-bind="instructions" rows="8">${esc(c.instructions)}</textarea></label>
      <p class="hint">Runs <code id="command">${esc(commandPreview(c))}</code></p>`,
  },
  reply: {
    tone: "slack",
    icon: "↩",
    app: "Slack",
    title: "Reply in the thread",
  },
  bug: {
    tone: "linear",
    icon: "⚑",
    app: "Linear",
    title: "If it reports a bug",
    fields: (c) => `<label>The session ${select("fix", Object.keys(FIXES), (f) => FIXES[f], c.fix)}</label>
      ${
        c.fix === "off"
          ? `<p class="hint">The session never changes code, and pinned rejects <code>pinned linear create</code>.</p>`
          : `<div class="grid">
               <label>Team ${input("team", c.team, 'list="linear-teams" placeholder="Engineering"')}</label>
               <label>Label ${input("label", c.label, 'list="linear-labels" placeholder="none"')}</label>
             </div>
             <p class="hint">To fix a bug, the session files one Linear issue in this team with a link to the thread, fixes the bug and opens a pull request.</p>`
      }`,
  },
  coding: moveStep("coding"),
  review: moveStep("review"),
  ask: {
    tone: "vercel",
    icon: "▲",
    app: "Vercel",
    title: "Ask a model",
    optional: true,
    on: (c) => !!c.ask,
    issues: (c) => {
      const ask = c.ask;
      if (!ask) return [];
      const questions = ask.questions ?? [];
      const model = ask.model.trim();
      const decision = suggestions.models.some((m) => m.id === model && m.kind === "decision");
      const bare = decision && questions.some((q) => !(q.choices ?? []).some((choice) => choice.trim()));
      const stray = questions.flatMap((q) =>
        (q.stopOn ?? [])
          .map((s) => s.trim())
          .filter(Boolean)
          .filter((s) => !(q.choices ?? []).some((choice) => choice.trim().toLowerCase() === s.toLowerCase()))
          .map((s) => `“${s}” is not a choice for ${q.name.trim() || "a question"}.`),
      );
      return [
        !settings.vercel && "Connect Vercel AI Gateway under Connectors.",
        !ask.model.trim() && "Name the model.",
        questions.some((q) => !q.name.trim()) && "Name each question.",
        questions.some((q) => !q.ask.trim()) && "Write what each question asks.",
        bare && `${model} is a decision model: give every question choices.`,
        ...stray,
      ].filter(Boolean);
    },
    fields: (c) => {
      const ask = c.ask;
      const rows = (ask?.questions ?? [])
        .map(
          (q, i) => `<div class="grid">
          <label>Name ${input(`ask.questions.${i}.name`, q.name, 'placeholder="kind" spellcheck="false"')}</label>
          <label>Question ${input(`ask.questions.${i}.ask`, q.ask, 'placeholder="What does it ask for?"')}</label>
        </div>
        <div class="grid">
          <label>Choices <input data-bind="ask.questions.${i}.choices" data-list="" value="${esc((q.choices ?? []).join(", "))}" placeholder="bug, question"></label>
          <label>Stop on <input data-bind="ask.questions.${i}.stopOn" data-list="" value="${esc((q.stopOn ?? []).join(", "))}" placeholder="none"></label>
        </div>
        <div class="actions start"><button class="secondary" data-action="remove-question" data-index="${i}">Remove</button></div>`,
        )
        .join("");
      return `<label>Model ${input("ask.model", ask?.model ?? "", 'list="vercel-models" placeholder="typesafe-ai/jev" spellcheck="false"')}</label>
        <label>Instructions
          <textarea data-bind="ask.instructions" rows="4">${esc(ask?.instructions ?? "")}</textarea></label>
        ${rows}
        <div class="actions start"><button class="secondary" data-action="add-question">Add question</button></div>`;
    },
  },
  decide: {
    tone: "vercel",
    icon: "▲",
    app: "Vercel",
    title: "Sort message",
    on: () => true,
    summary: (c) => {
      const names = (c.trigger?.decide?.categories ?? []).map((cat) => cat.name?.trim()).filter(Boolean);
      return names.length ? `Sort into ${orList(names)}` : "Name the categories";
    },
    issues: (c) => {
      const decide = c.trigger?.decide ?? {};
      return [
        !settings.vercel && "Connect Vercel AI Gateway under Connectors.",
        !(decide.model ?? "").trim() && "Name the decision model.",
        !(decide.categories ?? []).length && "Name the categories.",
      ].filter(Boolean);
    },
  },
  proof: {
    tone: "proof",
    icon: "▶",
    app: "Playwright",
    title: "Prove it works",
    optional: true,
    on: (c) => c.proof !== false,
    summary: () => "Video posted on the pull request",
  },
};

/** A connector's steps in run order, each with the event that leads into it. */
const flowOf = (c) => {
  const triggers = graphTriggers(c);
  if (triggers.length > 1) {
    const steps = triggers.map((t) => TRIGGERS[t.watch?.kind]?.step).filter(Boolean).map((step) => [step]);
    if (!steps.length) return [];
    if ((c.graph?.nodes ?? []).some((n) => nodeTypeOf(n) === "join")) steps.push(["join"]);
    steps.push(["agent", ""]);
    return steps;
  }
  // One workflow with a trigger this app doesn't know must not blank the whole page.
  const known = TRIGGERS[c.trigger?.kind];
  if (!known) return [];
  return [[known.step], ...known.steps(c)];
};

const routesTo = (c) =>
  settings.connectors.flatMap((r) =>
    r.trigger?.kind === "slack-message" && c.id ? (r.trigger.decide?.categories ?? []).filter((cat) => cat.workflow === c.id).map((cat) => ({ router: r.name, category: cat.name })) : [],
  );


const isOn = (c, id) => !STEPS[id]?.optional || !!STEPS[id]?.on?.(c);

const hubIdOf = (machine) => (machine === LOCAL ? account?.machine_id ?? "" : machine);
const localIdOf = (id) => (id && id === account?.machine_id ? LOCAL : id);
/** A connector's `machine` is a machine id, "" for any, or an object for a box per issue. */
const isBox = (c) => c.machine?.kind === BOX;
const runOnName = (c) => (isBox(c) ? `Upstash Box (${c.machine.size})` : c.machine ? machineName(localIdOf(c.machine)) : "any machine");

function folderMachine(c) {
  const preferred = isBox(c) ? "" : localIdOf(c.machine);
  if (preferred && machines.has(preferred)) return preferred;
  return machines.has(LOCAL) ? LOCAL : onlineMachines()[0];
}

function runOnHtml(c) {
  const known = [...machines.entries()].filter(([, m]) => !m.view.upstash_box).map(([id, m]) => [hubIdOf(id), `${machineName(id)}${m.view.online ? "" : " (offline)"}`]);
  if (c.machine && !isBox(c) && !known.some(([id]) => id === c.machine)) known.push([c.machine, "A removed machine"]);
  const labels = Object.fromEntries([["", "Any online machine"], ...known, [BOX, `A fresh Upstash Box per ${subject(c)}`]]);
  if (isBox(c)) {
    return `${select("machine", Object.keys(labels), (id) => labels[id], BOX)}
      <span class="hint">Each ${subject(c)} gets its own box. pinned deletes it 30 minutes after the session goes quiet, or when you close its tab, and after 4 hours at most.</span>`;
  }
  return `${select("machine", Object.keys(labels), (id) => labels[id], c.machine)}
    <span class="hint">${c.machine ? "Falls back to another online machine while this one is offline." : "Each run goes to whichever machine is online."}</span>`;
}

const connectorAccountName = (c) => !isBox(c) && c.account && accountName(folderMachine(c), c.account);

/** The Antigravity account that a session of the workflow runs on, `step`'s own session when one is
 * given; nothing when claude runs it. Its account is the step's, the workflow's or the folder's project's. */
function antigravityFor(c, step) {
  if (isBox(c)) return undefined;
  const machine = folderMachine(c);
  const folder = step?.folder?.trim() || c.folder?.trim();
  const id = step?.account?.trim() || c.account || machines.get(machine)?.projects?.find((p) => p.path === folder)?.account;
  const runs = id && accountOf(machine, id);
  return runs?.provider === "antigravity" ? runs : undefined;
}
function sessionModels(c, step) {
  const own = antigravityFor(c, step);
  return own ? (own.models ?? []).map((m) => m.slug) : MODELS;
}
/** Whether the account a session of the workflow runs on has `model`. Claude takes more than pinned
 * lists, and an Antigravity account that never signed in lists none. */
function hasModel(c, step, model) {
  const claudes = MODELS.includes(model) || model.startsWith("claude");
  if (antigravityFor(c, step)) return sessionModels(c, step).length ? sessionModels(c, step).includes(model) : !claudes;
  const others = (machines.get(folderMachine(c))?.accounts ?? []).filter((a) => a.provider === "antigravity");
  return claudes || !others.some((a) => a.models?.some((m) => m.slug === model));
}
/** Takes back the model that a session of the workflow can't run on its account. An empty one is the
 * workflow's for a step, which then names the first of its own where the workflow's won't run either. */
function fitModel(c, step) {
  const fits = (model) => !model || hasModel(c, step, model);
  if (!step) c.model = fits(c.model) ? c.model : "";
  else if (!fits(step.model || c.model)) step.model = fits(c.model) ? "" : sessionModels(c, step)[0] ?? "";
}
function fitModels(c) {
  fitModel(c);
  for (const step of c.graph?.nodes ?? []) if (graphNodeKind(step) === "session") fitModel(c, step);
  return c;
}
const defaultModelHint = (c, step) => (antigravityFor(c, step) ? "Antigravity's default" : "claude's default");

/** The accounts of the connector's machine that can run one. Its prompts rely on the hooks of Claude Code, which Codex has not. */
function accountSelectHtml(c) {
  const machine = folderMachine(c);
  const ids = ["", ...(machines.get(machine)?.accounts ?? []).filter((a) => HARNESS.has(a.provider)).map((a) => a.id)];
  if (c.account && !ids.includes(c.account)) ids.push(c.account);
  const label = (id) => (!id ? "Project's account" : accountOf(machine, id)?.name ?? `${id} (not on ${machineName(machine)})`);
  return select("account", ids, label, c.account);
}

const repoHint = (c) =>
  isBox(c)
    ? `The box clones ${c.repo.trim() ? `<code>${esc(c.repo.trim())}</code>` : "the repository"} into <code>~/pinned</code> and pushes${settings.github ? " with your GitHub token" : ""}.`
    : !c.repo.trim()
    ? "A machine without the folder can't run this session."
    : `A machine without ${c.folder.trim() ? "this folder" : "a clone"} clones <code>${esc(c.repo.trim())}</code> into <code>~/pinned</code>${settings.github ? " with your GitHub token" : ""}.`;


async function loadFolders(c) {
  const editing = view;
  const machine = folderMachine(c);
  suggestions.folders = [];
  suggestions.projects = [];
  try {
    suggestions.projects = await callOn(machine, { cmd: "list_projects" });
    suggestions.folders = suggestions.projects.map((p) => p.path);
  } catch {}
  fillList("folders", suggestions.folders);
  if (machine && !machines.get(machine)?.accounts) {
    await accountsOf(machine).catch(console.warn);
    if (view !== editing) return;
    if (!view.draft.id) fitModels(view.draft);
    if (page === "connectors") redraw();
  }
}

async function fillRepo() {
  const draft = view.draft;
  const folder = draft.folder.trim();
  let repo = null;
  try {
    repo = folder ? await callOn(folderMachine(draft), { cmd: "git_remote", path: folder }) : null;
  } catch {}
  if (view.draft !== draft || draft.folder.trim() !== folder) return;
  if (repo) draft.repo = repo;
  fitModels(draft);
  redraw();
}

function runnerLabel(id) {
  if (!id) return "this Mac";
  if (id === account?.machine_id) {
    const named = machines.get(LOCAL)?.hubView?.name;
    if (named) return named;
    if (copyStatus?.machine_name) return copyStatus.machine_name;
    return typeof machineName === "function" ? machineName(LOCAL) : "this Mac";
  }
  for (const [key, m] of machines) {
    if (key === id || m.hubView?.id === id || m.view?.id === id) return m.hubView?.name || m.view?.name || (typeof machineName === "function" ? machineName(key) : id);
  }
  return "another Mac";
}

function offlineNotice() {
  const copy = copyStatus;
  if (!copy?.copied) return "";
  if (copy.here && copy.runner === account.machine_id) {
    return `<div class="card" id="workflow-notice"><p>The hub is off. This Mac checks Linear and Slack and runs the workflows itself. It hands everything back when the hub returns.</p></div>`;
  }
  if (copy.gone_secs != null && copy.runner && copy.runner !== account.machine_id) {
    return `<div class="card" id="workflow-notice"><p>While the hub is off, workflows run on ${esc(runnerLabel(copy.runner))}. This Mac's sessions and settings work from its copy.</p></div>`;
  }
  if (copy.gone_secs == null && !copy.here) {
    return `<div class="card" id="workflow-notice"><p>This Mac can't reach the hub. Workflows keep running on the hub for your other machines. This Mac's sessions and settings work from its copy.</p></div>`;
  }
  return "";
}

function heldNotice() {
  const id = settings.workflows_held_for;
  if (!id) return "";
  const name = esc(runnerLabel(id));
  return `<div class="card" id="workflow-hold"><p>Workflows wait for ${name}, which ran them while the hub was off, to hand them back</p>
    <div class="actions"><button class="secondary" data-action="release-workflows">Run them on the hub now</button></div>
    <p class="hint">Anything ${name} started while the hub was off may start again.</p></div>`;
}

function runnerChoices() {
  const seen = new Set();
  const choices = [];
  const add = (id, name) => {
    if (!id || seen.has(id)) return;
    seen.add(id);
    choices.push([id, name]);
  };
  for (const [key, m] of machines) {
    if (m.view?.upstash_box) continue;
    const id = key === LOCAL ? account?.machine_id : m.hubView?.id || key;
    add(id, m.hubView?.name || m.view?.name || runnerLabel(id));
  }
  if (settings.offline_runner) add(settings.offline_runner, runnerLabel(settings.offline_runner));
  return choices;
}

function runnerPicker() {
  const choices = runnerChoices();
  if (!choices.length) return "";
  const current = settings.offline_runner ?? "";
  const placeholder = current ? "" : `<option value="" disabled selected>Choose a machine</option>`;
  const options = placeholder + choices.map(([id, name]) => `<option value="${esc(id)}"${id === current ? " selected" : ""}>${esc(name)}</option>`).join("");
  return `<div class="card" id="offline-runner"><label>Offline runner <select id="offline-runner-pick">${options}</select></label>
    <p class="hint">The machine that runs workflows when the hub is stopped.</p></div>`;
}

function workflowNotice() {
  if (typeof hub === "undefined" || !hub || !account) return "";
  if (hubUp()) return `${heldNotice()}${runnerPicker()}`;
  return offlineNotice();
}

/** Ready-made scheduled workflows. The folder is all that is left to choose. */
const WORKFLOW_TEMPLATES = [
  {
    id: "fix-ci",
    name: "Fix CI failures",
    pitch: "Finds yesterday's most common CI failure and opens a pull request with the fix.",
    cron: "0 8 * * *",
    instructions: `Fix the CI failure that hit this repository most yesterday, end to end, without waiting for me.

1. List yesterday's failed runs with gh run list --status failure --created <yesterday's date>, and read their logs with gh run view --log-failed. If nothing failed, say so and stop.
2. Group the failures by cause and pick the one behind the most runs. If an open pull request already fixes it, say so and stop.
3. Reproduce it, fix the root cause and run the project's existing tests and checks. Never skip, delete or loosen a test to make it pass.
4. Commit, push and open a pull request with gh pr create. Say which runs failed, what caused it and how the fix works.`,
  },
  {
    id: "triage-issues",
    name: "Triage new issues",
    pitch: "Reads each new GitHub issue, labels it and comments with what it found.",
    cron: "0 9 * * 1-5",
    instructions: `Triage this repository's new GitHub issues, without waiting for me.

1. List the open issues that have no label and no triage comment yet with gh issue list. If there are none, say so and stop.
2. Read each one and the code it touches. Decide whether it is a bug, a request or a question, how urgent it is, and whether another issue already covers it.
3. Add the labels that fit, only ones the repository already has. Then leave one short comment with what you found: a bug's cause and where it lives, the detail that is missing, or a link to the duplicate.

Never close an issue, and never edit, commit or push code.`,
  },
  {
    id: "docs-current",
    name: "Keep the docs current",
    pitch: "Checks the docs against the week's merged changes and opens a pull request with the corrections.",
    cron: "0 9 * * 3",
    instructions: `Bring this repository's documentation up to date with its code, end to end, without waiting for me.

1. List what merged in the last 7 days with gh pr list --state merged and git log. If an earlier documentation pull request of yours is still open, continue on its branch.
2. Check the README, the docs and their examples against those changes: commands, options, defaults, paths and names. If everything still matches, say so and stop.
3. Correct only what is wrong or missing, in each file's own voice and structure, and run the commands and examples you touch.
4. Commit, push and open a pull request with gh pr create. List each correction with the change behind it.`,
  },
  {
    id: "release-notes",
    name: "Weekly release notes",
    pitch: "Turns the week's merged pull requests into release notes, in a pull request.",
    cron: "0 16 * * 5",
    instructions: `Write this week's release notes for this repository, end to end, without waiting for me.

1. List the pull requests merged in the last 7 days with gh pr list --state merged, and read each one whose title does not explain it. If nothing merged, say so and stop.
2. Write for the people who use the product: what is new, what changed and what was fixed, one line each with its pull request number. Leave out internal work that changes nothing for them.
3. Add the notes to the changelog file the repository already has, in its format, or to a new CHANGELOG.md.
4. Commit, push and open a pull request with gh pr create, with the notes in its description. If this week's pull request is already open, update it instead.`,
  },
];

/** Whether every word of `query` starts a word of `text`, in any order. */
const matchesWords = (text, query) => {
  const words = (s) => s.toLowerCase().split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  return words(query).every((typed) => words(text).some((word) => word.startsWith(typed)));
};

/** The templates `query` finds, all of them without one, as cards that open a filled-in draft. */
function templateListHtml(query = "") {
  const cards = WORKFLOW_TEMPLATES.map((template) => ({ ...template, when: scheduleApi().describeCron(template.cron) }))
    .filter(({ name, pitch, when }) => matchesWords(`Suggestions ${name} ${pitch} ${when} schedule`, query))
    .map(
      ({ id, name, pitch, when }) => `<button class="template" data-action="use-template" data-template="${id}">
        ${iconHtml(STEPS["schedule-trigger"])}
        <span><b>${esc(name)}</b><span class="hint">${esc(pitch)}</span><span class="hint">${esc(when)}</span></span>
      </button>`,
    );
  return cards.length ? `<div class="template-list">${cards.join("")}</div>` : "";
}

function connectorsHtml() {
  if (view.name === "edit") return workflowEditorHtml();
  if (view.name === "pick") return triggerChoiceHtml();
  const intro = `<h2>Workflows</h2>
    <p class="hint">A workflow watches a connector and opens a Claude Code tab on its own when something happens, so the agent starts before you ask.</p>
    ${workflowNotice()}`;
  return `${intro}
    ${settings.connectors.map(cardHtml).join("")}
    <div class="workflow-list-actions">
      <button class="new-card" data-action="new-connector">＋ New workflow</button>
      <button class="new-card import-card" data-action="import-connector">Import workflow</button>
    </div>
    <p class="hint${checkedStale() ? " stale" : ""}" id="checked">${esc(checkedText())}</p>`;
}

function cardHtml(c, i) {
  const steps = flowOf(c).filter(([id]) => isOn(c, id));
  const run = runNowHtml(c);
  return `<div class="flow-card" data-index="${i}" data-on="${c.enabled}">
    <button class="open" data-action="edit-connector">
      <span class="chain">${steps.map(([id]) => iconHtml(STEPS[id])).join("<i></i>")}</span>
      <b>${esc(c.name)}</b>
      <span class="hint">${esc(sentence(c))}</span>
    </button>
    <button class="secondary export-flow" data-action="export-connector" title="Export basic workflow configuration">Export</button>
    ${run.button}
    ${switchHtml('data-toggle="enabled"', c.enabled)}
    ${run.outcome}
  </div>`;
}

/** Each workflow's last Run now, by id: `{ state: "running" }`, the `RunStarted` it answered
 * with `state: "started"`, or `{ state: "refused", error }`. Kept while the app runs. */
const runNow = new Map();

const hasSessionStep = (c) => (c?.graph?.nodes ?? []).some((n) => nodeTypeOf(n) === "session" || nodeTypeOf(n) === "talk");

/** Why a workflow has no session of its own to run now, or null when it has one. */
function runNowBlocked(c) {
  const triggers = graphTriggers(c);
  if (triggers.length > 1) {
    if (triggers.some((t) => !TRIGGERS[t.watch?.kind])) return "Repair its trigger first.";
    if ((c.trigger?.kind ?? triggers[0]?.watch?.kind) === "slack-message" && !hasSessionStep(c)) {
      return "It sorts Slack messages into other workflows and has no session of its own.";
    }
    return null;
  }
  if (c.trigger?.kind === "slack-message") return "It sorts Slack messages into other workflows and has no session of its own.";
  if (c.trigger?.kind === "called") return "It answers only the Slack threads another workflow hands it.";
  if (!TRIGGERS[c.trigger?.kind]) return "Repair its trigger first.";
  return null;
}

/** The card's Run now button and the line under it with how the last run went. */
function runNowHtml(c) {
  const blocked = runNowBlocked(c);
  const last = runNow.get(c.id);
  if (blocked) return { button: `<button class="secondary run-now" disabled title="${esc(blocked)}">Run now</button>`, outcome: "" };
  if (last?.state === "running") return { button: `<button class="secondary run-now" disabled aria-busy="true">Starting…</button>`, outcome: "" };
  const button = `<button class="secondary run-now" data-action="run-now" title="Start this workflow's session now, without waiting for its trigger">Run now</button>`;
  if (last?.state === "started") {
    const where = last.machine_name || machineName(last.machine);
    const open = `<button class="link" data-action="run-now-open" data-machine="${esc(last.machine)}" data-tab="${esc(last.tab)}">Open session</button>`;
    return { button, outcome: `<p class="run-now-outcome started" role="status">Started on ${esc(where)}. ${open}</p>` };
  }
  if (last?.state === "refused") return { button, outcome: `<p class="run-now-outcome refused" role="alert">Didn't start: ${esc(last.error)}</p>` };
  return { button, outcome: "" };
}

function who(c) {
  const agent = antigravityFor(c) ? "Antigravity" : "Claude";
  return c.ask ? `${c.ask.model.trim() || "a model"} classifies it, then ${agent}` : agent;
}

function shortWatchPhrase(watch) {
  const kind = watch?.kind;
  if (kind === "linear-label") return (watch.label ?? "").trim() ? `Label “${watch.label.trim()}”` : "Linear label";
  if (kind === "linear-status") {
    const from = (watch.from ?? "").trim();
    const to = (watch.to ?? "").trim();
    if (from && to) return `“${from}” → “${to}”`;
    if (to) return `“${to}”`;
    if (from) return `Leaves “${from}”`;
    return "Status change";
  }
  if (kind === "linear-assigned") return watch.to?.kind === "nobody" ? "Unassigned" : `Assigned to ${assignedTo(watch.to)}`;
  if (kind === "slack-mention") return (watch.channel ?? "").trim() ? `@mention in #${watch.channel.trim().replace(/^#/, "")}` : "Slack @mention";
  if (kind === "slack-message") return (watch.channel ?? "").trim() ? `#${watch.channel.trim().replace(/^#/, "")}` : "Slack message";
  if (kind === "observability") return "PostHog error";
  if (kind === "called") return "Called";
  if (kind === "manual") return "Manual";
  if (kind === "schedule") return scheduleApi().describeCron(cronText(watch));
  return kind ?? "Trigger";
}

function multiTriggerPhrase(c) {
  const triggers = graphTriggers(c);
  const joins = (c.graph?.nodes ?? []).filter((n) => nodeTypeOf(n) === "join");
  const edges = c.graph?.edges ?? [];
  const joinedIds = new Set();
  const clauses = [];
  for (const j of joins) {
    const members = [];
    for (const e of edges) {
      if (e.to !== j.id) continue;
      const t = triggers.find((n) => n.id === e.from);
      if (t && !members.includes(t)) {
        members.push(t);
        joinedIds.add(t.id);
      }
    }
    if (members.length) clauses.push({ and: members.map((t) => shortWatchPhrase(t.watch)) });
  }
  for (const t of triggers) {
    if (!joinedIds.has(t.id)) clauses.push({ single: shortWatchPhrase(t.watch) });
  }
  const wrap = clauses.length > 1;
  return clauses
    .map((item) => (item.and ? (wrap && item.and.length > 1 ? `(${item.and.join(" AND ")})` : item.and.join(" AND ")) : item.single))
    .join(" OR ");
}

function sentence(c) {
  const machine = (account || isBox(c)) && c.machine ? ` on ${isBox(c) ? "a fresh Upstash Box" : runOnName(c)}` : "";
  const as = connectorAccountName(c) ? ` with the ${connectorAccountName(c)} account` : "";
  const folder = isBox(c) ? folderName((c.repo ?? "").replace(/\.git$/, "")) : folderName(c.folder ?? "");
  const where = (folder ? ` in ${folder}${machine}` : machine) + as;
  const triggers = graphTriggers(c);
  if (triggers.length > 1) {
    if (triggers.some((t) => !TRIGGERS[t.watch?.kind])) return "Open this workflow to repair its trigger.";
    return `When ${multiTriggerPhrase(c)}, ${who(c)} runs${where}.`;
  }
  // An unknown trigger still gets a card, so the workflow can be opened and fixed.
  if (!TRIGGERS[c.trigger?.kind]) return "Open this workflow to repair its trigger.";
  const then = c.fix === "off" ? "answers in the thread" : "answers in the thread and fixes bugs";
  return TRIGGERS[c.trigger.kind].sentence(c, where, then);
}

function triggerChoiceHtml() {
  return `<div class="editor-bar"><button class="secondary" data-action="close-editor" title="Back to workflows">←</button><h2>New workflow</h2></div>
    <p class="hint">Pick what starts the agent. You set up the rest of the flow next.</p>
    <input type="search" id="trigger-search" aria-label="Search triggers" aria-controls="trigger-results" placeholder="Search triggers, such as “schedule” or “CI fail”" value="${esc(view.query ?? "")}" autocomplete="off" spellcheck="false">
    <div id="trigger-results">${triggerResultsHtml(view.query)}</div>`;
}

/** What the new-workflow page groups under each provider. */
const TRIGGER_GROUPS = {
  Schedule: ["schedule"],
  GitHub: ["github-issue", "github-pr"],
  Linear: ["linear-label", "linear-status", "linear-assigned"],
  Slack: ["slack-mention", "slack-message"],
  PostHog: ["observability"],
  Workflow: ["called", "manual"],
};

/** A kind's rows: one, or one per event for GitHub pull requests. `detail` is found by search and not shown. */
const triggerRows = (kind) =>
  kind === "github-pr"
    ? Object.entries(GITHUB_PR_EVENTS).map(([on, { event, name, label, short }]) => ({ kind, on, title: `Pull request › ${event}`, pitch: name, detail: `${label} ${short}` }))
    : [{ kind, title: TRIGGERS[kind].text, pitch: TRIGGERS[kind].pitch, detail: `${STEPS[TRIGGERS[kind].step].title} ${TRIGGERS[kind].terms ?? ""}` }];

function triggerRowHtml({ kind, on, title, pitch }) {
  const { needs, step } = TRIGGERS[kind];
  const connected = triggerReady(kind);
  return `<button class="template" data-action="${connected ? "pick-trigger" : "connect-for-trigger"}" data-kind="${kind}"${on ? ` data-on="${on}"` : ""}>
      ${iconHtml(STEPS[step])}
      <span><b>${esc(title)}</b><span class="hint">${esc(connected ? pitch : `Connect ${NEEDS[needs].name} under Connectors first.`)}</span></span>
    </button>`;
}

function triggerResultsHtml(query = "") {
  const section = (title, body) => (body ? `<section class="trigger-group"><h3>${title}</h3>${body}</section>` : "");
  const groups = Object.entries(TRIGGER_GROUPS).map(([provider, kinds]) =>
    section(
      provider,
      kinds
        .flatMap(triggerRows)
        .filter((row) => matchesWords(`${provider} ${row.title} ${row.pitch} ${row.detail}`, query))
        .map(triggerRowHtml)
        .join(""),
    ),
  );
  return section("Suggestions", templateListHtml(query)) + groups.join("") || `<p class="hint" role="status">No trigger matches “${esc(query.trim())}”.</p>`;
}

/** The join a trigger feeds, which makes it an AND with that join's other triggers. */
const joinOf = (c, id) => c.graph.edges.filter((e) => e.from === id).map((e) => c.graph.nodes.find((n) => n.id === e.to)).find((n) => n && graphNodeKind(n) === "join");

/** A piece of the setup sentence: a button that opens the panel of `node`, on `field` when it names one. */
const setupChip = (node, text, { field = "", missing = false } = {}) =>
  `<button type="button" class="setup-chip" data-action="open-setup" data-node="${esc(node)}" data-field="${esc(field)}"${missing ? " data-missing" : ""}>${esc(text)}</button>`;

function setupTriggerChips(c, node) {
  const { watch } = node;
  const summary = graphNodeSummary(node, c);
  if (watch?.kind === "manual") return setupChip(node.id, summary);
  if (watch?.kind !== "schedule") return setupChip(node.id, graphNodeUi(node, c).title) + (summary ? setupChip(node.id, summary) : "");
  const next = c.enabled && !scheduleProblem(watch) ? setupChip(node.id, `Next run ${nextRunTexts(watch, 1)[0]}${zoneNote(watch)}`, { field: "time" }) : "";
  return setupChip(node.id, summary, { field: "every", missing: !!scheduleProblem(watch) }) + next;
}

/** One row per trigger. Triggers of one join follow each other with "and", the others with "or". */
function setupTriggersHtml(c) {
  const together = new Map();
  for (const node of graphTriggers(c)) {
    const key = joinOf(c, node.id)?.id ?? node.id;
    together.set(key, [...(together.get(key) ?? []), node]);
  }
  const rows = [...together.values()].flatMap((nodes, group) =>
    nodes.map((node, i) => {
      const word = i ? "and" : group ? "or" : "";
      return `${word ? `<span>${word}</span>` : ""}${iconHtml(graphNodeUi(node, c))}${setupTriggerChips(c, node)}`;
    }),
  );
  const base = graphTriggers(c).find((n) => COMBINABLE_TRIGGERS.includes(n.watch?.kind));
  const add = base ? `<button type="button" class="setup-chip setup-add" data-action="add-trigger-or" data-node="${esc(base.id)}">＋ Add trigger</button>` : "";
  return rows.map((row, i) => `<div class="setup-row">${row}${i === rows.length - 1 ? add : ""}</div>`).join("");
}

/** Where and how the first session runs. A step's own field wins over the session defaults, so each chip opens the one in force. */
function setupSessionHtml(c) {
  if (!hasSessionStep(c)) return "";
  const at = c.graph.nodes.findIndex((n) => graphNodeKind(n) === "session");
  const step = c.graph.nodes[at];
  const ownOf = (key) => (step?.[key] ?? "").trim();
  const chip = (key, text, missing) => (ownOf(key) ? setupChip(step.id, text, { field: `graph.nodes.${at}.${key}` }) : setupChip("session", text, { field: key, missing }));
  const folder = isBox(c) ? "" : ownOf("folder") || c.folder.trim();
  const repo = folderName((ownOf("repo") || c.repo).trim().replace(/\.git$/, ""));
  const place = folder ? chip("folder", folderName(folder)) : repo ? chip("repo", repo) : chip(isBox(c) ? "repo" : "folder", isBox(c) ? "choose a repository" : "choose a folder", true);
  const machine = isBox(c) ? "a fresh Upstash Box" : c.machine ? runOnName(c) : "any online machine";
  const worktree = step?.worktree || c.worktree ? "a new worktree" : "the folder itself";
  const model = ownOf("model") || c.model.trim() || defaultModelHint(c, step);
  return `<div class="setup-row">
      ${account || isBox(c) ? `<span>on</span>${setupChip("session", machine, { field: "machine" })}` : ""}
      <span>in</span>${place}
      <span>using</span>${step ? setupChip(step.id, worktree, { field: `graph.nodes.${at}.worktree` }) : setupChip("session", worktree, { field: "worktree" })}
      <span>with</span>${chip("model", model)}${chip("effort", `${ownOf("effort") || c.effort} effort`)}
    </div>`;
}

/** The first thing that keeps the draft from being saved, as a button that opens its step. */
function setupMissingHtml(c) {
  const missing = new Map();
  for (const node of c.graph.nodes) for (const issue of graphNodeIssues(node, c)) if (!missing.has(issue)) missing.set(issue, node.id);
  if (!missing.size) return "";
  const [[issue, id]] = missing;
  return `<div class="setup-row"><button type="button" class="setup-missing" data-action="open-setup" data-node="${esc(id)}">${esc(issue)}</button>${missing.size > 1 ? `<span>and ${missing.size - 1} more</span>` : ""}</div>`;
}

/** The draft as a sentence above the map: what starts it, then where its session runs. */
const setupHtml = (c) => (c.graph?.nodes?.length ? setupTriggersHtml(c) + setupSessionHtml(c) + setupMissingHtml(c) : "");

const editorTabsHtml = () => `<nav class="editor-tabs" aria-label="Workflow">
    ${[["settings", "Settings"], ["runs", "Run history"]]
      .map(([tab, label]) => `<button type="button" data-action="editor-tab" data-tab="${tab}"${tab === (view.tab ?? "settings") ? ' aria-current="page"' : ""}>${label}</button>`)
      .join("")}
  </nav>`;

/** This workflow's runs. `view.runs` is null until the hub answers. */
function editorRunsHtml() {
  const { list, error } = view.runs;
  const body = error ? `<p class="error">${esc(error)}</p>` : !list ? `<p class="hint">Loading…</p>` : list.length ? list.map(workflowRunHtml).join("") : `<p class="hint">Its trigger has not started a run yet.</p>`;
  return `<div class="editor-runs"><p class="hint">What its triggers started, newest first. A session you start with Run now is not listed.</p>${body}</div>`;
}

async function loadEditorRuns() {
  const asked = (view.runs = { list: null, error: null });
  redraw();
  let answer;
  try {
    answer = { list: await connectorCall("workflow_runs", { workflow: view.draft.id }), error: null };
  } catch (e) {
    answer = { list: null, error: isOlderPinned(e) ? "Update pinned on the hub to see workflow runs." : String(e?.message ?? e) };
  }
  if (view.runs !== asked) return;
  view.runs = answer;
  if (view.tab === "runs" && settingsOpen() && page === "connectors") redraw();
}

function workflowEditorHtml() {
  const c = view.draft;
  return `<datalist id="linear-labels">${options(suggestions.labels)}</datalist>
    <datalist id="linear-columns">${options(suggestions.columns)}</datalist>
    <datalist id="linear-teams">${options(suggestions.teams)}</datalist>
    <datalist id="slack-channels">${options(suggestions.channels)}</datalist>
    <datalist id="models">${options(sessionModels(c))}</datalist>
    <datalist id="folders">${options(suggestions.folders)}</datalist>
    <datalist id="github-repos">${options(suggestions.repos)}</datalist>
    <datalist id="vercel-models">${vercelModelOptions(suggestions.models)}</datalist>
    <div class="editor-bar">
      <button class="secondary" data-action="close-editor" title="Back to workflows">←</button>
      ${input("name", c.name, 'class="title" placeholder="Workflow name"')}
      ${switchHtml('data-bind="enabled"', c.enabled)}
      <button class="secondary" data-action="export-connector" title="Export basic workflow configuration">Export</button>
      ${c.id ? `<button class="secondary danger" data-action="delete-connector">Delete</button>` : ""}
      <button class="primary" id="save-connector" data-action="save-connector" title="Save (⌘S)"></button>
    </div>
    ${c.id ? editorTabsHtml() : ""}
    ${view.tab === "runs" ? editorRunsHtml() : editorMapHtml(c)}`;
}

function editorMapHtml(c) {
  return `<div class="workflow-setup" id="workflow-setup">${setupHtml(c)}</div>
    <div class="editor">
      <div class="canvas-wrap">
        <div class="canvas"></div>
        <div class="canvas-zoom" role="toolbar" aria-label="Zoom">
          <button data-action="zoom-fit" title="Fit to view">${icon("maximize")}</button>
          <button data-action="zoom-in" title="Zoom in">${icon("zoom-in")}</button>
          <button data-action="zoom-out" title="Zoom out">${icon("zoom-out")}</button>
        </div>
      </div>
      <p class="error" id="editor-error"></p>
      ${panelHtml(c)}
    </div>`;
}

const TILE = 84;
const TEXT_W = 150;
const TEXT_H = 56;
const COL = 230;
const PAD = 48;
const STUB = 40;
const END = 24;
const MENU_W = 280;

const graphApi = () => globalThis.PinnedGraph;
const WATCH_STEP = {
  "linear-label": "linear-trigger",
  "linear-status": "linear-status-trigger",
  "linear-assigned": "linear-assigned-trigger",
  "slack-mention": "slack-trigger",
  "slack-message": "message-trigger",
  called: "called-trigger",
  observability: "observability-trigger",
  manual: "manual-trigger",
  "github-issue": "github-trigger",
  "github-pr": "github-pr-trigger",
  schedule: "schedule-trigger",
};
const LINEAR_TRIGGER = new Set(["linear-label", "linear-status", "linear-assigned"]);
const GITHUB_TRIGGER = new Set(["github-issue", "github-pr"]);
const startsOnAnyIssue = (watch) => watch?.kind === "github-issue" && watch.label !== null && !(watch.label ?? "").trim();

const graphNodeKind = (node) => node.type ?? node.kind;

function syncTriggerFromWatch(c, watch) {
  if (!watch) return;
  const next = graphApi()?.triggerFromWatch?.(watch);
  if (!next) return;
  if (next.kind === "slack-message") c.trigger = { ...next, decide: c.trigger?.decide ?? { model: "", instructions: "", categories: [], fallback: null } };
  else c.trigger = next;
}

const OLDER_HUB = "This workflow comes from an older hub; update the hub.";

/** A Slack channel id, which shows without the `#`. */
const SLACK_CHANNEL_ID = /^[CG][A-Z0-9]{8,}$/;
/** The channel a post-in-channel step names, read the way the backend reads it: no `#` in front. */
const postChannel = (node) => (node.channel ?? "").trim().replace(/^#+/, "");

/** What each node does, in its own words on the canvas picker and at the top of its panel. */
function graphNodeUi(node, c) {
  const type = graphNodeKind(node);
  const agent = antigravityFor(c, node) ? { tone: "", icon: icon("antigravity"), app: "Antigravity" } : { tone: "claude", icon: "✳", app: "Claude Code" };
  if (type === "trigger") return { ...(STEPS[WATCH_STEP[node.watch?.kind ?? "called"]] ?? STEPS["called-trigger"]), about: node.watch?.kind === "schedule" ? "Starts a run at the times you set." : "Starts the run when something happens." };
  if (type === "join") return { tone: "join", icon: "⋀", app: "Workflow", title: "Join", about: "Waits for every connected trigger to match before continuing." };
  if (type === "classify") return { tone: "vercel", icon: "▲", app: "Vercel AI Gateway", title: "Classify", about: "Asks a model about the trigger, then continues down the matching answer." };
  if (type === "switch") return { tone: "switch", icon: "⇉", app: "Workflow", title: "Switch", about: "Continues down the first case matching a value of the run, such as the outcome a session reported, or an earlier answer. Asks nothing itself." };
  if (type === "talk") return { ...agent, title: "Talk to the session", about: "Types text into the run's session, opening it first." };
  if (type === "session") return { ...agent, title: "Run a session", about: "Opens the run's session with this setup. Later session steps type into it." };
  if (type === "page") return { tone: "slack", icon: "@", app: "Slack", title: "Page a group", about: "Pings a Slack user group in the run's thread." };
  if (type === "reply") return { tone: "slack", icon: "↩", app: "Slack", title: "Reply in thread", about: "Posts text in the run's Slack thread, hub-side." };
  if (type === "post-in-channel") return { tone: "slack", icon: "#", app: "Slack", title: "Post in a channel", about: "Posts a new message in a Slack channel, whatever started the run." };
  if (type === "file-issue") return { tone: "linear", icon: "⚑", app: "Linear", title: "File an issue", about: "Files a Linear issue for the run's Slack thread, linking back to it." };
  if (type === "take-issue") return { tone: "linear", icon: "✓", app: "Linear", title: "Work an issue", about: "Works the thread on an existing Linear issue." };
  if (type === "move-column") return { tone: "linear", icon: "⇥", app: "Linear", title: "Move issue", about: "Moves the run's Linear issue to the named column." };
  if (type === "proof") return { tone: "proof", icon: "▶", app: "Playwright", title: "Proof video", about: "Requires a proof video on the pull request." };
  if (type === "convex-data") return CONVEX_STEP;
  if (type === "bunny-storage") return BUNNY_STEP;
  if (type === "stage-picked") return { ...STEPS.picked, title: "Stage picked", about: "Moves the issue to the picked column when the session opens." };
  if (type === "call") return { tone: "called", icon: "↳", app: "Workflow", title: "Call workflow", about: "Runs another workflow's map with this run's session." };
  if (type === "stop") return { tone: "", icon: "■", app: "", title: "Stop", about: "Ends this branch on purpose." };
  if (type === "approve") return { tone: "join", icon: "✋", app: "You", title: "Ask for approval", about: "Stops the run until a person approves or rejects it, or the time runs out." };
  return { tone: "", icon: "?", app: "", title: node.name ?? "Node" };
}

function graphNodeSummary(node, c) {
  const type = graphNodeKind(node);
  if (type === "trigger") {
    const step = WATCH_STEP[node.watch?.kind ?? "called"];
    return STEPS[step]?.summary?.(c, node.watch) ?? node.name;
  }
  if (type === "join") {
    const api = graphApi();
    const inputs = api?.joinInputs?.(c.graph, node.id) ?? [];
    if (inputs.length < 2) return "Connect 2+ triggers";
    const matchBy = node.matchBy?.kind ?? "auto";
    if (api?.isAllLinearJoin?.(c.graph, node.id) && matchBy === "auto") return "All match (same issue)";
    const mode = matchBy === "any-in-window" ? "any" : "auto";
    const mins = node.windowMinutes ?? 60;
    return `All match · ${mode} · ${mins}m`;
  }
  if (type === "classify") {
    const model = (node.model ?? "").trim();
    const names = (node.questions ?? []).map((q) => q.name?.trim()).filter(Boolean);
    if (!model) return "Name a model";
    const short = model.split("/").pop();
    return names.length ? `Ask ${short}: ${names.join(", ")}` : `Ask ${short}`;
  }
  if (type === "switch") {
    const question = (node.value ?? "").trim() || node.question?.trim();
    const equals = (node.cases ?? []).map((item) => item.equals?.trim()).filter(Boolean);
    if (!question) return "Pick a question";
    if (!equals.length) return `${question} continues`;
    return `${question} is ${equals.join(", ")}`;
  }
  if (type === "talk") return node.prompt?.trim() || "Session opens on the first talk";
  if (type === "session") return sessionNodeSummary(node, c);
  if (type === "page") return node.group?.trim() ? `@${node.group.trim().replace(/^@/, "")}` : "Name a group";
  if (type === "reply") {
    const text = (node.text ?? "").trim();
    return text ? `Post "${text.length > 40 ? `${text.slice(0, 40)}…"` : `${text}"`} in thread` : "Write the reply";
  }
  if (type === "post-in-channel") {
    const channel = postChannel(node);
    if (!channel) return "Name a channel";
    if (!(node.text ?? "").trim()) return "Write the message";
    return SLACK_CHANNEL_ID.test(channel) ? `Post in ${channel}` : `Post in #${channel}`;
  }
  if (type === "file-issue") {
    const title = (node.title ?? "").trim();
    const team = (node.team ?? "").trim();
    if (!title) return "Name the issue";
    return team ? `File "${title.length > 32 ? `${title.slice(0, 32)}…"` : `${title}"`} in ${team}` : `File "${title}"`;
  }
  if (type === "take-issue") return (node.issue ?? "").trim() ? `Work ${(node.issue ?? "").trim()}` : "The thread's filed issue";
  if (type === "move-column") return (node.column ?? "").trim() ? `Move to ${(node.column ?? "").trim()}` : "Name a column";
  if (type === "proof") return "Require proof video";
  if (type === "convex-data") return convexStepSummary(node);
  if (type === "bunny-storage") return bunnyStepSummary(node);
  if (type === "stage-picked") return c.columns.picked.trim() ? `Move to ${c.columns.picked.trim()}` : "Move to the picked column";
  if (type === "call") {
    const target = settings.connectors.find((k) => k.id === node.workflow);
    return target?.name ?? (node.workflow ? "Missing workflow" : "Pick a workflow");
  }
  if (type === "stop") return "Ends this branch";
  if (type === "approve") return approveSummary(node);
  return node.name ?? "";
}

/** "Waits 1 day for a yes", "Waits 90 min for a yes". */
function approveSummary(node) {
  const minutes = node.timeoutMinutes ?? 24 * 60;
  const span = minutes % (24 * 60) === 0 ? `${minutes / (24 * 60)} day${minutes === 24 * 60 ? "" : "s"}` : minutes % 60 === 0 ? `${minutes / 60} h` : `${minutes} min`;
  return `Waits ${span} for a yes`;
}

function legacyThreadStepsFor(c) {
  const api = graphApi();
  if (!c?.id || !api?.legacyThreadSteps) return null;
  const stored = (settings.connectors ?? []).find((k) => k.id === c.id);
  return stored?.graph ? api.legacyThreadSteps(stored.graph) : null;
}

/** Whether every path into `node` (or the workflow's triggers) provides a Slack thread. */
function slackRun(c, node) {
  if (node && legacyThreadStepsFor(c)?.has(`${node.id}\0${graphNodeKind(node)}`)) {
    return true;
  }
  const api = graphApi();
  if (node && c?.graph && api?.nodeCapabilities) {
    const caps = api.nodeCapabilities(c.graph, node.id);
    return caps.hasThread && !caps.lacksThread;
  }
  const watches = connectorWatches(c);
  return watches.length > 0 && watches.every((w) => !LINEAR_TRIGGER.has(w?.kind) && w?.kind !== "observability" && w?.kind !== "schedule" && !GITHUB_TRIGGER.has(w?.kind));
}
/** What a step that acts on the run's thread or issue says under an unjoined observability, GitHub or schedule trigger. */
function noSubject(c, node) {
  const api = graphApi();
  if (node && c?.graph && api?.nodeCapabilities) {
    if (!api.nodeCapabilities(c.graph, node.id).lacksSubject) return false;
    const source = api.missingSubjectSource?.(c.graph, node.id) ?? "an observability trigger";
    return `This step needs a Slack thread or a Linear issue, which ${source} does not give it.`;
  }
  const watches = connectorWatches(c);
  if (!watches.length) return false;
  if (watches.every((w) => w?.kind === "schedule")) return "This step needs a Slack thread or a Linear issue, which a schedule trigger does not give it.";
  if (watches.every((w) => w?.kind === "observability")) return "This step needs a Slack thread or a Linear issue, which an observability trigger does not give it.";
  if (watches.every((w) => w?.kind === "github-issue")) return "This step needs a Slack thread or a Linear issue, which a GitHub issue trigger does not give it.";
  if (watches.every((w) => w?.kind === "github-pr")) return "This step needs a Slack thread or a Linear issue, which a GitHub pull request trigger does not give it.";
  return false;
}
/** A session step's one-line summary: its prompt, or where and how it opens. Empty fields read
 * as the connector's own session settings, so the summary falls back to those. */
function sessionNodeSummary(node, c) {
  const first = (node.prompt ?? "").trim() || "Session opens here";
  const where = folderName(((node.folder ?? "").trim() || c.folder).replace(/\.git$/, "")) || "no folder";
  const model = (node.model ?? "").trim() || c.model.trim() || "default model";
  const effort = (node.effort ?? "").trim() || c.effort;
  const permission = PERMISSIONS[(node.permission ?? "").trim() || c.permissionMode] ?? "";
  return [first, where, model, effort, permission].filter(Boolean).join(" · ");
}
/** A session step needs somewhere to open: its own folder or repository, or the connector's. */
function sessionNodeIssues(node, c) {
  const folder = ((node.folder ?? "").trim() || c.folder.trim());
  const repo = ((node.repo ?? "").trim() || c.repo.trim());
  const watches = connectorWatches(c);
  // Any other trigger hands the session an issue, a thread or an error to work on.
  const idle = watches.length && watches.every((w) => w?.kind === "schedule") && ![node.prompt, node.instructions, c.instructions].some((text) => (text ?? "").trim());
  return [!folder && !repo && "Choose the folder or the repository the session opens in.", idle && "Write what the session does on each run."].filter(Boolean);
}

function graphNodeIssues(node, c) {
  const type = graphNodeKind(node);
  if (type === "trigger") {
    const issues = [...(STEPS[WATCH_STEP[node.watch?.kind ?? "called"]]?.issues?.(c, node.watch) ?? [])];
    if (graphTriggers(c).length > 1 && (node.watch?.kind === "called" || node.watch?.kind === "manual")) {
      issues.push("Cannot be combined with other triggers.");
    }
    return issues;
  }
  if (type === "join") {
    const problem = graphApi()?.joinProblem?.(c.graph, node);
    return problem ? [problem] : [];
  }
  if (type === "classify") {
    const pseudo = { ...c, ask: { model: node.model, instructions: node.instructions, questions: (node.questions ?? []).map((q) => ({ ...q, choices: (q.choices ?? []).map((ch) => ch.label ?? ch.id ?? ch) })) } };
    return STEPS.ask.issues(pseudo);
  }
  if (type === "switch") {
    const problem = graphApi()?.switchProblem(c.graph, node);
    return problem ? [problem] : [];
  }
  if (type === "talk") return [];
  if (type === "approve") return [graphApi()?.approveProblem?.(node), !(node.text ?? "").trim() && "Write what the person approves."].filter(Boolean);
  if (type === "session") return sessionNodeIssues(node, c);
  if (type === "page") return [noSubject(c, node) || (!slackRun(c, node) && "A page step needs a Slack thread on every path into it."), !node.group?.trim() && "Name the Slack user group to page."].filter(Boolean);
  if (type === "reply") return [noSubject(c, node) || (!slackRun(c, node) && "A reply step needs a Slack thread on every path into it."), !(node.text ?? "").trim() && "Write the reply text."].filter(Boolean);
  if (type === "post-in-channel") {
    const byHand = connectorWatches(c).every((w) => w?.kind === "manual");
    return [
      !hasSlack() && "Connect Slack under Connectors.",
      !postChannel(node) && "Name the channel to post in.",
      !(node.text ?? "").trim() && "Write the message.",
      byHand && "Run now opens only the first session, so this step would never post. Start the workflow from a schedule, Slack, Linear, GitHub or PostHog.",
    ].filter(Boolean);
  }
  if (type === "file-issue") return [noSubject(c, node) || (!slackRun(c, node) && "A file-issue step needs a Slack thread on every path into it."), !(node.team ?? "").trim() && "Name the Linear team.", !(node.title ?? "").trim() && "Name the issue title."].filter(Boolean);
  if (type === "take-issue") return [noSubject(c, node) || (!slackRun(c, node) && "A take-issue step needs a Slack thread on every path into it.")].filter(Boolean);
  if (type === "move-column") return [noSubject(c, node), !(node.column ?? "").trim() && "Name the column."].filter(Boolean);
  if (type === "stage-picked") return [noSubject(c, node)].filter(Boolean);
  if (type === "proof") return [];
  if (type === "convex-data") return convexStepIssues(node);
  if (type === "bunny-storage") return bunnyStepIssues(node);
  if (type === "call") {
    const target = settings.connectors.find((k) => k.id === node.workflow);
    return [!node.workflow && "Choose a workflow.", node.workflow && !target && "That workflow was deleted."].filter(Boolean);
  }
  return [];
}

function graphNodeIndex(id) {
  return view.draft.graph.nodes.findIndex((n) => n.id === id);
}

function boundGraphNode(path) {
  const match = /^graph\.nodes\.(\d+)\b/.exec(path);
  if (!match) return null;
  return view.draft.graph?.nodes?.[Number(match[1])] ?? null;
}

function keepSwitchQuestion(node) {
  const target = view.draft.graph.nodes.find((n) => n.id === node.classify && graphNodeKind(n) === "classify");
  const names = (target?.questions ?? []).map((q) => q.name).filter(Boolean);
  if (!names.includes(node.question)) node.question = names[0] ?? "";
}

function retargetCasePort(node, index, button) {
  const item = node.cases?.[index];
  const api = graphApi();
  if (!item || !api) return;
  const wired = view.draft.graph.edges.some((e) => e.from === node.id && e.port === item.id);
  if (!wired) {
    item.id = api.nextCaseId(node.cases.filter((_, i) => i !== index), item.equals);
    if (button) button.dataset.port = item.id;
  }
  if (button) button.textContent = `${item.equals.trim() || "This case"} ends here`;
}

function graphLayout(c) {
  const api = graphApi();
  const graph = c.graph;
  if (!graph?.nodes?.length) return null;
  const nodes = graph.nodes.map((node) => {
    const portList = api ? api.ports(node) : [{ id: "out", label: "" }];
    const portCount = portList.length || 1;
    const h = api?.nodeHeight(node) ?? (portCount > 2 ? Math.max(TILE, portCount * 28 + 16) : TILE);
    return { node, id: node.id, cx: TEXT_W / 2 + node.position[0], cy: node.position[1], h, ports: portCount, portList };
  });
  const top = Math.min(...nodes.map((n) => n.cy - n.h / 2));
  const left = Math.min(...nodes.map((n) => n.cx - TEXT_W / 2));
  const dx = PAD - left;
  const dy = PAD - top;
  for (const n of nodes) {
    n.cx += dx;
    n.cy += dy;
  }
  const byId = Object.fromEntries(nodes.map((n) => [n.id, n]));
  const edges = graph.edges
    .map((e, index) => ({
      ...e,
      index,
      from: byId[e.from],
      to: byId[e.to],
      portLabel: byId[e.from]?.portList?.find((p) => p.id === e.port)?.label,
      selected: view.selectedEdge === index,
    }))
    .filter((e) => e.from && e.to);
  const right = Math.max(...nodes.map((n) => n.cx + TEXT_W / 2));
  const bottom = Math.max(...nodes.map((n) => n.cy + n.h / 2 + TEXT_H));
  return { nodes, edges, width: right + PAD, height: bottom + PAD, graph };
}

function graphPickerHtml(c, anchor, flowWidth) {
  if (!view.graphPick) return "";
  const api = graphApi();
  const types = api?.PICKER_TYPES ?? ["talk", "stop"];
  const items = types
    .map((type) => {
      const ui = graphNodeUi({ type, watch: { kind: "called" } }, c);
      return `<button data-action="graph-pick-type" data-type="${type}">${iconHtml(ui)}<span class="pick-text"><b>${esc(ui.title)}</b>${ui.about ? `<small>${esc(ui.about)}</small>` : ""}</span></button>`;
    })
    .join("");
  // The menu lives inside the flow, so keep it off the panel: shift it left when the
  // anchor sits too close to the flow's right edge for the whole menu to fit.
  const x = Math.max(8, Math.min(anchor.x, (flowWidth ?? anchor.x + MENU_W + 8) - MENU_W - 8));
  return `<div class="add-menu graph-picker" style="width:${MENU_W}px;left:${x}px;top:${anchor.y}px">${items}</div>`;
}

function flowHtml(c) {
  const laid = graphLayout(c);
  if (!laid) {
    return `<div class="flow graph-flow" data-width="720" data-height="240" style="width:720px;height:240px">
      <p class="hint" style="position:absolute;left:${PAD}px;top:${PAD}px;max-width:420px">${OLDER_HUB}</p>
    </div>`;
  }
  const { nodes, edges, width, height, graph } = laid;
  const api = graphApi();
  const dangling = api
    ? graph.nodes.flatMap((node) =>
        api.ports(node).flatMap((port) => {
          if (graph.edges.some((e) => e.from === node.id && e.port === port.id)) return [];
          const box = nodes.find((n) => n.id === node.id);
          const y = portY(box, port.id);
          return [{ node, port: port.id, label: port.label, x: box.cx + TILE / 2 + STUB, y, laid: box }];
        }),
      )
    : [];
  const flowWidth = Math.max(width, ...dangling.map((d) => d.x + END), 0) + (dangling.length ? PAD : 0);
  const picker = view.graphPick ? graphPickerHtml(c, view.graphPick, flowWidth) : "";
  const boxes = api?.groups ? api.groups(graph).map((g) => `<div class="group" style="left:${g.left}px;top:${g.top}px;width:${g.right - g.left}px;height:${g.bottom - g.top}px"><span>${esc(g.name)}</span></div>`).join("") : "";
  return `<div class="flow graph-flow" data-width="${flowWidth}" data-height="${height}" style="width:${flowWidth}px;height:${height}px">
    ${boxes}
    ${nodes.map((n) => graphNodeHtml(c, n)).join("")}
    <svg class="edges" width="${flowWidth}" height="${height}" aria-hidden="true">
      <defs><marker id="flow-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path class="arrow" d="M0 1 9 5 0 9z"/></marker></defs>
      ${edges.map((edge) => graphEdgeSvg(edge)).join("")}
      ${dangling.map((d) => `<path d="M${d.laid.cx + TILE / 2} ${d.y}h${STUB}"/>`).join("")}
    </svg>
    ${edges.map((edge) => graphEdgeLabels(edge)).join("")}
    ${edges.map((edge) => graphEdgeAddButton(edge)).join("")}
    ${dangling.map((d) => graphDangleButton(d)).join("")}
    ${picker}
  </div>`;
}

function graphDangleButton({ node, port, x, y }) {
  return `<button class="end graph-port-add" data-action="graph-append" data-from="${esc(node.id)}" data-port="${esc(port)}" title="Add a step" style="left:${x}px;top:${y - END / 2}px">${icon("plus")}</button>`;
}

function graphEdgeAddButton(edge) {
  const [x1, y1, x2, y2] = graphEdgeEnds(edge);
  const x = (x1 + x2) / 2;
  const y = (y1 + y2) / 2;
  return `<button class="edge-add" data-action="graph-splice" data-edge="${edge.index}" title="Insert a step" style="left:${x - 12}px;top:${y - 12}px">${icon("plus")}</button>`;
}

const nodeAt = (n) => `left:${n.cx - TEXT_W / 2}px;top:${n.cy - n.h / 2}px`;

function graphNodeHtml(c, n) {
  const ui = graphNodeUi(n.node, c);
  const issues = graphNodeIssues(n.node, c);
  const open = view.open === n.id;
  const kind = graphNodeKind(n.node);
  const nodeClass = kind === "trigger" ? " trigger" : kind === "join" ? " join" : "";
  const portHandles = n.portList
    .map((port, portIndex) => {
      const y = (n.h * (portIndex + 0.5)) / n.ports;
      const x = (TEXT_W + TILE) / 2;
      return `<button type="button" class="port-handle" data-node="${esc(n.id)}" data-port="${esc(port.id)}" style="left:${x}px;top:${y}px;transform:translate(-50%,-50%)" title="${esc(port.label || port.id)}"></button>`;
    })
    .join("");
  return `<div class="step graph-node${open ? " open" : ""}" data-node="${esc(n.id)}" style="${nodeAt(n)}">
    ${portHandles}
    <button class="node${nodeClass}" data-action="graph-open-node" data-node="${esc(n.id)}" aria-expanded="${open}" title="${esc(`${ui.app}: ${ui.title}`)}" style="height:${n.h}px">
      ${iconHtml(ui)}${issues.length ? `<span class="warn" title="${esc(issues.join(" "))}">!</span>` : ""}
    </button>
    <span class="text"><b>${esc(n.node.name || ui.title)}</b><span class="summary">${esc(graphNodeSummary(n.node, c))}</span></span>
  </div>`;
}

function portY(laid, portId) {
  const portIndex = laid.portList.findIndex((p) => p.id === portId);
  const idx = portIndex < 0 ? 0 : portIndex;
  return laid.cy - laid.h / 2 + (laid.h * (idx + 0.5)) / laid.ports;
}

function graphEdgeEnds(edge) {
  const y1 = portY(edge.from, edge.port);
  return [edge.from.cx + TILE / 2, y1, edge.to.cx - TILE / 2, edge.to.cy];
}

function graphEdgeSvg(edge) {
  const [x1, y1, x2, y2] = graphEdgeEnds(edge);
  const bend = (x2 - x1) / 2;
  const cls = edge.selected ? "edge-selected" : "";
  return `<g class="edge-group${cls ? ` ${cls}` : ""}" data-edge="${edge.index}">
    <path class="edge-hit" data-action="graph-select-edge" data-edge="${edge.index}" d="M${x1} ${y1}C${x1 + bend} ${y1} ${x2 - bend} ${y2} ${x2 - 6} ${y2}"/>
    <path d="M${x1} ${y1}C${x1 + bend} ${y1} ${x2 - bend} ${y2} ${x2 - 6} ${y2}" marker-end="url(#flow-arrow)"/>
  </g>`;
}

function graphEdgeLabels(edge) {
  const [x1, y1, x2, y2] = graphEdgeEnds(edge);
  if (edge.portLabel) return `<span class="port-label" style="left:${x1 + 8}px;top:${y1}px">${esc(edge.portLabel)}</span>`;
  return "";
}

function classifyFields(node, c) {
  const i = graphNodeIndex(node.id);
  const base = `graph.nodes.${i}`;
  const rows = (node.questions ?? [])
    .map((q, qi) => {
      const choices = (q.choices ?? []).map((ch) => (typeof ch === "string" ? ch : ch.label ?? ch.id)).join(", ");
      return `<div class="grid">
          <label>Name ${input(`${base}.questions.${qi}.name`, q.name, 'placeholder="kind" spellcheck="false"')}</label>
          <label>Question ${input(`${base}.questions.${qi}.ask`, q.ask, "")}</label>
        </div>
        <label>Choices <input data-bind="${base}.questions.${qi}.choices" data-list="" value="${esc(choices)}" placeholder="bug, question"></label>
        <div class="actions start"><button class="secondary" data-action="graph-remove-question" data-index="${qi}">Remove question</button></div>`;
    })
    .join("");
  return `<label>Model ${input(`${base}.model`, node.model ?? "", 'list="vercel-models" spellcheck="false"')}</label>
    <label>Instructions<textarea data-bind="${base}.instructions" rows="3">${esc(node.instructions ?? "")}</textarea></label>
    ${rows}
    <div class="actions start"><button class="secondary" data-action="graph-add-question">Add question</button></div>
    <label>Branch on ${input(`${base}.branchOn`, node.branchOn ?? "", 'placeholder="kind" spellcheck="false"')}</label>
    <label>Gate ${select(`${base}.gate.kind`, ["direct", "decide"], (k) => (k === "decide" ? "Decide (thresholds)" : "Direct"), node.gate?.kind ?? "direct")}</label>
    ${
      node.gate?.kind === "decide"
        ? `<div class="grid">
        <label>Unsure below ${input(`${base}.gate.unsureBelow`, node.gate.unsureBelow ?? 0.6, 'type="number" step="0.01" min="0" max="1"')}</label>
        <label>Page at ${input(`${base}.gate.pageAt`, node.gate.pageAt ?? 0.85, 'type="number" step="0.01" min="0" max="1"')}</label>
      </div>`
        : ""
    }
    <label>Fallback ${select(`${base}.fallback.kind`, ["none", "extra", "existing"], (k) => k, node.fallback?.kind ?? "none")}</label>
    ${choiceEnders(node)}`;
}

function choiceLabels(question) {
  return (question?.choices ?? []).map((ch) => (typeof ch === "string" ? ch : ch.label ?? ch.id)).filter((label) => label != null && String(label) !== "");
}

function switchFields(node, c) {
  const i = graphNodeIndex(node.id);
  const base = `graph.nodes.${i}`;
  const classifies = (c.graph?.nodes ?? []).filter((n) => graphNodeKind(n) === "classify");
  const target = classifies.find((n) => n.id === node.classify);
  const questions = target?.questions ?? [];
  const names = questions.map((q) => q.name).filter(Boolean);
  const question = questions.find((q) => q.name === node.question);
  const labels = choiceLabels(question);
  const classifyIds = classifies.map((n) => n.id);
  const classifyValues = classifyIds.includes(node.classify) ? classifyIds : ["", ...classifyIds];
  const questionValues = names.includes(node.question) ? names : ["", ...names];
  const value = (node.value ?? "").trim();
  const valueField = `<label>Value of the run ${input(`${base}.value`, node.value ?? "", 'list="switch-values" placeholder="Empty reads a classify answer" spellcheck="false"')}<datalist id="switch-values">${options(["vars.outcome", "trigger.title", "trigger.text", "issue.identifier"])}</datalist></label>
    <p class="hint">vars.outcome is what a session step reports. Any name works under trigger., answers., issue. or vars.</p>`;
  const classifySelect = value
    ? ""
    : classifies.length
    ? `<label>Classify ${select(`${base}.classify`, classifyValues, (id) => classifies.find((n) => n.id === id)?.name || "Choose a classify", node.classify ?? "")}</label>`
    : `<p class="hint">Add a classify node first. A switch reads an answer that node already gave.</p>`;
  const questionSelect = value || !target
    ? ""
    : names.length
      ? `<label>Question ${select(`${base}.question`, questionValues, (name) => name || "Choose a question", node.question ?? "")}</label>`
      : `<p class="hint">That classify has no questions yet.</p>`;
  const cases = (node.cases ?? [])
    .map((item, ci) => {
      const listId = `switch-choices-${i}-${ci}`;
      const datalist = labels.length ? `<datalist id="${listId}">${labels.map((label) => `<option value="${esc(label)}"></option>`).join("")}</datalist>` : "";
      const shown = item.equals?.trim() || "This case";
      const listAttr = labels.length ? `list="${listId}" ` : "";
      return `<div class="category">
        <label>Equals ${input(`${base}.cases.${ci}.equals`, item.equals ?? "", `${listAttr}placeholder="no" spellcheck="false"`)}${datalist}</label>
        <div class="actions start">
          <button class="secondary" data-action="graph-end-choice" data-port="${esc(item.id)}">${esc(shown)} ends here</button>
          <button class="secondary" data-action="graph-remove-case" data-index="${ci}">Remove case</button>
        </div>
      </div>`;
    })
    .join("");
  return `${valueField}
    ${classifySelect}
    ${questionSelect}
    ${cases}
    <div class="actions start"><button class="secondary" data-action="graph-add-case">Add case</button></div>
    <p class="hint">The first case that matches, ignoring case, takes that port. Anything else, or no value, leaves through otherwise.</p>`;
}

function choiceEnders(node) {
  const api = graphApi();
  const skip = new Set([api?.FALLBACK ?? "fallback", api?.NOWHERE ?? "nowhere"]);
  const buttons = (api?.ports(node) ?? [])
    .filter((port) => port.label && !skip.has(port.id))
    .map((port) => `<button class="secondary" data-action="graph-end-choice" data-port="${esc(port.id)}">${esc(port.label)} ends here</button>`)
    .join("");
  return buttons ? `<div class="actions start">${buttons}</div>` : "";
}

function triggerAddPickerHtml() {
  const items = (view.triggerPick.mode === "or" ? COMBINABLE_TRIGGERS : JOINABLE_TRIGGERS).map((kind) => {
    const info = TRIGGERS[kind];
    const ready = triggerReady(kind);
    const hint = ready ? "" : ` <span class="hint">(Connect ${esc(NEEDS[info.needs]?.name ?? "")})</span>`;
    return `<button type="button" class="secondary trigger-pick-item" data-action="pick-add-trigger" data-kind="${esc(kind)}">${iconHtml(STEPS[info.step])}<span><b>${esc(info.text)}</b>${hint}</span></button>`;
  }).join("");
  return `<div class="trigger-add-picker">
    <p class="hint">Pick the trigger to add:</p>
    <div class="trigger-pick-list">${items}</div>
    <div class="actions start"><button type="button" class="secondary" data-action="cancel-add-trigger">Cancel</button></div>
  </div>`;
}

function combineTriggersHtml(node) {
  const kind = node.watch?.kind;
  if (kind === "called" || kind === "manual") return "";
  const picking = view.triggerPick?.nodeId === node.id && (view.triggerPick.mode === "and" || view.triggerPick.mode === "or");
  return `<div class="combine-triggers">
    <h2 class="looks-title">Combine triggers</h2>
    <div class="actions start">
      ${kind === "schedule" ? "" : `<button type="button" class="secondary" data-action="add-trigger-and" data-node="${esc(node.id)}">+ Require another trigger (AND)</button>`}
      <button type="button" class="secondary" data-action="add-trigger-or" data-node="${esc(node.id)}">+ Also trigger on (OR)</button>
    </div>
    ${picking ? triggerAddPickerHtml() : ""}
  </div>`;
}

function joinFields(node, c) {
  const api = graphApi();
  const i = graphNodeIndex(node.id);
  const base = `graph.nodes.${i}`;
  const inputs = api?.joinInputs?.(c.graph, node.id) ?? [];
  const allLinear = api?.isAllLinearJoin?.(c.graph, node.id) ?? false;
  const matchBy = node.matchBy?.kind ?? "auto";
  const autoLabel = allLinear ? "Same Linear issue" : "Same Linear issue key (when Linear is included)";
  const list = inputs.length
    ? `<ul class="join-trigger-list">${inputs
        .map(
          (t) =>
            `<li><button type="button" class="link" data-action="graph-open-node" data-node="${esc(t.id)}">${esc(t.name || graphNodeUi(t, c).title)}</button> <span class="hint">${esc(graphNodeSummary(t, c))}</span></li>`,
        )
        .join("")}</ul>`
    : `<p class="hint">Connect at least two triggers into this join.</p>`;
  const picking = view.triggerPick?.mode === "join" && view.triggerPick?.nodeId === node.id;
  const matchSelect = `<label>Match by ${select(`${base}.matchBy.kind`, ["auto", "any-in-window"], (k) => (k === "any-in-window" ? "Any arrival within window" : autoLabel), matchBy)}</label>`;
  const windowHtml =
    allLinear && matchBy === "auto"
      ? `<p class="hint">Runs when one Linear issue matches every trigger.</p>`
      : `<label>Window (minutes) ${input(`${base}.windowMinutes`, node.windowMinutes ?? 60, 'type="number" min="1" max="10080" step="1"')}</label>
      <p class="hint">How long the join waits for every connected trigger to arrive (1 to 10080 minutes).</p>`;
  return `<div class="join-inputs">
      <h2 class="looks-title">Connected triggers (${inputs.length})</h2>
      ${list}
      <div class="actions start"><button type="button" class="secondary" data-action="add-trigger-to-join" data-node="${esc(node.id)}">+ Add trigger to join</button></div>
      ${picking ? triggerAddPickerHtml() : ""}
    </div>
    ${matchSelect}
    ${windowHtml}`;
}

function sessionFields(c) {
  const watches = connectorWatches(c);
  if (watches.length && watches.every((w) => w?.kind === "observability")) return `${STEPS.agent.fields(c)}
    <h2 class="looks-title">File a Linear ticket</h2>${STEPS.ticket.fields(c)}`;
  if (watches.length && watches.every((w) => GITHUB_TRIGGER.has(w?.kind) || w?.kind === "schedule")) return `${STEPS.agent.fields(c)}
    <h2 class="looks-title">Proof video</h2>
    ${check("proof", c.proof !== false, "Require a proof video on the pull request")}
    <p class="meta">${esc(STEPS.proof.summary())}. The session does it through its tools; a proof step in the map requires it the same way.</p>`;
  return `${STEPS.agent.fields(c)}
    <h2 class="looks-title">If it reports a bug</h2>${STEPS.bug.fields(c)}
    <h2 class="looks-title">Issue columns</h2>
    ${STEPS.picked.fields(c)}${STEPS.coding.fields(c)}${STEPS.review.fields(c)}
    <h2 class="looks-title">Proof video</h2>
    ${check("proof", c.proof !== false, "Require a proof video on the pull request")}
    <p class="meta">${esc(STEPS.proof.summary())}. The session does it through its tools; a proof step in the map requires it the same way.</p>`;
}

/** The values a step's text fields can fill from the run, n8n's expressions read plainly. */
const TEMPLATE_HINT = `<p class="hint">Fill values from the run with {{trigger.text}}, {{trigger.title}}, {{trigger.url}}, {{answers.question}}, {{issue.identifier}} and {{issue.url}}. Unknown spans stay as written.</p>`;
const templateHint = (c) =>
  graphTriggers(c).length > 1
    ? `<p class="hint">Fill values from the run with {{trigger.text}}, {{trigger.title}}, {{trigger.url}}, {{triggers.&lt;name&gt;.text}}, {{answers.question}}, {{issue.identifier}} and {{issue.url}}. Unknown spans stay as written.</p>`
    : TEMPLATE_HINT;
function graphNodePanel(c) {
  if (view.open === "session") {
    const ui = graphNodeUi({ type: "session" }, c);
    return `<aside class="node-panel" aria-label="Session">
      <div class="node-panel-head">${iconHtml(ui)}<span class="text"><span class="app">${ui.app}</span><b>Session defaults</b></span>
        <button class="secondary close" data-action="close-step" title="Close (Esc)">✕</button></div>
      <div class="details"><p class="hint">New session steps copy these settings. Older apps run the workflow from here. Box and run-on stay here for every step.</p>${sessionFields(c)}</div>
    </aside>`;
  }
  const node = view.draft.graph?.nodes?.find((n) => n.id === view.open);
  if (!node) return "";
  const ui = graphNodeUi(node, c);
  const type = graphNodeKind(node);
  const hint = templateHint(c);
  let body = "";
  if (type === "trigger") {
    const i = graphNodeIndex(node.id);
    const multi = joinOf(c, node.id) ? "join" : graphTriggers(c).length > 1;
    const watch = node.watch ?? { kind: "called" };
    body = `${(STEPS[WATCH_STEP[watch.kind]] ?? STEPS["called-trigger"]).fields(c, watch, `graph.nodes.${i}.watch`, multi)}${combineTriggersHtml(node)}`;
  } else if (type === "join") body = joinFields(node, c);
  else if (type === "classify") body = classifyFields(node, c);
  else if (type === "switch") body = switchFields(node, c);
  else if (type === "talk") {
    const i = graphNodeIndex(node.id);
    body = `<label>Prompt<textarea data-bind="graph.nodes.${i}.prompt" rows="6">${esc(node.prompt ?? "")}</textarea></label>
      ${hint}
      <div class="actions start"><button class="secondary" data-action="graph-open-session">Session settings (folder, model, fix…)</button></div>`;
  } else if (type === "session") {
    const i = graphNodeIndex(node.id);
    const b = (field) => `graph.nodes.${i}.${field}`;
    body = `<label>Prompt<textarea data-bind="${b("prompt")}" rows="4" placeholder="What this step tells the session">${esc(node.prompt ?? "")}</textarea></label>${hint}
      <p class="hint">The first session step opens the session with this setup; later ones type into it. Empty fields inherit the session defaults below.</p>
      <label>Folder <span class="row">${input(b("folder"), node.folder ?? "", `placeholder="${esc(c.folder)}" spellcheck="false"`)}</span></label>
      <label>Repository ${input(b("repo"), node.repo ?? "", `placeholder="${esc(c.repo)}" spellcheck="false"`)}</label>
      <div class="grid">
        <label>Model ${input(b("model"), node.model ?? "", `list="step-models" placeholder="${esc(c.model.trim() || defaultModelHint(c, node))}"`)}<datalist id="step-models">${options(sessionModels(c, node))}</datalist></label>
        <label>Effort ${select(b("effort"), ["", ...EFFORTS], (v) => v || c.effort, node.effort ?? "")}</label>
        <label>Permissions ${select(b("permission"), ["", ...Object.keys(PERMISSIONS)], (v) => (v ? PERMISSIONS[v] : PERMISSIONS[c.permissionMode]), node.permission ?? "")}</label>
        <label>Account ${input(b("account"), node.account ?? "", `placeholder="Project's account" spellcheck="false"`)}</label>
      </div>
      ${check(b("worktree"), node.worktree, `Separate git worktree per ${subject(c)}`)}
      <label>Instructions sent before the ${subject(c)}
        <textarea data-bind="${b("instructions")}" rows="4" placeholder="${esc(c.instructions)}">${esc(node.instructions ?? "")}</textarea></label>
      <label>Outcomes it reports <input data-bind="${b("outcomes")}" data-list="" value="${esc((node.outcomes ?? []).join(", "))}" placeholder="done, blocked, needs-person" spellcheck="false"></label>
      <p class="hint">When it finishes, the session reports one of these as {{vars.outcome}}, and a switch on vars.outcome sends the run down its path: on to the next step, to an approval, or to a person.</p>
      ${(node.outcomes ?? []).some((o) => String(o).trim()) ? `<div class="actions start"><button class="secondary" data-action="graph-branch-outcomes">Branch on the outcome</button></div>` : ""}
      <div class="actions start"><button class="secondary" data-action="graph-open-session">Session defaults (box, run on…)</button></div>`;
  } else if (type === "approve") {
    const i = graphNodeIndex(node.id);
    body = `<label>What the person approves<textarea data-bind="graph.nodes.${i}.text" rows="4" placeholder="Merge the fix for {{trigger.title}}?">${esc(node.text ?? "")}</textarea></label>
      <label>Wait at most (minutes) ${input(`graph.nodes.${i}.timeoutMinutes`, node.timeoutMinutes ?? 24 * 60, 'type="number" min="1" max="10080" step="1"')}</label>
      ${hint}
      <p class="hint">The run stops here and asks you on Needs you, with a notification. Approve takes the approved port, Reject the rejected port, and no answer in time the expired port. A port with nothing wired ends the run there.</p>`;
  } else if (type === "page") {
    const i = graphNodeIndex(node.id);
    body = `<label>Group ${input(`graph.nodes.${i}.group`, node.group ?? "", 'placeholder="@oncall" spellcheck="false"')}</label>`;
  } else if (type === "reply") {
    const i = graphNodeIndex(node.id);
    body = `<label>Text<textarea data-bind="graph.nodes.${i}.text" rows="4" placeholder="What the workflow posts in the thread">${esc(node.text ?? "")}</textarea></label>
      ${hint}
      <p class="hint">Posts in the run's Slack thread, hub-side. If the session posts the same text, the second post is skipped, whichever runs first.</p>`;
  } else if (type === "post-in-channel") {
    const i = graphNodeIndex(node.id);
    body = `${slackBotSelect(c)}<label>Channel ${input(`graph.nodes.${i}.channel`, node.channel ?? "", 'list="slack-channels" placeholder="engg-chat" spellcheck="false"')}</label>
      <label>Message<textarea data-bind="graph.nodes.${i}.text" rows="4" placeholder="What the workflow posts in the channel">${esc(node.text ?? "")}</textarea></label>
      <p class="hint">Fill values from the run with {{trigger.title}}, {{trigger.url}}, {{trigger.text}}, {{answers.&lt;question&gt;}}, {{issue.url}} and {{vars.&lt;name&gt;}}. A session sets a variable with <code>pinned run set name "value"</code>, and {{vars.name}} then holds that value. The step posts nothing when a value is empty or missing, and the run fails and says which.</p>
      <p class="hint">Invite the bot to the channel with <code>/invite @your-bot</code>, or it cannot post there. A filled value never mentions anyone: only what you type in this step can.</p>`;
  } else if (type === "file-issue") {
    const i = graphNodeIndex(node.id);
    const b = (field) => `graph.nodes.${i}.${field}`;
    body = `<div class="grid">
        <label>Team ${input(b("team"), node.team ?? "", 'list="linear-teams" placeholder="Engineering"')}</label>
        <label>Label ${input(b("label"), node.label ?? "", 'list="linear-labels" placeholder="none"')}</label>
      </div>
      <label>Assignee ${input(b("assignee"), node.assignee ?? "", 'placeholder="Nobody" spellcheck="false"')}</label>
      <label>Title ${input(b("title"), node.title ?? "", 'placeholder="What broke" spellcheck="false"')}</label>
      <label>Description<textarea data-bind="${b("description")}" rows="4" placeholder="Links back to the thread on its own">${esc(node.description ?? "")}</textarea></label>
      <p class="hint">Files a Linear issue for the run's Slack thread. An issue the thread already filed is answered, never filed twice.</p>${hint}`;
  } else if (type === "take-issue") {
    const i = graphNodeIndex(node.id);
    body = `<label>Issue ${input(`graph.nodes.${i}.issue`, node.issue ?? "", 'placeholder="Filed issue" spellcheck="false"')}</label>
      <p class="hint">Works the thread on an existing issue. Empty takes the issue the thread already filed.</p>${hint}`;
  } else if (type === "move-column") {
    const i = graphNodeIndex(node.id);
    body = `<label>Column ${input(`graph.nodes.${i}.column`, node.column ?? "", 'list="linear-columns" placeholder="In Dev"')}</label>
      <p class="hint">Moves the run's Linear issue to the named column.</p>`;
  } else if (type === "proof") {
    body = `<p class="hint">Requires a proof video on the pull request, like the connector's proof flag. The session drives the change in a Playwright script, records a video and posts it as a comment on the pull request. The video is uploaded to the repository's <code>pinned-evidence</code> prerelease and the comment links it, so it opens or downloads instead of playing inline: GitHub has no API for inline video. Nothing is committed to the repository.</p>`;
  } else if (type === "convex-data") {
    body = convexStepPanel(node);
  } else if (type === "bunny-storage") {
    body = bunnyStepPanel(node);
  } else if (type === "call") {
    const i = graphNodeIndex(node.id);
    const targets = settings.connectors.filter((k) => k.id !== c.id);
    body = `<label>Workflow ${select(`graph.nodes.${i}.workflow`, ["", ...targets.map((k) => k.id)], (id) => targets.find((k) => k.id === id)?.name ?? id, node.workflow ?? "")}</label>`;
  } else if (type === "stage-picked") body = `<p class="hint">Moves the Linear issue to the connector's picked column when the session opens.</p>`;
  const removable = type !== "trigger" || graphTriggers(c).length > 1;
  const at = view.draft.graph?.nodes?.findIndex((n) => n.id === view.open) ?? -1;
  const groupRow = at < 0 ? "" : `<label>Group ${input(`graph.nodes.${at}.group_name`, view.draft.graph.nodes[at].group_name ?? "", `list="node-groups" placeholder="Triage" spellcheck="false"`)}<datalist id="node-groups">${options([...new Set(view.draft.graph.nodes.map((n) => (n.group_name ?? "").trim()).filter(Boolean))])}</datalist></label>
    <p class="meta">Draws a titled box around the steps in this group.</p>`;
  return `<aside class="node-panel" aria-label="${esc(ui.title)}">
    <div class="node-panel-head">${iconHtml(ui)}<span class="text"><span class="app">${ui.app}</span><b>${esc(node.name || ui.title)}</b></span>
      <button class="secondary close" data-action="close-step" title="Close (Esc)">✕</button></div>
    <div class="details">${ui.about ? `<p class="hint">${esc(ui.about)}</p>` : ""}${body}${groupRow}${removable ? `<div class="actions start"><button class="secondary danger" data-action="graph-delete-node">Delete node</button></div>` : ""}</div>
  </aside>`;
}

function panelHtml(c) {
  if (view.name !== "edit") return "";
  return graphNodePanel(c);
}

function applyGraphPick(type) {
  const api = graphApi();
  if (!api || !view.graphPick) return;
  const upstreamId = view.graphPick.mode === "splice" ? view.draft.graph.edges[view.graphPick.edgeIndex]?.from : view.graphPick.from;
  const fresh = api.newNode(type, view.draft.graph, upstreamId);
  if (fresh.type === "session") {
    // A new session step starts as a copy of the connector's own setup, so it runs
    // standalone and stays readable once the defaults change.
    const c = view.draft;
    Object.assign(fresh, { folder: c.folder ?? "", repo: c.repo ?? "", model: c.model ?? "", effort: c.effort ?? "", permission: c.permissionMode ?? "", account: c.account ?? "", worktree: !!c.worktree, instructions: c.instructions ?? "" });
  }
  if (fresh.type === "convex-data") fresh.connection = convexDefaultConnection(view.draft);
  if (view.graphPick.mode === "splice") {
    const edge = view.draft.graph.edges[view.graphPick.edgeIndex];
    view.draft.graph = api.splice(view.draft.graph, edge, fresh);
  } else {
    view.draft.graph = api.append(view.draft.graph, view.graphPick.from, view.graphPick.port, fresh);
  }
  view.graphPick = null;
  view.open = fresh.id;
  redraw();
}

function syncLegacyFromGraph(c) {
  const trigger = c.graph?.nodes?.find((n) => graphNodeKind(n) === "trigger");
  if (trigger?.watch) syncTriggerFromWatch(c, trigger.watch);
}

function syncWatchFromTrigger(c) {
  const trigger = c.graph?.nodes?.find((n) => graphNodeKind(n) === "trigger");
  const api = graphApi();
  if (trigger && api?.watchOf) trigger.watch = api.watchOf(c.trigger);
}

const READABLE_ZOOM = 0.75;
const MIN_ZOOM = 0.5;
const MAX_ZOOM = 1.5;

function fitZoom(floor) {
  const canvas = settingsPage.querySelector(".canvas");
  const flow = canvas.firstElementChild;
  return Math.max(floor, Math.min(1, canvas.clientWidth / flow.dataset.width, canvas.clientHeight / flow.dataset.height));
}

function applyZoom() {
  const canvas = settingsPage.querySelector(".canvas");
  const flow = canvas?.firstElementChild;
  if (!flow) return;
  const zoom = view.zoom ?? fitZoom(READABLE_ZOOM);
  flow.style.zoom = zoom;
  if (view.pan) [canvas.scrollLeft, canvas.scrollTop] = view.pan;
  settingsPage.querySelector('[data-action="zoom-in"]').disabled = zoom >= MAX_ZOOM;
  settingsPage.querySelector('[data-action="zoom-out"]').disabled = zoom <= MIN_ZOOM;
}

function zoomAround(zoom, at) {
  const canvas = settingsPage.querySelector(".canvas");
  const flow = canvas.firstElementChild;
  const box = canvas.getBoundingClientRect();
  const [x, y] = at ?? [box.left + canvas.clientWidth / 2, box.top + canvas.clientHeight / 2];
  const was = flow.getBoundingClientRect();
  const scale = Number(flow.style.zoom) || 1;
  view.zoom = Math.round(Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, zoom)) * 100) / 100;
  view.pan = null;
  applyZoom();
  const now = flow.getBoundingClientRect();
  canvas.scrollLeft += now.left + ((x - was.left) / scale) * view.zoom - x;
  canvas.scrollTop += now.top + ((y - was.top) / scale) * view.zoom - y;
  view.pan = [canvas.scrollLeft, canvas.scrollTop];
}

const zoomNow = () => Number(settingsPage.querySelector(".flow").style.zoom);

const changed = () => JSON.stringify(view.draft) !== view.original;

function refresh() {
  const c = view.draft;
  if (view.tab !== "runs") refreshMap(c);

  const save = document.getElementById("save-connector");
  save.disabled = !!c.id && !changed();
  save.textContent = !c.id ? "Create" : changed() ? "Save" : "Saved";
}

function refreshMap(c) {
  settingsPage.querySelector(".canvas").innerHTML = flowHtml(c);
  applyZoom();
  document.getElementById("workflow-setup").innerHTML = setupHtml(c);
  const command = document.getElementById("command");
  if (command) command.textContent = commandPreview(c);
  const repo = document.getElementById("repo");
  if (repo) repo.innerHTML = repoHint(c);
  const emptyLabelHint = settingsPage.querySelector("[data-empty-label-hint]");
  if (emptyLabelHint) emptyLabelHint.hidden = !startsOnAnyIssue(graphTriggers(c).find((n) => n.id === view.open)?.watch ?? c.trigger);

  const nextRuns = document.getElementById("schedule-next");
  const watch = openWatch();
  if (nextRuns && watch?.kind === "schedule") {
    const text = scheduleNextText(watch);
    // A live region written again with the same words would be read out again.
    if (nextRuns.textContent !== text) nextRuns.textContent = text;
    nextRuns.className = scheduleProblem(watch) ? "error" : "";
  }
}

function redraw() {
  // The hub's settings push redraws the new-workflow page, which must not interrupt a search.
  const typing = document.activeElement?.id === "trigger-search" ? document.activeElement.selectionStart : null;
  settingsPage.dataset.view = view.name;
  settingsPage.innerHTML = readOnlyWithoutHub("Workflows", connectorsHtml());
  if (typing !== null) {
    const search = document.getElementById("trigger-search");
    search?.focus();
    search?.setSelectionRange(typing, typing);
  }
  if (view.name === "edit" && settingsPage.querySelector(".editor-bar")) refresh();
}

function edit(index, draft = clone(settings.connectors[index]), open = null) {
  const trigger = draft.graph?.nodes?.find((n) => graphNodeKind(n) === "trigger");
  if (trigger?.watch) syncTriggerFromWatch(draft, trigger.watch);
  const first = draft.graph?.nodes?.[0]?.id ?? null;
  view = { name: "edit", index, draft, original: JSON.stringify(draft), open: open ?? first, zoom: null, pan: null, menu: false, graphPick: null, triggerPick: null, selectedEdge: null, connectFrom: null, drag: null };
  if (slackBots().length > 1) loadSlackChannels(draft.slackBot ?? "");
  loadFolders(draft);
}

/** Opens the editor on an unsaved draft, on its trigger. */
function openDraft(draft) {
  if (graphApi()) draft.graph = graphApi().startingGraph(draft);
  edit(-1, draft);
  showStep(draft.graph.nodes[0]?.id, true);
}

/** A fresh connector of `kind`, filled with the defaults that make it work once a folder is chosen.
 * `was` holds what the trigger starts with. */
function blank(kind, was) {
  const machine = active ? hubIdOf(active.machine) : "";
  const { trigger, defaults } = TRIGGERS[kind];
  const c = {
    id: "",
    account: "",
    enabled: true,
    trigger: trigger(was),
    folder: active?.view.cwd ?? "",
    machine,
    repo: "",
    model: "opus",
    effort: "high",
    permissionMode: "auto",
    proof: true,
    team: "",
    label: "",
    fix: "off",
    worktree: false,
    columns: { picked: "", coding: "", review: "" },
    ...clone(defaults ?? {}),
  };
  return fitModels({ ...c, name: defaultName(c), instructions: defaultText(c) });
}

function commandPreview(c) {
  const own = connectorAccountName(c) && c.account !== DEFAULT_ACCOUNT;
  const parts = [antigravityFor(c) ? "antigravity" : own ? `CLAUDE_CONFIG_DIR=<${connectorAccountName(c)}'s home> claude` : "claude"];
  if (c.model) parts.push(`--model ${c.model}`);
  parts.push(`--effort ${c.effort}`, `--permission-mode ${c.permissionMode}`);
  if (c.worktree) parts.push(`--worktree=<${subject(c)}>`);
  return [...parts, `"<instructions + ${subject(c)}>"`].join(" ");
}

function checkedText() {
  const checked = settings.checked;
  if (!checked) return "Not checked yet. Connectors are checked every minute.";
  const at = new Date(checked.at).toLocaleTimeString(APP_LOCALE);
  const age = checkedStale() ? ` (${Math.floor((Date.now() - new Date(checked.at).getTime()) / 60000)} min ago)` : "";
  // A run that waits for a machine with memory free is not a failure: a later check starts it.
  if (checked.error && /^a session in .* waits for free memory: /.test(checked.error)) return `Last checked at ${at}${age}. ${checked.error[0].toUpperCase()}${checked.error.slice(1)}.`;
  return checked.error ? `Last check at ${at}${age} failed: ${checked.error}` : `Last checked at ${at}${age}. Connectors are checked every minute.`;
}

/** True when the last check is over three minutes old, so the line shows its age and reads as a warning. */
const checkedStale = () => !!settings.checked && Date.now() - new Date(settings.checked.at).getTime() > 3 * 60000;

/** Writes the checked line in place. Only this line changes: a form being edited is never rebuilt. */
function paintChecked() {
  const line = document.getElementById("checked");
  if (!line) return;
  line.textContent = checkedText();
  line.classList.toggle("stale", checkedStale());
}

/** While the settings page stays open, the checked line follows the hub's check: one fetch a minute, and
 * one at once when the window shows again (`visibleInterval`). */
async function refreshChecked() {
  if (!settingsOpen() || page !== "connectors") return;
  const sentAt = settingsGen;
  let latest;
  try {
    latest = await connectorCall("get_settings");
  } catch (e) {
    return console.warn("get_settings", e);
  }
  // A push or a save landed while this was in flight, so what it read may be older than what is shown.
  if (settingsGen !== sentAt) return;
  onHubSettings(latest);
}
visibleInterval(refreshChecked, 60000);

const trimmed = (s) => (s ?? "").trim();

function tidyAssignee(to) {
  if (to?.kind === "anyone" || to?.kind === "nobody") return { kind: to.kind };
  if (to?.kind === "user") return { kind: "user", id: trimmed(to.id), name: trimmed(to.name) };
  return { kind: "me" };
}

/** Null is a name an imported file leaves out, which `STEPS` asks for before a save. */
const tidyTriggerName = (name) => (name === null ? null : trimmed(name));

function tidyTrigger(trigger) {
  const { kind, label, channel, repo, decide, apps } = trigger ?? {};
  const out = { kind };
  if (label !== undefined) out.label = GITHUB_TRIGGER.has(kind) ? tidyTriggerName(label) : trimmed(label);
  if (channel !== undefined) out.channel = trimmed(channel);
  if (repo !== undefined) out.repo = GITHUB_TRIGGER.has(kind) ? tidyTriggerName(repo) : trimmed(repo);
  if (kind === "slack-message" && apps) out.apps = true;
  if (kind === "github-issue") {
    out.repo = tidyTriggerName(repo);
    out.label = tidyTriggerName(label);
  }
  if (kind === "github-pr") {
    const on = trigger.on || "opened";
    out.on = on;
    out.repo = tidyTriggerName(repo);
    out.base = tidyTriggerName(trigger.base);
    out.label = tidyTriggerName(label);
    if (trigger.drafts && on !== "merged") out.drafts = true;
    if (trigger.forks) out.forks = true;
  }
  if (kind === "schedule" && trigger?.schedule?.kind === "cron") {
    out.schedule = { kind: "cron", expr: trimmed(trigger.schedule.expr) };
    out.tz = trimmed(trigger.tz);
  }
  if (kind === "observability") {
    out.source = { kind: trigger.source?.kind ?? "posthog" };
    // With a choice of projects, the default is saved by its id, so removing it never moves the workflow.
    const project = trimmed(trigger.source?.project) || (posthogProjects().length > 1 ? posthogProjects()[0].project : "");
    if (trigger.source?.project === null) out.source.project = null;
    else if (project) out.source.project = project;
  }
  if (decide) {
    out.decide = {
      model: trimmed(decide.model),
      instructions: trimmed(decide.instructions),
      categories: decide.categories.map((cat) => ({
        name: trimmed(cat.name),
        description: trimmed(cat.description),
        workflow: cat.workflow || null,
        mention: trimmed(cat.mention).replace(/^@/, "") || null,
      })),
      fallback: decide.fallback || null,
    };
  }
  if (kind === "linear-status" || kind === "linear-assigned") {
    out.scope = { team: tidyTriggerName(trigger.scope?.team), project: tidyTriggerName(trigger.scope?.project) };
    out.by = trigger.by || "anyone";
  }
  if (kind === "linear-status") {
    out.from = tidyTriggerName(trigger.from);
    out.to = tidyTriggerName(trigger.to);
  }
  if (kind === "linear-assigned") out.to = tidyAssignee(trigger.to);
  return out;
}

function tidyWatch(watch) {
  const out = tidyTrigger(watch);
  if (out.kind === "slack-message") delete out.decide;
  return out;
}

/** The draft with its typed names trimmed, as the backend matches them. */
function tidy(c) {
  const t = trimmed;
  const list = (values) => (values ?? []).map(t).filter(Boolean);
  const out = {
    ...c,
    name: t(c.name),
    folder: t(c.folder),
    repo: t(c.repo),
    model: t(c.model),
    account: t(c.account),
    team: t(c.team),
    label: t(c.label),
    trigger: tidyTrigger(c.trigger),
    columns: Object.fromEntries(Object.entries(c.columns).map(([stage, column]) => [stage, t(column)])),
  };
  if (c.ask) {
    out.ask = {
      model: t(c.ask.model),
      instructions: t(c.ask.instructions),
      questions: (c.ask.questions ?? []).map((q) => ({ name: t(q.name), ask: t(q.ask), choices: list(q.choices), stopOn: list(q.stopOn) })),
    };
  } else delete out.ask;
  if (c.graph) {
    const graph = clone(c.graph);
    const triggers = (graph.nodes ?? []).filter((n) => graphNodeKind(n) === "trigger");
    const api = graphApi();
    if (triggers.length === 1 && api?.watchOf) {
      const legacyWatch = api.watchOf(c.trigger);
      const nodeWatch = api.watchOf(triggers[0].watch);
      if (JSON.stringify(legacyWatch) !== JSON.stringify(nodeWatch)) {
        triggers[0].watch = api.watchOf(out.trigger);
      }
    }
    for (const node of graph.nodes ?? []) {
      const type = graphNodeKind(node);
      if (type === "trigger" && node.watch) node.watch = tidyWatch(node.watch);
      if (type === "join") {
        node.matchBy = { kind: node.matchBy?.kind === "any-in-window" ? "any-in-window" : "auto" };
        if (typeof node.windowMinutes === "string") {
          node.windowMinutes = node.windowMinutes.trim() === "" ? Number.NaN : Number(node.windowMinutes);
        }
      }
      if (type === "approve" && typeof node.timeoutMinutes === "string") {
        node.timeoutMinutes = node.timeoutMinutes.trim() === "" ? Number.NaN : Number(node.timeoutMinutes);
      }
      if (type === "bunny-storage" && node.mode === "off") {
        node.zone = node.zone ?? "";
        node.prefix = node.prefix ?? "";
      }
    }
    out.graph = graph;
    if (triggers[0]?.watch) {
      syncTriggerFromWatch(out, triggers[0].watch);
      out.trigger = tidyTrigger(out.trigger);
    }
  }
  return out;
}

const defaultText = (c) => TRIGGERS[c.trigger?.kind]?.instructions?.(c) ?? "";
const defaultName = (c) => (c.trigger?.kind === "github-pr" ? githubPrEvent(c.trigger).name : TRIGGERS[c.trigger?.kind]?.name);

function resolveAssignee(prev, value) {
  if (String(value).startsWith("user:")) {
    const id = String(value).slice("user:".length);
    const listed = (suggestions.users ?? []).find((u) => u.id === id);
    const kept = prev?.kind === "user" && prev.id === id ? prev.name : "";
    return { kind: "user", id, name: listed?.name ?? kept ?? "" };
  }
  return { kind: value };
}

/** Fields that change which steps the flow has, so the draft is reshaped and the editor redrawn. */
const RESHAPES = {
  "trigger.kind": (c, kind) => {
    const next = {
      ...c,
      trigger: TRIGGERS[kind].trigger(c.trigger),
      ...(GITHUB_TRIGGER.has(kind) ? { columns: { picked: "", coding: "", review: "" } } : {}),
    };
    if (next.graph) syncWatchFromTrigger(next);
    return next;
  },
  "trigger.on": (c, on) => {
    const trigger = { ...c.trigger, on };
    if (on === "merged") delete trigger.drafts;
    const next = { ...c, trigger };
    if (next.graph) syncWatchFromTrigger(next);
    return next;
  },
  "trigger.to.kind": (c, value) => {
    const next = { ...c, trigger: { ...c.trigger, to: resolveAssignee(c.trigger.to, value) } };
    if (next.graph) syncWatchFromTrigger(next);
    return next;
  },
  fix: (c, fix) => ({ ...c, fix }),
  account: (c, account) => fitModels({ ...c, account }),
  machine: (c, machine) => fitModels({ ...c, machine: machine === BOX ? { kind: BOX, size: "medium" } : machine }),
};

const NODE_WATCH_KIND_RE = /^graph\.nodes\.(\d+)\.watch\.kind$/;
const NODE_WATCH_ON_RE = /^graph\.nodes\.(\d+)\.watch\.on$/;
const NODE_WATCH_TO_KIND_RE = /^graph\.nodes\.(\d+)\.watch\.to\.kind$/;

function reshapeFor(path) {
  if (!path) return null;
  if (path in RESHAPES) return RESHAPES[path];
  const kindMatch = NODE_WATCH_KIND_RE.exec(path);
  if (kindMatch) {
    const idx = Number(kindMatch[1]);
    return (c, kind) => {
      const node = c.graph?.nodes?.[idx];
      if (!node) return c;
      const fresh = TRIGGERS[kind].trigger(node.watch);
      node.watch = graphApi()?.watchOf?.(fresh) ?? fresh;
      if (GITHUB_TRIGGER.has(kind) && graphTriggers(c).every((t) => GITHUB_TRIGGER.has(t.watch?.kind))) {
        c.columns = { picked: "", coding: "", review: "" };
      }
      syncLegacyFromGraph(c);
      return c;
    };
  }
  const onMatch = NODE_WATCH_ON_RE.exec(path);
  if (onMatch) {
    const idx = Number(onMatch[1]);
    return (c, on) => {
      const node = c.graph?.nodes?.[idx];
      if (!node?.watch) return c;
      const next = { ...node.watch, on };
      if (on === "merged") delete next.drafts;
      node.watch = next;
      syncLegacyFromGraph(c);
      return c;
    };
  }
  const toMatch = NODE_WATCH_TO_KIND_RE.exec(path);
  if (toMatch) {
    const idx = Number(toMatch[1]);
    return (c, value) => {
      const node = c.graph?.nodes?.[idx];
      if (!node?.watch) return c;
      node.watch = { ...node.watch, to: resolveAssignee(node.watch.to, value) };
      syncLegacyFromGraph(c);
      return c;
    };
  }
  return null;
}

/** The fields of a step that decide which account runs its session. */
const PLACES_STEP = /^graph\.nodes\.\d+\.(account|folder)$/;

/** Applies `change` to the draft, swapping in the new defaults where the old ones were untouched. */
function reshape(change) {
  const before = view.draft;
  const after = change(clone(before));
  const beforeName = defaultName(before);
  const afterName = defaultName(after);
  if (beforeName && afterName && before.name === beforeName) after.name = afterName;
  const text = defaultText(before).trim();
  if (before.instructions.trim() === text) after.instructions = defaultText(after);
  // `startingGraph` copies the default into the session step, and the step's own text wins at the run.
  for (const node of after.graph?.nodes ?? []) {
    if (text && graphNodeKind(node) === "session" && (node.instructions ?? "").trim() === text) node.instructions = defaultText(after);
  }
  view.draft = after;
  if (JSON.stringify(before.machine) !== JSON.stringify(after.machine)) {
    loadFolders(after);
    fillRepo();
  }
  redraw();
}

function bind(path, value) {
  const keys = path.split(".");
  const last = keys.pop();
  keys.reduce((o, key) => o[key], view.draft)[last] = value;
}

/** Makes a destructive button take two clicks: the first relabels it, a second within 3 seconds acts. */
function armed(button, text) {
  if ("armed" in button.dataset) return true;
  const label = button.textContent;
  button.dataset.armed = "";
  button.textContent = text;
  setTimeout(() => {
    delete button.dataset.armed;
    button.textContent = label;
  }, 3000);
  return false;
}

function showStep(id, focus) {
  view.open = id;
  view.graphPick = null;
  view.triggerPick = null;
  redraw();
  settingsPage.querySelector(".flow .open")?.scrollIntoView({ block: "nearest", inline: "nearest" });
  if (focus) settingsPage.querySelector(".node-panel .details [data-bind]")?.focus();
}

const actions = {
  "go-integrations": () => showPage("integrations"),
  async "release-workflows"() {
    const name = runnerLabel(settings.workflows_held_for);
    if (typeof confirm === "function" && !confirm(`Anything ${name} started while the hub was off may start again.`)) return;
    try {
      await hub.hub({ cmd: "release_workflows" });
      settings.workflows_held_for = null;
      if (page === "connectors") redraw();
    } catch (e) {
      const line = document.getElementById("checked");
      if (line) line.textContent = String(e?.message ?? e);
    }
  },
  "open-linear-keys": () => (TAURI ? invoke("open_linear_keys") : window.open(LINEAR_KEYS, "_blank", "noopener")),
  async "connect-linear"() {
    const key = document.getElementById("linear-key").value;
    if (!key.trim()) return;
    try {
      settings.linear = await connectorCall("connect_linear", { key });
      if (pendingWorkflow && triggerReady(pendingWorkflow.kind)) return await resumeWorkflow();
      showPage("integrations");
    } catch (e) {
      document.getElementById("linear-error").textContent = e;
    }
  },
  async "disconnect-linear"() {
    await connectorCall("disconnect_linear");
    settings.linear = null;
    suggestions = { ...suggestions, labels: [], columns: [], teams: [], users: [] };
    showPage("integrations");
  },
  async "connect-slack"() {
    const token = document.getElementById("slack-token").value;
    if (!token.trim()) return;
    try {
      const found = await connectorCall("connect_slack", { token });
      slackNote = found.added === false ? `Updated the token for @${found.name}` : `Added @${found.name} in ${found.team}`;
      slackAdding = false;
      await pullSettings();
      if (pendingWorkflow && triggerReady(pendingWorkflow.kind)) return await resumeWorkflow();
      showPage("integrations");
    } catch (e) {
      document.getElementById("slack-error").textContent = e;
    }
  },
  "open-upstash-console": () => (TAURI ? invoke("open_url", { url: UPSTASH_CONSOLE }) : window.open(UPSTASH_CONSOLE, "_blank", "noopener")),
  async "connect-upstash"() {
    const key = document.getElementById("upstash-key").value;
    if (!key.trim()) {
      document.getElementById("upstash-error").textContent = "Paste the Box API key first.";
      return;
    }
    try {
      settings.upstash = await connectorCall("connect_upstash", { key });
      showPage("integrations");
    } catch (e) {
      document.getElementById("upstash-error").textContent = e;
    }
  },
  async "add-box-token"() {
    const name = document.getElementById("box-token-name").value;
    const token = document.getElementById("box-token").value;
    if (!name.trim() || !token.trim()) return;
    try {
      settings.box_claude_tokens = await connectorCall("set_box_claude_token", { name, token });
      showPage("integrations");
    } catch (e) {
      document.getElementById("upstash-error").textContent = e;
    }
  },
  async "remove-box-token"(button) {
    try {
      settings.box_claude_tokens = await connectorCall("remove_box_claude_token", { name: button.dataset.name });
      showPage("integrations");
    } catch (e) {
      document.getElementById("upstash-error").textContent = e;
    }
  },
  async "use-for-boxes"(button) {
    const { account: name, machine } = button.dataset;
    boxLogins.minting = { account: name, machine };
    redrawBoxLogins();
    try {
      settings.box_claude_tokens = await connectorCall("mint_box_claude_token", { machine, account: name });
      boxLogins.minting = null;
      showPage("integrations");
    } catch (e) {
      boxLogins.minting = null;
      redrawBoxLogins();
      const line = document.getElementById("upstash-error");
      if (line) line.textContent = e;
    }
  },
  async "cancel-box-login"(button) {
    const { account: name, machine } = button.dataset;
    await connectorCall("cancel_box_claude_token", { machine, account: name }).catch(console.warn);
  },
  async "answer-box"(button) {
    const id = button.dataset.id;
    const allow = button.dataset.allow === "yes";
    try {
      await connectorCall("answer_box", { id, allow });
      settings.box_asks = (settings.box_asks || []).filter((ask) => ask.id !== id);
      showPage("integrations");
    } catch (e) {
      const line = document.getElementById("upstash-error");
      if (line) line.textContent = e;
    }
  },
  async "disconnect-upstash"(button) {
    if (!armed(button, "Delete the boxes?")) return;
    try {
      await connectorCall("disconnect_upstash");
    } catch (e) {
      // The hub keeps the key until every box is deleted, so a later try can still delete them.
      document.getElementById("upstash-error").textContent = e;
      return;
    }
    settings.upstash = null;
    settings.box_claude_tokens = {};
    showPage("integrations");
  },
  "open-github-tokens": () => (TAURI ? invoke("open_github_tokens") : window.open(GITHUB_TOKENS, "_blank", "noopener")),
  async "connect-github"() {
    const token = document.getElementById("github-token").value;
    if (!token.trim()) return;
    try {
      settings.github = await connectorCall("connect_github", { token });
      suggestions.repos = [];
      if (pendingWorkflow && triggerReady(pendingWorkflow.kind)) return await resumeWorkflow();
      showPage("integrations");
    } catch (e) {
      document.getElementById("github-error").textContent = e;
    }
  },
  async "disconnect-github"() {
    await connectorCall("disconnect_github");
    settings.github = null;
    suggestions.repos = [];
    showPage("integrations");
  },
  "open-vercel-keys": () => (TAURI ? invoke("open_url", { url: VERCEL_KEYS }) : window.open(VERCEL_KEYS, "_blank", "noopener")),
  async "connect-vercel"() {
    const key = document.getElementById("vercel-key").value;
    if (!key.trim()) return;
    try {
      settings.vercel = await connectorCall("connect_vercel", { key });
      showPage("integrations");
    } catch (e) {
      document.getElementById("vercel-error").textContent = e;
    }
  },
  async "disconnect-vercel"() {
    await connectorCall("disconnect_vercel");
    settings.vercel = null;
    showPage("integrations");
  },
  "open-elevenlabs-keys": () => (TAURI ? invoke("open_url", { url: ELEVENLABS_KEYS }) : window.open(ELEVENLABS_KEYS, "_blank", "noopener")),
  async "connect-elevenlabs"() {
    const key = document.getElementById("elevenlabs-key").value;
    if (!key.trim()) return;
    try {
      settings.elevenlabs = await connectorCall("connect_elevenlabs", { key });
      elevenlabsVoices = null;
      showPage("integrations");
    } catch (e) {
      document.getElementById("elevenlabs-error").textContent = e;
    }
  },
  async "disconnect-elevenlabs"() {
    await connectorCall("disconnect_elevenlabs");
    settings.elevenlabs = null;
    elevenlabsVoices = null;
    showPage("integrations");
  },
  "open-posthog-project": () => openPosthog(POSTHOG_PROJECT_PAGE),
  "open-posthog-keys": () => openPosthog(POSTHOG_KEYS_PAGE),
  async "connect-posthog"() {
    const key = document.getElementById("posthog-key").value;
    const project = document.getElementById("posthog-project").value.trim();
    const host = posthogHostTyped();
    // The first field left empty, in the form's order, is named and focused.
    const missing = [
      [!host, "posthog-host", "Enter the self-hosted address."],
      [!project, "posthog-project", "Enter the project id."],
      [!key.trim(), "posthog-key", "Paste the key."],
    ].find(([empty]) => empty);
    if (missing) {
      document.getElementById("posthog-error").textContent = missing[2];
      return document.getElementById(missing[1]).focus();
    }
    try {
      const account = await connectorCall("connect_posthog", { key, project, host });
      // The hub keeps a project already connected in place, by its id, and adds any other.
      const projects = posthogProjects();
      const at = projects.findIndex((p) => p.project === account.project);
      settings.posthog_projects = at < 0 ? [...projects, account] : projects.map((p, i) => (i === at ? account : p));
      settings.posthog = settings.posthog_projects[0];
      posthogAdding = false;
      if (pendingWorkflow && triggerReady(pendingWorkflow.kind)) return await resumeWorkflow();
      showPage("integrations");
    } catch (e) {
      document.getElementById("posthog-error").textContent = e;
    }
  },
  async "disconnect-posthog"(button) {
    const project = button?.dataset?.project ?? "";
    await connectorCall("disconnect_posthog", { project });
    const gone = project || posthogProjects()[0]?.project;
    settings.posthog_projects = posthogProjects().filter((p) => p.project !== gone);
    settings.posthog = settings.posthog_projects[0] ?? null;
    await pullSettings();
    showPage("integrations");
  },
  "add-posthog-project"() {
    posthogAdding = true;
    showPage("integrations");
  },
  "add-question"() {
    view.draft.ask.questions.push({ name: "", ask: "", choices: [], stopOn: [] });
    redraw();
  },
  "remove-question"(button) {
    view.draft.ask.questions.splice(Number(button.dataset.index), 1);
    redraw();
  },
  "add-slack-bot"() {
    slackAdding = true;
    showPage("integrations");
  },
  async "remove-slack-bot"(button) {
    const bot = button.dataset.bot;
    slackNote = "";
    slackRowErrors = {};
    try {
      await connectorCall("disconnect_slack", { bot });
      suggestions.channels = [];
      await pullSettings();
    } catch (e) {
      slackRowErrors[bot] = String(e);
    }
    showPage("integrations");
  },
  "new-connector"() {
    view = { name: "pick" };
    redraw();
    settingsPage.scrollTop = 0;
  },
  "export-connector"(button) {
    const card = button?.closest?.(".flow-card");
    const connector = card ? settings.connectors[Number(card.dataset.index)] : view.name === "edit" ? view.draft : null;
    if (!connector || typeof downloadWorkflowExport !== "function") return;
    downloadWorkflowExport(connector);
  },
  "import-connector"() {
    if (typeof openWorkflowImportDialog !== "function") return;
    openWorkflowImportDialog({
      target: "personal",
      onImport(parsed) {
        const api = globalThis.PinnedWorkflowTransfer;
        if (!api) return;
        const draft = api.toPersonalDraft(parsed, { startingGraph: graphApi()?.startingGraph });
        edit(-1, draft);
        view.original = "";
        redraw();
      },
    });
  },
  "connect-for-trigger"(button) {
    pendingWorkflow = { kind: button.dataset.kind, on: button.dataset.on };
    showPage("integrations");
    const needs = TRIGGERS[pendingWorkflow.kind].needs;
    // Cards lower on Connectors sit below the fold, under the note that sent the user here.
    if (needs === "posthog") document.getElementById("posthog-card")?.scrollIntoView({ block: "center" });
    if (needs === "github") document.getElementById("github-card")?.scrollIntoView({ block: "center" });
  },
  "resume-workflow": () => resumeWorkflow(),
  "forget-pending-workflow"() {
    pendingWorkflow = null;
    showPage("integrations");
  },
  "pick-trigger"(button) {
    openDraft(blank(button.dataset.kind, { on: button.dataset.on }));
  },
  "use-template"(button) {
    const { name, cron, instructions } = WORKFLOW_TEMPLATES.find((template) => template.id === button.dataset.template);
    openDraft({ ...blank("schedule", { schedule: { expr: cron } }), name, instructions });
    if (!view.draft.folder) actions["open-setup"]({ dataset: { node: "session", field: "folder" } });
  },
  async "run-now"(button) {
    const c = settings.connectors[Number(button.closest(".flow-card").dataset.index)];
    if (!c || runNow.get(c.id)?.state === "running") return;
    runNow.set(c.id, { state: "running" });
    redraw();
    try {
      runNow.set(c.id, { state: "started", ...(await connectorCall("run_workflow", { id: c.id })) });
    } catch (err) {
      runNow.set(c.id, { state: "refused", error: String(err?.message ?? err) });
    }
    if (settingsOpen() && page === "connectors" && view.name === "list") redraw();
  },
  "run-now-open"(button) {
    revealTab(button.dataset.machine, button.dataset.tab).catch((err) => {
      const line = button.closest(".run-now-outcome");
      if (line) line.textContent = `Couldn't open that session: ${err?.message ?? err}`;
    });
  },
  "edit-connector"(button) {
    edit(Number(button.closest(".flow-card").dataset.index));
    redraw();
  },
  "close-editor"(button) {
    if (view.name === "edit" && (!view.draft.id || changed()) && !armed(button, "Discard changes?")) return;
    view = { name: "list" };
    redraw();
  },

  "graph-open-node"(button) {
    const id = button.dataset.node;
    showStep(view.open === id ? null : id);
  },
  "graph-open-session"() {
    view.open = "session";
    redraw();
  },
  "graph-splice"(button) {
    const flow = settingsPage.querySelector(".flow");
    const box = button.getBoundingClientRect();
    const origin = flow.getBoundingClientRect();
    const zoom = zoomNow() || 1;
    view.graphPick = { mode: "splice", edgeIndex: Number(button.dataset.edge), x: (box.left - origin.left) / zoom, y: (box.bottom - origin.top) / zoom + 6 };
    refresh();
  },
  "graph-append"(button) {
    const flow = settingsPage.querySelector(".flow");
    const box = button.getBoundingClientRect();
    const origin = flow.getBoundingClientRect();
    const zoom = zoomNow() || 1;
    view.graphPick = { mode: "append", from: button.dataset.from, port: button.dataset.port, x: (box.left - origin.left) / zoom, y: (box.bottom - origin.top) / zoom + 6 };
    refresh();
  },
  "graph-pick-type"(button) {
    applyGraphPick(button.dataset.type);
  },
  "graph-select-edge"(button) {
    view.selectedEdge = Number(button.dataset.edge);
    refresh();
  },
  "graph-delete-node"() {
    const api = graphApi();
    if (!api || !view.open || view.open === "session") return;
    const node = view.draft.graph?.nodes?.find((n) => n.id === view.open);
    if (node && graphNodeKind(node) === "trigger" && graphTriggers(view.draft).length <= 1) return;
    view.draft.graph = api.remove(view.draft.graph, view.open);
    syncLegacyFromGraph(view.draft);
    view.open = null;
    view.triggerPick = null;
    redraw();
  },
  "add-trigger-and"(button) {
    view.triggerPick = { mode: "and", nodeId: button.dataset.node };
    redraw();
  },
  "add-trigger-or"(button) {
    view.open = button.dataset.node;
    view.triggerPick = { mode: "or", nodeId: view.open };
    redraw();
    settingsPage.querySelector(".trigger-pick-item")?.focus();
    settingsPage.querySelector(".trigger-add-picker")?.scrollIntoView({ block: "center" });
  },
  "open-setup"(button) {
    const { node, field } = button.dataset;
    showStep(node, true);
    if (field) settingsPage.querySelector(`.node-panel :is([data-bind="${field}"], [data-schedule="${field}"])`)?.focus();
  },
  "editor-tab"(button) {
    const { tab } = button.dataset;
    // The keys that delete an edge or close a menu of the map must find nothing while it is out of sight.
    Object.assign(view, { tab, selectedEdge: null, graphPick: null });
    const loading = tab === "runs" ? loadEditorRuns() : redraw();
    settingsPage.querySelector(`[data-tab="${tab}"]`)?.focus();
    return loading;
  },
  "add-trigger-to-join"(button) {
    view.triggerPick = { mode: "join", nodeId: button.dataset.node };
    redraw();
  },
  "toggle-day"(button) {
    if (button.getAttribute("aria-disabled") === "true") return;
    const day = Number(button.dataset.day);
    const { days } = scheduleRule(openWatch());
    patchSchedule({ every: "week", days: days.includes(day) ? days.filter((d) => d !== day) : [...days, day] });
    redrawFocused(`[data-day="${day}"]`);
  },
  "pick-weekdays"() {
    patchSchedule({ every: "week", days: WEEKDAYS });
    redrawFocused('[data-action="pick-weekdays"]');
  },
  "cancel-add-trigger"() {
    view.triggerPick = null;
    redraw();
  },
  "pick-add-trigger"(button) {
    const api = graphApi();
    const pick = view.triggerPick;
    const kind = button.dataset.kind;
    if (!api || !pick || !TRIGGERS[kind]) return;
    const watch = api.watchOf(TRIGGERS[kind].trigger());
    let res;
    if (pick.mode === "and") {
      res = api.addTrigger(view.draft.graph, watch, { mode: "and", withTriggerId: pick.nodeId });
    } else if (pick.mode === "or") {
      res = api.addTrigger(view.draft.graph, watch, { mode: "or", fromTriggerId: pick.nodeId });
    } else if (pick.mode === "join") {
      res = api.addTrigger(view.draft.graph, watch, { mode: "join", joinId: pick.nodeId });
    }
    if (!res) return;
    view.draft.graph = res.graph;
    view.triggerPick = null;
    view.open = res.triggerId;
    syncLegacyFromGraph(view.draft);
    redraw();
  },
  "graph-branch-outcomes"() {
    const res = graphApi()?.branchOnOutcomes?.(view.draft.graph, view.open);
    if (!res) return;
    view.draft.graph = res.graph;
    view.open = res.switchId;
    redraw();
  },
  "graph-add-case"() {
    const api = graphApi();
    const node = view.draft.graph.nodes.find((n) => n.id === view.open);
    if (!api || !node || graphNodeKind(node) !== "switch") return;
    if (!node.cases) node.cases = [];
    node.cases.push({ id: api.nextCaseId(node.cases), equals: "" });
    const index = node.cases.length - 1;
    redraw();
    settingsPage.querySelector(`.node-panel [data-bind$=".cases.${index}.equals"]`)?.focus();
  },
  "graph-remove-case"(button) {
    const node = view.draft.graph.nodes.find((n) => n.id === view.open);
    if (!node?.cases) return;
    const index = Number(button.dataset.index);
    const id = node.cases[index]?.id;
    node.cases.splice(index, 1);
    if (id) view.draft.graph.edges = view.draft.graph.edges.filter((e) => !(e.from === node.id && e.port === id));
    redraw();
  },
  "graph-add-question"() {
    const node = view.draft.graph.nodes.find((n) => n.id === view.open);
    if (!node?.questions) node.questions = [];
    node.questions.push({ name: "", ask: "", choices: [] });
    redraw();
  },
  "graph-remove-question"(button) {
    const node = view.draft.graph.nodes.find((n) => n.id === view.open);
    node.questions.splice(Number(button.dataset.index), 1);
    redraw();
  },
  "graph-end-choice"(button) {
    const api = graphApi();
    const from = view.open;
    const port = button.dataset.port;
    if (!api || !from || !view.draft.graph) return;
    let graph = view.draft.graph;
    const existing = graph.edges.filter((e) => e.from === from && e.port === port);
    const onlyStop = existing.length === 1 && graphNodeKind(graph.nodes.find((n) => n.id === existing[0].to) ?? {}) === "stop";
    if (onlyStop) return;
    for (const edge of existing) graph = api.disconnect(graph, edge);
    const stop = api.newNode("stop", graph);
    view.draft.graph = api.append(graph, from, port, stop);
    redraw();
  },

  "close-step": () => showStep(null),




  "open-add-menu"() {
    view.menu = !view.menu;
    refresh();
  },
  "zoom-in": () => zoomAround(Math.floor(zoomNow() * 10 + 1e-6) / 10 + 0.1),
  "zoom-out": () => zoomAround(Math.ceil(zoomNow() * 10 - 1e-6) / 10 - 0.1),
  "zoom-fit"() {
    view.zoom = fitZoom(MIN_ZOOM);
    view.pan = [0, 0];
    applyZoom();
  },


  async "pick-folder"() {
    const picked = await invoke("pick_folder", { start: view.draft.folder });
    if (!picked) return;
    view.draft.folder = picked;
    redraw();
    fillRepo();
  },
  async "save-connector"() {
    if (view.tab === "runs") {
      view.tab = "settings";
      redraw();
    }
    const error = document.getElementById("editor-error");
    if (!view.draft.graph?.nodes?.length) {
      error.textContent = OLDER_HUB;
      return;
    }

    const c = tidy(view.draft);
    if (!c.name) {
      error.textContent = "Name the workflow.";
      return settingsPage.querySelector(".editor-bar .title").focus();
    }
    const api = graphApi();
    const graphErr = api?.validate(c.graph, (id) => settings.connectors.some((k) => k.id === id && k.trigger?.kind === "called"), legacyThreadStepsFor(c));
    if (graphErr) {
      document.getElementById("editor-error").textContent = graphErr;
      return;
    }
    const bad = c.graph.nodes.find((n) => graphNodeIssues(n, c).length);
    if (bad) {
      showStep(bad.id, true);
      document.getElementById("editor-error").textContent = graphNodeIssues(bad, c)[0];
      return;
    }
    try {
      const saved = await connectorCall("save_connector", { connector: c });
      // The hub pushes its settings before it answers, so a new workflow may already be listed.
      let index = settings.connectors.findIndex((known) => known.id === saved.id);
      if (index < 0) index = settings.connectors.push(saved) - 1;
      settings.connectors[index] = saved;
      Object.assign(view, { index, draft: clone(saved), original: JSON.stringify(saved) });
      redraw();
    } catch (err) {
      error.textContent = err;
    }
  },
  async "delete-connector"(button) {
    if (!armed(button, "Click again to delete")) return;
    await connectorCall("delete_connector", { id: view.draft.id });
    settings.connectors = settings.connectors.filter((known) => known.id !== view.draft.id);
    view = { name: "list" };
    redraw();
  },
};

/** What `hub.askUnlock` rejects with when the user cancels the password prompt: their own choice, not a failure. */
const PASSWORD_CANCELLED = "this needs your password";

/** Runs an action and shows what escapes it. An action that shows its own error catches it first, so
 * only a call it never guarded reaches here. */
function runAction(name, button) {
  return Promise.resolve()
    .then(() => actions[name](button))
    .catch((e) => {
      const text = String(e?.message ?? e).replace(/^Error:\s*/, "");
      if (text === PASSWORD_CANCELLED) return;
      console.error(name, e);
      if (typeof flash === "function") flash(text, [], 6000);
    });
}

let canvasPan = null;
let canvasPanned = false;

settingsPage.addEventListener("click", (e) => {
  const button = e.target.closest("[data-action]");
  if (button) {
    e.preventDefault();
    return runAction(button.dataset.action, button);
  }
  if (canvasPanned || !e.target.closest(".canvas") || e.target.closest(".step, .branch, .add-menu, .graph-picker, .edge-add, .graph-port-add, .port-handle")) return;
  if (view.graphPick) {
    view.graphPick = null;
    return refresh();
  }
  if (view.open) showStep(null);
});

settingsPage.addEventListener("pointerdown", (e) => {
  canvasPanned = false;
  const handle = e.target.closest(".port-handle");
  if (handle && view.name === "edit") {
    view.connectFrom = { node: handle.dataset.node, port: handle.dataset.port };
    handle.setPointerCapture(e.pointerId);
    return;
  }
  const nodeBtn = e.target.closest(".graph-node .node");
  if (nodeBtn && view.name === "edit" && !e.target.closest(".warn")) {
    const id = nodeBtn.closest(".graph-node").dataset.node;
    const node = view.draft.graph.nodes.find((n) => n.id === id);
    if (node) {
      view.graphDrag = { id, pointer: e.pointerId, x: e.clientX, y: e.clientY, pos: [...node.position] };
      nodeBtn.setPointerCapture(e.pointerId);
      return;
    }
  }
  const canvas = e.target.closest(".canvas");
  if (!canvas || e.button !== 0 || e.pointerType === "touch" || e.target.closest(".step, .branch, button, .add-menu, .graph-picker, .edge-add, .port-handle")) return;
  canvasPan = { canvas, id: e.pointerId, x: e.clientX, y: e.clientY, left: canvas.scrollLeft, top: canvas.scrollTop };
});

settingsPage.addEventListener("pointermove", (e) => {
  if (view.graphDrag?.pointer === e.pointerId) {
    const api = graphApi();
    const zoom = zoomNow() || 1;
    const dx = (e.clientX - view.graphDrag.x) / zoom;
    const dy = (e.clientY - view.graphDrag.y) / zoom;
    view.draft.graph = api.move(view.draft.graph, view.graphDrag.id, [Math.round(view.graphDrag.pos[0] + dx), Math.round(view.graphDrag.pos[1] + dy)]);
    refresh();
    return;
  }
  if (canvasPan?.id !== e.pointerId) return;
  const dx = e.clientX - canvasPan.x;
  const dy = e.clientY - canvasPan.y;
  if (!canvasPanned && Math.hypot(dx, dy) < 4) return;
  if (!canvasPanned) {
    canvasPanned = true;
    canvasPan.canvas.setPointerCapture(e.pointerId);
    canvasPan.canvas.classList.add("panning");
  }
  canvasPan.canvas.scrollLeft = canvasPan.left - dx;
  canvasPan.canvas.scrollTop = canvasPan.top - dy;
});

for (const type of ["pointerup", "pointercancel"]) {
  settingsPage.addEventListener(type, (e) => {
    if (view.graphDrag?.pointer === e.pointerId) {
      view.graphDrag = null;
      return;
    }
    if (view.connectFrom) {
      const target = [...document.elementsFromPoint(e.clientX, e.clientY)].map((el) => el.closest?.(".graph-node")).find(Boolean);
      const api = graphApi();
      if (target && api) {
        try {
          view.draft.graph = api.connect(view.draft.graph, view.connectFrom.node, view.connectFrom.port, target.dataset.node);
        } catch {}
      }
      view.connectFrom = null;
      refresh();
    }
    if (canvasPan?.id !== e.pointerId) return;
    canvasPan.canvas.classList.remove("panning");
    canvasPan = null;
  });
}

settingsPage.addEventListener(
  "wheel",
  (e) => {
    if (!(e.ctrlKey || e.metaKey) || !e.target.closest(".canvas")) return;
    e.preventDefault();
    // A mouse notch is about 100 and a pinch frame a few units, so both zoom by at most 10% a frame.
    zoomAround(zoomNow() * Math.exp(-Math.max(-10, Math.min(10, e.deltaY)) / 100), [e.clientX, e.clientY]);
  },
  { passive: false },
);

settingsPage.addEventListener(
  "scroll",
  (e) => {
    if (e.target.classList?.contains("canvas") && view.name === "edit") view.pan = [e.target.scrollLeft, e.target.scrollTop];
  },
  true,
);

settingsPage.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && e.target.id === "linear-key") runAction("connect-linear");
  if (e.key === "Enter" && e.target.id === "slack-token") runAction("connect-slack");
  if (e.key === "Enter" && e.target.id === "github-token") runAction("connect-github");
  if (e.key === "Enter" && e.target.id === "vercel-key") runAction("connect-vercel");
  if (e.key === "Enter" && e.target.id === "posthog-key") runAction("connect-posthog");
  if (e.key === "Enter" && e.target.id === "elevenlabs-key") runAction("connect-elevenlabs");
  if (e.key === "Enter" && e.target.id === "upstash-key") runAction("connect-upstash");
  if (e.key === "Enter" && e.target.id === "box-token") runAction("add-box-token");
  if (e.key === "Enter" && e.target.id === "convex-key") runAction("connect-convex");
  if (e.key === "Enter" && e.target.id === "bunny-key") runAction("connect-bunny");
  if (view.name !== "edit" || page !== "connectors") return;
  if (e.key === "s" && (e.metaKey || e.ctrlKey)) {
    e.preventDefault();
    runAction("save-connector");
  }
  if (view.tab === "runs") return;
  if (e.key === "Escape" && view.menu) {
    view.menu = false;
    return refresh();
  }
  if (e.key === "Escape" && view.open) showStep(null);
  if ((e.key === "Delete" || e.key === "Backspace") && view.selectedEdge != null && !e.target.closest("input, textarea, select")) {
    const api = graphApi();
    const edge = view.draft.graph.edges[view.selectedEdge];
    if (api && edge) {
      e.preventDefault();
      view.draft.graph = api.disconnect(view.draft.graph, edge);
      view.selectedEdge = null;
      refresh();
    }
  }
});

settingsPage.addEventListener("change", (e) => {
  const kind = e.target.dataset.boxKind;
  if (!kind) return;
  const access = boxAccess();
  const mode = e.target.value;
  access[kind] = { mode };
  if (mode === "fixed" && settings.boxes?.[kind]?.row) access[kind].row = settings.boxes[kind].row;
  connectorCall("set_box_access", { access }).then((saved) => {
    settings.boxes = saved;
    showPage("integrations");
  }, (err) => {
    const line = document.getElementById("upstash-error");
    if (line) line.textContent = err;
  });
});

/** A session gets a worktree when its step or the session defaults ask for one, so with a single
 * session step the two boxes are one switch: turning either off turns the worktree off. */
function syncWorktree(path, value) {
  const steps = (view.draft.graph?.nodes ?? []).filter((n) => graphNodeKind(n) === "session");
  if (steps.length !== 1 || (path !== "worktree" && boundGraphNode(path) !== steps[0]) || !/(^|\.)worktree$/.test(path)) return;
  view.draft.worktree = steps[0].worktree = value;
}

/** A switch's `value` or a session's `outcomes` field. */
function isOutcomeField(path) {
  return !!path?.startsWith("graph.nodes.") && /\.(value|outcomes)$/.test(path) && ["switch", "session"].includes(graphNodeKind(boundGraphNode(path) ?? {}));
}

settingsPage.addEventListener("change", (e) => {
  if (isOutcomeField(e.target.dataset.bind)) redraw();
});

/** What a schedule field's value sets, or null while it is not a time or a number the field takes. */
function schedulePatch(field) {
  const key = field.dataset.schedule;
  if (key === "time") return /^\d\d:\d\d$/.test(field.value) ? { time: field.value } : null;
  const n = Number(field.value);
  const ok = field.value.trim() !== "" && Number.isInteger(n) && n >= Number(field.min) && n <= Number(field.max);
  return ok ? { [key]: n } : null;
}

settingsPage.addEventListener("change", (e) => {
  const key = e.target.dataset.schedule;
  if (key === "every") patchSchedule({ every: e.target.value });
  // A field left empty or out of range goes back to what the schedule holds.
  else if (!key || schedulePatch(e.target)) return;
  redrawFocused(`[data-schedule="${key}"]`);
});

settingsPage.addEventListener("input", (e) => {
  if (e.target.id === "trigger-search") {
    view.query = e.target.value;
    document.getElementById("trigger-results").innerHTML = triggerResultsHtml(view.query);
    return;
  }
  const path = e.target.dataset.bind;
  if (e.target.dataset.schedule && e.target.dataset.schedule !== "every") {
    const patch = schedulePatch(e.target);
    if (!patch) return;
    patchSchedule(patch);
    return refresh();
  }
  if (!path || reshapeFor(path)) return;
  // The expression may pass through one of the simpler choices while it is typed.
  if (path.endsWith(".schedule.expr")) view.customSchedule = view.open;

  const listed = "list" in e.target.dataset;
  let value = e.target.type === "checkbox" ? e.target.checked : listed ? e.target.value.split(",").map((s) => s.trim()) : e.target.value;
  if (path.includes(".choices") && path.startsWith("graph.nodes")) {
    value = value.map((label) => ({ id: label, label, description: "" }));
  }
  if (path.endsWith(".windowMinutes") || path.endsWith(".timeoutMinutes")) {
    value = String(value).trim() === "" ? Number.NaN : Number(value);
  }
  bind(path, value);
  syncWorktree(path, value);
  if (!value && (path === "trigger.forks" || path === "trigger.drafts")) {
    delete view.draft.trigger[path.slice("trigger.".length)];
  }
  if (!value && /^graph\.nodes\.(\d+)\.watch\.(forks|drafts)$/.test(path)) {
    const node = boundGraphNode(path);
    if (node?.watch) delete node.watch[path.endsWith(".forks") ? "forks" : "drafts"];
  }
  // A switch's value and a session's outcomes change the panel around them; it redraws when the
  // field is left (the change listener below), so typing keeps focus and an unfinished list.
  if (isOutcomeField(path)) return;
  if (path.startsWith("graph.nodes.") && (path.endsWith(".classify") || path.endsWith(".question") || /\.cases\.\d+\.equals$/.test(path))) {
    const node = boundGraphNode(path);
    if (node && graphNodeKind(node) === "switch") {
      if (path.endsWith(".classify")) keepSwitchQuestion(node);
      const caseMatch = /\.cases\.(\d+)\.equals$/.exec(path);
      if (caseMatch) retargetCasePort(node, Number(caseMatch[1]), e.target.closest(".category")?.querySelector('[data-action="graph-end-choice"]'));
      if (path.endsWith(".classify") || path.endsWith(".question")) {
        redraw();
        return;
      }
    }
  }
  if (path.startsWith("graph.nodes.") && path.endsWith(".matchBy.kind")) {
    redraw();
    return;
  }
  if (path.startsWith("trigger.") && view.draft.graph) syncWatchFromTrigger(view.draft);
  if (path.startsWith("graph.nodes") && path.includes(".watch.")) syncLegacyFromGraph(view.draft);
  if (PLACES_STEP.test(path)) fillList("step-models", sessionModels(view.draft, boundGraphNode(path)));
  refresh();
});

settingsPage.addEventListener("change", async (e) => {
  if (e.target.id === "elevenlabs-voice") {
    try {
      settings.elevenlabs = await connectorCall("set_elevenlabs_voice", { voice: e.target.value });
    } catch (error) {
      document.getElementById("elevenlabs-error").textContent = error;
    }
    return;
  }
  if (e.target.id === "posthog-host-choice") {
    posthogHost = e.target.value;
    document.getElementById("posthog-host").hidden = posthogHost !== "self";
    return;
  }
  if (e.target.id === "offline-runner-pick") {
    const machine = e.target.value;
    if (!machine) return;
    try {
      await hub.hub({ cmd: "set_offline_runner", machine });
      settings.offline_runner = machine;
    } catch (err) {
      const line = document.getElementById("checked");
      if (line) line.textContent = String(err?.message ?? err);
    }
    return;
  }
  const path = e.target.dataset.bind;
  const fn = reshapeFor(path);
  if (fn) return reshape((c) => fn(c, e.target.value));
  if (path === "folder") return fillRepo();
  if (PLACES_STEP.test(path)) {
    const step = boundGraphNode(path);
    const { model } = step;
    fitModel(view.draft, step);
    if (step.model !== model) redraw();
    return;
  }
  if ((path === "trigger.repo" || /^graph\.nodes\.\d+\.watch\.repo$/.test(path)) && !view.draft.folder.trim() && !view.draft.repo.trim()) {
    view.draft.repo = e.target.value.trim();
    return refresh();
  }
  if (path === "slackBot") return void loadSlackChannels(e.target.value);
  if (e.target.dataset.toggle !== "enabled") return;
  // The list's switch saves right away, as the connector's other fields are already saved.
  const i = e.target.closest(".flow-card").dataset.index;
  try {
    settings.connectors[i] = await connectorCall("save_connector", { connector: { ...settings.connectors[i], enabled: e.target.checked } });
  } catch (err) {
    e.target.checked = !e.target.checked;
    document.getElementById("checked").textContent = String(err);
    return;
  }
  e.target.closest(".flow-card").dataset.on = e.target.checked;
});

addEventListener("resize", applyZoom);

document.querySelector("#settings-nav .links").addEventListener("click", (e) => {
  const b = e.target.closest("[data-page]");
  if (b) showPage(b.dataset.page);
});
settingsSection({ page: "general", label: "General", icon: "settings", show: () => showGeneral(), search: [
  { title: "Keep this Mac awake", terms: ["sleep display power"] },
  { title: "Captain and workers", terms: ["orchestration max workers orchestrator captain capitao capitão"] },
  { title: "Way of working", terms: ["taste profile economical balanced aggressive custom strategy model ladder hard work parallel workers pace autonomy review diff second opinion context notes orchestrator captain capitao capitão"] },
  { title: "Global orchestrator", terms: ["global orchestrator orquestrador orchestrator admiral commander host machine busy queue refuse reports memory name auto-merge auto merge automerge approval profile pull request review"] },
  { title: "Always on top", terms: ["optional features always on top pin window acima topo funcionalidades opcionais"] },
  { title: "Run in the background", terms: ["no window background memory ram web app dock hidden segundo plano"] },
  { title: "Organization", terms: ["sidebar working section auto settle merged inactive threads pull request workflow workflows worker workers idle"] },
  { title: "Send shortcut", terms: ["enter new line multiline cmd ctrl composer"] },
  { title: "Compaction", terms: ["compact context tokens threshold summarize history cache composer never"] },
] });
settingsSection({ page: "integrations", label: "Connectors", icon: "plug", show: () => ((settingsPage.innerHTML = readOnlyWithoutHub("Connectors", integrationsHtml())), loadExternalAgents(), loadBoxLogins(), loadConvexProjects()), search: [
  { title: "External agents (MCP)", terms: ["mcp oauth grok external agent remote connector orchestrator captain capitao capitão token revoke"], id: "external-agents" },
  { title: "Linear", terms: ["api key issues labels connector"] },
  { title: "Slack", terms: ["bot token channels mentions connector"] },
  { title: "GitHub", terms: ["token repositories clone issue issues pr pull request ci checks review merge connector"] },
  { title: "Vercel AI Gateway", terms: ["api key models classify connector"] },
  { title: "PostHog", terms: ["errors error tracking observability project api key connector"] },
  { title: "ElevenLabs", terms: ["voice listen read aloud speech audio tts api key connector"] },
  { title: "Upstash Box", terms: ["sandbox cloud box claude setup-token subscription connector permission fresh fixed ask"] },
  { title: "Convex", terms: ["database tables documents deploy key logs query connector"], id: "convex" },
  { title: "Bunny Storage", terms: ["bunny storage cdn video image files upload bucket connector"], id: "bunny" },
] });
settingsSection({ page: "projects", label: "Projects", icon: "folder", show: () => showProjectsPage(), search: [{ title: "Projects", terms: ["history turns changed files"] }] });
settingsSection({ page: "connectors", label: "Workflows", icon: "workflow", show: () => {
  redraw();
  refreshCopy().then(() => {
    if (page === "connectors") redraw();
  });
}, search: [{ title: "Workflows", terms: ["linear label status assigned column slack mention github issue issues pr pull request ci checks review merge automation trigger schedule cron time daily weekly posthog error errors observability"] }] });
settingsSection({ page: "account", label: "Account", icon: "circle-user", show: () => showAccount(), search: [{ title: "Password", terms: ["account change sign in out email"] }, { title: "Share usage and errors", terms: ["telemetry analytics privacy diagnostics crashes"], when: () => globalThis.pinnedTelemetry?.standing !== "unavailable" }] });
settingsSection({ page: "machines", label: "Machines", icon: "server", show: () => showMachinesAndRecheckSync(), search: [{ title: "Machines", terms: ["pair rename remove server node computer run in the background window"] }] });
settingsSection({ page: "archive", label: "Archive", icon: "archive", show: () => showArchive(), search: [{ title: "Archive", terms: ["archived threads unarchive delete restore"] }] });
document.getElementById("settings-toggle").onclick = toggleSettings;
document.getElementById("settings-back").onclick = toggleSettings;

listen("connectors-checked", (payload) => {
  settings.checked = payload;
  paintChecked();
  if (typeof onWorkflowAlerts === "function") onWorkflowAlerts(payload);
});

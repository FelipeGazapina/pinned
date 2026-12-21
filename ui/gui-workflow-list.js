/** workflow-list: the Workflows page's list, or its first use while the account has no workflow. The
 * hub's settings redraw it at least once a minute, so what the person chose on it is kept here. */

/** `folded` holds the names of the closed folder groups, and `menu` the id of the workflow whose More menu is open. */
const workflowList = { tab: "all", query: "", folded: new Set(), menu: null };

const workflowListShown = () => settingsOpen() && page === "connectors" && view.name === "list";

/** Each workflow's last Run now, by id: `{ state: "running" }`, the `RunStarted` it answered
 * with `state: "started"`, or `{ state: "refused", error }`. Kept while the app runs. */
const runNow = new Map();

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

/** The Run now button of a list row or of a failed `run`, the line with how the last one went, and why it is off. */
function runNowHtml(c, { label = "Run now", run = "" } = {}) {
  const blocked = runNowBlocked(c);
  const last = runNow.get(c.id);
  if (blocked) return { button: `<button class="secondary run-now" disabled title="${esc(blocked)}">${label}</button>`, outcome: "", blocked };
  const action = `data-action="run-now"${run ? ` data-run="${esc(run)}"` : ""}`;
  // Not `disabled`, which would drop the focus of the person who pressed it. A press while it starts does nothing.
  if (last?.state === "running") return { button: `<button class="secondary run-now" ${action} aria-disabled="true" aria-busy="true">Starting…</button>`, outcome: "" };
  const button = `<button class="secondary run-now" ${action} title="Start this workflow's session now, without waiting for its trigger">${label}</button>`;
  if (last?.state === "started") {
    const where = last.machine_name || machineName(last.machine);
    const open = `<button class="link" data-action="run-now-open" data-machine="${esc(last.machine)}" data-tab="${esc(last.tab)}">Open session</button>`;
    return { button, outcome: `<p class="run-now-outcome started" role="status">Started on ${esc(where)}. ${open}</p>` };
  }
  if (last?.state === "refused") return { button, outcome: `<p class="run-now-outcome refused" role="alert">Didn't start: ${esc(last.error)}</p>` };
  return { button, outcome: "" };
}

/** Draws the page that shows a Run now again: the list, the runs, or a workflow's own runs. */
function drawRunNow() {
  drawWorkflowRuns();
  if (settingsOpen() && page === "connectors" && (view.name === "list" || view.tab === "runs")) redraw();
}

/** Each group of triggers that starts a workflow, with the first thing its editor says is missing on
 * the way from it, or null when a run of it can go through. */
function workflowWays(c) {
  if (!c.graph?.nodes?.length) return connectorWatches(c).map((watch) => ({ nodes: [{ id: "", watch }], problem: triggerStep(watch).issues?.(c)[0] ?? null }));
  return triggerGroups(c).map((nodes) => {
    const reached = new Set(nodes.map((node) => node.id));
    for (const id of reached) for (const edge of c.graph.edges) if (edge.from === id) reached.add(edge.to);
    const issues = c.graph.nodes.filter((node) => reached.has(node.id)).flatMap((node) => graphNodeIssues(node, c));
    return { nodes, problem: issues[0] ?? null };
  });
}

/** When the soonest schedule among the triggers `nodes` is due, or nothing without one. A run that is not over holds the next one back. */
function workflowNextRun(c, nodes) {
  const now = Date.now();
  const due = nodes
    .filter(({ watch }) => watch?.kind === "schedule")
    .map(({ id, watch }) => ({ id, watch, at: scheduleApi().nextRun(cronText(watch), watch.tz, now) }))
    .filter(({ at }) => at !== null)
    .sort((a, b) => a.at - b.at)[0];
  if (!due) return "";
  const held = workflowRunsUi.runs?.some((run) => run.workflow === c.id && !workflowRunOver(run) && run.subject?.issue?.startsWith(`schedule:${due.id}:`));
  return `Next run ${scheduleApi().whenText(due.at, now, due.watch.tz)}${zoneNote(due.watch)}${held ? ", once the last one ends" : ""}`;
}

/** What a row says under a workflow that is on: `problem` when nothing can start it, else `notes` on
 * its next run and on the triggers that can't start it. */
function workflowStanding(c) {
  const ways = workflowWays(c);
  const blocked = ways.filter((way) => way.problem);
  if (blocked.length === ways.length) return { problem: blocked[0]?.problem ?? "Repair its trigger.", notes: [] };
  const next = workflowNextRun(c, ways.filter((way) => !way.problem).flatMap((way) => way.nodes));
  const some = blocked.length && `${blocked.length === 1 ? "One trigger" : `${blocked.length} triggers`} can't start it. ${blocked[0].problem}`;
  return { problem: null, notes: [next, some].filter(Boolean) };
}

function workflowStarts(c) {
  const watches = connectorWatches(c);
  if (!watches.length || watches.some((w) => !TRIGGERS[w.kind])) return "Unknown trigger";
  return graphTriggers(c).length > 1 ? multiTriggerPhrase(c) : shortWatchPhrase(watches[0]);
}

const WORKFLOW_TABS = [
  { id: "all", label: "All", holds: () => true, empty: "No workflow yet." },
  { id: "on", label: "On", holds: (c) => c.enabled, empty: "No workflow is on." },
  { id: "paused", label: "Paused", holds: (c) => !c.enabled, empty: "No workflow is paused." },
];

function workflowMenuHtml(c) {
  const open = workflowList.menu === c.id;
  const item = (action, label, danger = "") => `<button type="button" data-action="${action}"${danger}>${label}</button>`;
  return `<span class="workflow-more"><button type="button" class="secondary" data-action="workflow-menu" aria-label="More actions for ${esc(c.name)}" aria-expanded="${open}">${icon("ellipsis")}</button>
      ${open ? `<span class="workflow-menu">${item("edit-connector", "Edit")}${item("workflow-history", "Run history")}${item("export-connector", "Export")}${item("delete-workflow", "Delete", ' class="danger"')}</span>` : ""}</span>`;
}

function workflowLastRunHtml(c) {
  const { runs } = workflowRunsUi;
  const run = runs?.find((r) => r.workflow === c.id);
  if (!run) return `<span class="hint">${runs ? "No run yet" : ""}</span>`;
  const status = workflowRunStatus(run);
  return `<button type="button" class="workflow-last" data-action="show-runs" data-run="${esc(run.id)}" title="${esc(status)}. Open this run.">${workflowRunDot(run)}<span class="sr-only">${esc(status)}, </span>${esc(workflowRunAgo(run.started_at))}</button>`;
}

function workflowRowHtml(c) {
  const { problem, notes } = c.enabled ? workflowStanding(c) : { problem: null, notes: [] };
  const run = runNowHtml(c);
  const icons = connectorWatches(c).map((watch) => iconHtml(triggerStep(watch))).join("");
  return `<div class="workflow-row" role="row" data-workflow="${esc(c.id)}" data-on="${c.enabled}"${workflowList.menu === c.id ? " data-menu" : ""}>
    <div class="workflow-name" role="cell"><span class="workflow-icons">${icons || iconHtml()}</span>
      <span class="workflow-text"><button type="button" class="workflow-open" data-action="edit-connector" title="${esc(sentence(c))}"><b>${esc(c.name)}</b></button><span class="hint">${esc(sentence(c))}</span></span></div>
    <div class="workflow-starts" role="cell">${esc(workflowStarts(c))}</div>
    <div class="workflow-status" role="cell">${switchHtml(`data-toggle="enabled" aria-label="${esc(c.name)} is on"`, c.enabled)}
      <span class="workflow-text"><span${problem ? ' class="workflow-problem"' : ""}>${problem ? "Can't start" : c.enabled ? "On" : "Paused"}</span>${(problem ? [problem] : notes).map((note) => `<span class="hint">${esc(note)}</span>`).join("")}</span></div>
    <div class="workflow-ran" role="cell">${workflowLastRunHtml(c)}</div>
    <div class="workflow-actions" role="cell">${run.button}${workflowMenuHtml(c)}</div>
    ${run.outcome ? `<div class="workflow-outcome" role="cell">${run.outcome}</div>` : ""}
  </div>`;
}

/** The rows the tab and the search leave, under a header per project folder when there are several.
 * A search shows its matches in every group, closed or not. */
function workflowRowsHtml() {
  const { holds, empty } = WORKFLOW_TABS.find(({ id }) => id === workflowList.tab);
  const query = workflowList.query.trim();
  const shown = settings.connectors.filter((c) => holds(c) && matchesWords(`${c.name} ${workflowStarts(c)} ${sentence(c)} ${workflowPlace(c)}`, query));
  if (!shown.length) return `<p class="hint" role="status">${query ? `No workflow matches “${esc(query)}”.` : empty}</p>`;
  const groups = new Map();
  for (const c of shown) groups.set(workflowPlace(c), [...(groups.get(workflowPlace(c)) ?? []), c]);
  const names = [...groups.keys()].sort((a, b) => !a - !b || a.localeCompare(b));
  const rowsOf = (name) => {
    const rows = groups.get(name);
    if (groups.size === 1) return rows.map(workflowRowHtml).join("");
    const open = !!query || !workflowList.folded.has(name);
    const head = `${icon("chevron-right")}<span>${esc(name || "No folder")}</span> <span class="count">${rows.length}</span>`;
    return `<div role="rowgroup"><div role="row"><div role="cell" class="workflow-group">${query ? head : `<button type="button" data-action="workflow-group" data-group="${esc(name)}" aria-expanded="${open}">${head}</button>`}</div></div>
      ${open ? rows.map(workflowRowHtml).join("") : ""}</div>`;
  };
  return `<div class="workflow-table" role="table" aria-label="Workflows">
      <div class="workflow-row workflow-heads" role="row">${["Name", "Starts", "Status", "Last run"].map((head) => `<span role="columnheader">${head}</span>`).join("")}<span role="columnheader"><span class="sr-only">Actions</span></span></div>
      ${names.map(rowsOf).join("")}
    </div>`;
}

/** The runs of the last seven days, today's included. Past WORKFLOW_RUNS_KEPT the hub drops the oldest
 * runs of the workflow that has the most, done and failed apart. When that reached into these days,
 * `since` is where the runs are complete from, and only the days from it are counted. */
function workflowWeek(runs, now = Date.now()) {
  const midnight = (back) => {
    const day = new Date(now);
    day.setHours(0, 0, 0, 0);
    return day.setDate(day.getDate() - back);
  };
  const groups = new Map();
  for (const run of runs.filter(workflowRunOver)) {
    const key = `${run.status} ${run.workflow}`;
    groups.set(key, [...(groups.get(key) ?? []), Date.parse(run.started_at)]);
  }
  const most = Math.max(...[...groups.values()].map((group) => group.length));
  const from = Math.max(...[...groups.values()].filter((group) => group.length >= most - 1).map((group) => Math.min(...group)));
  const since = runs.length >= WORKFLOW_RUNS_KEPT && from > midnight(6) ? from : null;
  const days = [6, 5, 4, 3, 2, 1, 0].map((back) => ({ from: midnight(back), to: midnight(back - 1) })).filter(({ to }) => !since || to > since);
  const count = (status, from, to = Infinity) => runs.filter((run) => run.status === status && Date.parse(run.started_at) >= from && Date.parse(run.started_at) < to).length;
  return { since, failed: count("failed", days[0].from), done: count("done", days[0].from), days: days.map(({ from, to }) => ({ from, done: count("done", from, to) })) };
}

function workflowSparkHtml(days) {
  const most = Math.max(1, ...days.map((day) => day.done));
  const named = days.map(({ from, done }) => ({ done, text: `${new Date(from).toLocaleDateString(APP_LOCALE, { weekday: "short", day: "numeric", month: "short" })}: ${done}` }));
  return `<span class="workflow-spark" role="img" aria-label="Succeeded per day. ${named.map((day) => day.text).join(", ")}">${named.map(({ done, text }) => `<i title="${text}"${done ? ` style="height:${Math.round((done / most) * 100)}%"` : ""}></i>`).join("")}</span>`;
}

function workflowCardsHtml() {
  const { runs, error } = workflowRunsUi;
  const week = runs && workflowWeek(runs);
  const span = week?.since ? `since ${scheduleApi().whenText(week.since, Date.now(), browserZone())}` : "7d";
  const number = (n) => `<b>${n ?? "–"}</b>`;
  const card = (label, body, tab) =>
    tab
      ? `<button type="button" class="workflow-card" data-action="show-runs" data-tab="${tab}"><span class="hint">${label}</span><span class="workflow-figure">${body}</span></button>`
      : `<div class="workflow-card"><span class="hint">${label}</span><span class="workflow-figure">${body}</span></div>`;
  const on = settings.connectors.filter((c) => c.enabled).length;
  return `<div class="workflow-cards">
      ${card("Workflows", `${number(settings.connectors.length)}<span class="hint">${on} on</span>`)}
      ${card(`Succeeded ${span}`, `${number(week?.done)}${week ? workflowSparkHtml(week.days) : ""}`)}
      ${card(`${workflowRunDot({ status: "failed" })}Failed ${span}`, number(week?.failed), "failed")}
      ${card(`${workflowRunDot({ status: "waiting" })}Waiting`, number(runs?.filter((run) => run.status === "waiting").length), "waiting")}
      ${card("Run history", `<span>View all</span>`, "all")}
    </div>
    ${error ? `<p class="hint">${esc(error)}</p>` : ""}`;
}

/** What the page says before the account has a workflow. A schedule needs no connector, so nothing has to be connected first. */
const workflowFirstUseHtml = () => `<h2>Workflows</h2>
    ${workflowNotice()}
    <div class="workflow-first">
      <span class="workflow-first-icon">${icon("clock")}</span>
      <h3>What should run on its own?</h3>
      <p class="hint">Pick when it starts and what to do. Each run opens as a session: review it, and merge what is good.</p>
      <div class="actions"><button class="primary" data-action="new-connector">New workflow</button>
        <button class="secondary" data-action="import-connector">Import workflow</button></div>
    </div>
    <section class="trigger-group"><h3>Suggestions</h3>${templateListHtml()}</section>
    <p class="hint workflow-connect">To start from Linear, Slack, GitHub or PostHog, connect it under <button type="button" class="link" data-action="open-connectors">Connectors</button>.</p>`;

function workflowListHtml() {
  if (!settings.connectors.length) return workflowFirstUseHtml();
  const tabs = WORKFLOW_TABS.map(({ id, label, holds }) => [id, `${label} <span class="count">${settings.connectors.filter(holds).length}</span>`]);
  return `<div class="workflow-head"><h2>Workflows</h2>
      <button class="secondary" data-action="import-connector">Import</button>
      <button class="primary" data-action="new-connector">New workflow</button></div>
    <p class="hint${checkedStale() ? " stale" : ""}" id="checked">${esc(checkedText())}</p>
    ${workflowNotice()}
    ${workflowCardsHtml()}
    <div class="workflow-bar">${tabsHtml("Workflows", "workflow-tab", tabs, workflowList.tab)}
      <input type="search" id="workflow-search" aria-label="Search workflows" aria-controls="workflow-rows" placeholder="Search workflows" value="${esc(workflowList.query)}" autocomplete="off" spellcheck="false"></div>
    <div class="workflow-rows" id="workflow-rows">${workflowRowsHtml()}</div>
    ${hub && account && hubUp() ? runnerPicker() : ""}`;
}

/** Closes the open More menu in place: a redraw between a press and its click would lose the click. */
function closeWorkflowMenu() {
  workflowList.menu = null;
  const menu = settingsPage.querySelector(".workflow-menu");
  const more = menu?.parentElement.querySelector('[data-action="workflow-menu"]');
  more?.setAttribute("aria-expanded", "false");
  menu?.closest(".workflow-row").removeAttribute("data-menu");
  menu?.remove();
  return more;
}

addEventListener("mousedown", (e) => workflowList.menu && !e.target.closest(".workflow-more") && closeWorkflowMenu(), true);
// A chosen item closes it too, once its action has read the row it sits in. Delete stays for its second click.
addEventListener("click", (e) => e.target.closest(".workflow-menu button:not(.danger)") && Promise.resolve().then(closeWorkflowMenu));
addEventListener(
  "keydown",
  (e) => {
    if (e.key !== "Escape" || !workflowList.menu || !workflowListShown()) return;
    e.preventDefault();
    e.stopPropagation();
    closeWorkflowMenu()?.focus();
  },
  true,
);

Object.assign(actions, {
  async "run-now"(button) {
    const c = rowWorkflow(button);
    if (!c || runNow.get(c.id)?.state === "running") return;
    runNow.set(c.id, { state: "running" });
    drawRunNow();
    try {
      runNow.set(c.id, { state: "started", ...(await connectorCall("run_workflow", { id: c.id })) });
    } catch (err) {
      runNow.set(c.id, { state: "refused", error: String(err?.message ?? err) });
    }
    drawRunNow();
  },
  "run-now-open"(button) {
    revealTab(button.dataset.machine, button.dataset.tab).catch((err) => {
      const line = button.closest(".run-now-outcome");
      if (line) line.textContent = `Couldn't open that session: ${err?.message ?? err}`;
    });
  },
  "workflow-tab"(button) {
    workflowList.tab = button.dataset.tab;
    redraw();
  },
  "workflow-group"(button) {
    const { group } = button.dataset;
    if (!workflowList.folded.delete(group)) workflowList.folded.add(group);
    redraw();
  },
  "workflow-menu"(button) {
    const { id } = rowWorkflow(button);
    workflowList.menu = workflowList.menu === id ? null : id;
    redraw();
    settingsPage.querySelector(".workflow-menu")?.scrollIntoView({ block: "nearest" });
  },
  "workflow-history"(button) {
    edit(settings.connectors.indexOf(rowWorkflow(button)));
    redraw();
    return actions["editor-tab"]({ dataset: { tab: "runs" } });
  },
  async "delete-workflow"(button) {
    if (!armed(button, "Click again to delete")) return;
    await deleteWorkflow(rowWorkflow(button).id);
    if (workflowListShown()) redraw();
  },
  "open-connectors": () => showPage("integrations"),
});

settingsPage.addEventListener("input", (e) => {
  if (e.target.id !== "workflow-search") return;
  workflowList.query = e.target.value;
  document.getElementById("workflow-rows").innerHTML = workflowRowsHtml();
});

// The switch saves right away, as the workflow's other fields are already saved.
settingsPage.addEventListener("change", async (e) => {
  if (e.target.dataset.toggle !== "enabled") return;
  const c = rowWorkflow(e.target);
  try {
    const saved = await connectorCall("save_connector", { connector: { ...c, enabled: e.target.checked } });
    settings.connectors = settings.connectors.map((known) => (known.id === saved.id ? saved : known));
  } catch (err) {
    e.target.checked = !e.target.checked;
    document.getElementById("checked").textContent = String(err);
    return;
  }
  if (workflowListShown()) redraw();
});

visibleInterval(() => workflowListShown() && loadWorkflowRuns(), 60000);

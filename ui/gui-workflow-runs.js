/** The Workflow runs page, after Workflows: the account's workflow runs, newest first, as
 * `workflow_runs` answers them (crates/core/src/graph/runner.rs `view`). Each row opens to what
 * started the run, what its classify steps answered, its session and every step. Triggers and steps
 * hold text from Slack, Linear, GitHub and PostHog, so every value of the answer goes through `esc`. */

/** How many finished runs the hub keeps, and how many runs to ask it for: those and the live ones. */
const WORKFLOW_RUNS_KEPT = 200;
const WORKFLOW_RUNS_ASKED = 500;

/** `runs` is the last answer, null until the first arrives; `error` says why the last call failed. The Workflows list reads it too. */
let workflowRunsUi = { runs: null, error: null };
let workflowRunsAsked = null;
/** What the page shows of them: a tab, one workflow or all, and the runs open to their detail. */
const workflowRunsView = { tab: "all", workflow: "", open: new Set() };

const WORKFLOW_RUN_STATUS = { running: "Running", waiting: "Waiting", done: "Done", failed: "Failed" };
const workflowRunStatus = (run) => WORKFLOW_RUN_STATUS[run.status] ?? run.status;
const workflowRunOver = (run) => run.status !== "running" && run.status !== "waiting";
const workflowRunDot = (run) => `<i class="run-dot" data-status="${esc(run.status)}"></i>`;

/** The runs page's tabs, as the status each one holds. */
const WORKFLOW_RUN_TABS = [
  { id: "all", label: "All", holds: () => true, empty: "This workflow has no run yet." },
  { id: "failed", label: "Needs another try", holds: (run) => run.status === "failed", empty: "No run needs another try." },
  { id: "waiting", label: "Waiting", holds: (run) => run.status === "waiting", empty: "No run is waiting." },
];

/** What a failed run's reason means and what to do about it. The first match wins; any other reason is shown as it came. */
const WORKFLOW_RUN_TROUBLES = [
  { reason: /free memory|memory free/i, title: "The machine was short on memory", fix: "Close a session there, or lower Keep memory free in Settings › Way of working. Then run it again." },
  { reason: /the most it allows at once/, title: "Too many workers were running in this project", fix: "Wait for one to finish, or raise Workers at once in Settings › Way of working. Then run it again." },
  { reason: /permission pinned cannot read/, title: "A step has a permission pinned can't read", fix: "Open the workflow, choose that step's permission again and save it." },
  { reason: /not signed in for this account|sign in there/, title: "The account isn't signed in on that machine", fix: "Sign it in under Settings › Accounts, or choose another account in the workflow. Then run it again." },
  { reason: /is not connected/, title: "A connector is missing", fix: "Connect it under Connectors, or choose another one in the workflow. Then run it again." },
  { reason: /no machine (of the account )?is online|no machine started the run/i, title: "No machine was online", fix: "Open pinned on one of your machines, then run it again." },
];

/** An RFC 3339 time as `ago` words it, or a dash when the run has none. */
function workflowRunAgo(at) {
  if (!at) return "—";
  const since = ago(Date.parse(at) / 1000);
  return since === "now" ? "just now" : `${since} ago`;
}
const workflowRunStep = (step) => step.name || step.node;

const GITHUB_PR_RUN_EVENTS = {
  opened: "PR opened",
  "checks-passed": "CI passed",
  "checks-failed": "CI failed",
  "changes-requested": "Changes requested",
  approved: "Approved",
  merged: "Merged",
};

/** "Weekdays at 09:00, due 21 Dec 09:00". */
function workflowRunSlot(trigger) {
  const due = Date.parse(trigger.due_at);
  const when = Number.isNaN(due) ? "" : `, due ${scheduleApi().whenText(due, Date.now(), trigger.tz)}${zoneNote(trigger)}`;
  return `${scheduleApi().describeCron(trigger.expr)}${when}`;
}

function workflowRunTriggerSubject(trigger) {
  if (!trigger) return "";
  if (trigger.kind === "schedule") return workflowRunSlot(trigger);
  if (trigger.kind === "issue") return [trigger.identifier, trigger.title].filter(Boolean).join(" ");
  if (trigger.kind === "github-issue") return [trigger.repo && trigger.number ? `${trigger.repo}#${trigger.number}` : "", trigger.title].filter(Boolean).join(" ");
  if (trigger.kind === "github-pr") {
    const ref = trigger.repo && trigger.number ? `${trigger.repo}#${trigger.number}` : "";
    const ev = GITHUB_PR_RUN_EVENTS[trigger.event] ?? trigger.event ?? "";
    const head = [ref, ev].filter(Boolean).join(" · ");
    return [head, trigger.title].filter(Boolean).join(" ");
  }
  if (trigger.kind === "observed") return trigger.title ?? "";
  if (trigger.kind === "slack") return `#${trigger.channelName ?? ""}`;
  return "";
}

/** What the run works on, read from its trigger: the issue, the error, the channel, or each joined part. */
function workflowRunSubject(run) {
  const trigger = run.trigger ?? {};
  if (trigger.kind === "joined") {
    const parts = [];
    for (const part of trigger.triggers ?? []) {
      const text = workflowRunTriggerSubject(part?.input);
      if (text && !parts.includes(text)) parts.push(text);
    }
    if (parts.length) return parts.join(" · ");
    const primary = workflowRunTriggerSubject(trigger.primary);
    const count = (trigger.triggers ?? []).length;
    if (primary) return count > 1 ? `${primary} (${count} triggers)` : primary;
  }
  const single = workflowRunTriggerSubject(trigger);
  if (single) return single;
  if (run.subject?.issue?.startsWith("schedule:")) return "On its schedule";
  return run.subject?.issue ?? [run.subject?.channel, run.subject?.thread].filter(Boolean).join(" · ");
}

function workflowRunTriggerHtml(run) {
  const trigger = run.trigger;
  if (trigger?.kind === "joined") {
    const items = (trigger.triggers ?? [])
      .map((part) => {
        const label = part.node_name || part.node_id || "Trigger";
        const summary = workflowRunTriggerSubject(part.input);
        return `<li><b>${esc(label)}</b>${summary ? ` <span>${esc(summary)}</span>` : ""}<pre>${esc(JSON.stringify(part.input, null, 2))}</pre></li>`;
      })
      .join("");
    return `<ul class="workflow-run-triggers">${items}</ul>`;
  }
  return `<pre>${esc(JSON.stringify(trigger, null, 2))}</pre>`;
}

/** What went wrong in plain words, and a way on: run the workflow again, or open it. */
function workflowRunFailureHtml(run) {
  const why = run.why || "It stopped without saying why.";
  const trouble = WORKFLOW_RUN_TROUBLES.find(({ reason }) => reason.test(why));
  const said = trouble ? `<p>${trouble.fix}</p><p class="hint">${esc(why)}</p>` : `<p class="error">${esc(why)}</p>`;
  const saved = savedWorkflow(run.workflow);
  const again = saved && runNowHtml(saved, { label: "Run again", run: run.id });
  const next = saved
    ? `<div class="actions">${again.button}<button type="button" class="secondary" data-action="open-workflow" data-run="${esc(run.id)}">Open workflow</button></div>
      ${again.outcome}<p class="hint">${esc(again.blocked ?? "Run again opens only the workflow's first session, without what started this run. It is not listed here.")}</p>`
    : `<p class="hint">This workflow was deleted.</p>`;
  return `<div class="workflow-run-failure"><b>${trouble?.title ?? "The run failed"}</b>${said}${next}</div>`;
}

function workflowRunOutcomeHtml(run) {
  if (run.status === "failed") return workflowRunFailureHtml(run);
  const on = run.waiting_on;
  if (!on) return "";
  const workflow = on.workflow === run.workflow ? run.workflow_name : on.workflow;
  return `<p>Waiting on <b>${esc(workflowRunStep(on))}</b> in ${esc(workflow)}</p>`;
}

function workflowRunClassifiedHtml(run) {
  if (!run.classified?.length) return `<p class="hint">No classify step answered</p>`;
  return run.classified
    .map((c) => `<p><b>${esc(workflowRunStep(c))}</b></p><ul>${c.answers.map(([question, answer]) => `<li>${esc(question)}: ${esc(answer)}</li>`).join("")}</ul>`)
    .join("");
}

/** A failed run whose tab this app has can also be forked or rewound from its card. */
function workflowRunSessionHtml(run) {
  const session = run.session;
  const claude = session.claude ? ` · Claude ${esc(session.claude)}` : "";
  if (session.state === "detached") return `<p>Tab closed${claude}</p>`;
  if (session.state !== "live") return `<p>No session</p>`;
  const machine = localIdOf(session.machine);
  const button = (action, label, extra = "") => ` <button type="button" class="secondary" data-action="${action}" data-machine="${esc(machine)}" data-tab="${esc(session.tab)}"${extra}>${label}</button>`;
  const here = tabByKey(keyOf(machine, session.tab));
  const open = here ? button("workflow-run-open", "Open thread") : "";
  // The conversation the run ran in: fork and rewind refuse once the tab has moved on to another.
  const sessionAttr = ` data-session="${esc(session.claude ?? "")}"`;
  const recover = here && run.status === "failed" ? button("workflow-run-fork", "Fork from here", sessionAttr) + button("workflow-run-rewind", "Rewind", sessionAttr) : "";
  return `<p class="workflow-run-session">${esc(machineName(machine))} · ${esc(session.tab)}${claude}${open}${recover}</p>`;
}

function workflowRunStepsHtml(run) {
  const steps = run.steps.map((step) => {
    const elsewhere = step.workflow === run.workflow ? "" : ` <span class="hint">${esc(step.workflow)}</span>`;
    return `<li><span class="hint">${esc(workflowRunAgo(step.at))}</span>${elsewhere} <b>${esc(workflowRunStep(step))}</b> <code>${esc(JSON.stringify(step.what))}</code></li>`;
  });
  return `<ol class="workflow-run-steps">${steps.join("")}</ol>`;
}

function workflowRunHtml(run) {
  return `<details class="workflow-run" data-workflow="${esc(run.workflow)}"${workflowRunsView.open.has(run.id) ? " open" : ""}>
      <summary data-run="${esc(run.id)}">${icon("chevron-right")}<b>${esc(run.workflow_name)}</b> <span class="workflow-run-subject">${esc(workflowRunSubject(run))}</span>
        <span class="workflow-run-when">${esc(workflowRunAgo(run.started_at))}</span>
        <span class="workflow-run-status">${workflowRunDot(run)}${esc(workflowRunStatus(run))}</span></summary>
      <div class="workflow-run-detail">
      ${workflowRunOutcomeHtml(run)}
      <p class="hint">Started ${esc(workflowRunAgo(run.started_at))} · last step ${esc(workflowRunAgo(run.last_step_at))}</p>
      <h3>${run.trigger?.kind === "joined" ? "Triggers" : "Trigger"}</h3>${workflowRunTriggerHtml(run)}
      <h3>Classification</h3>${workflowRunClassifiedHtml(run)}
      <h3>Session</h3>${workflowRunSessionHtml(run)}
      <h3>Steps</h3>${workflowRunStepsHtml(run)}
      </div>
    </details>`;
}

/** The workflows to filter by: the saved ones, then any deleted since it ran. */
function workflowRunFilterHtml(runs) {
  const names = new Map([...settings.connectors.map((c) => [c.id, c.name]), ...runs.filter((run) => !savedWorkflow(run.workflow)).map((run) => [run.workflow, run.workflow_name])]);
  return `<select id="workflow-run-filter" aria-label="Workflow">${options(["", ...names.keys()], (id) => (id ? names.get(id) : "All workflows"), workflowRunsView.workflow)}</select>`;
}

function workflowRunsHtml() {
  const { runs, error } = workflowRunsUi;
  const { tab, workflow } = workflowRunsView;
  const mine = (runs ?? []).filter((run) => !workflow || run.workflow === workflow);
  const tabs = WORKFLOW_RUN_TABS.map(({ id, label, holds }) => [id, `${label} <span class="count">${mine.filter(holds).length}</span>`]);
  const { holds, empty } = WORKFLOW_RUN_TABS.find(({ id }) => id === tab);
  const shown = mine.filter(holds);
  const list = shown.length ? `<div class="workflow-run-list">${shown.map(workflowRunHtml).join("")}</div>` : `<p class="hint">${empty}</p>`;
  const body = runs?.length
    ? `<div class="workflow-bar">${tabsHtml("Runs", "workflow-runs-tab", tabs, tab)}${workflowRunFilterHtml(runs)}</div>${list}`
    : error ? "" : `<p class="hint">${runs ? "No workflow has run yet." : "Loading…"}</p>`;
  const kept = runs?.length >= WORKFLOW_RUNS_KEPT ? ` pinned keeps ${WORKFLOW_RUNS_KEPT} finished runs, and drops the oldest of the workflow that has the most.` : "";
  return `<h2>Workflow runs</h2><p class="hint">What your workflows' triggers started, newest first. A session you start with Run now is not listed.${kept}</p>
    ${error ? `<p class="error">${esc(error)}</p>` : ""}${body}`;
}

function drawWorkflowRuns() {
  if (!settingsOpen() || page !== "workflow-runs") return;
  drawPage(workflowRunsHtml());
}

/** Asks for the runs, and draws the page that shows them when they arrive. The last answer stays up meanwhile. */
async function loadWorkflowRuns() {
  const asked = (workflowRunsAsked = {});
  let answer;
  try {
    answer = { runs: await connectorCall("workflow_runs", { limit: WORKFLOW_RUNS_ASKED }), error: null };
  } catch (e) {
    answer = { runs: workflowRunsUi.runs, error: isOlderPinned(e) ? "Update pinned on the hub to see workflow runs." : String(e?.message ?? e) };
  }
  // A later call asked again, and its answer is the one to draw.
  if (workflowRunsAsked !== asked) return;
  workflowRunsUi = answer;
  drawWorkflowRuns();
  if (workflowListShown()) redraw();
}

/** Forgets the last account's runs when it signs out. */
function resetWorkflowRuns() {
  workflowRunsUi = { runs: null, error: null };
  workflowRunsAsked = null;
  Object.assign(workflowRunsView, { tab: "all", workflow: "", open: new Set() });
}

/** Opens the page on one tab, or on one run open to its detail. */
function openWorkflowRuns({ tab = "all", run = null }) {
  Object.assign(workflowRunsView, { tab, workflow: "" });
  if (run) workflowRunsView.open = new Set([run]);
  showPage("workflow-runs");
  const row = run && settingsPage.querySelector(`summary[data-run="${CSS.escape(run)}"]`);
  row?.focus();
  row?.scrollIntoView({ block: "center" });
}

actions["show-runs"] = (button) => openWorkflowRuns(button.dataset);

actions["workflow-runs-tab"] = (button) => {
  workflowRunsView.tab = button.dataset.tab;
  drawWorkflowRuns();
};

actions["open-workflow"] = (button) => {
  const saved = rowWorkflow(button);
  if (!saved) return;
  if (view.name !== "edit" || view.draft.id !== saved.id) {
    if (unsavedDraft() && !armed(button, "Discard changes?")) return;
    edit(settings.connectors.indexOf(saved));
  }
  view.tab = "settings";
  showPage("connectors");
};

settingsPage.addEventListener("change", (e) => {
  if (e.target.id !== "workflow-run-filter") return;
  workflowRunsView.workflow = e.target.value;
  drawWorkflowRuns();
});

// `toggle` does not bubble, so it is caught on the way down.
settingsPage.addEventListener(
  "toggle",
  (e) => {
    const run = e.target.querySelector?.("summary")?.dataset.run;
    if (run) workflowRunsView.open[e.target.open ? "add" : "delete"](run);
  },
  true,
);

/** Writes why a card action stopped on its session line, as text. */
function workflowRunSay(button, text) {
  const line = button.closest(".workflow-run-session");
  if (line) line.textContent = text;
}

actions["workflow-run-open"] = (button) =>
  revealTab(button.dataset.machine, button.dataset.tab).catch((err) => workflowRunSay(button, `Couldn't open that session: ${err?.message ?? err}`));

/** The sessions a fork or rewind is working on now, by machine and tab: a second click on one does nothing until the first is done. */
const workflowRunBusy = new Set();

/** Runs `act` for the card's session, unless a fork or rewind of it is already under way. */
async function workflowRunOnce(button, act) {
  const key = keyOf(button.dataset.machine, button.dataset.tab);
  if (workflowRunBusy.has(key)) return;
  workflowRunBusy.add(key);
  try {
    await act();
  } finally {
    workflowRunBusy.delete(key);
  }
}

/** The run's tab and the turns of its conversation, read first when this app hasn't yet, or why the
 * card can't fork or rewind it. */
async function workflowRunTurns(button) {
  const tab = tabByKey(keyOf(button.dataset.machine, button.dataset.tab));
  if (!tab) return { why: "That session's tab is gone." };
  if (!threadOf(tab).loaded) await fetchThread(tab);
  const t = threadOf(tab);
  if (t.error) return { why: `Couldn't read that session: ${t.error}` };
  // A read already in flight returns at once from fetchThread, with the thread still unloaded.
  if (!t.loaded) return { why: "Still reading that session. Try again in a moment." };
  if (button.dataset.session && t.session && t.session !== button.dataset.session) return { why: "That session has moved on to another conversation since this run." };
  const turns = turnsFor(t);
  if (!turns.some((turn) => turn.user)) return { why: "That session has no conversation yet." };
  if (turnLive(tab)) return { why: "That session is working. Try again once it stops." };
  return { tab, turns };
}

// Forks through the newest settled response, the one that carries "Fork from this response".
actions["workflow-run-fork"] = (button) =>
  workflowRunOnce(button, async () => {
    const { tab, turns, why } = await workflowRunTurns(button);
    if (why) return workflowRunSay(button, why);
    const answer = turns.findLast((turn) => turn.answer)?.answer;
    if (!answer) return workflowRunSay(button, `Nothing to fork yet: ${agentOf(tab)} hasn't finished a response.`);
    try {
      await forkTab(tab, answer.id);
    } catch (err) {
      workflowRunSay(button, `Couldn't fork that session: ${err?.message ?? err}`);
    }
  });

// Opens the thread on "Edit from here" for its newest prompt; its own dialog asks before anything rewinds.
actions["workflow-run-rewind"] = (button) =>
  workflowRunOnce(button, async () => {
    const { turns, why } = await workflowRunTurns(button);
    if (why) return workflowRunSay(button, why);
    const user = turns.findLast((turn) => turn.user).user;
    try {
      await revealTab(button.dataset.machine, button.dataset.tab);
    } catch (err) {
      return workflowRunSay(button, `Couldn't open that session: ${err?.message ?? err}`);
    }
    await editFromHere(user.id);
  });

settingsSection({ page: "workflow-runs", label: "Workflow runs", icon: "rows-3", show: () => (drawWorkflowRuns(), loadWorkflowRuns()), search: [{ title: "Workflow runs", terms: ["workflow runs history trigger classify steps failed stalled"] }] });

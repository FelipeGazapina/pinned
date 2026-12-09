/** Tells the user that a workflow run failed when it fails, not when someone next opens the
 * workflow: one system notification per run, and a card on Needs you until it is dismissed. The
 * runs come with every check the hub or this Mac pushes (`checked.failed_runs`,
 * crates/core/src/connectors.rs `Connectors::failed_runs`): the last day's, newest first. */

/** The runs already notified and the cards dismissed, by run id, kept on this device. */
const WORKFLOW_ALERTS_SEEN = "pinned.workflow-alerts.seen";
const WORKFLOW_ALERTS_DISMISSED = "pinned.workflow-alerts.dismissed";
/** A run that failed longer ago than this, first heard of now (a device that was off, say), gets a
 * card and no notification. */
const WORKFLOW_ALERT_FRESH_MS = 15 * 60 * 1000;

/** The last check's failed runs, newest first. */
let workflowFailedRuns = [];

function workflowAlertIds(key) {
  try {
    const ids = JSON.parse(globalThis.localStorage?.getItem(key) ?? "[]");
    return new Set(Array.isArray(ids) ? ids : []);
  } catch {
    return new Set();
  }
}

/** Keeps only the ids of runs the check still lists, so the sets never grow past a day of failures. */
function keepWorkflowAlertIds(key, ids, listed) {
  try {
    globalThis.localStorage?.setItem(key, JSON.stringify([...ids].filter((id) => listed.has(id))));
  } catch {}
}

/** The line a notification and a card show: the workflow, then why it failed, cut to one sentence's length. */
function workflowAlertText(failed) {
  const why = String(failed.why ?? "").trim() || "it stopped without saying why";
  return { title: `Workflow failed: ${failed.workflow_name || failed.workflow}`, body: why.length > 240 ? `${why.slice(0, 239)}…` : why };
}

async function notifyWorkflowFailed(failed) {
  const { title, body } = workflowAlertText(failed);
  if (typeof TAURI !== "undefined" && TAURI && typeof invoke === "function") return invoke("notify_os", { title, body }).catch(() => {});
  if (globalThis.Notification?.permission !== "granted") return;
  const registration = await globalThis.navigator?.serviceWorker?.getRegistration();
  registration?.showNotification(title, { body, tag: `workflow:${failed.run}` });
}

/** Reads a check: notifies each run that failed in the last minutes and was not notified here yet,
 * and redraws the cards. `checked` is the check itself, or null when the store has none yet. */
function onWorkflowAlerts(checked, now = Date.now()) {
  const failed = Array.isArray(checked?.failed_runs) ? checked.failed_runs : [];
  const listed = new Set(failed.map((f) => f.run));
  const seen = workflowAlertIds(WORKFLOW_ALERTS_SEEN);
  for (const f of failed) {
    if (seen.has(f.run)) continue;
    seen.add(f.run);
    if (now - Date.parse(f.at) <= WORKFLOW_ALERT_FRESH_MS) notifyWorkflowFailed(f);
  }
  keepWorkflowAlertIds(WORKFLOW_ALERTS_SEEN, seen, listed);
  keepWorkflowAlertIds(WORKFLOW_ALERTS_DISMISSED, workflowAlertIds(WORKFLOW_ALERTS_DISMISSED), listed);
  const changed = JSON.stringify(failed) !== JSON.stringify(workflowFailedRuns);
  workflowFailedRuns = failed;
  if (changed && typeof modelChanged === "function") modelChanged({ repaintThread: false });
}

/** The Needs you cards: each failed run not dismissed here. */
function workflowAlertCards() {
  const dismissed = workflowAlertIds(WORKFLOW_ALERTS_DISMISSED);
  return workflowFailedRuns
    .filter((f) => !dismissed.has(f.run))
    .map((f) => ({ key: `workflow:${f.run}`, kind: "workflow", title: f.workflow_name || f.workflow, where: "Workflow", machine: null, since: Date.parse(f.at) || null, tab: null, ask: null, limit: null, line: workflowAlertText(f).body, confirmation: null, run: f.run }));
}

function dismissWorkflowAlert(run) {
  const dismissed = workflowAlertIds(WORKFLOW_ALERTS_DISMISSED);
  dismissed.add(run);
  keepWorkflowAlertIds(WORKFLOW_ALERTS_DISMISSED, dismissed, new Set(workflowFailedRuns.map((f) => f.run)));
  if (typeof modelChanged === "function") modelChanged({ repaintThread: false });
}

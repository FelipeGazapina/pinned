/** Tells the user what a workflow needs from them when it happens, not when someone next opens the
 * workflow: a run that failed, and an approve step waiting on a person. Each gets one system
 * notification and a card on Needs you. Both come with every check the hub or this Mac pushes
 * (crates/core/src/connectors.rs `Check::failed_runs`, the last day's, and `Check::approvals`). */

/** The runs already notified and the cards dismissed, by run id, kept on this device. */
const WORKFLOW_ALERTS_SEEN = "pinned.workflow-alerts.seen";
const WORKFLOW_ALERTS_DISMISSED = "pinned.workflow-alerts.dismissed";
/** A run that failed longer ago than this, first heard of now (a device that was off, say), gets a
 * card and no notification. */
const WORKFLOW_ALERT_FRESH_MS = 15 * 60 * 1000;

/** The last check's failed runs, newest first, and its approve steps waiting on a person, oldest first. */
let workflowFailedRuns = [];
let workflowApprovals = [];
/** The approvals answered here whose run the next check has not moved on yet, by key. */
const workflowAnswered = new Set();
/** HTML-safe: the key travels through a card's data-key attribute. */
const workflowApprovalKey = (a) => JSON.stringify([a.run, a.node, a.asked_at]);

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
  return notifyWorkflow(workflowAlertText(failed), `workflow:${failed.run}`);
}

async function notifyWorkflow({ title, body }, tag) {
  if (typeof TAURI !== "undefined" && TAURI && typeof invoke === "function") return invoke("notify_os", { title, body }).catch(() => {});
  if (globalThis.Notification?.permission !== "granted") return;
  const registration = await globalThis.navigator?.serviceWorker?.getRegistration();
  registration?.showNotification(title, { body, tag });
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
  const approvals = Array.isArray(checked?.approvals) ? checked.approvals : [];
  for (const a of approvals) {
    const key = workflowApprovalKey(a);
    listed.add(key);
    if (seen.has(key)) continue;
    seen.add(key);
    if (now - Date.parse(a.asked_at) <= WORKFLOW_ALERT_FRESH_MS) notifyWorkflow({ title: `Approve? ${a.workflow_name || a.workflow}`, body: workflowApprovalText(a) }, `approval:${key}`);
  }
  for (const key of workflowAnswered) if (!listed.has(key)) workflowAnswered.delete(key);
  keepWorkflowAlertIds(WORKFLOW_ALERTS_SEEN, seen, listed);
  keepWorkflowAlertIds(WORKFLOW_ALERTS_DISMISSED, workflowAlertIds(WORKFLOW_ALERTS_DISMISSED), listed);
  const changed = JSON.stringify([failed, approvals]) !== JSON.stringify([workflowFailedRuns, workflowApprovals]);
  workflowFailedRuns = failed;
  workflowApprovals = approvals;
  if (changed && typeof modelChanged === "function") modelChanged({ repaintThread: false });
}

/** What an approval card and its notification say: the step's text, or its name when it has none. */
const workflowApprovalText = (a) => String(a.text ?? "").trim() || a.name || "A workflow asks you to approve its next step.";

/** The Needs you cards: each approval not answered here, then each failed run not dismissed here. */
function workflowAlertCards() {
  const dismissed = workflowAlertIds(WORKFLOW_ALERTS_DISMISSED);
  const approvals = workflowApprovals
    .filter((a) => !workflowAnswered.has(workflowApprovalKey(a)))
    .map((a) => ({ key: `approval:${workflowApprovalKey(a)}`, kind: "workflow-approval", title: workflowApprovalText(a), where: a.workflow_name || a.workflow, machine: null, since: Date.parse(a.asked_at) || null, tab: null, ask: null, limit: null, line: `Waits until ${new Date(a.expires_at * 1000).toLocaleString()}`, confirmation: null, approval: a }));
  return approvals.concat(workflowFailedRuns
    .filter((f) => !dismissed.has(f.run))
    .map((f) => ({ key: `workflow:${f.run}`, kind: "workflow", title: f.workflow_name || f.workflow, where: "Workflow", machine: null, since: Date.parse(f.at) || null, tab: null, ask: null, limit: null, line: workflowAlertText(f).body, confirmation: null, run: f.run })));
}

function dismissWorkflowAlert(run) {
  const dismissed = workflowAlertIds(WORKFLOW_ALERTS_DISMISSED);
  dismissed.add(run);
  keepWorkflowAlertIds(WORKFLOW_ALERTS_DISMISSED, dismissed, new Set(workflowFailedRuns.map((f) => f.run)));
  if (typeof modelChanged === "function") modelChanged({ repaintThread: false });
}

/** Forgets the last account's cards when it signs out; the next check fills them again. */
function resetWorkflowAlerts() {
  workflowFailedRuns = [];
  workflowApprovals = [];
  workflowAnswered.clear();
}

/** Sends the person's answer to the approve step on `card`, and drops the card until the next check
 * shows the run moved on. A refused answer (the time ran out, or another device answered first)
 * brings the card back with the next check. */
async function decideWorkflowApproval(card, approve) {
  const a = card.approval;
  const key = workflowApprovalKey(a);
  workflowAnswered.add(key);
  if (typeof modelChanged === "function") modelChanged({ repaintThread: false });
  try {
    await connectorCall("decide_workflow_approval", { run: a.run, node: a.node, asked_at: a.asked_at, approve });
  } catch (error) {
    workflowAnswered.delete(key);
    console.warn("pinned: the approval did not go through:", error);
    if (typeof modelChanged === "function") modelChanged({ repaintThread: false });
  }
}

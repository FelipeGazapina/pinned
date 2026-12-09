/** request-state: where each request stands, in six fixed states. `requestState(tab)` reads a thread
 * and names it: working, needs, stuck, waiting, review or done, or null when the thread has no request
 * to track. A thread is stuck when its turn runs but nothing has moved for STUCK_AFTER_SECONDS. It is
 * ready to review only once it shows proof: a pull request or a TodoWrite list with every step done.
 * Only the user, an orchestrator or a Captain marks it done; a worker never does. */

const STUCK_AFTER_SECONDS = 10 * 60;
const REQUEST_STATES = ["working", "needs", "stuck", "waiting", "review", "done"];
const REQUEST_WORD = { working: "Working", needs: "Needs you", stuck: "Stuck", waiting: "Waiting", review: "Review", done: "Done" };
/** The dot a state draws, from gui-glyph.css: stuck reads as failed, review as the unread blue. */
const REQUEST_GLYPH = { stuck: "failed", review: "unread", done: "done" };

/* pure start */
/** The state of one request from what its thread shows. `idle` is the seconds since anything moved,
 * 0 when the thread's steps are not loaded. `markedAt` and `activeAt` are unix seconds: a mark holds
 * until the thread moves again. */
function requestStateOf({ phase, role, limited, idle, proof, markedAt, activeAt }) {
  if (phase === "asking" || phase === "input") return "needs";
  if (phase === "failed") return limited ? "waiting" : "stuck";
  if (phase === "delegating") return "waiting";
  if (phase === "working") return idle >= STUCK_AFTER_SECONDS ? "stuck" : "working";
  if (phase !== "done") return null;
  if (markedAt && markedAt >= activeAt) return "done";
  return proof && role !== "worker" ? "review" : null;
}

/** "3 of 5" for a TodoWrite list, or "" when the thread has none. */
function stepsLabel(steps) {
  if (!steps?.length) return "";
  return `${steps.filter((s) => s.status === "completed").length} of ${steps.length}`;
}

/** Whether a TodoWrite list is finished: it has steps and every one is completed. */
const stepsFinished = (steps) => !!steps?.length && steps.every((s) => s.status === "completed");

/** The words a card shows for its state: stuck says for how long, review says what the proof is. */
function requestLine({ state, idle, pr, steps }) {
  if (state === "stuck") return idle >= STUCK_AFTER_SECONDS ? `Stuck for ${Math.floor(idle / 60)}m` : "Stopped";
  if (state === "review") return pr ? `PR #${pr} ready to review` : `${stepsLabel(steps)} steps done, ready to review`;
  if (state === "done") return "Done";
  return stepsLabel(steps);
}
/* pure end */

let doneMarks = {};
try {
  doneMarks = JSON.parse(load("gui-done")) ?? {};
} catch {}
onRekey((from, to) => {
  if (!(from in doneMarks)) return;
  doneMarks[to] = doneMarks[from];
  delete doneMarks[from];
  save("gui-done", JSON.stringify(doneMarks));
});

const nowSeconds = () => Date.now() / 1000;
/** The last time anything happened in the thread, in unix seconds. */
const requestActivity = (tab) => Math.max(lastActivity(tab), unixOf(threadOf(tab).items.at(-1)?.at));
const requestSteps = (tab) => threadOf(tab).todos?.steps;
const requestPr = (tab) => (prOf(tab) ?? tab.view.pr)?.number ?? null;

function requestFacts(tab) {
  const t = threadOf(tab);
  const activeAt = requestActivity(tab);
  return {
    phase: phaseOf(tab),
    role: tab.view.role,
    limited: !!tab.view.resume_at,
    idle: t.items.length ? Math.max(0, nowSeconds() - activeAt) : 0,
    proof: !!requestPr(tab) || stepsFinished(requestSteps(tab)),
    markedAt: doneMarks[threadKey(tab)] ?? 0,
    activeAt,
  };
}

function requestState(tab) {
  return requestStateOf(requestFacts(tab));
}

/** The card's one line about its request, or "" when it has none. */
function requestLineOf(tab) {
  const facts = requestFacts(tab);
  const state = requestStateOf(facts);
  return requestLine({ state, idle: facts.idle, pr: requestPr(tab), steps: requestSteps(tab) });
}

/** A worker's finished turn is judged by its Captain or the Orchestrator, never marked by itself. */
const canMarkDone = (tab) => tab.view.role !== "worker";

function markDone(tab) {
  if (!canMarkDone(tab) || requestState(tab) !== "review") return;
  doneMarks[threadKey(tab)] = nowSeconds();
  save("gui-done", JSON.stringify(doneMarks));
  if (guiOn()) renderSidebar();
}

/** How many threads are in each state, over the tabs given. */
function requestCounts(tabs) {
  const counts = Object.fromEntries(REQUEST_STATES.map((s) => [s, 0]));
  for (const tab of tabs) {
    const state = requestState(tab);
    if (state) counts[state]++;
  }
  return counts;
}

/** Threads already flagged stuck, so the alert fires once per stall and the row's minutes keep counting. */
const stuckSeen = new Set();
visibleInterval(() => {
  let changed = stuckSeen.size > 0;
  for (const tab of tabs) {
    const stuck = requestState(tab) === "stuck";
    if (stuck && !stuckSeen.has(tab.key)) {
      stuckSeen.add(tab.key);
      alertStuck(tab);
      changed = true;
    } else if (!stuck && stuckSeen.delete(tab.key)) changed = true;
  }
  if (changed && guiOn()) renderSidebar();
}, 30 * 1000);

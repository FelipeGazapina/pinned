// Auto-settle rules and Organization settings helpers for the sidebar.
// gui-sidebar.js wires them into section routing; node --test drives this file alone.

const AUTO_SETTLE_CHOICES = [
  [null, "Never"],
  [10, "After 10 minutes"],
  [30, "After 30 minutes"],
  [60, "After 1 hour"],
  [120, "After 2 hours"],
  [1440, "After 24 hours"],
];

const AUTO_SETTLE_DEFAULT_MINUTES = 30;
const AUTO_SETTLE_NON_WORKFLOW_CONNECTORS = new Set(["session", "delegate", "captain"]);

function autoSettleLabel(minutes) {
  const known = AUTO_SETTLE_CHOICES.find(([value]) => value === minutes);
  if (known) return known[1];
  if (minutes % 60 === 0) return `After ${minutes / 60} ${minutes === 60 ? "hour" : "hours"}`;
  return `After ${minutes} ${minutes === 1 ? "minute" : "minutes"}`;
}

function autoSettleOptions(minutes) {
  const current = minutes === undefined ? AUTO_SETTLE_DEFAULT_MINUTES : minutes;
  const choices = AUTO_SETTLE_CHOICES.some(([value]) => value === current)
    ? AUTO_SETTLE_CHOICES
    : [...AUTO_SETTLE_CHOICES, [current, autoSettleLabel(current)]];
  return choices
    .map(([value, label]) => `<option value="${value ?? "never"}"${value === current ? " selected" : ""}>${label}</option>`)
    .join("");
}

const autoSettleMinutes = (value) => (value === "never" ? null : Number(value));

function threadSettlementKind(view) {
  if (!view || view.orchestrator_global || view.role === "orchestrator") return "session";
  if (view.role === "worker" || view.role === "reviewer" || view.connector === "delegate") return "worker";
  if (
    typeof view.connector === "string" &&
    view.connector.length > 0 &&
    !AUTO_SETTLE_NON_WORKFLOW_CONNECTORS.has(view.connector) &&
    !view.connector.startsWith("mcp:")
  ) {
    return "workflow";
  }
  return "session";
}

function autoSettleIdleSince({ updated = 0, lastMessageAt = 0, lastPromptAt = 0, lastAgentAt = 0 } = {}) {
  return Math.max(updated || 0, lastMessageAt || 0, lastPromptAt || 0, lastAgentAt || 0);
}

function evaluateSettlement(facts, settings) {
  const isoUnix = (iso) => Date.parse(iso) / 1000 || 0;
  const prEndedAt = (s) => isoUnix(s.state === "merged" ? s.merged_at : s.closed_at);

  if (facts.manualSettledAt && facts.manualSettledAt >= (facts.lastPromptAt || 0)) {
    return { settled: true, reason: "manual" };
  }
  if (facts.pinned) return { settled: false, reason: "pinned" };
  if (facts.noAutoSettle) return { settled: false, reason: "disabled" };
  if (facts.turnLive) return { settled: false, reason: "live" };
  if (facts.delegating) return { settled: false, reason: "delegating" };
  if (facts.waiting) return { settled: false, reason: "waiting" };

  const idleSince = autoSettleIdleSince({
    updated: facts.view?.updated,
    lastMessageAt: facts.view?.last_message_at,
    lastPromptAt: facts.lastPromptAt,
    lastAgentAt: facts.lastAgentAt,
  });
  if (!idleSince) return { settled: false, reason: "no_timestamp" };

  const kind = threadSettlementKind(facts.view);
  const automated = kind === "workflow" || kind === "worker";
  const unsettledAt = facts.unsettledAt || 0;

  const statuses = facts.prStatuses ?? [];
  const hasOpenPr = statuses.some((s) => !s || s.state === "open" || s.state === "draft");
  if (!hasOpenPr && statuses.length > 0) {
    const last = statuses.reduce((a, b) => (!a || prEndedAt(b) > prEndedAt(a) ? b : a), null);
    const latestUser = facts.lastPromptAt || facts.view?.updated || facts.view?.last_message_at || 0;
    if (last && (last.state === "closed" || settings.onMerge) && prEndedAt(last) >= Math.max(latestUser, unsettledAt)) {
      return { settled: true, reason: "pr" };
    }
  }
  if (!automated) {
    if (hasOpenPr) return { settled: false, reason: "open_pr" };
    if (settings.keepPrs && statuses.length > 0) return { settled: false, reason: "keep_prs" };
  }

  const automatedMinutes = settings.automatedMinutes === undefined ? AUTO_SETTLE_DEFAULT_MINUTES : settings.automatedMinutes;
  const graceSecs = automated ? (automatedMinutes ? automatedMinutes * 60 : null) : settings.days ? settings.days * 86400 : null;
  if (!graceSecs) return { settled: false, reason: "off" };

  const since = Math.max(idleSince, unsettledAt);
  return facts.now - since >= graceSecs ? { settled: true, reason: "idle" } : { settled: false, reason: "grace" };
}

// Settled threads detach from the active spawn tree so idle workers leave their Captain's block.
function partitionSettled(list, isSettled) {
  const live = [];
  const settled = [];
  for (const tab of list) (isSettled(tab) ? settled : live).push(tab);
  return { live, settled };
}

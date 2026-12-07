/** Pure portable workflow export/import codec. No DOM. */

export const WORKFLOW_EXPORT_KIND = "pinned-workflow";
export const WORKFLOW_EXPORT_VERSION = 1;
export const MAX_WORKFLOW_FILE_BYTES = 1024 * 1024;

const EFFORTS = new Set(["low", "medium", "high", "xhigh", "max"]);
/** From the narrowest to the widest. */
const PERMISSIONS = new Set(["plan", "manual", "dontAsk", "acceptEdits", "auto", "bypassPermissions"]);
const FIXES = new Set(["off", "ask", "auto"]);
const BY_VALUES = new Set(["anyone", "me", "not-me"]);
const ASSIGNEE_KINDS = new Set(["anyone", "me", "nobody", "user"]);
const SOURCES = new Set(["posthog"]);
const GATES = new Set(["direct", "decide"]);
const FALLBACKS = new Set(["none", "extra", "existing"]);
const JOIN_MATCH_KINDS = new Set(["auto", "any-in-window"]);
const NON_COMBINABLE_TRIGGERS = new Set(["called", "manual"]);
const NON_JOINABLE_TRIGGERS = new Set(["called", "manual", "schedule"]);
const TRIGGER_KINDS = new Set([
  "manual",
  "called",
  "schedule",
  "linear-label",
  "linear-status",
  "linear-assigned",
  "slack-mention",
  "slack-message",
  "observability",
  "github-issue",
  "github-pr",
]);
const GITHUB_PR_EVENTS = new Set(["opened", "checks-passed", "checks-failed", "changes-requested", "approved", "merged"]);
const NODE_TYPES = new Set([
  "trigger",
  "join",
  "classify",
  "switch",
  "talk",
  "session",
  "page",
  "stage-picked",
  "reply",
  "post-in-channel",
  "file-issue",
  "take-issue",
  "move-column",
  "proof",
  "convex-data",
  "bunny-storage",
  "call",
  "stop",
]);
const BUNNY_MODES = new Set(["read_write", "full", "read_only", "off"]);

const isRecord = (v) => typeof v === "object" && v !== null && !Array.isArray(v);
const str = (v) => (typeof v === "string" ? v : "");
const strList = (v) => (Array.isArray(v) ? v.filter((x) => typeof x === "string").map((x) => x.trim()).filter(Boolean) : []);
const byteLength = (text) => new TextEncoder().encode(text).byteLength;

export function workflowFileName(name) {
  const slug = str(name)
    .normalize("NFKD")
    .replace(/\p{M}/gu, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 64)
    .replace(/-+$/g, "");
  return slug ? `${slug}.workflow.json` : "workflow.json";
}

function sanitizeModel(raw) {
  const model = str(raw).trim();
  if (model.startsWith("-")) throw new Error('Model name cannot start with "-".');
  return model;
}

/** A value this app does not know is refused, since any other put in its place could allow more. */
function oneOf(known, raw, unset, what) {
  if (raw === undefined || raw === null || raw === "") return unset;
  if (!known.has(raw)) throw new Error(`Unsupported ${what} "${String(raw)}".`);
  return raw;
}

/** A workspace-specific Linear or GitHub name never goes in a file. Null says the workflow had one, so an import asks for it, and "" is any. */
const privateName = (v) => (v === null || str(v).trim() ? null : "");
const linearScope = (scope) => ({ team: privateName(scope?.team), project: privateName(scope?.project) });

function sanitizeDecide(raw) {
  if (!isRecord(raw)) return null;
  const categories = Array.isArray(raw.categories)
    ? raw.categories.filter(isRecord).map((c) => ({
        name: str(c.name).trim(),
        description: str(c.description),
      }))
    : [];
  const fallback = typeof raw.fallback === "string" && raw.fallback.trim() ? raw.fallback.trim() : null;
  return {
    model: str(raw.model).trim(),
    instructions: str(raw.instructions),
    categories,
    fallback,
  };
}

function sanitizeAsk(raw) {
  if (!isRecord(raw)) return null;
  const questions = Array.isArray(raw.questions)
    ? raw.questions.filter(isRecord).map((q) => ({
        name: str(q.name).trim(),
        ask: str(q.ask),
        choices: strList(q.choices),
        stopOn: strList(q.stopOn ?? q.stop_on),
      }))
    : [];
  return {
    model: str(raw.model).trim(),
    instructions: str(raw.instructions),
    questions,
  };
}

function sanitizeTrigger(raw) {
  if (!isRecord(raw)) throw new Error("Trigger must be an object.");
  const kind = raw.kind;
  if (!TRIGGER_KINDS.has(kind)) throw new Error(`Unsupported trigger kind "${String(kind ?? "")}".`);
  switch (kind) {
    case "manual":
      return { kind: "manual" };
    case "called":
      return { kind: "called" };
    case "schedule": {
      const sched = raw.schedule;
      const isCron = isRecord(sched) && sched.kind === "cron";
      const expr = isCron ? str(sched.expr).trim() : "";
      const tz = str(raw.tz).trim();
      if (!isCron || !expr) throw new Error("Scheduled workflows must use a repeating cron expression.");
      if (!tz) throw new Error("Scheduled workflows must include a timezone.");
      return { kind: "schedule", schedule: { kind: "cron", expr }, tz };
    }
    case "linear-label":
      return { kind: "linear-label" };
    case "linear-status":
      return { kind: "linear-status", from: privateName(raw.from), to: privateName(raw.to), scope: linearScope(raw.scope), by: oneOf(BY_VALUES, raw.by, "anyone", "trigger author") };
    case "linear-assigned": {
      return { kind: "linear-assigned", to: { kind: oneOf(ASSIGNEE_KINDS, raw.to?.kind, "me", "assignee") }, scope: linearScope(raw.scope), by: oneOf(BY_VALUES, raw.by, "anyone", "trigger author") };
    }
    case "slack-mention":
      return { kind: "slack-mention" };
    case "slack-message": {
      const decide = sanitizeDecide(raw.decide);
      return { kind: "slack-message", ...(raw.apps ? { apps: true } : {}), ...(decide ? { decide } : {}) };
    }
    case "observability":
      // Null says the workflow named its PostHog project, so an import asks for one.
      return { kind: "observability", source: { kind: oneOf(SOURCES, raw.source?.kind, "posthog", "error source"), ...(raw.source?.project === null || str(raw.source?.project).trim() ? { project: null } : {}) } };
    case "github-issue":
      return { kind: "github-issue", repo: privateName(raw.repo), label: privateName(raw.label) };
    case "github-pr":
      return {
        kind: "github-pr",
        on: oneOf(GITHUB_PR_EVENTS, raw.on, "opened", "GitHub PR event"),
        repo: privateName(raw.repo),
        base: privateName(raw.base),
        label: privateName(raw.label),
        ...(raw.drafts ? { drafts: true } : {}),
        ...(raw.forks ? { forks: true } : {}),
      };
  }
}

function sanitizeGate(raw) {
  const kind = oneOf(GATES, raw?.kind, "direct", "classify gate");
  if (kind === "direct") return { kind };
  const unsureBelow = Number.isFinite(raw.unsureBelow)
    ? raw.unsureBelow
    : Number.isFinite(raw.unsure_below)
      ? raw.unsure_below
      : 0.6;
  const pageAt = Number.isFinite(raw.pageAt)
    ? raw.pageAt
    : Number.isFinite(raw.page_at)
      ? raw.page_at
      : 0.85;
  return { kind, unsureBelow, pageAt };
}

function sanitizeFallback(raw) {
  const kind = oneOf(FALLBACKS, raw?.kind, "none", "classify fallback");
  return kind === "existing" ? { kind, port: str(raw.port).trim() } : { kind };
}

function sanitizePosition(raw) {
  if (Array.isArray(raw) && raw.length >= 2 && Number.isFinite(raw[0]) && Number.isFinite(raw[1])) {
    return [Math.round(raw[0]), Math.round(raw[1])];
  }
  return [0, 0];
}

function sanitizeWatch(raw) {
  const clean = sanitizeTrigger(raw);
  if (clean.kind === "slack-message") {
    const { decide, ...rest } = clean;
    return rest;
  }
  return clean;
}

function sanitizeNode(raw, { keepWatch = false } = {}) {
  if (!isRecord(raw)) throw new Error("Each graph node must be an object.");
  const id = str(raw.id).trim();
  if (!id) throw new Error("Every graph node must have a non-empty id.");
  const type = raw.type ?? raw.kind;
  if (!NODE_TYPES.has(type)) throw new Error(`Unsupported graph node type "${String(type ?? "")}".`);
  const groupName = str(raw.group_name).trim();
  const base = {
    id,
    name: str(raw.name),
    position: sanitizePosition(raw.position),
    ...(groupName ? { group_name: groupName } : {}),
  };
  switch (type) {
    case "trigger":
      if (keepWatch) {
        if (!isRecord(raw.watch)) throw new Error(`Trigger node "${base.name || base.id}" must include a watch configuration.`);
        return { ...base, type: "trigger", watch: sanitizeWatch(raw.watch) };
      }
      // Single-trigger files take their watch from top-level `trigger`, so a file can never name two.
      return { ...base, type: "trigger" };
    case "join": {
      const matchKind = oneOf(JOIN_MATCH_KINDS, raw.matchBy?.kind ?? raw.match_by?.kind, "auto", "join match mode");
      const rawWindow = raw.windowMinutes ?? raw.window_minutes;
      let windowMinutes = 60;
      if (rawWindow !== undefined && rawWindow !== null) {
        if (typeof rawWindow !== "number" || !Number.isInteger(rawWindow) || rawWindow < 1 || rawWindow > 10080) {
          throw new Error(`Join node "${base.name || base.id}" window must be an integer between 1 and 10080 minutes.`);
        }
        windowMinutes = rawWindow;
      }
      return { ...base, type: "join", matchBy: { kind: matchKind }, windowMinutes };
    }
    case "classify": {
      const questions = Array.isArray(raw.questions)
        ? raw.questions.filter(isRecord).map((q) => ({
            name: str(q.name).trim(),
            ask: str(q.ask),
            choices: Array.isArray(q.choices)
              ? q.choices.filter(isRecord).map((ch) => {
                  const choiceId = str(ch.id?.id ?? ch.id ?? ch.label).trim();
                  return {
                    id: choiceId,
                    label: str(ch.label ?? choiceId),
                    description: str(ch.description),
                  };
                })
              : [],
          }))
        : [];
      const branchOnRaw = raw.branchOn ?? raw.branch_on;
      const branchOn = typeof branchOnRaw === "string" && branchOnRaw.trim() ? branchOnRaw.trim() : null;
      return {
        ...base,
        type: "classify",
        model: str(raw.model).trim(),
        instructions: str(raw.instructions),
        questions,
        ...(branchOn ? { branchOn } : {}),
        gate: sanitizeGate(raw.gate),
        fallback: sanitizeFallback(raw.fallback),
      };
    }
    case "switch": {
      const cases = Array.isArray(raw.cases)
        ? raw.cases.filter(isRecord).map((item) => ({
            id: str(item.id).trim(),
            equals: str(item.equals),
          }))
        : [];
      return {
        ...base,
        type: "switch",
        classify: str(raw.classify).trim(),
        question: str(raw.question).trim(),
        cases,
      };
    }
    case "talk":
      return { ...base, type: "talk", prompt: str(raw.prompt) };
    case "session": {
      // The hub keeps a step's effort as text, ignores its case, and takes the workflow's for one it does not know.
      const effort = str(raw.effort).trim().toLowerCase();
      return {
        ...base,
        type: "session",
        prompt: str(raw.prompt),
        model: sanitizeModel(raw.model),
        effort: EFFORTS.has(effort) ? effort : "",
        permission: oneOf(PERMISSIONS, raw.permission, "", "permission mode"),
        worktree: Boolean(raw.worktree),
        instructions: str(raw.instructions),
      };
    }
    case "page":
      // The hub names a Page step after its Slack group (`lay_decide` in migrate.rs).
      return { ...base, name: "Page a group", type: "page" };
    case "stage-picked":
      return { ...base, type: "stage-picked" };
    case "reply":
      return { ...base, type: "reply", text: str(raw.text) };
    // A channel belongs to the author's workspace, so the file keeps only the message.
    case "post-in-channel":
      return { ...base, type: "post-in-channel", text: str(raw.text) };
    case "file-issue":
      return { ...base, type: "file-issue", title: str(raw.title), description: str(raw.description) };
    case "take-issue":
      return { ...base, type: "take-issue" };
    case "move-column":
      return { ...base, type: "move-column" };
    case "proof":
      return { ...base, type: "proof" };
    case "convex-data":
      // An empty list keeps a step that was limited to some tables from reading them all.
      return { ...base, type: "convex-data", tables: Array.isArray(raw.tables) ? [] : null };
    case "bunny-storage":
      return {
        ...base,
        type: "bunny-storage",
        zone: privateName(raw.zone),
        prefix: privateName(raw.prefix),
        mode: oneOf(BUNNY_MODES, raw.mode, "read_write", "Bunny Storage mode"),
      };
    case "call":
      return { ...base, type: "call" };
    case "stop":
      return { ...base, type: "stop" };
  }
}

function sanitizeGraph(raw, fallbackTrigger = null) {
  if (raw === undefined || raw === null) return null;
  if (!isRecord(raw) || !Array.isArray(raw.nodes) || !Array.isArray(raw.edges)) {
    throw new Error("Workflow graph must contain nodes and edges arrays.");
  }
  const triggerCount = raw.nodes.filter((n) => isRecord(n) && (n.type ?? n.kind) === "trigger").length;
  const keepWatch = triggerCount > 1;
  const nodes = raw.nodes.map((node) => sanitizeNode(node, { keepWatch }));
  const byId = new Map();
  for (const node of nodes) {
    if (byId.has(node.id)) throw new Error(`Duplicate node id "${node.id}".`);
    byId.set(node.id, node);
  }
  const triggers = nodes.filter((n) => n.type === "trigger");
  if (triggers.length === 0) {
    throw new Error("Workflow graph must contain a trigger node.");
  }
  if (triggers.length > 1) {
    for (const t of triggers) {
      if (NON_COMBINABLE_TRIGGERS.has(t.watch?.kind)) {
        throw new Error(`Trigger "${t.name || t.id}" cannot be combined with other triggers.`);
      }
    }
  }
  const triggerIds = new Set(triggers.map((t) => t.id));

  const edges = raw.edges.map((rawEdge) => {
    if (!isRecord(rawEdge) || typeof rawEdge.from !== "string" || typeof rawEdge.port !== "string" || typeof rawEdge.to !== "string") {
      throw new Error("Each graph edge must have string from, port, and to fields.");
    }
    const edge = { from: rawEdge.from.trim(), port: rawEdge.port.trim(), to: rawEdge.to.trim() };
    if (!edge.from || !edge.port || !edge.to) throw new Error("Graph edges cannot have empty from, port, or to fields.");
    if (!byId.has(edge.from)) throw new Error(`Graph edge references unknown source node "${edge.from}".`);
    if (!byId.has(edge.to)) throw new Error(`Graph edge references unknown target node "${edge.to}".`);
    if (triggerIds.has(edge.to)) throw new Error("Nothing may connect into the trigger node.");
    return edge;
  });

  for (const node of nodes) {
    if (node.type === "join") {
      const seen = new Set();
      for (const edge of edges) {
        if (edge.to !== node.id) continue;
        const from = byId.get(edge.from);
        if (from.type !== "trigger") {
          throw new Error(`Join node "${node.name || node.id}" can only join triggers, not "${from.name || from.id}".`);
        }
        const kind = from.watch?.kind ?? fallbackTrigger?.kind;
        if (NON_JOINABLE_TRIGGERS.has(kind)) {
          throw new Error(`Join node "${node.name || node.id}" cannot join trigger "${from.name || from.id}".`);
        }
        if (seen.has(edge.from)) {
          throw new Error(`Join node "${node.name || node.id}" has a duplicate edge from "${from.name || from.id}".`);
        }
        seen.add(edge.from);
      }
      if (seen.size < 2) {
        throw new Error(`Join node "${node.name || node.id}" needs at least two triggers wired into it.`);
      }
      continue;
    }
    if (node.type !== "switch") continue;
    if (node.classify) {
      const target = byId.get(node.classify);
      if (!target || target.type !== "classify") {
        throw new Error(`Switch node "${node.name || node.id}" must reference an existing classify node.`);
      }
      const hasQuestion = target.questions.some((q) => q.name && q.name === node.question);
      if (!hasQuestion) {
        throw new Error(`Switch node "${node.name || node.id}" must reference a question on classify node "${target.name || target.id}".`);
      }
    }
    const seenCases = new Set();
    for (const { id } of node.cases) {
      if (!id || id === "out") {
        throw new Error(`Switch node "${node.name || node.id}" needs a case port name other than "out".`);
      }
      if (seenCases.has(id)) {
        throw new Error(`Switch node "${node.name || node.id}" repeats case port "${id}".`);
      }
      seenCases.add(id);
    }
  }

  return { nodes, edges };
}

function sanitizeBot(raw) {
  if (!isRecord(raw)) return null;
  const once = Boolean(raw.once);
  const limits = raw.limits;
  const validLimits =
    isRecord(limits) &&
    typeof limits.usd === "number" &&
    Number.isFinite(limits.usd) &&
    limits.usd > 0 &&
    typeof limits.minutes === "number" &&
    Number.isFinite(limits.minutes) &&
    Number.isInteger(limits.minutes) &&
    limits.minutes >= 1;
  return {
    once,
    ...(validLimits ? { limits: { usd: limits.usd, minutes: limits.minutes } } : {}),
  };
}

/** The portable workflow in `raw`, a stored workflow or a file. Throws on what it can't carry, so nothing is dropped in silence. */
function portable(raw, name, trigger, bot) {
  const ask = sanitizeAsk(raw.ask);
  const watched = sanitizeTrigger(trigger);
  const graph = sanitizeGraph(raw.graph, watched);
  const botOut = sanitizeBot(bot);
  if (!graph && (ask?.questions.length || watched.decide?.categories.length)) {
    throw new Error("This workflow asks a question before it runs, and has no steps that ask it.");
  }
  return {
    kind: WORKFLOW_EXPORT_KIND,
    version: WORKFLOW_EXPORT_VERSION,
    name,
    model: sanitizeModel(raw.model),
    effort: oneOf(EFFORTS, raw.effort, "high", "effort"),
    permissionMode: oneOf(PERMISSIONS, raw.permissionMode, "auto", "permission mode"),
    worktree: Boolean(raw.worktree),
    proof: raw.proof === undefined ? true : Boolean(raw.proof),
    fix: oneOf(FIXES, raw.fix, "off", "fix setting"),
    instructions: str(raw.instructions),
    trigger: watched,
    ...(ask ? { ask } : {}),
    ...(graph ? { graph } : {}),
    ...(botOut ? { bot: botOut } : {}),
  };
}

export function exportWorkflow(connector, bot = null) {
  const watch = connector.graph?.nodes?.find((n) => (n?.type ?? n?.kind) === "trigger")?.watch;
  return portable(connector, str(connector.name).trim() || str(bot?.name).trim(), connector.trigger ?? watch, bot);
}

/** The file's text. It is read back first, so a file that an import would refuse is never written. */
export function formatWorkflowExport(connector, bot = null) {
  const json = `${JSON.stringify(exportWorkflow(connector, bot), null, 2)}\n`;
  parseWorkflowImport(json);
  return json;
}

export function parseWorkflowImport(input) {
  let raw = input;
  if (typeof input === "string") {
    if (byteLength(input) > MAX_WORKFLOW_FILE_BYTES) {
      throw new Error("Workflow file is too large (limit 1 MB).");
    }
    if (!input.trim()) {
      throw new Error("Paste or choose a workflow JSON file.");
    }
    try {
      raw = JSON.parse(input);
    } catch (err) {
      throw new Error(`Invalid JSON: ${err?.message || "could not parse"}.`);
    }
  }
  if (!isRecord(raw)) {
    throw new Error("Workflow file must contain a JSON object.");
  }
  if (raw.kind !== WORKFLOW_EXPORT_KIND) {
    throw new Error(`Unsupported workflow file kind (expected "${WORKFLOW_EXPORT_KIND}").`);
  }
  if (raw.version !== WORKFLOW_EXPORT_VERSION) {
    throw new Error(`Unsupported workflow version "${String(raw.version ?? "")}" (expected ${WORKFLOW_EXPORT_VERSION}).`);
  }
  const name = str(raw.name).trim();
  if (!name) {
    throw new Error("Workflow must have a non-empty name.");
  }
  return portable(raw, name, raw.trigger, raw.bot);
}

function expandTrigger(trigger) {
  const clean = sanitizeTrigger(trigger);
  switch (clean.kind) {
    case "manual":
      return { kind: "manual" };
    case "called":
      return { kind: "called" };
    case "schedule":
      return { kind: "schedule", schedule: { kind: "cron", expr: clean.schedule.expr }, tz: clean.tz };
    case "linear-label":
      return { kind: "linear-label", label: "" };
    case "linear-status":
      return { kind: "linear-status", from: clean.from, to: clean.to, scope: { ...clean.scope }, by: clean.by };
    case "linear-assigned":
      return {
        kind: "linear-assigned",
        to: clean.to.kind === "user" ? { kind: "user", id: "", name: "" } : { kind: clean.to.kind },
        scope: { ...clean.scope },
        by: clean.by,
      };
    case "slack-mention":
      return { kind: "slack-mention", channel: "" };
    case "slack-message":
      return {
        kind: "slack-message",
        channel: "",
        ...(clean.apps ? { apps: true } : {}),
        decide: clean.decide
          ? {
              model: clean.decide.model,
              instructions: clean.decide.instructions,
              categories: clean.decide.categories.map((cat) => ({
                name: cat.name,
                description: cat.description,
                workflow: null,
                mention: null,
              })),
              fallback: clean.decide.fallback ?? null,
            }
          : { model: "", instructions: "", categories: [], fallback: null },
      };
    case "observability":
      return { kind: "observability", source: { ...clean.source } };
    case "github-issue":
      return { kind: "github-issue", repo: clean.repo, label: clean.label };
    case "github-pr":
      return {
        kind: "github-pr",
        on: clean.on,
        repo: clean.repo,
        base: clean.base,
        label: clean.label,
        ...(clean.drafts ? { drafts: true } : {}),
        ...(clean.forks ? { forks: true } : {}),
      };
    default:
      return { kind: "manual" };
  }
}

function expandWatch(trigger) {
  const expanded = expandTrigger(trigger);
  if (expanded.kind === "slack-message") {
    return { kind: "slack-message", channel: "", ...(expanded.apps ? { apps: true } : {}) };
  }
  return expanded;
}

function expandNode(node, triggerWatch) {
  const base = {
    id: node.id,
    name: node.name,
    position: [node.position[0], node.position[1]],
    ...(node.group_name ? { group_name: node.group_name } : {}),
  };
  switch (node.type) {
    case "trigger":
      return { ...base, type: "trigger", watch: node.watch ? expandWatch(node.watch) : structuredClone(triggerWatch) };
    case "join":
      return { ...base, type: "join", matchBy: { kind: node.matchBy?.kind ?? "auto" }, windowMinutes: node.windowMinutes ?? 60 };
    case "classify":
      return {
        ...base,
        type: "classify",
        model: node.model,
        instructions: node.instructions,
        questions: node.questions.map((q) => ({
          name: q.name,
          ask: q.ask,
          choices: q.choices.map((ch) => ({ id: ch.id, label: ch.label, description: ch.description })),
        })),
        branchOn: node.branchOn ?? null,
        gate: { ...node.gate },
        fallback: { ...node.fallback },
      };
    case "switch":
      return {
        ...base,
        type: "switch",
        classify: node.classify,
        question: node.question,
        cases: node.cases.map((item) => ({ id: item.id, equals: item.equals })),
      };
    case "talk":
      return { ...base, type: "talk", prompt: node.prompt };
    case "session":
      return {
        ...base,
        type: "session",
        prompt: node.prompt,
        folder: "",
        repo: "",
        model: node.model,
        effort: node.effort,
        permission: node.permission,
        account: "",
        worktree: Boolean(node.worktree),
        instructions: node.instructions,
      };
    case "page":
      return { ...base, type: "page", group: "" };
    case "stage-picked":
      return { ...base, type: "stage-picked" };
    case "reply":
      return { ...base, type: "reply", text: node.text };
    case "post-in-channel":
      return { ...base, type: "post-in-channel", channel: "", text: node.text };
    case "file-issue":
      return { ...base, type: "file-issue", team: "", label: "", assignee: "", title: node.title, description: node.description };
    case "take-issue":
      return { ...base, type: "take-issue", issue: "" };
    case "move-column":
      return { ...base, type: "move-column", column: "" };
    case "proof":
      return { ...base, type: "proof" };
    case "convex-data":
      return { ...base, type: "convex-data", connection: "", tables: node.tables };
    case "bunny-storage":
      return { ...base, type: "bunny-storage", zone: node.zone, prefix: node.prefix, mode: node.mode };
    case "call":
      return { ...base, type: "call", workflow: "" };
    case "stop":
      return { ...base, type: "stop" };
    default:
      return base;
  }
}

export function toPersonalDraft(portable, { startingGraph } = {}) {
  const clean = parseWorkflowImport(portable);
  const firstGraphTrigger = clean.graph?.nodes?.find((n) => n.type === "trigger" && n.watch);
  const trigger = expandTrigger(firstGraphTrigger?.watch ?? clean.trigger);
  const triggerWatch = expandWatch(firstGraphTrigger?.watch ?? clean.trigger);
  const draft = {
    id: "",
    name: clean.name,
    enabled: false,
    trigger,
    folder: "",
    repo: "",
    machine: "",
    account: "",
    slackBot: "",
    model: clean.model,
    effort: clean.effort,
    permissionMode: clean.permissionMode,
    worktree: clean.worktree,
    proof: clean.proof,
    fix: clean.fix,
    team: "",
    label: "",
    instructions: clean.instructions,
    columns: { picked: "", coding: "", review: "" },
    ...(clean.ask ? { ask: structuredClone(clean.ask) } : {}),
  };

  if (clean.graph) {
    draft.graph = {
      nodes: clean.graph.nodes.map((node) => expandNode(node, triggerWatch)),
      edges: clean.graph.edges.map((edge) => ({ from: edge.from, port: edge.port, to: edge.to })),
    };
  } else if (typeof startingGraph === "function") {
    draft.graph = startingGraph(draft);
  } else {
    draft.graph = {
      nodes: [
        { id: "trigger-1", name: "Trigger", position: [0, 0], type: "trigger", watch: triggerWatch },
        {
          id: "session-1",
          name: "Run session",
          position: [230, 0],
          type: "session",
          prompt: "",
          folder: "",
          repo: "",
          model: draft.model,
          effort: draft.effort,
          permission: draft.permissionMode,
          account: "",
          worktree: draft.worktree,
          instructions: draft.instructions,
        },
      ],
      edges: [{ from: "trigger-1", port: "out", to: "session-1" }],
    };
  }

  return draft;
}

const TEAM_TRIGGERS = new Set(["manual", "linear-label", "slack-mention", "github-issue", "github-pr"]);
const LINEAR_CHANGE_TRIGGERS = new Set(["linear-status", "linear-assigned"]);
const LINEAR_NODE_TYPES = new Set(["trigger", "session", "talk"]);

function extractSteps(promptText) {
  return str(promptText)
    .split(/\r?\n/)
    .map((line) => line.replace(/^\s*(?:\d+[.)]|[-*])(?:\s+|$)/, "").trim())
    .filter(Boolean);
}

const speaks = (node) => node.type === "session" || node.type === "talk";

/** The nodes a run can reach from the trigger, each branch to its end as the hub runs them, going no further than the ones `until` picks. */
function reached({ nodes, edges }, until = () => false) {
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const found = new Set();
  const visit = (node) => {
    if (found.has(node)) return;
    found.add(node);
    if (!until(node)) for (const edge of edges) if (edge.from === node.id) visit(byId.get(edge.to));
  };
  nodes.filter((n) => n.type === "trigger").forEach(visit);
  return [...found];
}

/** Whether one line of `out` edges joins every node. */
const isLine = ({ nodes, edges }, found) =>
  found.length === nodes.length && edges.length === nodes.length - 1 && edges.every((e) => e.port === "out") && new Set(edges.map((e) => e.from)).size === edges.length;

export function toTeamWizardDraft(portable, { policy = { usd: 5, minutes: 30 }, ceilingTimes = 4, isOwner = false } = {}) {
  const clean = parseWorkflowImport(portable);
  const graph = clean.graph ?? { nodes: [], edges: [] };
  const nodes = reached(graph);
  // The run's session opens with the setup of the first step that speaks to it, and a talk step has none of its own.
  // Each branch can open with another step. The one bot then takes the narrowest of them.
  const modes = [...PERMISSIONS];
  const modeOf = (node) => node.permission || clean.permissionMode;
  const [opener] = reached(graph, speaks).filter(speaks).sort((a, b) => modes.indexOf(modeOf(a)) - modes.indexOf(modeOf(b)));
  const firstSession = opener?.type === "session" ? opener : null;
  const instructions = firstSession?.instructions || clean.instructions;
  const promptNodes = nodes.filter((n) => speaks(n) && str(n.prompt).trim());
  const promptSource = promptNodes.length ? promptNodes.map((n) => n.prompt).join("\n") : instructions;
  const extracted = extractSteps(promptSource);
  const steps = extracted.length ? extracted : [""];

  const triggerNodes = graph.nodes.filter((n) => n.type === "trigger");
  const triggerKind = clean.trigger.kind;
  const triggerAdjusted = triggerNodes.length > 1 || !TEAM_TRIGGERS.has(triggerKind);
  const trigger = triggerAdjusted ? "manual" : triggerKind;
  const nodeById = new Map(graph.nodes.map((n) => [n.id, n]));
  const triggerKinds = triggerNodes.length ? triggerNodes.map((n) => n.watch?.kind) : [triggerKind];
  const hasLinearChangeTrigger = triggerKinds.some((kind) => LINEAR_CHANGE_TRIGGERS.has(kind));
  const hasLinearChangeJoin = graph.nodes.some(
    (n) => n.type === "join" && graph.edges.some((e) => e.to === n.id && LINEAR_CHANGE_TRIGGERS.has(nodeById.get(e.from)?.watch?.kind)),
  );

  const once = Boolean(clean.bot?.once);
  const factor = isOwner ? ceilingTimes : 1;
  const maxUsd = policy.usd * factor;
  const maxMinutes = Math.max(1, Math.round(policy.minutes * factor));

  let limits = { usd: policy.usd, minutes: policy.minutes };
  const rawLimits = clean.bot?.limits;
  if (
    isRecord(rawLimits) &&
    typeof rawLimits.usd === "number" &&
    Number.isFinite(rawLimits.usd) &&
    rawLimits.usd > 0 &&
    typeof rawLimits.minutes === "number" &&
    Number.isFinite(rawLimits.minutes) &&
    rawLimits.minutes > 0
  ) {
    limits = {
      usd: Math.min(rawLimits.usd, maxUsd),
      minutes: Math.min(Math.max(1, Math.round(rawLimits.minutes)), maxMinutes),
    };
  }

  const connectorConfig = {
    model: firstSession?.model || clean.model,
    effort: firstSession?.effort || clean.effort,
    permissionMode: firstSession?.permission || clean.permissionMode,
    worktree: Boolean(clean.worktree || nodes.some((n) => n.worktree)),
    proof: Boolean(clean.proof),
    instructions: promptNodes.length ? instructions : "",
  };

  const hasNonLinearGraph = Boolean(clean.graph && !isLine(graph, nodes)) || nodes.some((n) => !LINEAR_NODE_TYPES.has(n.type));

  return {
    name: clean.name,
    steps,
    trigger,
    triggerAdjusted,
    hasLinearChangeTrigger,
    hasLinearChangeJoin,
    label: trigger === "github-issue" || trigger === "github-pr" ? clean.trigger.label : "",
    channel: "",
    ...(trigger === "github-pr"
      ? {
          prEvent: clean.trigger.on || "opened",
          base: clean.trigger.base,
          drafts: Boolean(clean.trigger.drafts),
          forks: Boolean(clean.trigger.forks),
        }
      : {}),
    once,
    limits,
    connectorConfig,
    hasNonLinearGraph,
  };
}

/** Pure portable workflow export/import codec. No DOM. */

export const WORKFLOW_EXPORT_KIND = "pinned-workflow";
export const WORKFLOW_EXPORT_VERSION = 1;
export const MAX_WORKFLOW_FILE_BYTES = 1024 * 1024;

const EFFORTS = new Set(["low", "medium", "high", "xhigh", "max"]);
const PERMISSIONS = new Set(["manual", "acceptEdits", "auto", "dontAsk", "bypassPermissions", "plan"]);
const FIXES = new Set(["off", "ask", "auto"]);
const BY_VALUES = new Set(["anyone", "me", "not-me"]);
const ASSIGNEE_KINDS = new Set(["anyone", "me", "nobody"]);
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
]);
const NODE_TYPES = new Set([
  "trigger",
  "classify",
  "switch",
  "talk",
  "session",
  "page",
  "stage-picked",
  "reply",
  "file-issue",
  "take-issue",
  "move-column",
  "proof",
  "convex-data",
  "call",
  "stop",
]);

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

function sanitizeModel(raw, { strict = false } = {}) {
  const model = str(raw).trim();
  if (model.startsWith("-")) {
    if (strict) throw new Error('Model name cannot start with "-".');
    return "";
  }
  return model;
}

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

function sanitizeTrigger(raw, { strict = false } = {}) {
  if (!isRecord(raw)) {
    if (strict) throw new Error("Trigger must be an object.");
    return { kind: "manual" };
  }
  const kind = raw.kind;
  if (typeof kind !== "string" || !TRIGGER_KINDS.has(kind)) {
    if (strict) throw new Error(`Unsupported trigger kind "${String(kind ?? "")}".`);
    return { kind: "manual" };
  }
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
      if (!isCron || !expr) {
        if (strict) throw new Error("Scheduled workflows must use a repeating cron expression.");
        return { kind: "manual" };
      }
      if (strict && !tz) throw new Error("Scheduled workflows must include a timezone.");
      return { kind: "schedule", schedule: { kind: "cron", expr }, tz };
    }
    case "linear-label":
      return { kind: "linear-label" };
    case "linear-status":
      return { kind: "linear-status", by: BY_VALUES.has(raw.by) ? raw.by : "anyone" };
    case "linear-assigned": {
      const toKind = ASSIGNEE_KINDS.has(raw.to?.kind) ? raw.to.kind : "me";
      return { kind: "linear-assigned", to: { kind: toKind }, by: BY_VALUES.has(raw.by) ? raw.by : "anyone" };
    }
    case "slack-mention":
      return { kind: "slack-mention" };
    case "slack-message": {
      const decide = sanitizeDecide(raw.decide);
      return { kind: "slack-message", ...(raw.apps ? { apps: true } : {}), ...(decide ? { decide } : {}) };
    }
    case "observability":
      return { kind: "observability", source: { kind: "posthog" } };
    default:
      return { kind: "manual" };
  }
}

function sanitizeGate(raw) {
  if (isRecord(raw) && raw.kind === "decide") {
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
    return { kind: "decide", unsureBelow, pageAt };
  }
  return { kind: "direct" };
}

function sanitizeFallback(raw) {
  if (isRecord(raw) && raw.kind === "extra") return { kind: "extra" };
  if (isRecord(raw) && raw.kind === "existing" && typeof raw.port === "string" && raw.port.trim()) {
    return { kind: "existing", port: raw.port.trim() };
  }
  return { kind: "none" };
}

function sanitizePosition(raw) {
  if (Array.isArray(raw) && raw.length >= 2 && Number.isFinite(raw[0]) && Number.isFinite(raw[1])) {
    return [Math.round(raw[0]), Math.round(raw[1])];
  }
  return [0, 0];
}

function sanitizeNode(raw, { strict = false } = {}) {
  if (!isRecord(raw)) {
    if (strict) throw new Error("Each graph node must be an object.");
    return null;
  }
  const id = str(raw.id).trim();
  if (!id) {
    if (strict) throw new Error("Every graph node must have a non-empty id.");
    return null;
  }
  const type = raw.type ?? raw.kind;
  if (typeof type !== "string" || !NODE_TYPES.has(type)) {
    if (strict) throw new Error(`Unsupported graph node type "${String(type ?? "")}".`);
    return null;
  }
  const groupName = str(raw.group_name).trim();
  const base = {
    id,
    name: str(raw.name),
    position: sanitizePosition(raw.position),
    ...(groupName ? { group_name: groupName } : {}),
  };
  switch (type) {
    case "trigger":
      // What it watches is the file's own `trigger`, so a file can never name two.
      return { ...base, type: "trigger" };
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
    case "session":
      return {
        ...base,
        type: "session",
        prompt: str(raw.prompt),
        model: sanitizeModel(raw.model, { strict }),
        effort: EFFORTS.has(raw.effort) ? raw.effort : "",
        permission: PERMISSIONS.has(raw.permission) ? raw.permission : "",
        worktree: Boolean(raw.worktree),
        instructions: str(raw.instructions),
      };
    case "page":
      return { ...base, type: "page" };
    case "stage-picked":
      return { ...base, type: "stage-picked" };
    case "reply":
      return { ...base, type: "reply", text: str(raw.text) };
    case "file-issue":
      return { ...base, type: "file-issue", title: str(raw.title), description: str(raw.description) };
    case "take-issue":
      return { ...base, type: "take-issue" };
    case "move-column":
      return { ...base, type: "move-column" };
    case "proof":
      return { ...base, type: "proof" };
    case "convex-data":
      return { ...base, type: "convex-data" };
    case "call":
      return { ...base, type: "call" };
    case "stop":
      return { ...base, type: "stop" };
    default:
      return null;
  }
}

function sanitizeGraph(raw, { strict = false } = {}) {
  if (raw === undefined || raw === null) return null;
  if (!isRecord(raw) || !Array.isArray(raw.nodes) || !Array.isArray(raw.edges)) {
    if (strict) throw new Error("Workflow graph must contain nodes and edges arrays.");
    return null;
  }
  const nodes = [];
  const byId = new Map();
  let triggerCount = 0;
  let triggerId = null;

  for (const rawNode of raw.nodes) {
    const node = sanitizeNode(rawNode, { strict });
    if (!node) continue;
    if (byId.has(node.id)) {
      if (strict) throw new Error(`Duplicate node id "${node.id}".`);
      continue;
    }
    byId.set(node.id, node);
    nodes.push(node);
    if (node.type === "trigger") {
      triggerCount += 1;
      triggerId = node.id;
    }
  }

  if (strict) {
    if (triggerCount !== 1) {
      throw new Error(triggerCount === 0 ? "Workflow graph must contain a trigger node." : "Workflow graph must contain only one trigger node.");
    }
  }

  const edges = [];
  for (const rawEdge of raw.edges) {
    if (!isRecord(rawEdge) || typeof rawEdge.from !== "string" || typeof rawEdge.port !== "string" || typeof rawEdge.to !== "string") {
      if (strict) throw new Error("Each graph edge must have string from, port, and to fields.");
      continue;
    }
    const edge = { from: rawEdge.from.trim(), port: rawEdge.port.trim(), to: rawEdge.to.trim() };
    if (!edge.from || !edge.port || !edge.to) {
      if (strict) throw new Error("Graph edges cannot have empty from, port, or to fields.");
      continue;
    }
    if (!byId.has(edge.from)) {
      if (strict) throw new Error(`Graph edge references unknown source node "${edge.from}".`);
      continue;
    }
    if (!byId.has(edge.to)) {
      if (strict) throw new Error(`Graph edge references unknown target node "${edge.to}".`);
      continue;
    }
    if (triggerId && edge.to === triggerId) {
      if (strict) throw new Error("Nothing may connect into the trigger node.");
      continue;
    }
    edges.push(edge);
  }

  if (strict) {
    for (const node of nodes) {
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

export function exportWorkflow(connector, bot = null) {
  const c = isRecord(connector) ? connector : {};
  const b = isRecord(bot) ? bot : null;
  const name = (str(c.name).trim() || str(b?.name).trim());
  const model = sanitizeModel(c.model, { strict: false });
  const effort = EFFORTS.has(c.effort) ? c.effort : "high";
  const permissionMode = PERMISSIONS.has(c.permissionMode) ? c.permissionMode : "auto";
  const worktree = Boolean(c.worktree);
  const proof = c.proof === undefined ? true : Boolean(c.proof);
  const fix = FIXES.has(c.fix) ? c.fix : "off";
  const instructions = str(c.instructions);
  const graph = sanitizeGraph(c.graph, { strict: false });
  const graphWatch = graph && c.graph.nodes.find((n) => (n?.type ?? n?.kind) === "trigger")?.watch;
  const trigger = sanitizeTrigger(isRecord(c.trigger) ? c.trigger : graphWatch);
  const ask = sanitizeAsk(c.ask);
  const botOut = sanitizeBot(b);

  return {
    kind: WORKFLOW_EXPORT_KIND,
    version: WORKFLOW_EXPORT_VERSION,
    name,
    model,
    effort,
    permissionMode,
    worktree,
    proof,
    fix,
    instructions,
    trigger,
    ...(ask ? { ask } : {}),
    ...(graph ? { graph } : {}),
    ...(botOut ? { bot: botOut } : {}),
  };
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
  const model = sanitizeModel(raw.model, { strict: true });
  const effort = EFFORTS.has(raw.effort) ? raw.effort : "high";
  const permissionMode = PERMISSIONS.has(raw.permissionMode) ? raw.permissionMode : "auto";
  const worktree = Boolean(raw.worktree);
  const proof = raw.proof === undefined ? true : Boolean(raw.proof);
  const fix = FIXES.has(raw.fix) ? raw.fix : "off";
  const instructions = str(raw.instructions);
  const trigger = sanitizeTrigger(raw.trigger, { strict: true });
  const ask = sanitizeAsk(raw.ask);
  const graph = raw.graph !== undefined && raw.graph !== null ? sanitizeGraph(raw.graph, { strict: true }) : null;
  const botOut = sanitizeBot(raw.bot);

  return {
    kind: WORKFLOW_EXPORT_KIND,
    version: WORKFLOW_EXPORT_VERSION,
    name,
    model,
    effort,
    permissionMode,
    worktree,
    proof,
    fix,
    instructions,
    trigger,
    ...(ask ? { ask } : {}),
    ...(graph ? { graph } : {}),
    ...(botOut ? { bot: botOut } : {}),
  };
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
      return { kind: "linear-status", from: "", to: "", scope: { team: "", project: "" }, by: clean.by };
    case "linear-assigned":
      return { kind: "linear-assigned", to: { kind: clean.to.kind }, scope: { team: "", project: "" }, by: clean.by };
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
      return { kind: "observability", source: { kind: "posthog" } };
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
      return { ...base, type: "trigger", watch: structuredClone(triggerWatch) };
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
    case "file-issue":
      return { ...base, type: "file-issue", team: "", label: "", assignee: "", title: node.title, description: node.description };
    case "take-issue":
      return { ...base, type: "take-issue", issue: "" };
    case "move-column":
      return { ...base, type: "move-column", column: "" };
    case "proof":
      return { ...base, type: "proof" };
    case "convex-data":
      return { ...base, type: "convex-data", connection: "", tables: null };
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
  const trigger = expandTrigger(clean.trigger);
  const triggerWatch = expandWatch(clean.trigger);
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

const TEAM_TRIGGERS = new Set(["manual", "linear-label", "slack-mention"]);
const LINEAR_NODE_TYPES = new Set(["trigger", "session", "talk"]);

function extractSteps(promptText) {
  return str(promptText)
    .split(/\r?\n/)
    .map((line) => line.replace(/^\s*(?:\d+[.)]|[-*])(?:\s+|$)/, "").trim())
    .filter(Boolean);
}

/** The nodes in the order they run when one line joins them all, or null when the graph branches, loops or leaves one out. */
function singleLine({ nodes, edges }) {
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const next = new Map(edges.filter((e) => e.port === "out").map((e) => [e.from, byId.get(e.to)]));
  const line = new Set();
  for (let node = nodes.find((n) => n.type === "trigger"); node && !line.has(node); node = next.get(node.id)) line.add(node);
  return line.size === nodes.length && edges.length === nodes.length - 1 ? [...line] : null;
}

export function toTeamWizardDraft(portable, { policy = { usd: 5, minutes: 30 }, ceilingTimes = 4, isOwner = false } = {}) {
  const clean = parseWorkflowImport(portable);
  const line = clean.graph ? singleLine(clean.graph) : [];
  const nodes = line ?? clean.graph.nodes;
  const sessionNodes = nodes.filter((n) => n.type === "session");
  const firstSession = sessionNodes[0] ?? null;
  const instructions = firstSession?.instructions || clean.instructions;
  const promptNodes = nodes.filter((n) => (n.type === "session" || n.type === "talk") && str(n.prompt).trim());
  const promptSource = promptNodes.length ? promptNodes.map((n) => n.prompt).join("\n") : instructions;
  const extracted = extractSteps(promptSource);
  const steps = extracted.length ? extracted : [""];

  const triggerKind = clean.trigger.kind;
  const triggerAdjusted = !TEAM_TRIGGERS.has(triggerKind);
  const trigger = triggerAdjusted ? "manual" : triggerKind;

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
    worktree: Boolean(clean.worktree || sessionNodes.some((n) => n.worktree)),
    proof: Boolean(clean.proof),
    instructions: promptNodes.length ? instructions : "",
  };

  const hasNonLinearGraph = !line || nodes.some((n) => !LINEAR_NODE_TYPES.has(n.type));

  return {
    name: clean.name,
    steps,
    trigger,
    triggerAdjusted,
    label: "",
    channel: "",
    once,
    limits,
    connectorConfig,
    hasNonLinearGraph,
  };
}

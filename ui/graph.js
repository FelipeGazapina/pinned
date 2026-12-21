/** Pure graph edits for the workflow editor. No DOM. */

export const COL = 230;
export const TILE = 84;
export const TEXT_W = 150;
/** Label block under the tile, including the gap the canvas leaves above the text. */
export const TEXT_H = 56;
/** Old canvas row. One pitch is the tile plus its label, with a gap so the boxes do not touch. */
export const ROW = 150;
export const OUT = "out";
export const ERROR = "error";
export const FALLBACK = "fallback";
export const NOWHERE = "nowhere";
export const REJECTED = "rejected";
export const EXPIRED = "expired";
/** How long an approve step waits when it names no time, and the most it may: a day, a week. */
export const APPROVE_TIMEOUT = 24 * 60;
export const APPROVE_TIMEOUT_MAX = 7 * 24 * 60;

const DEFAULT_ASK = {
  model: "typesafe-ai/jev",
  instructions: "Classify the request below for an engineering team. Answer from the text only.",
  questions: [
    {
      name: "kind",
      ask: "What does it ask for?",
      choices: [
        { id: "bug", label: "bug", description: "" },
        { id: "question", label: "question", description: "" },
        { id: "critique", label: "critique", description: "" },
        { id: "enhancement", label: "enhancement", description: "" },
      ],
    },
    {
      name: "agent",
      ask: "Can a coding agent handle it on its own, without a person deciding first?",
      choices: [
        { id: "yes", label: "yes", description: "" },
        { id: "no", label: "no", description: "" },
      ],
    },
  ],
};

let seq = 0;
export function resetIds(forTests = 0) {
  seq = forTests;
}

function newId(prefix, graph) {
  const used = new Set(graph?.nodes?.map((node) => node.id) ?? []);
  let id;
  do {
    seq += 1;
    id = `${prefix}-${seq}`;
  } while (used.has(id));
  return id;
}

function clone(value) {
  return JSON.parse(JSON.stringify(value));
}

function nodeKind(node) {
  return node.type ?? node.kind;
}

function edgeKey(e) {
  return `${e.from}\0${e.port}\0${e.to}`;
}

function findEdgeIndex(graph, edge) {
  const key = edgeKey(edge);
  return graph.edges.findIndex((e) => edgeKey(e) === key);
}

/** Output ports for a node, in draw order. Talk and session steps also wire `error`,
 * which runs when their turn fails instead of `out`. */
export function ports(node) {
  const type = nodeKind(node);
  if (type === "stop") return [];
  if (type === "approve") return [{ id: OUT, label: "approved" }, { id: REJECTED, label: "rejected" }, { id: EXPIRED, label: "expired" }];
  if (type === "talk" || type === "session") return [{ id: OUT, label: "" }, { id: ERROR, label: "error" }];
  if (type === "switch") {
    const list = (node.cases ?? []).map((item) => ({ id: String(item.id), label: item.equals ?? "" }));
    list.push({ id: OUT, label: "otherwise" });
    return list;
  }
  if (type !== "classify") return [{ id: OUT, label: "" }];

  const branchOn = node.branchOn ?? node.branch_on ?? null;
  if (!branchOn) return [{ id: OUT, label: "" }];

  const question = (node.questions ?? []).find((q) => q.name === branchOn);
  const list = [];
  for (const choice of question?.choices ?? []) {
    const id = choice.id?.id ?? choice.id ?? choice.label;
    list.push({ id: String(id), label: choice.label ?? String(id) });
  }
  const fallback = node.fallback ?? { kind: "none" };
  if (fallback.kind === "extra") list.push({ id: FALLBACK, label: "fallback" });
  const gate = node.gate ?? { kind: "direct" };
  if (gate.kind === "decide") list.push({ id: NOWHERE, label: "nowhere" });
  return list;
}

/** Puts a switch on `vars.outcome` after session step `sessionId`, with a case per outcome it
 * reports. What the step led to before moves to the switch's otherwise. Null when it reports none. */
export function branchOnOutcomes(graph, sessionId) {
  const session = nodeById(graph, sessionId);
  const outcomes = [...new Set((session?.outcomes ?? []).map((o) => String(o).trim()).filter(Boolean))];
  if (!outcomes.length) return null;
  const cases = [];
  for (const equals of outcomes) cases.push({ id: nextCaseId(cases, equals), equals });
  const switchNode = { ...newNode("switch", graph), name: "Route on outcome", classify: "", question: "", value: "vars.outcome", cases };
  const after = graph.edges.filter((e) => e.from === sessionId && e.port === OUT);
  let next = { ...graph, edges: graph.edges.filter((e) => !after.includes(e)) };
  next = append(next, sessionId, OUT, switchNode);
  for (const e of after) next = connect(next, switchNode.id, OUT, e.to);
  return { graph: next, switchId: switchNode.id };
}

export function nextCaseId(cases, equals = "") {
  const used = new Set((cases ?? []).map((item) => String(item.id)));
  used.add(OUT);
  const text = String(equals ?? "").trim();
  const base = text && !/\s/.test(text) ? text : "";
  if (base && !used.has(base)) return base;
  const stem = base || "case";
  for (let i = 1; i < 1000; i += 1) {
    const id = `${stem}-${i}`;
    if (!used.has(id)) return id;
  }
  return `case-${used.size + 1}`;
}

function nearestClassify(graph, upstreamId) {
  const classifies = graph.nodes.filter((n) => nodeKind(n) === "classify");
  if (!classifies.length) return null;
  if (upstreamId) {
    const incoming = new Map();
    for (const edge of graph.edges) {
      const list = incoming.get(edge.to);
      if (list) list.push(edge.from);
      else incoming.set(edge.to, [edge.from]);
    }
    const seen = new Set();
    const queue = [upstreamId];
    while (queue.length) {
      const id = queue.shift();
      if (!id || seen.has(id)) continue;
      seen.add(id);
      const node = nodeById(graph, id);
      if (node && nodeKind(node) === "classify") return node;
      for (const prev of incoming.get(id) ?? []) queue.push(prev);
    }
    return null;
  }
  return classifies.reduce((best, node) => {
    if (!best) return node;
    const [bx, by] = best.position;
    const [x, y] = node.position;
    if (x !== bx) return x > bx ? node : best;
    if (y !== by) return y < by ? node : best;
    return String(node.id) < String(best.id) ? node : best;
  }, null);
}

const LINEAR_WATCH_KINDS = new Set(["linear-label", "linear-status", "linear-assigned"]);
const SLACK_WATCH_KINDS = new Set(["slack-mention", "slack-message", "called"]);
const NON_COMBINABLE_WATCH_KINDS = new Set(["called", "manual"]);
export const NON_JOINABLE_WATCH_KINDS = new Set(["called", "manual", "schedule"]);
const NEEDS_THREAD = new Set(["reply", "page", "file-issue", "take-issue"]);
const NEEDS_THREAD_OR_ISSUE = new Set(["reply", "page", "file-issue", "take-issue", "move-column", "stage-picked"]);

function uniqueName(used, base) {
  let name = base;
  for (let i = 2; used.has(name); i += 1) name = `${base} ${i}`;
  return name;
}

export function newNode(type, graph, upstreamId, watch) {
  const id = newId(type, graph);
  const used = new Set((graph?.nodes ?? []).map((n) => n.name));
  const name = uniqueName(used, type);

  const base = { id, name, position: [0, 0] };
  switch (type) {
    case "trigger": {
      const existing = triggersOf(graph);
      const preferY = existing.length ? Math.max(...existing.map((n) => n.position[1])) + ROW : 0;
      const node = { ...base, name: uniqueName(used, "Trigger"), type: "trigger", watch: watch ? watchOf(watch) : { kind: "called" } };
      if (graph?.nodes?.length) node.position = [0, clearY(graph, { ...node, position: [0, preferY] })];
      return node;
    }
    case "join":
      return { ...base, name: uniqueName(used, "Join"), type: "join", matchBy: { kind: "auto" }, windowMinutes: 60 };
    case "classify":
      return {
        ...base,
        type: "classify",
        model: DEFAULT_ASK.model,
        instructions: DEFAULT_ASK.instructions,
        questions: clone(DEFAULT_ASK.questions),
        branchOn: "kind",
        gate: { kind: "direct" },
        fallback: { kind: "none" },
      };
    case "switch": {
      const classify = nearestClassify(graph, upstreamId);
      const question = classify?.questions?.[0]?.name ?? "";
      let switchName = question ? `Stops on ${question}` : "switch";
      if (used.has(switchName)) {
        const stem = switchName;
        for (let i = 2; used.has(switchName); i += 1) switchName = `${stem} ${i}`;
      }
      return { ...base, name: switchName, type: "switch", classify: classify?.id ?? "", question, cases: [] };
    }
    case "talk":
      return { ...base, type: "talk", prompt: "" };
    case "reply":
      return { ...base, type: "reply", text: "" };
    case "post-in-channel":
      return { ...base, name: uniqueName(used, "Post in a channel"), type: "post-in-channel", channel: "", text: "" };
    case "file-issue":
      return { ...base, type: "file-issue", team: "", label: "", assignee: "", title: "", description: "" };
    case "take-issue":
      return { ...base, type: "take-issue", issue: "" };
    case "move-column":
      return { ...base, type: "move-column", column: "" };
    case "proof":
      return { ...base, type: "proof" };
    case "convex-data":
      return { ...base, type: "convex-data", connection: "", tables: null };
    case "bunny-storage": {
      let bunnyName = "Bunny Storage";
      for (let i = 2; used.has(bunnyName); i += 1) bunnyName = `Bunny Storage ${i}`;
      return { ...base, name: bunnyName, type: "bunny-storage", zone: "", prefix: "", mode: "read_write" };
    }
    case "session":
      return { ...base, type: "session", prompt: "", folder: "", repo: "", model: "", effort: "", permission: "", account: "", worktree: false, instructions: "" };
    case "page":
      return { ...base, type: "page", group: "" };
    case "stage-picked":
      return { ...base, type: "stage-picked" };
    case "call":
      return { ...base, type: "call", workflow: "" };
    case "approve":
      return { ...base, name: uniqueName(used, "Approve"), type: "approve", text: "", timeoutMinutes: APPROVE_TIMEOUT };
    case "stop":
      return { ...base, type: "stop" };
    default:
      throw new Error(`unknown node type ${type}`);
  }
}

function nodeById(graph, id) {
  return graph.nodes.find((n) => n.id === id);
}

export function nodeHeight(node) {
  const n = ports(node).length;
  return n > 2 ? Math.max(TILE, n * 28 + 16) : TILE;
}

function nodeBox(node) {
  const h = nodeHeight(node);
  const [x, y] = node.position;
  return { id: node.id, left: x - TEXT_W / 2, right: x + TEXT_W / 2, top: y - h / 2, bottom: y + h / 2 + TEXT_H };
}

function intersects(a, b) {
  return a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
}

/** Boxes in graph coordinates. `bottom` includes the label under the tile. */
export function layout(graph) {
  return graph.nodes.map(nodeBox);
}

/** One titled box per named group, around its member nodes, n8n's group boxes. */
export function groups(graph) {
  const boxes = layout(graph);
  const byId = new Map(boxes.map((box) => [box.id, box]));
  const members = new Map();
  for (const node of graph.nodes) {
    const name = (node.group_name ?? "").trim();
    if (!name) continue;
    const box = byId.get(node.id);
    if (!box) continue;
    if (!members.has(name)) members.set(name, []);
    members.get(name).push(box);
  }
  const PAD = 24;
  return [...members].map(([name, boxes]) => ({
    name,
    left: Math.min(...boxes.map((b) => b.left)) - PAD,
    right: Math.max(...boxes.map((b) => b.right)) + PAD,
    top: Math.min(...boxes.map((b) => b.top)) - PAD - 20,
    bottom: Math.max(...boxes.map((b) => b.bottom)) + PAD,
  }));
}

/** Pairs of node ids whose boxes intersect, labels included. */
export function collisions(boxes) {
  const hits = [];
  for (let i = 0; i < boxes.length; i += 1) {
    for (let j = i + 1; j < boxes.length; j += 1) {
      if (intersects(boxes[i], boxes[j])) hits.push([boxes[i].id, boxes[j].id]);
    }
  }
  return hits;
}

function fanY(node, portId) {
  const list = ports(node);
  const n = Math.max(1, list.length);
  const idx = Math.max(0, list.findIndex((p) => p.id === portId));
  return node.position[1] + (idx - (n - 1) / 2) * ROW;
}

function clearY(graph, node) {
  const [x, prefer] = node.position;
  const blocked = graph.nodes.filter((n) => Math.abs(n.position[0] - x) < TEXT_W).map(nodeBox);
  for (let i = 0; i < 48; i += 1) {
    const y = prefer + (i === 0 ? 0 : (i % 2 ? 1 : -1) * Math.ceil(i / 2) * ROW);
    const box = nodeBox({ ...node, position: [x, y] });
    if (!blocked.some((b) => intersects(box, b))) return y;
  }
  return prefer + 48 * ROW;
}

/** Insert `newNode` on `edge`. The new node takes the target's column. Every node at or right of that column moves one column right. */
export function splice(graph, edge, newNode) {
  const idx = findEdgeIndex(graph, edge);
  if (idx < 0) throw new Error("edge not found");
  const from = nodeById(graph, edge.from);
  const to = nodeById(graph, edge.to);
  if (!from || !to) throw new Error("edge endpoints missing");

  const insertX = to.position[0];
  const shifted = graph.nodes.map((n) => (n.position[0] >= insertX ? { ...n, position: [n.position[0] + COL, n.position[1]] } : n));
  const placed = { ...newNode, position: [insertX, to.position[1]] };
  placed.position = [insertX, clearY({ nodes: shifted }, placed)];
  const nodes = [...shifted, placed].sort((a, b) => a.position[0] - b.position[0] || String(a.id).localeCompare(String(b.id)));
  const outPort = ports(placed)[0]?.id ?? OUT;
  const edges = graph.edges.slice();
  edges.splice(idx, 1, { from: edge.from, port: edge.port, to: placed.id }, { from: placed.id, port: outPort, to: edge.to });
  return { nodes, edges };
}

/** Connect a dangling port to a new node one column to the right, on a row that does not cover a neighbor. */
export function append(graph, fromNode, port, newNode) {
  const from = nodeById(graph, fromNode);
  if (!from) throw new Error("from node missing");
  const x = from.position[0] + COL;
  const placed = { ...newNode, position: [x, fanY(from, port)] };
  placed.position = [x, clearY(graph, placed)];
  return {
    nodes: [...graph.nodes, placed],
    edges: [...graph.edges, { from: fromNode, port, to: placed.id }],
  };
}

export function connect(graph, from, port, to) {
  if (!nodeById(graph, from) || !nodeById(graph, to)) throw new Error("unknown node");
  if (!ports(nodeById(graph, from)).some((p) => p.id === port)) throw new Error("invalid port");
  const edge = { from, port, to };
  if (findEdgeIndex(graph, edge) >= 0) return graph;
  return { ...graph, edges: [...graph.edges, edge] };
}

export function disconnect(graph, edge) {
  const idx = findEdgeIndex(graph, edge);
  if (idx < 0) return graph;
  const edges = graph.edges.slice();
  edges.splice(idx, 1);
  return { ...graph, edges };
}

export function move(graph, nodeId, position) {
  return {
    ...graph,
    nodes: graph.nodes.map((n) => (n.id === nodeId ? { ...n, position: [position[0], position[1]] } : n)),
  };
}

export function remove(graph, nodeId) {
  const node = nodeById(graph, nodeId);
  if (!node) return graph;
  const outPorts = ports(node);
  const incoming = graph.edges.filter((e) => e.to === nodeId);
  const outgoing = graph.edges.filter((e) => e.from === nodeId);
  const edges = graph.edges.filter((e) => e.from !== nodeId && e.to !== nodeId);

  // Deleting a node bridges its out chain; error edges end with it.
  const outTargets = outPorts.some((p) => p.id === OUT) ? outgoing.filter((e) => e.port === OUT) : [];
  if (outTargets.length) {
    const seen = new Set(edges.map(edgeKey));
    for (const inn of incoming) {
      for (const out of outTargets) {
        const bridged = { from: inn.from, port: inn.port, to: out.to };
        const key = edgeKey(bridged);
        if (!seen.has(key)) {
          seen.add(key);
          edges.push(bridged);
        }
      }
    }
  }

  return { nodes: graph.nodes.filter((n) => n.id !== nodeId), edges };
}

export function triggersOf(graph) {
  return (graph?.nodes ?? []).filter((n) => nodeKind(n) === "trigger");
}

export function joinInputs(graph, joinId) {
  const seen = new Set();
  const result = [];
  for (const e of graph?.edges ?? []) {
    if (e.to !== joinId || seen.has(e.from)) continue;
    const from = nodeById(graph, e.from);
    if (from && nodeKind(from) === "trigger") {
      seen.add(e.from);
      result.push(from);
    }
  }
  return result;
}

export function isAllLinearJoin(graph, joinId) {
  const inputs = joinInputs(graph, joinId);
  return inputs.length >= 2 && inputs.every((n) => LINEAR_WATCH_KINDS.has(n.watch?.kind));
}

export function orTargets(graph, triggerId) {
  const edges = graph?.edges ?? [];
  const targets = [];
  const seen = new Set();
  const joins = [];
  const joinSeen = new Set();
  for (const e of edges) {
    if (e.from !== triggerId) continue;
    const target = nodeById(graph, e.to);
    if (!target) continue;
    if (nodeKind(target) === "join") {
      if (!joinSeen.has(target.id)) {
        joinSeen.add(target.id);
        joins.push(target.id);
      }
    } else if (!seen.has(target.id)) {
      seen.add(target.id);
      targets.push(target.id);
    }
  }
  for (const joinId of joins) {
    for (const e of edges) {
      if (e.from !== joinId) continue;
      const target = nodeById(graph, e.to);
      if (!target || nodeKind(target) === "join" || seen.has(target.id)) continue;
      seen.add(target.id);
      targets.push(target.id);
    }
  }
  return targets;
}

export function addTrigger(graph, watch, options = {}) {
  const trigger = newNode("trigger", graph, undefined, watch);
  const mode = options?.mode;

  if (mode === "or") {
    const rawTargets =
      options.connectTo !== undefined && options.connectTo !== null
        ? Array.isArray(options.connectTo)
          ? options.connectTo
          : [options.connectTo]
        : options.fromTriggerId
          ? orTargets(graph, options.fromTriggerId)
          : [];
    const edges = graph.edges.slice();
    const seen = new Set(edges.map(edgeKey));
    for (const to of rawTargets) {
      if (!to || !nodeById(graph, to)) continue;
      const edge = { from: trigger.id, port: OUT, to };
      const key = edgeKey(edge);
      if (!seen.has(key)) {
        seen.add(key);
        edges.push(edge);
      }
    }
    return { graph: { nodes: [...graph.nodes, trigger], edges }, triggerId: trigger.id, joinId: null };
  }

  if (mode === "join" && options?.joinId && nodeById(graph, options.joinId)) {
    return {
      graph: {
        nodes: [...graph.nodes, trigger],
        edges: [...graph.edges, { from: trigger.id, port: OUT, to: options.joinId }],
      },
      triggerId: trigger.id,
      joinId: options.joinId,
    };
  }

  if (mode === "and" && options?.withTriggerId) {
    const withNode = nodeById(graph, options.withTriggerId);
    if (!withNode) throw new Error("withTriggerId not found");

    const existingJoins = [];
    const existingJoinSet = new Set();
    const directOutgoing = [];
    for (const e of graph.edges) {
      if (e.from !== options.withTriggerId) continue;
      const target = nodeById(graph, e.to);
      if (target && nodeKind(target) === "join") {
        if (!existingJoinSet.has(target.id)) {
          existingJoinSet.add(target.id);
          existingJoins.push(target.id);
        }
      } else {
        directOutgoing.push(e);
      }
    }

    if (existingJoins.length && !directOutgoing.length) {
      const edges = graph.edges.slice();
      const seen = new Set(edges.map(edgeKey));
      for (const jId of existingJoins) {
        const edge = { from: trigger.id, port: OUT, to: jId };
        const key = edgeKey(edge);
        if (!seen.has(key)) {
          seen.add(key);
          edges.push(edge);
        }
      }
      return {
        graph: { nodes: [...graph.nodes, trigger], edges },
        triggerId: trigger.id,
        joinId: existingJoins[0],
      };
    }

    const joinX = withNode.position[0] + COL;
    const shifted = graph.nodes.map((n) => (n.position[0] >= joinX ? { ...n, position: [n.position[0] + COL, n.position[1]] } : n));
    const withAll = { nodes: [...shifted, trigger], edges: graph.edges };
    const join = newNode("join", withAll);
    const preferY = Math.round((withNode.position[1] + trigger.position[1]) / 2);
    join.position = [joinX, clearY(withAll, { ...join, position: [joinX, preferY] })];

    const directSet = new Set(directOutgoing);
    const edges = graph.edges.filter((e) => !directSet.has(e));
    const seen = new Set(edges.map(edgeKey));
    const pushEdge = (edge) => {
      const key = edgeKey(edge);
      if (!seen.has(key)) {
        seen.add(key);
        edges.push(edge);
      }
    };
    for (const jId of existingJoins) {
      pushEdge({ from: trigger.id, port: OUT, to: jId });
    }
    pushEdge({ from: options.withTriggerId, port: OUT, to: join.id });
    pushEdge({ from: trigger.id, port: OUT, to: join.id });
    for (const e of directOutgoing) {
      pushEdge({ from: join.id, port: OUT, to: e.to });
    }

    return {
      graph: { nodes: [...shifted, trigger, join], edges },
      triggerId: trigger.id,
      joinId: join.id,
    };
  }

  return { graph: { nodes: [...graph.nodes, trigger], edges: graph.edges.slice() }, triggerId: trigger.id, joinId: null };
}

export function joinProblem(graph, node) {
  if (nodeKind(node) !== "join") return null;
  const windowMinutes = node.windowMinutes ?? node.window_minutes ?? 60;
  if (typeof windowMinutes !== "number" || !Number.isInteger(windowMinutes) || windowMinutes < 1 || windowMinutes > 10080) {
    return `“${node.name}” window must be between 1 and 10080 minutes.`;
  }
  const seen = new Set();
  for (const e of graph.edges) {
    if (e.to !== node.id) continue;
    const from = nodeById(graph, e.from);
    if (!from) continue;
    if (nodeKind(from) !== "trigger") return `“${node.name}” can only join triggers, not “${from.name}”.`;
    if (NON_JOINABLE_WATCH_KINDS.has(from.watch?.kind)) return `“${node.name}” cannot join trigger “${from.name}”.`;
    if (seen.has(e.from)) return `“${node.name}” has a duplicate edge from “${from.name}”.`;
    seen.add(e.from);
  }
  if (seen.size < 2) return `“${node.name}” needs at least two triggers wired into it.`;
  return null;
}

function watchProvidesThread(watch) {
  return SLACK_WATCH_KINDS.has(watch?.kind);
}

function watchProvidesIssue(watch) {
  return LINEAR_WATCH_KINDS.has(watch?.kind);
}

function subjectlessLabel(kind) {
  if (kind === "github-issue") return "a GitHub issue trigger";
  if (kind === "github-pr") return "a GitHub pull request trigger";
  if (kind === "observability") return "an observability trigger";
  if (kind === "schedule") return "a schedule trigger";
  return "a GitHub or observability trigger";
}

function capabilityRoots(graph) {
  const roots = [];
  for (const node of graph?.nodes ?? []) {
    const type = nodeKind(node);
    if (type === "trigger") {
      if (node.watch?.kind === "manual") continue;
      roots.push([node.id, watchProvidesThread(node.watch), watchProvidesIssue(node.watch), node.watch?.kind ?? ""]);
    } else if (type === "join") {
      const inputs = joinInputs(graph, node.id);
      const hasThread = inputs.some((n) => watchProvidesThread(n.watch));
      const hasIssue = inputs.some((n) => watchProvidesIssue(n.watch));
      const kinds = new Set(inputs.map((n) => n.watch?.kind).filter(Boolean));
      const sourceKind = kinds.size === 1 ? [...kinds][0] : "mixed";
      roots.push([node.id, hasThread, hasIssue, sourceKind]);
    }
  }
  return roots;
}

/** Thread-only steps already reachable without a Slack thread (with an issue) in a stored graph, keyed by `id\0kind`. */
export function legacyThreadSteps(graph) {
  const legacy = new Set();
  for (const [root, hasThread, hasIssue] of capabilityRoots(graph)) {
    const visited = new Set();
    const stack = (graph?.edges ?? []).filter((e) => e.from === root).map((e) => [e.to, hasThread, hasIssue]);
    while (stack.length) {
      const [id, thread, issue] = stack.pop();
      const key = `${id}\0${thread ? 1 : 0}\0${issue ? 1 : 0}`;
      if (visited.has(key)) continue;
      visited.add(key);
      const node = nodeById(graph, id);
      if (!node) continue;
      const type = nodeKind(node);
      if (type === "join" || type === "trigger") continue;
      if (!thread && issue && NEEDS_THREAD.has(type)) {
        legacy.add(`${node.id}\0${type}`);
      }
      const nextIssue = issue || type === "file-issue" || type === "take-issue";
      for (const e of graph?.edges ?? []) {
        if (e.from === id) stack.push([e.to, thread, nextIssue]);
      }
    }
  }
  return legacy;
}

function checkCapabilities(graph, allowLegacyThreadSteps = null) {
  for (const [root, hasThread, hasIssue, sourceKind] of capabilityRoots(graph)) {
    const visited = new Set();
    const stack = graph.edges.filter((e) => e.from === root).map((e) => [e.to, hasThread, hasIssue]);
    while (stack.length) {
      const [id, thread, issue] = stack.pop();
      const key = `${id}\0${thread ? 1 : 0}\0${issue ? 1 : 0}`;
      if (visited.has(key)) continue;
      visited.add(key);
      const node = nodeById(graph, id);
      if (!node) continue;
      const type = nodeKind(node);
      if (type === "join" || type === "trigger") continue;
      if (!thread && !issue && NEEDS_THREAD_OR_ISSUE.has(type)) {
        return `“${node.name}” needs a Slack thread or a Linear issue, which ${subjectlessLabel(sourceKind)} does not give it.`;
      }
      if (!thread && NEEDS_THREAD.has(type)) {
        if (!allowLegacyThreadSteps?.has(`${node.id}\0${type}`)) {
          return `“${node.name}” needs a Slack thread on every path into it.`;
        }
      }
      const nextIssue = issue || type === "file-issue" || type === "take-issue";
      for (const e of graph.edges) {
        if (e.from === id) stack.push([e.to, thread, nextIssue]);
      }
    }
  }
  return null;
}

/** @param { (workflowId: string) => boolean } called */
export function validate(graph, called, allowLegacyThreadSteps = null) {
  const ids = new Set();
  for (const n of graph.nodes) {
    if (ids.has(n.id)) return `Duplicate node id “${n.id}”.`;
    ids.add(n.id);
  }

  const triggers = triggersOf(graph);
  if (!triggers.length) return "Add a trigger node.";
  const bunnies = graph.nodes.filter((n) => nodeKind(n) === "bunny-storage");
  if (bunnies.length > 1) return "Only one Bunny Storage step is allowed.";
  if (triggers.length > 1) {
    for (const t of triggers) {
      if (NON_COMBINABLE_WATCH_KINDS.has(t.watch?.kind)) {
        return `“${t.name}” cannot be combined with other triggers.`;
      }
    }
  }

  for (const e of graph.edges) {
    const from = nodeById(graph, e.from);
    const to = nodeById(graph, e.to);
    if (to && nodeKind(to) === "trigger") return "Nothing may connect into a trigger.";
    if (!from) return `Edge from unknown node “${e.from}”.`;
    if (!to) return `Edge to unknown node “${e.to}”.`;
    if (!ports(from).some((p) => p.id === e.port)) return `Invalid port “${e.port}” on “${from.name}”.`;
  }

  const visiting = new Set();
  const stack = new Set();
  const callTarget = (id) => {
    const n = nodeById(graph, id);
    return n && nodeKind(n) === "call" ? n.workflow : null;
  };

  function walk(nodeId) {
    if (stack.has(nodeId)) return "Call workflows must not form a cycle.";
    if (visiting.has(nodeId)) return null;
    visiting.add(nodeId);
    stack.add(nodeId);
    for (const e of graph.edges.filter((x) => x.from === nodeId)) {
      const wf = callTarget(e.to);
      if (wf) {
        if (!called(wf)) return `“${nodeById(graph, nodeId).name}” calls a missing workflow.`;
        const err = walkCall(wf);
        if (err) return err;
      } else {
        const err = walk(e.to);
        if (err) return err;
      }
    }
    stack.delete(nodeId);
    return null;
  }

  function walkCall(workflowId) {
    if (stack.has(`wf:${workflowId}`)) return "Call workflows must not form a cycle.";
    stack.add(`wf:${workflowId}`);
    stack.delete(`wf:${workflowId}`);
    return null;
  }

  for (const n of graph.nodes) {
    const jProblem = joinProblem(graph, n);
    if (jProblem) return jProblem;
    if (nodeKind(n) === "call" && n.workflow) {
      if (!called(n.workflow)) return `“${n.name}” calls a missing workflow.`;
    }
    const problem = switchProblem(graph, n) ?? approveProblem(n);
    if (problem) return problem;
  }

  for (const t of triggers) {
    const err = walk(t.id);
    if (err) return err;
  }

  return checkCapabilities(graph, allowLegacyThreadSteps);
}

export function approveProblem(node) {
  if (nodeKind(node) !== "approve") return null;
  const minutes = node.timeoutMinutes ?? APPROVE_TIMEOUT;
  if (!Number.isInteger(minutes) || minutes < 1 || minutes > APPROVE_TIMEOUT_MAX) return `“${node.name}” must wait between 1 minute and a week (${APPROVE_TIMEOUT_MAX} minutes).`;
  return null;
}

/** What a switch's `value` may read: the run's data that templates fill. */
export const SWITCH_ROOTS = ["trigger", "triggers", "answers", "issue", "vars"];

export function switchProblem(graph, node) {
  if (nodeKind(node) !== "switch") return null;
  const value = String(node.value ?? "").trim();
  if (value) {
    if (!value.includes(".") || !SWITCH_ROOTS.includes(value.split(".")[0])) return `“${node.name}” must read a value under ${SWITCH_ROOTS.map((r) => `${r}.`).join(", ")}`;
    return casesProblem(node);
  }
  const target = nodeById(graph, node.classify);
  if (!target || nodeKind(target) !== "classify") return `“${node.name}” must follow a classify node.`;
  const asked = (target.questions ?? []).some((q) => q.name && q.name === node.question);
  if (!asked) return `“${node.name}” must use a question on “${target.name}”.`;
  return casesProblem(node);
}

function casesProblem(node) {
  const seen = new Set();
  for (const item of node.cases ?? []) {
    const id = String(item?.id ?? "");
    if (!id || id === OUT) return `“${node.name}” needs a port name other than otherwise.`;
    if (seen.has(id)) return `“${node.name}” repeats the port “${id}”.`;
    seen.add(id);
  }
  return null;
}

/** A Linear or GitHub name a trigger matches. Null stays: an import sets it on a name its file leaves out, and the editor asks for it. */
const triggerNameOf = (name) => (name === null ? null : typeof name === "string" ? name : "");

function scopeOf(scope) {
  return { team: triggerNameOf(scope?.team), project: triggerNameOf(scope?.project) };
}

/** An assignee the hub's `Assignee` reads. A leftover id on Anyone, Me or Nobody is dropped. */
function assigneeOf(to) {
  const kind = to?.kind;
  if (kind === "anyone" || kind === "nobody" || kind === "me") return { kind };
  if (kind === "user") return { kind: "user", id: to.id ?? "", name: to.name ?? "" };
  return { kind: "me" };
}

/** An observability trigger's source. PostHog is the only one today; a project id it names stays, and none reads the default project. Null is one an imported file leaves out. */
const sourceOf = (source) => ({ kind: source?.kind ?? "posthog", ...(source?.project || source?.project === null ? { project: source.project } : {}) });

/** The graph watch for a workflow trigger. Unknown kinds stay Called, as a graph with no watch does. */
export function watchOf(trigger) {
  const kind = trigger?.kind ?? "called";
  if (kind === "manual") return { kind };
  if (kind === "schedule") return { kind, schedule: { kind: "cron", expr: trigger.schedule?.expr ?? "" }, tz: trigger.tz ?? "" };
  if (kind === "linear-label") return { kind, label: trigger.label ?? "" };
  if (kind === "linear-status") return { kind, from: triggerNameOf(trigger.from), to: triggerNameOf(trigger.to), scope: scopeOf(trigger.scope), by: trigger.by || "anyone" };
  if (kind === "linear-assigned") return { kind, to: assigneeOf(trigger.to), scope: scopeOf(trigger.scope), by: trigger.by || "anyone" };
  if (kind === "slack-message") return { kind, channel: trigger.channel ?? "", ...(trigger.apps ? { apps: true } : {}) };
  if (kind === "slack-mention") return { kind, channel: trigger.channel ?? "" };
  if (kind === "observability") return { kind, source: sourceOf(trigger.source) };
  if (kind === "github-issue") return { kind, repo: triggerNameOf(trigger.repo), label: triggerNameOf(trigger.label) };
  if (kind === "github-pr") {
    return {
      kind,
      repo: triggerNameOf(trigger.repo),
      on: trigger.on || "opened",
      base: triggerNameOf(trigger.base),
      label: triggerNameOf(trigger.label),
      ...(trigger.drafts ? { drafts: true } : {}),
      ...(trigger.forks ? { forks: true } : {}),
    };
  }
  return { kind: "called" };
}

/** The workflow trigger a graph watch projects, without a Slack message workflow's `decide`. */
export function triggerFromWatch(watch) {
  const kind = watch?.kind ?? "called";
  if (kind === "manual") return { kind };
  if (kind === "schedule") return { kind, schedule: { kind: "cron", expr: watch.schedule?.expr ?? "" }, tz: watch.tz ?? "" };
  if (kind === "linear-label") return { kind, label: watch.label ?? "" };
  if (kind === "linear-status") return { kind, from: triggerNameOf(watch.from), to: triggerNameOf(watch.to), scope: scopeOf(watch.scope), by: watch.by || "anyone" };
  if (kind === "linear-assigned") return { kind, to: assigneeOf(watch.to), scope: scopeOf(watch.scope), by: watch.by || "anyone" };
  if (kind === "slack-message") return { kind, channel: watch.channel ?? "", ...(watch.apps ? { apps: true } : {}) };
  if (kind === "slack-mention") return { kind, channel: watch.channel ?? "" };
  if (kind === "observability") return { kind, source: sourceOf(watch.source) };
  if (kind === "github-issue") return { kind, repo: triggerNameOf(watch.repo), label: triggerNameOf(watch.label) };
  if (kind === "github-pr") {
    return {
      kind,
      repo: triggerNameOf(watch.repo),
      on: watch.on || "opened",
      base: triggerNameOf(watch.base),
      label: triggerNameOf(watch.label),
      ...(watch.drafts ? { drafts: true } : {}),
      ...(watch.forks ? { forks: true } : {}),
    };
  }
  return { kind: "called" };
}

/** One trigger of the chosen kind and one session. A connector without `graph` is not guessed into this. */
export function startingGraph(connector) {
  resetIds(0);
  const tid = newId("trigger");
  const sessionId = newId("session");
  const setup = connector ? { prompt: "", folder: connector.folder ?? "", repo: connector.repo ?? "", model: connector.model ?? "", effort: connector.effort ?? "", permission: connector.permissionMode ?? "", account: connector.account ?? "", worktree: !!connector.worktree, instructions: connector.instructions ?? "" } : null;
  return {
    nodes: [
      { id: tid, name: "Trigger", position: [0, 0], type: "trigger", watch: watchOf(connector?.trigger) },
      { id: sessionId, name: "Run session", position: [COL, 0], type: "session", ...(setup ?? { prompt: "", folder: "", repo: "", model: "", effort: "", permission: "", account: "", worktree: false, instructions: "" }) },
    ],
    edges: [{ from: tid, port: OUT, to: sessionId }],
  };
}

export function nodeCapabilities(graph, nodeId) {
  const triggers = triggersOf(graph);
  const roots = [];
  for (const node of graph?.nodes ?? []) {
    const type = nodeKind(node);
    if (type === "trigger") {
      if (node.watch?.kind === "manual") {
        roots.push([node.id, true, true]);
      } else {
        roots.push([node.id, watchProvidesThread(node.watch), watchProvidesIssue(node.watch)]);
      }
    } else if (type === "join") {
      const inputs = joinInputs(graph, node.id);
      const hasThread = inputs.some((n) => watchProvidesThread(n.watch));
      const hasIssue = inputs.some((n) => watchProvidesIssue(n.watch));
      roots.push([node.id, hasThread, hasIssue]);
    }
  }
  let reached = false;
  let anyThread = false;
  let anyIssue = false;
  let lacksSubject = false;
  let lacksThread = false;
  for (const [root, hasThread, hasIssue] of roots) {
    const visited = new Set();
    const stack = (graph?.edges ?? []).filter((e) => e.from === root).map((e) => [e.to, hasThread, hasIssue]);
    while (stack.length) {
      const [id, thread, issue] = stack.pop();
      const key = `${id}\0${thread ? 1 : 0}\0${issue ? 1 : 0}`;
      if (visited.has(key)) continue;
      visited.add(key);
      if (id === nodeId) {
        reached = true;
        if (thread) anyThread = true;
        if (issue) anyIssue = true;
        if (!thread && !issue) lacksSubject = true;
        if (!thread) lacksThread = true;
        continue;
      }
      const node = nodeById(graph, id);
      if (!node) continue;
      const type = nodeKind(node);
      if (type === "join" || type === "trigger") continue;
      const nextIssue = issue || type === "file-issue" || type === "take-issue";
      for (const e of graph?.edges ?? []) {
        if (e.from === id) stack.push([e.to, thread, nextIssue]);
      }
    }
  }
  if (!reached) {
    const anyManual = triggers.some((t) => t.watch?.kind === "manual");
    anyThread = anyManual || triggers.some((t) => watchProvidesThread(t.watch));
    anyIssue = anyManual || triggers.some((t) => watchProvidesIssue(t.watch));
    lacksSubject = triggers.length > 0 && !anyThread && !anyIssue;
    lacksThread = triggers.length > 0 && !anyThread;
  }
  return { hasThread: anyThread, hasIssue: anyIssue, lacksSubject, lacksThread };
}

export function missingSubjectSource(graph, nodeId) {
  const triggers = triggersOf(graph);
  const sources = new Set();
  let reached = false;
  for (const [root, hasThread, hasIssue, sourceKind] of capabilityRoots(graph)) {
    const visited = new Set();
    const stack = (graph?.edges ?? []).filter((e) => e.from === root).map((e) => [e.to, hasThread, hasIssue]);
    while (stack.length) {
      const [id, thread, issue] = stack.pop();
      const key = `${id}\0${thread ? 1 : 0}\0${issue ? 1 : 0}`;
      if (visited.has(key)) continue;
      visited.add(key);
      if (id === nodeId) {
        reached = true;
        if (!thread && !issue) sources.add(sourceKind);
        continue;
      }
      const node = nodeById(graph, id);
      if (!node) continue;
      const type = nodeKind(node);
      if (type === "join" || type === "trigger") continue;
      const nextIssue = issue || type === "file-issue" || type === "take-issue";
      for (const e of graph?.edges ?? []) {
        if (e.from === id) stack.push([e.to, thread, nextIssue]);
      }
    }
  }
  if (!reached) {
    const subjectless = triggers.filter((t) => {
      const k = t.watch?.kind;
      return k !== "manual" && !watchProvidesThread(t.watch) && !watchProvidesIssue(t.watch);
    });
    if (subjectless.length && subjectless.length === triggers.length) {
      for (const t of subjectless) sources.add(t.watch?.kind);
    }
  }
  if (!sources.size) return null;
  if (sources.size === 1) return subjectlessLabel([...sources][0]);
  if (sources.has("schedule")) return "a GitHub, observability or schedule trigger";
  return "a GitHub or observability trigger";
}

export const PICKER_TYPES = ["join", "classify", "switch", "session", "approve", "reply", "post-in-channel", "file-issue", "take-issue", "move-column", "proof", "convex-data", "bunny-storage", "page", "call", "stop"];

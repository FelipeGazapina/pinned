/** Settings -> Performance: live KPI scorecard, Personal vs Teams workspace comparison, slowest
 * renders / RPCs / navigations / Rust IPC calls, auto-captured lag incidents with forensic trails,
 * cross-session history, and scrubbed plain-text / JSON report export. */

const perfUi = {
  tab: "rpc",
  workspace: "all",
  severity: "all",
  scope: "session",
  snap: null,
  backend: null,
  memory: null,
};

/** Client-side JEV triage state: by incident key `{ state: "pending" | "done" | "error", result, error }`. */
const perfTriage = new Map();
/** Signature -> `{ count, sentAt }` for client-side deduplication before calling `report_observability`. */
const perfSigState = new Map();
const PERF_TRIAGE_COOLDOWN_MS = 15 * 60 * 1000;
const PERF_TRIAGE_ERROR_BACKOFF_MS = 5 * 60 * 1000;
let perfTriageUnsupported = false;
let perfTriageBackoffUntil = 0;
let perfTriageInFlight = false;

const perfIncidentKey = (inc) => `${inc.at}:${inc.kind}:${inc.label}:${inc.ms}`;
const perfIncidentSig = (inc) => `${inc.kind}|${inc.workspace}|${inc.page}|${String(inc.label ?? "").split(" (")[0]}`.toLowerCase();

function perfIncidentPayload(inc, snap) {
  return {
    severity: String(inc.severity ?? "warn"),
    kind: String(inc.kind ?? "unknown"),
    label: String(inc.label ?? "unknown"),
    ms: Number(inc.ms) || 0,
    workspace: String(inc.workspace ?? ""),
    page: String(inc.page ?? ""),
    app_version: typeof document !== "undefined" ? document.body?.dataset?.version || "" : "",
    shell: typeof TAURI !== "undefined" && TAURI ? "desktop" : "web",
    dom_nodes: Number(inc.domNodes) || 0,
    tabs: Number(inc.tabs) || 0,
    in_flight: Array.isArray(inc.inFlight) ? inc.inFlight.slice(0, 12) : [],
    trail: Array.isArray(inc.trail)
      ? inc.trail.slice(-10).map((s) => ({
          kind: String(s.kind ?? ""),
          label: String(s.label ?? ""),
          ms: Number(s.ms) || 0,
          workspace: String(s.workspace ?? ""),
          page: String(s.page ?? ""),
        }))
      : [],
    summary: snap
      ? {
          health: String(snap.health?.grade ?? ""),
          active_ms: Number(snap.activeMs) || 0,
          inp_p95_ms: Number(snap.interactions?.p95) || 0,
          inp_max_ms: Number(snap.interactions?.max) || 0,
          stalls: Number(snap.stalls?.count) || 0,
          stall_max_ms: Number(snap.stalls?.maxMs) || 0,
          team_inp_p95_ms: Number(snap.workspaces?.team?.interactions?.p95) || 0,
          personal_inp_p95_ms: Number(snap.workspaces?.personal?.interactions?.p95) || 0,
          team_stalls: Number(snap.workspaces?.team?.stalls?.count) || 0,
          sync_ipc_slow: Number(snap.syncIpcSlow) || 0,
          sync_ipc_max_ms: Number(snap.syncIpcMax) || 0,
          dup_rpcs: Number(snap.dupRpcTotal) || 0,
          incidents_total: Number(snap.incidentCounts?.total) || 0,
        }
      : null,
  };
}

function perfHubReady() {
  return typeof hub !== "undefined" && !!hub && (typeof hubUp === "function" ? hubUp() : hub.online === true);
}

/** Sends one incident to the hub for JEV classification and GitHub `observability` issue filing. */
async function perfClassifyIncident(inc, { manual = false } = {}) {
  if (!inc || perfTriageUnsupported) return null;
  if (!perfHubReady()) {
    if (manual) {
      perfTriage.set(perfIncidentKey(inc), { state: "error", error: "Connect to the hub to classify with JEV." });
      paintPerformance();
    }
    return null;
  }
  const key = perfIncidentKey(inc);
  const sig = perfIncidentSig(inc);
  const now = Date.now();
  if (!manual && (perfTriageInFlight || now < perfTriageBackoffUntil)) return null;
  const seen = perfSigState.get(sig) ?? { count: 0, sentAt: 0 };
  if (!manual && now - seen.sentAt < PERF_TRIAGE_COOLDOWN_MS) return null;
  seen.sentAt = now;
  perfSigState.set(sig, seen);

  perfTriage.set(key, { state: "pending" });
  if (!manual) perfTriageInFlight = true;
  if (manual) paintPerformance();
  try {
    const snap = globalThis.pinnedPerf?.snapshot?.() ?? perfUi.snap;
    const result = await hub.hub({ cmd: "report_observability", incident: perfIncidentPayload(inc, snap) });
    perfTriageBackoffUntil = 0;
    perfTriage.set(key, { state: "done", result });
    if (typeof page !== "undefined" && page === "performance" && typeof settingsOpen === "function" && settingsOpen()) paintPerformance();
    return result;
  } catch (error) {
    const msg = String(error?.message ?? error);
    if (/unknown variant|can't answer/i.test(msg)) perfTriageUnsupported = true;
    else if (!manual) perfTriageBackoffUntil = Date.now() + PERF_TRIAGE_ERROR_BACKOFF_MS;
    perfTriage.set(key, { state: "error", error: msg });
    if (manual) paintPerformance();
    return null;
  } finally {
    if (!manual) perfTriageInFlight = false;
  }
}

function perfShouldAutoTriage(inc) {
  const sig = perfIncidentSig(inc);
  const entry = perfSigState.get(sig) ?? { count: 0, sentAt: 0 };
  entry.count += 1;
  perfSigState.set(sig, entry);
  if (inc.severity === "critical") return true;
  return entry.count >= 2;
}

function perfMs(ms) {
  const n = Number(ms) || 0;
  if (n >= 1000) return `${(n / 1000).toFixed(2)} s`;
  return `${Math.round(n)} ms`;
}

function perfDuration(ms) {
  const secs = Math.max(0, Math.floor((Number(ms) || 0) / 1000));
  const [h, m, s] = [Math.floor(secs / 3600), Math.floor((secs % 3600) / 60), secs % 60];
  return h ? `${h} h ${m} m` : m ? `${m} m ${s} s` : `${s} s`;
}

function perfBytes(bytes) {
  const n = Number(bytes) || 0;
  if (n >= 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  if (n >= 1024) return `${Math.round(n / 1024)} KB`;
  return `${n} B`;
}

function perfTime(unixMs) {
  if (!unixMs) return "";
  try {
    return new Date(unixMs).toLocaleTimeString(typeof APP_LOCALE === "undefined" ? undefined : APP_LOCALE, { hour: "2-digit", minute: "2-digit", second: "2-digit" });
  } catch {
    return "";
  }
}

function perfDayTime(unixMs) {
  if (!unixMs) return "";
  try {
    const loc = typeof APP_LOCALE === "undefined" ? undefined : APP_LOCALE;
    const d = new Date(unixMs);
    return `${d.toLocaleDateString(loc, { month: "short", day: "numeric" })} ${d.toLocaleTimeString(loc, { hour: "2-digit", minute: "2-digit" })}`;
  } catch {
    return "";
  }
}

function perfTone(value, warn, bad) {
  if (value >= bad) return "bad";
  if (value >= warn) return "warn";
  return "good";
}

/** Merges current session incidents with persisted cross-session incidents, newest first, deduplicated. */
function perfAllIncidents(snap, backend) {
  const seen = new Set();
  const merged = [];
  const push = (inc, source) => {
    if (!inc || typeof inc !== "object") return;
    const key = `${inc.at}:${inc.kind}:${inc.label}:${inc.ms}`;
    if (seen.has(key)) return;
    seen.add(key);
    merged.push({ ...inc, source });
  };
  for (const inc of snap?.incidents ?? []) push(inc, "session");
  for (const inc of snap?.history?.incidents ?? []) push(inc, "history");
  for (const inc of backend?.persisted_incidents ?? []) push(inc, "disk");
  return merged.sort((a, b) => (b.at || 0) - (a.at || 0));
}

/** Scrubbed plain-text performance report ready to paste in a GitHub issue or diagnostic thread. */
function perfReportText(snap, backend = null, memory = null) {
  const version = typeof document !== "undefined" ? document.body?.dataset?.version || "dev" : "dev";
  const shell = typeof TAURI !== "undefined" && TAURI ? "desktop" : "web";
  const lines = [
    `pinned ${version} (${shell}) · Performance Report`,
    `Health: ${snap.health.label} · Active: ${perfDuration(snap.activeMs)} · Uptime: ${perfDuration(snap.uptimeMs)}`,
    `Context: workspace=${snap.current.workspace} page=${snap.current.page} · DOM=${snap.domNodes} nodes · Tabs=${snap.tabs} · Peak in-flight=${snap.inFlightPeak}`,
    "",
    "KPIs:",
    `  Interactions (INP): p50=${perfMs(snap.interactions.p50)} p95=${perfMs(snap.interactions.p95)} max=${perfMs(snap.interactions.max)} (n=${snap.interactions.count}, 100ms+=${snap.interactions.slow}, 200ms+=${snap.interactions.lag})`,
    `  Main-thread stalls: count=${snap.stalls.count} severe=${snap.stalls.severe} max=${perfMs(snap.stalls.maxMs)} total=${perfMs(snap.stalls.totalMs)} rate=${snap.stalls.perMin}/min`,
    `  Sync IPC (main thread): slow=${snap.syncIpcSlow} max=${perfMs(snap.syncIpcMax)} · Duplicate in-flight RPCs=${snap.dupRpcTotal}`,
    `  WebSocket frames: n=${snap.ws.frames} bytes=${perfBytes(snap.ws.bytes)} maxFrame=${perfBytes(snap.ws.maxBytes)} maxHandle=${perfMs(snap.ws.maxMs)} slow=${snap.ws.slow}`,
    `  Auto-captured lag incidents: total=${snap.incidentCounts.total} (critical=${snap.incidentCounts.critical}, warn=${snap.incidentCounts.warn})`,
    "",
    "Workspace comparison:",
  ];
  for (const [name, b] of [["personal", snap.workspaces.personal], ["team", snap.workspaces.team]]) {
    lines.push(
      `  ${name}: active=${perfDuration(b.activeMs)} INP_p95=${perfMs(b.interactions.p95)} INP_max=${perfMs(b.interactions.max)} stalls=${b.stalls.count}(${b.stalls.perMin}/min, max=${perfMs(b.stalls.maxMs)}) slowRenders=${b.renders.slow} rpc_p95=${perfMs(b.rpcs.p95)} dupRpc=${b.rpcs.duplicates} incidents=${b.incidents.total}(crit=${b.incidents.critical})`,
    );
  }
  if (snap.navs.length) {
    lines.push("", "Slowest navigations:");
    for (const n of snap.navs.slice(0, 8)) {
      lines.push(`  ${n.label}: n=${n.count} paint_p95=${perfMs(n.paintP95)} paint_max=${perfMs(n.paintMax)} sync_max=${perfMs(n.syncMax)} settled_p95=${perfMs(n.settledP95)} settled_max=${perfMs(n.settledMax)} rpc_burst_max=${n.rpcBurstMax}`);
    }
  }
  if (snap.rpcs.length) {
    lines.push("", "Slowest RPC / IPC calls:");
    for (const r of snap.rpcs.slice(0, 10)) {
      lines.push(`  ${r.key}: n=${r.count} p95=${perfMs(r.p95)} max=${perfMs(r.max)} slow=${r.slow} err=${r.errors} dup=${r.duplicates} peak=${r.peakInFlight}`);
    }
  }
  if (snap.renders.length) {
    lines.push("", "Heaviest renders:");
    for (const r of snap.renders.slice(0, 8)) {
      lines.push(`  ${r.name}: n=${r.count} total=${perfMs(r.totalMs)} p95=${perfMs(r.p95)} max=${perfMs(r.max)} slow(16ms+)=${r.slow}`);
    }
  }
  if (backend?.commands?.length) {
    lines.push("", "Rust backend IPC:");
    for (const c of backend.commands.slice(0, 8)) {
      lines.push(`  ${c.lane}:${c.cmd}: n=${c.count} p95=${c.p95_ms} ms max=${c.max_ms} ms slow=${c.slow} err=${c.errors}`);
    }
  }
  if (memory && typeof memory.bytes === "number") {
    lines.push("", `Memory (${memory.measure || "footprint"}): ${perfBytes(memory.bytes)} across ${memory.processes ?? 0} processes`);
  }
  const incList = snap.incidents.slice(0, 10);
  if (incList.length) {
    lines.push("", "Recent lag incidents:");
    for (const inc of incList) {
      const flight = inc.inFlight?.length ? ` inFlight=[${inc.inFlight.join(", ")}]` : "";
      const tr = perfTriage.get(perfIncidentKey(inc))?.result;
      const jev = tr?.classification ? ` jev=${tr.classification}${tr.issue_number ? ` issue=#${tr.issue_number}` : ""}` : "";
      lines.push(`  [${inc.severity}] ${perfTime(inc.at)} ${inc.workspace}/${inc.page} ${inc.kind}: ${inc.label} (${perfMs(inc.ms)})${flight}${jev}`);
      for (const step of (inc.trail ?? []).slice(-4)) {
        lines.push(`    · ${step.kind} ${step.label} ${perfMs(step.ms)}`);
      }
    }
  }
  return `${lines.join("\n")}\n`;
}

function perfScorecardHtml(snap) {
  const teamSwitch = snap.navs.find((n) => n.label === "workspace:personal->team");
  const inpTone = perfTone(snap.interactions.p95, 100, 200);
  const stallTone = perfTone(snap.stalls.maxMs, 150, 500);
  const teamTone = perfTone(Math.max(snap.workspaces.team.interactions.p95, teamSwitch?.paintP95 ?? 0), 100, 200);
  const rpcP95 = snap.rpcs[0]?.p95 ?? 0;
  const rpcTone = snap.syncIpcSlow > 0 || snap.dupRpcTotal > 0 ? "warn" : perfTone(rpcP95, 500, 1500);

  return `<div class="perf-cards">
    <div class="perf-card" data-tone="${inpTone}">
      <div class="perf-card-head"><span>Interaction latency (INP)</span><span class="perf-pill" data-tone="${inpTone}">${inpTone === "good" ? "Fast" : inpTone === "warn" ? "Slow" : "Laggy"}</span></div>
      <div class="perf-kpi">${esc(perfMs(snap.interactions.p95))} <small>p95</small></div>
      <div class="perf-sub">max ${esc(perfMs(snap.interactions.max))} · ${snap.interactions.count} actions · ${snap.interactions.lag} &ge;200ms</div>
    </div>
    <div class="perf-card" data-tone="${stallTone}">
      <div class="perf-card-head"><span>Main-thread stalls</span><span class="perf-pill" data-tone="${stallTone}">${snap.stalls.count} freezes</span></div>
      <div class="perf-kpi">${esc(perfMs(snap.stalls.maxMs))} <small>max</small></div>
      <div class="perf-sub">${esc(perfMs(snap.stalls.totalMs))} frozen · ${snap.stalls.perMin}/min · ${snap.stalls.severe} severe</div>
    </div>
    <div class="perf-card" data-tone="${teamTone}">
      <div class="perf-card-head"><span>Teams workspace</span><span class="perf-pill" data-tone="${teamTone}">${snap.workspaces.team.incidents.total} incidents</span></div>
      <div class="perf-kpi">${esc(perfMs(snap.workspaces.team.interactions.p95))} <small>INP p95</small></div>
      <div class="perf-sub">${teamSwitch ? `switch ${esc(perfMs(teamSwitch.paintP95))} paint / ${esc(perfMs(teamSwitch.settledP95))} ready` : `${snap.workspaces.team.stalls.count} stalls · ${snap.workspaces.team.rpcs.duplicates} dup RPCs`}</div>
    </div>
    <div class="perf-card" data-tone="${rpcTone}">
      <div class="perf-card-head"><span>IPC, RPC &amp; Renders</span><span class="perf-pill" data-tone="${rpcTone}">${snap.dupRpcTotal} dup</span></div>
      <div class="perf-kpi">${esc(perfMs(snap.syncIpcMax))} <small>sync IPC max</small></div>
      <div class="perf-sub">${snap.syncIpcSlow} slow sync · ${snap.renders.reduce((n, r) => n + r.slow, 0)} slow renders · ${snap.ws.frames} WS frames</div>
    </div>
  </div>`;
}

function perfWorkspaceTableHtml(snap) {
  const row = (label, b) => {
    const tone = b.incidents.critical > 0 || b.interactions.p95 >= 200 ? "bad" : b.incidents.warn > 0 || b.interactions.p95 >= 100 ? "warn" : "good";
    return `<tr>
      <td><b>${esc(label)}</b></td>
      <td class="num">${esc(perfDuration(b.activeMs))}</td>
      <td class="num"><span class="perf-val" data-tone="${perfTone(b.interactions.p95, 100, 200)}">${esc(perfMs(b.interactions.p95))}</span> <span class="meta">/ ${esc(perfMs(b.interactions.max))}</span></td>
      <td class="num">${b.stalls.count} <span class="meta">(${b.stalls.perMin}/m)</span></td>
      <td class="num">${b.renders.slow} <span class="meta">/ ${b.renders.count}</span></td>
      <td class="num">${esc(perfMs(b.rpcs.p95))}${b.rpcs.duplicates ? ` <span class="perf-tag warn">${b.rpcs.duplicates} dup</span>` : ""}</td>
      <td class="num"><span class="perf-pill" data-tone="${tone}">${b.incidents.total}${b.incidents.critical ? ` (${b.incidents.critical} crit)` : ""}</span></td>
    </tr>`;
  };
  const topPages = snap.pages
    .slice(0, 6)
    .map(
      (p) => `<tr>
      <td><code>${esc(p.page)}</code></td>
      <td class="num">${esc(perfDuration(p.activeMs))}</td>
      <td class="num">${esc(perfMs(p.interactions.p95))} <span class="meta">/ ${esc(perfMs(p.interactions.max))}</span></td>
      <td class="num">${p.stalls.count}</td>
      <td class="num">${p.renders.slow}</td>
      <td class="num">${esc(perfMs(p.rpcs.p95))}</td>
      <td class="num">${p.incidents.total}</td>
    </tr>`,
    )
    .join("");
  return `<div class="perf-block">
    <h3>Personal vs Teams workspace</h3>
    <div class="perf-table-wrap"><table class="perf-table">
      <thead><tr><th>Workspace</th><th class="num">Active</th><th class="num">INP p95 / max</th><th class="num">Stalls</th><th class="num">Slow renders</th><th class="num">RPC p95</th><th class="num">Incidents</th></tr></thead>
      <tbody>${row("Personal", snap.workspaces.personal)}${row("Teams", snap.workspaces.team)}</tbody>
    </table></div>
    ${
      topPages
        ? `<details class="perf-subdetails"><summary>Breakdown by screen (${snap.pages.length})</summary>
          <div class="perf-table-wrap"><table class="perf-table">
            <thead><tr><th>Screen</th><th class="num">Active</th><th class="num">INP p95 / max</th><th class="num">Stalls</th><th class="num">Slow renders</th><th class="num">RPC p95</th><th class="num">Incidents</th></tr></thead>
            <tbody>${topPages}</tbody>
          </table></div></details>`
        : ""
    }
  </div>`;
}

function perfBottlenecksHtml(snap, backend) {
  const tabs = [
    ["rpc", `RPC & IPC (${snap.rpcs.length})`],
    ["renders", `Renders (${snap.renders.length})`],
    ["navs", `Navigations (${snap.navs.length})`],
    ...(backend ? [["backend", `Rust IPC (${backend.commands.length})`]] : []),
  ];
  const activeTab = tabs.some(([k]) => k === perfUi.tab) ? perfUi.tab : "rpc";
  let body = "";
  if (activeTab === "rpc") {
    const rows = snap.rpcs
      .slice(0, 15)
      .map(
        (r) => `<tr>
        <td><code>${esc(r.key)}</code>${r.transport === "local-sync" && r.slow > 0 ? ` <span class="perf-tag bad">main thread</span>` : ""}${r.duplicates > 0 ? ` <span class="perf-tag warn">${r.duplicates} dup</span>` : ""}</td>
        <td class="num">${r.count}</td>
        <td class="num">${esc(perfMs(r.p50))}</td>
        <td class="num"><span class="perf-val" data-tone="${r.transport === "local-sync" ? perfTone(r.p95, 50, 100) : perfTone(r.p95, 500, 1500)}">${esc(perfMs(r.p95))}</span></td>
        <td class="num">${esc(perfMs(r.max))}</td>
        <td class="num">${r.peakInFlight}</td>
        <td class="num">${r.errors || "—"}</td>
      </tr>`,
      )
      .join("");
    body = rows
      ? `<table class="perf-table"><thead><tr><th>Command</th><th class="num">Calls</th><th class="num">p50</th><th class="num">p95</th><th class="num">Max</th><th class="num">Peak</th><th class="num">Err</th></tr></thead><tbody>${rows}</tbody></table>`
      : `<p class="meta">No IPC or Hub RPC calls recorded yet.</p>`;
  } else if (activeTab === "renders") {
    const rows = snap.renders
      .slice(0, 15)
      .map(
        (r) => `<tr>
        <td><code>${esc(r.name)}</code></td>
        <td class="num">${r.count}</td>
        <td class="num">${esc(perfMs(r.totalMs))}</td>
        <td class="num"><span class="perf-val" data-tone="${perfTone(r.p95, 16, 50)}">${esc(perfMs(r.p95))}</span></td>
        <td class="num">${esc(perfMs(r.max))}</td>
        <td class="num">${r.slow}</td>
        <td class="num">${r.verySlow}</td>
      </tr>`,
      )
      .join("");
    body = rows
      ? `<table class="perf-table"><thead><tr><th>Renderer</th><th class="num">Runs</th><th class="num">Total</th><th class="num">p95</th><th class="num">Max</th><th class="num">&ge;16ms</th><th class="num">&ge;50ms</th></tr></thead><tbody>${rows}</tbody></table>`
      : `<p class="meta">No render measurements recorded yet.</p>`;
  } else if (activeTab === "navs") {
    const rows = snap.navs
      .slice(0, 15)
      .map(
        (n) => `<tr>
        <td><code>${esc(n.label)}</code></td>
        <td class="num">${n.count}</td>
        <td class="num"><span class="perf-val" data-tone="${perfTone(n.paintP95, 200, 300)}">${esc(perfMs(n.paintP95))}</span></td>
        <td class="num">${esc(perfMs(n.paintMax))}</td>
        <td class="num">${n.settledP95 ? esc(perfMs(n.settledP95)) : "—"}</td>
        <td class="num">${n.rpcBurstMax || "—"}</td>
      </tr>`,
      )
      .join("");
    body = rows
      ? `<table class="perf-table"><thead><tr><th>Transition</th><th class="num">Count</th><th class="num">Paint p95</th><th class="num">Paint max</th><th class="num">Settled p95</th><th class="num">RPC burst</th></tr></thead><tbody>${rows}</tbody></table>`
      : `<p class="meta">No workspace or page transitions recorded yet.</p>`;
  } else if (activeTab === "backend" && backend) {
    const rows = backend.commands
      .slice(0, 15)
      .map(
        (c) => `<tr>
        <td><code>${esc(c.lane)}:${esc(c.cmd)}</code>${c.lane === "sync" && c.slow > 0 ? ` <span class="perf-tag bad">blocks UI</span>` : ""}</td>
        <td class="num">${c.count}</td>
        <td class="num">${c.p50_ms} ms</td>
        <td class="num"><span class="perf-val" data-tone="${c.lane === "sync" ? perfTone(c.p95_ms, 50, 100) : perfTone(c.p95_ms, 250, 1000)}">${c.p95_ms} ms</span></td>
        <td class="num">${c.max_ms} ms</td>
        <td class="num">${c.slow}</td>
        <td class="num">${c.errors || "—"}</td>
      </tr>`,
      )
      .join("");
    body = rows
      ? `<table class="perf-table"><thead><tr><th>Rust command</th><th class="num">Calls</th><th class="num">p50</th><th class="num">p95</th><th class="num">Max</th><th class="num">Slow</th><th class="num">Err</th></tr></thead><tbody>${rows}</tbody></table>`
      : `<p class="meta">No backend IPC calls recorded yet.</p>`;
  }

  return `<div class="perf-block">
    <div class="perf-block-head">
      <h3>Bottlenecks</h3>
      <div class="perf-tabs" role="tablist">${tabs.map(([k, label]) => `<button type="button" role="tab" aria-selected="${k === activeTab}" class="chip${k === activeTab ? " active" : ""}" data-perf-tab="${k}">${esc(label)}</button>`).join("")}</div>
    </div>
    <div class="perf-table-wrap">${body}</div>
  </div>`;
}

function perfIncidentsHtml(snap, backend) {
  const all = perfUi.scope === "all" ? perfAllIncidents(snap, backend) : snap.incidents;
  const filtered = all.filter((inc) => {
    if (perfUi.workspace !== "all" && inc.workspace !== perfUi.workspace) return false;
    if (perfUi.severity === "critical" && inc.severity !== "critical") return false;
    return true;
  });

  const filterChip = (attr, value, label, active) =>
    `<button type="button" class="chip${active ? " active" : ""}" data-${attr}="${value}">${esc(label)}</button>`;

  const rows = filtered
    .slice(0, 30)
    .map((inc) => {
      const key = perfIncidentKey(inc);
      const triage = perfTriage.get(key);
      const tr = triage?.result;
      const triageBadge =
        triage?.state === "pending"
          ? `<span class="perf-tag">JEV…</span>`
          : tr?.issue_number
            ? `<span class="perf-pill" data-tone="bad">JEV: bug · #${tr.issue_number}</span>`
            : tr?.classification
              ? `<span class="perf-tag">${esc(`JEV: ${tr.classification}${typeof tr.probability === "number" ? ` ${Math.round(tr.probability * 100)}%` : ""}`)}</span>`
              : "";
      const triageBody =
        triage?.state === "pending"
          ? `<div class="perf-inc-meta">Classifying with JEV…</div>`
          : tr
            ? `<div class="perf-inc-meta">JEV triage: <code>${esc(tr.status)}</code>${tr.classification ? ` · <b>${esc(tr.classification)}</b>${typeof tr.probability === "number" ? ` (${Math.round(tr.probability * 100)}%)` : ""}` : ""}${tr.issue_url && tr.issue_number ? ` · <button type="button" class="outline perf-link-btn" data-perf-url="${esc(tr.issue_url)}">Open GitHub #${tr.issue_number} (observability)</button>` : ""}${tr.reason ? ` · ${esc(tr.reason)}` : ""}</div>`
            : triage?.state === "error"
              ? `<div class="perf-inc-meta">JEV triage failed: ${esc(triage.error)} <button type="button" class="outline perf-link-btn" data-perf-triage="${esc(key)}">Retry with JEV</button></div>`
              : `<div class="perf-inc-meta"><button type="button" class="outline perf-link-btn" data-perf-triage="${esc(key)}">Classify with JEV</button></div>`;
      const trail = (inc.trail ?? [])
        .map((step) => `<li><code>${esc(step.kind)}</code> ${esc(step.label)} <span class="meta">${esc(perfMs(step.ms))} · ${esc(step.workspace)}/${esc(step.page)}</span></li>`)
        .join("");
      const flight = inc.inFlight?.length ? `<div class="perf-inc-meta">In flight: ${inc.inFlight.map((f) => `<code>${esc(f)}</code>`).join(" ")}</div>` : "";
      const metaParts = [];
      if (inc.domNodes) metaParts.push(`${inc.domNodes} DOM nodes`);
      if (inc.tabs) metaParts.push(`${inc.tabs} tabs`);
      if (inc.meta?.rpcBurst) metaParts.push(`${inc.meta.rpcBurst} RPCs in switch`);
      if (inc.meta?.duplicate) metaParts.push("duplicate in-flight");
      if (inc.meta?.top?.length) metaParts.push(`top: ${inc.meta.top.join(", ")}`);
      return `<details class="perf-incident" data-severity="${esc(inc.severity)}">
        <summary>
          <span class="perf-pill" data-tone="${inc.severity === "critical" ? "bad" : "warn"}">${esc(inc.severity)}</span>
          <span class="perf-inc-kind">${esc(inc.kind)}</span>
          <span class="perf-inc-label">${esc(inc.label)}</span>
          ${triageBadge}
          <span class="perf-inc-where">${esc(inc.workspace)} · ${esc(inc.page)}</span>
          <span class="perf-inc-ms">${esc(perfMs(inc.ms))}</span>
          <span class="perf-inc-at meta">${esc(perfUi.scope === "all" ? perfDayTime(inc.at) : perfTime(inc.at))}</span>
        </summary>
        <div class="perf-inc-body">
          ${triageBody}
          ${metaParts.length ? `<div class="perf-inc-meta">${esc(metaParts.join(" · "))}</div>` : ""}
          ${flight}
          ${trail ? `<div class="perf-inc-trail-title">Activity trail right before lag</div><ol class="perf-trail">${trail}</ol>` : `<p class="meta">No preceding activity trail recorded.</p>`}
        </div>
      </details>`;
    })
    .join("");

  return `<div class="perf-block">
    <div class="perf-block-head">
      <h3>Auto-captured lag incidents (${filtered.length})</h3>
      <div class="perf-filters">
        ${filterChip("perf-ws", "all", "All workspaces", perfUi.workspace === "all")}
        ${filterChip("perf-ws", "team", "Teams", perfUi.workspace === "team")}
        ${filterChip("perf-ws", "personal", "Personal", perfUi.workspace === "personal")}
        ${filterChip("perf-sev", perfUi.severity === "critical" ? "all" : "critical", "Critical only", perfUi.severity === "critical")}
        ${filterChip("perf-scope", perfUi.scope === "all" ? "session" : "all", "Include history", perfUi.scope === "all")}
      </div>
    </div>
    ${rows || `<p class="meta">No lag incidents captured for this filter. Slow clicks (&ge;200ms), freezes (&ge;150ms), slow workspace switches and slow RPCs appear here automatically.</p>`}
  </div>`;
}

function perfSessionsHtml(snap) {
  const sessions = snap.history?.sessions ?? [];
  if (!sessions.length) return "";
  const rows = sessions
    .slice(0, 8)
    .map(
      (s) => `<tr>
      <td>${esc(perfDayTime(s.startedAt))}${s.id === snap.sessionId ? ` <span class="perf-tag">now</span>` : ""}</td>
      <td class="num">${esc(perfDuration(s.activeMs))}</td>
      <td><span class="perf-pill" data-tone="${s.grade === "laggy" ? "bad" : s.grade === "degraded" ? "warn" : "good"}">${esc(s.grade)}</span></td>
      <td class="num">${esc(perfMs(s.inpP95))}</td>
      <td class="num">${esc(perfMs(s.teamInpP95))}</td>
      <td class="num">${s.stalls} <span class="meta">(${s.teamStalls} team)</span></td>
      <td class="num">${s.incidents}${s.critical ? ` <span class="meta">(${s.critical} crit)</span>` : ""}</td>
    </tr>`,
    )
    .join("");
  return `<div class="perf-block">
    <h3>Recent sessions</h3>
    <div class="perf-table-wrap"><table class="perf-table">
      <thead><tr><th>Started</th><th class="num">Active</th><th>Health</th><th class="num">INP p95</th><th class="num">Teams INP</th><th class="num">Stalls</th><th class="num">Incidents</th></tr></thead>
      <tbody>${rows}</tbody>
    </table></div>
  </div>`;
}

function performanceHtml(snap, backend) {
  const gradeTone = snap.health.grade === "laggy" ? "bad" : snap.health.grade === "degraded" ? "warn" : "good";
  const persistedNote = backend?.log_ready ? " · local incident log active" : "";
  return `<div class="side-setting perf-head">
      <div>
        <label>Session health <span class="perf-pill" data-tone="${gradeTone}">${esc(snap.health.label)}</span></label>
        <p class="meta">Active ${esc(perfDuration(snap.activeMs))} · Uptime ${esc(perfDuration(snap.uptimeMs))} · ${snap.domNodes} DOM nodes · ${snap.tabs} tabs${esc(persistedNote)}</p>
      </div>
      <span class="perf-actions">
        <button type="button" class="outline" data-perf="refresh">${icon("rotate-cw")}<span>Refresh</span></button>
        <button type="button" class="outline" data-perf="copy">${icon("copy")}<span>Copy report</span></button>
        <button type="button" class="outline" data-perf="export">${icon("download")}<span>Export JSON</span></button>
        <button type="button" class="outline" data-perf="reset"><span>Reset</span></button>
      </span>
    </div>
    ${perfScorecardHtml(snap)}
    ${perfWorkspaceTableHtml(snap)}
    ${perfBottlenecksHtml(snap, backend)}
    ${perfIncidentsHtml(snap, backend)}
    ${perfSessionsHtml(snap)}`;
}

function perfDownloadJson(snap, backend, memory) {
  const payload = JSON.stringify({ generatedAt: new Date().toISOString(), frontend: snap, backend, memory }, null, 2);
  const blob = new Blob([payload], { type: "application/json" });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = `pinned-perf-${new Date().toISOString().slice(0, 19).replace(/[:T]/g, "-")}.json`;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function paintPerformance() {
  if (page !== "performance" || !settingsOpen() || !perfUi.snap) return;
  settingsPage.innerHTML = `<h2>Performance</h2><section id="performance">${performanceHtml(perfUi.snap, perfUi.backend)}</section>`;
  const root = document.getElementById("performance");
  if (!root) return;
  root.onclick = async (e) => {
    const tab = e.target.closest("[data-perf-tab]");
    if (tab) {
      perfUi.tab = tab.dataset.perfTab;
      return paintPerformance();
    }
    const ws = e.target.closest("[data-perf-ws]");
    if (ws) {
      perfUi.workspace = ws.dataset.perfWs;
      return paintPerformance();
    }
    const sev = e.target.closest("[data-perf-sev]");
    if (sev) {
      perfUi.severity = sev.dataset.perfSev;
      return paintPerformance();
    }
    const scope = e.target.closest("[data-perf-scope]");
    if (scope) {
      perfUi.scope = scope.dataset.perfScope;
      return paintPerformance();
    }
    const triageBtn = e.target.closest("[data-perf-triage]");
    if (triageBtn) {
      const targetKey = triageBtn.dataset.perfTriage;
      const found = perfAllIncidents(perfUi.snap, perfUi.backend).find((inc) => perfIncidentKey(inc) === targetKey);
      if (found) return perfClassifyIncident(found, { manual: true });
      return;
    }
    const urlBtn = e.target.closest("[data-perf-url]");
    if (urlBtn) {
      const url = urlBtn.dataset.perfUrl;
      if (typeof TAURI !== "undefined" && TAURI && typeof invoke === "function") invoke("open_url", { url }).catch(() => {});
      else if (typeof window !== "undefined" && window.open) window.open(url, "_blank", "noopener");
      return;
    }
    const action = e.target.closest("[data-perf]");
    if (!action) return;
    const act = action.dataset.perf;
    if (act === "refresh") {
      action.disabled = true;
      return readPerformance();
    }
    if (act === "copy") {
      try {
        await navigator.clipboard.writeText(perfReportText(perfUi.snap, perfUi.backend, perfUi.memory));
        const label = action.querySelector("span");
        if (label) label.textContent = "Copied";
      } catch (error) {
        console.warn("copy performance report", error);
      }
      return;
    }
    if (act === "export") {
      return perfDownloadJson(perfUi.snap, perfUi.backend, perfUi.memory);
    }
    if (act === "reset") {
      globalThis.pinnedPerf?.reset({ includeHistory: perfUi.scope === "all" });
      if (typeof TAURI !== "undefined" && TAURI) {
        await invoke("perf_reset", { clearLog: perfUi.scope === "all" }).catch(() => {});
      }
      return readPerformance();
    }
  };
}

async function readPerformance() {
  const perf = globalThis.pinnedPerf;
  if (!perf) {
    if (page === "performance" && settingsOpen()) {
      settingsPage.innerHTML = `<h2>Performance</h2><section id="performance"><p class="meta">Performance monitor is not loaded.</p></section>`;
    }
    return;
  }
  perf.persist();
  perfUi.snap = perf.snapshot();
  paintPerformance();
  if (typeof TAURI !== "undefined" && TAURI) {
    const [backend, memory] = await Promise.all([
      invoke("perf_backend_report").catch(() => null),
      invoke("memory_report").catch(() => null),
    ]);
    perfUi.backend = backend;
    perfUi.memory = memory;
    paintPerformance();
  }
}

function showPerformance() {
  return readPerformance();
}

/** Quietly persists auto-captured incidents to the desktop app's rotated local JSONL log and sends
 * actionable problems to the hub for automatic JEV classification and GitHub `observability` issue
 * creation so issues users never manually report are triaged and tracked. */
if (typeof globalThis.pinnedPerf?.onIncident === "function") {
  globalThis.pinnedPerf.onIncident((incident) => {
    if (typeof TAURI !== "undefined" && TAURI && typeof invoke === "function") {
      invoke("perf_record_incident", { incident }).catch(() => {});
    }
    if (perfShouldAutoTriage(incident)) {
      perfClassifyIncident(incident, { manual: false }).catch(() => {});
    }
  });
}

if (typeof settingsSection === "function") {
  settingsSection({
    page: "performance",
    label: "Performance",
    icon: "gauge",
    show: () => showPerformance(),
    search: [
      {
        title: "Performance",
        terms: ["performance perf lag freeze slow stalls inp latency kpi observability teams workspace report ipc rpc renders"],
      },
    ],
  });
}

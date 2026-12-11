/** Always-on, low-overhead performance observability and KPI collector.
 *
 * Measures user-perceived responsiveness across Personal and Teams workspaces without capturing any
 * user text, prompts, file paths, emails or secrets:
 * - Interaction responsiveness (INP-style click/keydown to next painted frame)
 * - Main-thread stalls (visibility-aware event-loop drift probe, safe in WebKit and Chromium)
 * - Workspace and page navigation latency (sync, paint, settled, and RPC burst count)
 * - Render duration and render-storm detection
 * - Local IPC (sync main-thread vs async blocking) and Hub/Team WebSocket RPC latency & duplicates
 * - Automatic lag incident capture with a forensic breadcrumb trail and cross-session persistence.
 *
 * Exposes `createPerfMonitor(env)` for deterministic tests and `pinnedPerf` for the running app. */

/** What a call fails with when its connection was lost, so nobody was there to answer it. A call that
 * the hub or a provider did not answer in time is not one: that wait is lag. telemetry.js shares it. */
const LOST_CONNECTION = /not connected to the hub|lost the connection to the hub|the connection to the hub dropped|this connection closed|the hub, which is off|\b(?:is|went) offline\b|\bstopped answering\b/i;

function createPerfMonitor(env = globalThis) {
  const STORAGE_KEY = "pinned-perf-v1";
  const MAX_SAMPLES = 240;
  const MAX_OP_SAMPLES = 120;
  const MAX_TRAIL = 40;
  const MAX_INCIDENTS = 100;
  const MAX_PERSISTED_INCIDENTS = 50;
  const MAX_SESSIONS = 12;
  const HEARTBEAT_MS = 250;
  const RENDER_WINDOW_MS = 1000;
  const COOLDOWN_MS = 1500;

  const THRESHOLDS = {
    interactionWarnMs: 100,
    interactionLagMs: 200,
    interactionCritMs: 500,
    stallMinMs: 100,
    stallWarnMs: 150,
    stallCritMs: 500,
    navPaintWarnMs: 200,
    navPaintLagMs: 300,
    navPaintCritMs: 700,
    navSettledLagMs: 1500,
    navSettledCritMs: 4000,
    renderSlowMs: 16,
    renderVerySlowMs: 50,
    renderStormMs: 200,
    renderStormCount: 40,
    ipcSyncWarnMs: 50,
    ipcSyncLagMs: 100,
    ipcSyncCritMs: 300,
    ipcAsyncLagMs: 1000,
    ipcAsyncCritMs: 3000,
    hubRpcLagMs: 1500,
    hubRpcCritMs: 4000,
    networkRpcLagMs: 3000,
    networkRpcCritMs: 8000,
    resumeRpcMs: 16_000,
    wsFrameLagMs: 100,
    wsFrameCritMs: 300,
  };

  /** Calls that make nobody wait on the app: background work, or a wait on the person (a sign-in). */
  const UNWATCHED_OPS = new Set(["telemetry", "report_observability", "mark_sessions", "favicon", "mint_box_claude_token"]);
  const MAX_FREEZES = 64;

  /** The lag and critical cuts for one call, or null when its wait is never the app's lag. */
  function rpcCuts(transport, op) {
    if (UNWATCHED_OPS.has(op)) return null;
    // A resume waits up to 15 s for its session on purpose.
    if (op === "run") return { lagMs: THRESHOLDS.resumeRpcMs, critMs: THRESHOLDS.resumeRpcMs };
    const relayed = transport !== "local-sync" && transport !== "local-async";
    if (op === "pull_request" || op === "pull_requests" || op.startsWith("pr_") || op === "github_repos" || (op === "branches" && relayed)) {
      return { lagMs: THRESHOLDS.networkRpcLagMs, critMs: THRESHOLDS.networkRpcCritMs };
    }
    if (transport === "local-sync") return { lagMs: THRESHOLDS.ipcSyncLagMs, critMs: THRESHOLDS.ipcSyncCritMs };
    if (transport === "local-async") return { lagMs: THRESHOLDS.ipcAsyncLagMs, critMs: THRESHOLDS.ipcAsyncCritMs };
    return { lagMs: THRESHOLDS.hubRpcLagMs, critMs: THRESHOLDS.hubRpcCritMs };
  }

  /** What a call acts on: two calls of one op in flight on the same target are a duplicate. */
  function rpcTarget(call) {
    if (!call || typeof call !== "object") return null;
    const parts = ["machine", "tab", "pr", "path"].filter((k) => call[k] != null).map((k) => `${k}:${call[k]}`);
    return parts.length ? parts.join("|") : null;
  }

  const perfClock = () => (env.performance?.now ? env.performance.now() : Date.now());
  const wallNow = () => (env.Date ? env.Date.now() : Date.now());
  const raf = (fn) => (typeof env.requestAnimationFrame === "function" ? env.requestAnimationFrame(fn) : setTimeout(fn, 0));
  const timerSet = (fn, ms) => (typeof env.setTimeout === "function" ? env.setTimeout(fn, ms) : setTimeout(fn, ms));
  const timerClear = (id) => (typeof env.clearTimeout === "function" ? env.clearTimeout(id) : clearTimeout(id));
  const intervalSet = (fn, ms) => (typeof env.setInterval === "function" ? env.setInterval(fn, ms) : setInterval(fn, ms));
  const intervalClear = (id) => (typeof env.clearInterval === "function" ? env.clearInterval(id) : clearInterval(id));

  const storageRead = () => {
    try {
      return env.localStorage?.getItem(STORAGE_KEY) ?? null;
    } catch {
      return null;
    }
  };
  const storageWrite = (value) => {
    try {
      if (value === null) env.localStorage?.removeItem(STORAGE_KEY);
      else env.localStorage?.setItem(STORAGE_KEY, value);
    } catch {}
  };

  const round1 = (n) => Math.round(n * 10) / 10;
  const round0 = (n) => Math.round(n);

  function pushRing(arr, value, max) {
    arr.push(value);
    if (arr.length > max) arr.splice(0, arr.length - max);
  }

  function percentile(values, p) {
    if (!values.length) return 0;
    const sorted = [...values].sort((a, b) => a - b);
    const idx = Math.min(sorted.length - 1, Math.max(0, Math.ceil((p / 100) * sorted.length) - 1));
    return round1(sorted[idx]);
  }

  function summarizeSeries(samples, count, extra = {}) {
    return {
      count,
      p50: percentile(samples, 50),
      p95: percentile(samples, 95),
      max: samples.length ? round1(Math.max(...samples)) : 0,
      ...extra,
    };
  }

  function emptyBucket() {
    return {
      activeMs: 0,
      interactions: [],
      interactionCount: 0,
      interactionSlow: 0,
      interactionLag: 0,
      interactionMax: 0,
      stalls: 0,
      stallSevere: 0,
      stallTotalMs: 0,
      stallMaxMs: 0,
      renders: 0,
      renderTotalMs: 0,
      renderSlow: 0,
      renderVerySlow: 0,
      renderMaxMs: 0,
      rpcs: [],
      rpcCount: 0,
      rpcSlow: 0,
      rpcErrors: 0,
      rpcDuplicates: 0,
      rpcMaxMs: 0,
      navs: [],
      navCount: 0,
      navSlow: 0,
      navMaxMs: 0,
      warnIncidents: 0,
      critIncidents: 0,
    };
  }

  function readContext() {
    const doc = env.document;
    const ds = doc?.body?.dataset ?? {};
    const team = ds.team === "on" || (typeof env.teamsCurrent === "function" && !!env.teamsCurrent());
    const workspace = team ? "team" : "personal";
    let page = "thread";
    if (ds.page === "settings") {
      page = `settings:${ds.settingsPage || (typeof env.page === "string" ? env.page : "general")}`;
    } else if (ds.page) {
      page = `page:${ds.page}`;
    } else if (ds.mode === "terminal") {
      page = "terminal";
    }
    return { workspace, page };
  }

  /** Privacy-safe selector tag for an interacted DOM element. Never reads text, values or labels. */
  function describeTarget(el) {
    if (!el || typeof el !== "object") return "unknown";
    const node = typeof el.closest === "function" ? el.closest("button, a, input, select, textarea, [role], [data-tc-nav], [data-team-pick], [data-open-page], [data-nav], [data-settings], [data-tab]") ?? el : el;
    const tag = String(node.tagName || "el").toLowerCase();
    const id = node.id ? `#${String(node.id).slice(0, 32)}` : "";
    const ds = node.dataset ?? {};
    const attrs = [];
    if (ds.teamPick !== undefined) attrs.push(ds.teamPick ? "team-switch" : "personal-switch");
    else if (ds.tcNav) attrs.push(`tc-nav:${ds.tcNav}`);
    else if (ds.tc) attrs.push(`tc:${ds.tc}`);
    else if (ds.tcRun) attrs.push(`tc-run:${ds.tcRun}`);
    else if (ds.tcOpen) attrs.push(`tc-open:${ds.tcOpen}`);
    else if (ds.tb) attrs.push(`tb:${ds.tb}`);
    else if (ds.tm) attrs.push(`tm:${ds.tm}`);
    else if (ds.openPage) attrs.push(`open-page:${ds.openPage}`);
    else if (ds.nav) attrs.push(`nav:${ds.nav}`);
    else if (ds.settings) attrs.push(`settings:${ds.settings}`);
    else if (ds.page) attrs.push(`page:${ds.page}`);
    else if (ds.action) attrs.push(`action:${ds.action}`);
    else if (ds.memory) attrs.push(`memory:${ds.memory}`);
    else if (ds.perf) attrs.push(`perf:${ds.perf}`);
    return `${tag}${id}${attrs.length ? `[${attrs[0]}]` : ""}`;
  }

  const sessionId = `s-${wallNow().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
  let startedAt = wallNow();
  let startedMono = perfClock();
  let lastTickMono = startedMono;
  let lastVisibleContext = readContext();
  let totalActiveMs = 0;

  let workspaces = { personal: emptyBucket(), team: emptyBucket() };
  let pages = new Map();
  let interactions = [];
  let interactionCount = 0;
  let interactionSlow = 0;
  let interactionLag = 0;
  let interactionMax = 0;

  let stalls = { count: 0, severe: 0, totalMs: 0, maxMs: 0 };
  let longTasks = { count: 0, totalMs: 0, maxMs: 0 };
  let wsStats = { frames: 0, bytes: 0, maxBytes: 0, totalMs: 0, maxMs: 0, slow: 0, byType: new Map() };

  let renders = new Map();
  let renderWindow = [];
  let renderStack = [];
  let rpcs = new Map();
  let inFlight = new Map();
  let inFlightByTarget = new Map();
  let inFlightTotal = 0;
  let inFlightPeak = 0;
  let navs = new Map();
  let activeNav = null;
  let latestNav = null;

  let trail = [];
  let incidents = [];
  let incidentSeq = 0;
  let cooldowns = new Map();
  let dirty = false;
  let saveTimer = null;
  let heartbeatId = null;
  let persistIntervalId = null;
  let observer = null;
  let installed = false;
  let ignoreNextBeat = false;
  /** Main-thread freezes as `{ end, ms }`, so a call that only waited behind one is not charged for it. */
  let freezes = [];
  /** When the window last came back from hidden, and how many times it lost focus. */
  let shownAt = -Infinity;
  let blurs = 0;
  const listeners = new Set();
  const samplers = new Set();

  function sample(kind, ms, ctx, call) {
    for (const fn of samplers) {
      try {
        fn(kind, ms, ctx, call);
      } catch {}
    }
  }

  function pageBucket(page) {
    let b = pages.get(page);
    if (!b) {
      b = emptyBucket();
      pages.set(page, b);
    }
    return b;
  }

  function addTrail(kind, label, ms, ctx = readContext()) {
    pushRing(trail, { at: wallNow(), kind, label, ms: round1(ms), workspace: ctx.workspace, page: ctx.page }, MAX_TRAIL);
  }

  function domNodeCount() {
    try {
      return env.document?.getElementsByTagName ? env.document.getElementsByTagName("*").length : 0;
    } catch {
      return 0;
    }
  }

  function openTabCount() {
    try {
      return Array.isArray(env.tabs) ? env.tabs.length : 0;
    } catch {
      return 0;
    }
  }

  function currentInFlightList() {
    const out = [];
    for (const [key, count] of inFlight) {
      if (count > 0) out.push(count > 1 ? `${key}×${count}` : key);
      if (out.length >= 12) break;
    }
    return out;
  }

  function schedulePersist(delay = 2000) {
    dirty = true;
    if (saveTimer !== null) return;
    saveTimer = timerSet(() => {
      saveTimer = null;
      persist();
    }, delay);
  }

  /** Whether the window was hidden at any point since `since`, when timers and frames are throttled. */
  function hiddenSince(since) {
    return !!env.document?.hidden || shownAt >= since;
  }

  /** How long the main thread was frozen between `start` and `end`, counting a freeze the heartbeat is
   * already late for but has not ticked to record. A call that `holdsThread` freezes it itself, so only
   * a freeze already under way when it started counts: never one the call caused. */
  function frozenBetween(start, end, holdsThread) {
    const spans = freezes.map((f) => [f.end - f.ms, f.end]);
    const late = end - lastTickMono - HEARTBEAT_MS;
    if (heartbeatId !== null && late >= THRESHOLDS.stallMinMs) spans.push([end - late, end]);
    let ms = 0;
    for (const [from, to] of spans) {
      if (holdsThread && from >= start) continue;
      ms += Math.max(0, Math.min(end, to) - Math.max(start, from));
    }
    return Math.min(ms, end - start);
  }

  function recordIncident({ severity, kind, label, ms, ctx = readContext(), meta = null, cooldownKey = null, since = null }) {
    const now = perfClock();
    if (hiddenSince(since ?? now - ms)) return null;
    const cdKey = cooldownKey ?? `${kind}:${label}`;
    const last = cooldowns.get(cdKey) ?? -Infinity;
    if (now - last < COOLDOWN_MS && severity !== "critical") return null;
    cooldowns.set(cdKey, now);

    const wb = workspaces[ctx.workspace] ?? workspaces.personal;
    const pb = pageBucket(ctx.page);
    if (severity === "critical") {
      wb.critIncidents++;
      pb.critIncidents++;
    } else {
      wb.warnIncidents++;
      pb.warnIncidents++;
    }

    const incident = {
      id: ++incidentSeq,
      at: wallNow(),
      severity,
      kind,
      label,
      ms: round1(ms),
      workspace: ctx.workspace,
      page: ctx.page,
      inFlight: currentInFlightList(),
      domNodes: domNodeCount(),
      tabs: openTabCount(),
      meta: meta ?? undefined,
      trail: trail.slice(-10),
    };
    pushRing(incidents, incident, MAX_INCIDENTS);
    schedulePersist(1500);
    for (const fn of listeners) {
      try {
        fn(incident);
      } catch {}
    }
    return incident;
  }

  function recordInteraction(label, ms, ctx = readContext()) {
    const dur = Math.max(0, ms);
    interactionCount++;
    pushRing(interactions, dur, MAX_SAMPLES);
    if (dur > interactionMax) interactionMax = dur;
    if (dur >= THRESHOLDS.interactionWarnMs) interactionSlow++;
    if (dur >= THRESHOLDS.interactionLagMs) interactionLag++;

    for (const b of [workspaces[ctx.workspace], pageBucket(ctx.page)]) {
      b.interactionCount++;
      pushRing(b.interactions, dur, MAX_OP_SAMPLES);
      if (dur > b.interactionMax) b.interactionMax = dur;
      if (dur >= THRESHOLDS.interactionWarnMs) b.interactionSlow++;
      if (dur >= THRESHOLDS.interactionLagMs) b.interactionLag++;
    }

    if (dur >= THRESHOLDS.interactionWarnMs) addTrail("interaction", label, dur, ctx);
    if (dur >= THRESHOLDS.interactionLagMs) {
      recordIncident({
        severity: dur >= THRESHOLDS.interactionCritMs ? "critical" : "warn",
        kind: "interaction",
        label,
        ms: dur,
        ctx,
      });
    }
    sample("interaction", dur, ctx);
    dirty = true;
  }

  function recordStall(driftMs, ctx = readContext()) {
    const dur = Math.max(0, driftMs);
    if (dur < THRESHOLDS.stallMinMs) return;
    stalls.count++;
    stalls.totalMs += dur;
    if (dur > stalls.maxMs) stalls.maxMs = dur;
    if (dur >= THRESHOLDS.stallCritMs) stalls.severe++;

    for (const b of [workspaces[ctx.workspace], pageBucket(ctx.page)]) {
      b.stalls++;
      b.stallTotalMs += dur;
      if (dur > b.stallMaxMs) b.stallMaxMs = dur;
      if (dur >= THRESHOLDS.stallCritMs) b.stallSevere++;
    }

    pushRing(freezes, { end: perfClock(), ms: dur }, MAX_FREEZES);
    addTrail("stall", `${round0(dur)}ms freeze`, dur, ctx);
    if (dur >= THRESHOLDS.stallWarnMs) {
      recordIncident({
        severity: dur >= THRESHOLDS.stallCritMs ? "critical" : "warn",
        kind: "stall",
        label: `main-thread stall (${ctx.page})`,
        ms: dur,
        ctx,
      });
    }
    sample("stall", dur, ctx);
    dirty = true;
  }

  function recordRender(name, ms, ctx = readContext()) {
    const dur = Math.max(0, ms);
    let entry = renders.get(name);
    if (!entry) {
      entry = { name, count: 0, totalMs: 0, maxMs: 0, slow: 0, verySlow: 0, samples: [] };
      renders.set(name, entry);
    }
    entry.count++;
    entry.totalMs += dur;
    if (dur > entry.maxMs) entry.maxMs = dur;
    if (dur >= THRESHOLDS.renderSlowMs) entry.slow++;
    if (dur >= THRESHOLDS.renderVerySlowMs) entry.verySlow++;
    pushRing(entry.samples, dur, MAX_OP_SAMPLES);

    for (const b of [workspaces[ctx.workspace], pageBucket(ctx.page)]) {
      b.renders++;
      b.renderTotalMs += dur;
      if (dur > b.renderMaxMs) b.renderMaxMs = dur;
      if (dur >= THRESHOLDS.renderSlowMs) b.renderSlow++;
      if (dur >= THRESHOLDS.renderVerySlowMs) b.renderVerySlow++;
    }

    if (dur >= THRESHOLDS.renderSlowMs) addTrail("render", name, dur, ctx);

    const now = perfClock();
    renderWindow.push({ at: now, name, ms: dur });
    const cutoff = now - RENDER_WINDOW_MS;
    while (renderWindow.length && renderWindow[0].at < cutoff) renderWindow.shift();

    let winMs = 0;
    for (const r of renderWindow) winMs += r.ms;
    if (winMs >= THRESHOLDS.renderStormMs || renderWindow.length >= THRESHOLDS.renderStormCount) {
      const byName = new Map();
      for (const r of renderWindow) {
        const s = byName.get(r.name) ?? { count: 0, ms: 0 };
        s.count++;
        s.ms += r.ms;
        byName.set(r.name, s);
      }
      const top = [...byName.entries()]
        .sort((a, b) => b[1].ms - a[1].ms)
        .slice(0, 4)
        .map(([k, v]) => `${k}×${v.count}(${round0(v.ms)}ms)`);
      recordIncident({
        severity: winMs >= 500 ? "critical" : "warn",
        kind: "render-storm",
        label: `render storm (${renderWindow.length} renders/s)`,
        ms: winMs,
        ctx,
        meta: { count: renderWindow.length, top },
        cooldownKey: "render-storm",
      });
    }
    dirty = true;
  }

  function startRender(name) {
    const frame = { start: perfClock(), childMs: 0 };
    renderStack.push(frame);
    let ended = false;
    return () => {
      if (ended) return;
      ended = true;
      const total = Math.max(0, perfClock() - frame.start);
      const idx = renderStack.lastIndexOf(frame);
      if (idx >= 0) renderStack.splice(idx, 1);
      const parent = renderStack[renderStack.length - 1];
      if (parent) parent.childMs += total;
      recordRender(name, Math.max(0, total - frame.childMs));
    };
  }

  function measureRender(name, fn) {
    const end = startRender(name);
    try {
      return fn();
    } finally {
      end();
    }
  }

  function startRpc(transport, op, call = null) {
    const key = `${transport}:${op}`;
    const target = rpcTarget(call);
    const targetKey = target != null ? `${key}:${target}` : key;
    const start = perfClock();
    const ctx = readContext();
    const activeCount = (inFlight.get(key) ?? 0) + 1;
    inFlight.set(key, activeCount);
    const activeTargetCount = (inFlightByTarget.get(targetKey) ?? 0) + 1;
    inFlightByTarget.set(targetKey, activeTargetCount);
    inFlightTotal++;
    if (inFlightTotal > inFlightPeak) inFlightPeak = inFlightTotal;
    const duplicate = activeTargetCount > 1;
    if (activeNav) activeNav.rpcBurst++;

    let entry = rpcs.get(key);
    if (!entry) {
      entry = { key, transport, op, count: 0, errors: 0, duplicates: 0, totalMs: 0, maxMs: 0, slow: 0, peakInFlight: 0, samples: [] };
      rpcs.set(key, entry);
    }
    if (activeCount > entry.peakInFlight) entry.peakInFlight = activeCount;
    if (duplicate) {
      entry.duplicates++;
      workspaces[ctx.workspace].rpcDuplicates++;
      pageBucket(ctx.page).rpcDuplicates++;
    }

    let ended = false;
    return (ok = true, error = null) => {
      if (ended) return;
      ended = true;
      const end = perfClock();
      const ms = Math.max(0, end - start);
      const next = (inFlight.get(key) ?? 1) - 1;
      if (next <= 0) inFlight.delete(key);
      else inFlight.set(key, next);
      const nextTarget = (inFlightByTarget.get(targetKey) ?? 1) - 1;
      if (nextTarget <= 0) inFlightByTarget.delete(targetKey);
      else inFlightByTarget.set(targetKey, nextTarget);
      inFlightTotal = Math.max(0, inFlightTotal - 1);

      entry.count++;
      entry.totalMs += ms;
      if (!ok) entry.errors++;
      if (ms > entry.maxMs) entry.maxMs = ms;
      pushRing(entry.samples, ms, MAX_OP_SAMPLES);

      const slowCut = transport === "local-sync" ? THRESHOLDS.ipcSyncWarnMs : transport === "local-async" ? THRESHOLDS.ipcAsyncLagMs : THRESHOLDS.hubRpcLagMs;
      const cuts = rpcCuts(transport, op);
      // A local-sync call runs on the app's main thread; the others wait without holding it.
      const frozenMs = frozenBetween(start, end, transport === "local-sync");
      const waitedMs = ms - frozenMs;
      const nobody = !ok && LOST_CONNECTION.test(String(error?.message ?? error ?? ""));

      if (ms >= slowCut) entry.slow++;
      for (const b of [workspaces[ctx.workspace], pageBucket(ctx.page)]) {
        b.rpcCount++;
        pushRing(b.rpcs, ms, MAX_OP_SAMPLES);
        if (ms > b.rpcMaxMs) b.rpcMaxMs = ms;
        if (!ok) b.rpcErrors++;
        if (ms >= slowCut) b.rpcSlow++;
      }

      if (ms >= slowCut || !ok || duplicate) addTrail("rpc", `${key}${ok ? "" : " err"}${duplicate ? " dup" : ""}`, ms, ctx);

      if (cuts && !nobody && waitedMs >= cuts.lagMs) {
        recordIncident({
          severity: waitedMs >= cuts.critMs ? "critical" : "warn",
          kind: transport === "local-sync" ? "ipc-sync" : transport === "local-async" ? "ipc-async" : "hub-rpc",
          label: key,
          ms: waitedMs,
          ctx,
          meta: { ok, duplicate, peakInFlight: entry.peakInFlight, frozenMs: round1(frozenMs) },
          since: start,
        });
      }
      const via = transport === "local-sync" || transport === "local-async" ? "local" : transport;
      sample("call", ms, ctx, { via, op, ok, error });
      dirty = true;
    };
  }

  function recordWsFrame(bytes, parseMs, dispatchMs, frameType = "unknown") {
    const total = Math.max(0, (parseMs || 0) + (dispatchMs || 0));
    wsStats.frames++;
    wsStats.bytes += bytes || 0;
    if ((bytes || 0) > wsStats.maxBytes) wsStats.maxBytes = bytes || 0;
    wsStats.totalMs += total;
    if (total > wsStats.maxMs) wsStats.maxMs = total;
    wsStats.byType.set(frameType, (wsStats.byType.get(frameType) ?? 0) + 1);
    if (total >= THRESHOLDS.wsFrameLagMs) {
      wsStats.slow++;
      const ctx = readContext();
      addTrail("ws", `${frameType} ${bytes}B · parse ${round0(parseMs || 0)}ms · dispatch ${round0(dispatchMs || 0)}ms`, total, ctx);
      recordIncident({
        severity: total >= THRESHOLDS.wsFrameCritMs ? "critical" : "warn",
        kind: "ws-frame",
        label: `ws:${frameType} (${bytes}B)`,
        ms: total,
        ctx,
        meta: { parseMs: round1(parseMs || 0), dispatchMs: round1(dispatchMs || 0), bytes },
      });
    }
  }

  function startNav(label, { workspace } = {}) {
    const start = perfClock();
    const ctx = workspace ? { ...readContext(), workspace } : readContext();
    let entry = navs.get(label);
    if (!entry) {
      entry = { label, count: 0, slow: 0, maxSyncMs: 0, maxPaintMs: 0, maxSettledMs: 0, paintSamples: [], settledSamples: [], rpcBurstMax: 0 };
      navs.set(label, entry);
    }
    const token = { label, start, ctx, rpcBurst: 0, painted: false, settled: false };
    activeNav = token;
    latestNav = token;

    return {
      syncDone() {
        const syncMs = Math.max(0, perfClock() - start);
        if (syncMs > entry.maxSyncMs) entry.maxSyncMs = syncMs;
        raf(() => {
          timerSet(() => {
            if (token.painted) return;
            token.painted = true;
            const paintMs = Math.max(0, perfClock() - start);
            entry.count++;
            pushRing(entry.paintSamples, paintMs, MAX_OP_SAMPLES);
            if (paintMs > entry.maxPaintMs) entry.maxPaintMs = paintMs;
            if (token.rpcBurst > entry.rpcBurstMax) entry.rpcBurstMax = token.rpcBurst;
            if (paintMs >= THRESHOLDS.navPaintWarnMs) entry.slow++;

            const nowCtx = workspace ? { ...readContext(), workspace } : readContext();
            for (const b of [workspaces[nowCtx.workspace], pageBucket(nowCtx.page)]) {
              b.navCount++;
              pushRing(b.navs, paintMs, MAX_OP_SAMPLES);
              if (paintMs > b.navMaxMs) b.navMaxMs = paintMs;
              if (paintMs >= THRESHOLDS.navPaintWarnMs) b.navSlow++;
            }
            addTrail("nav", label, paintMs, nowCtx);
            if (paintMs >= THRESHOLDS.navPaintLagMs) {
              recordIncident({
                severity: paintMs >= THRESHOLDS.navPaintCritMs ? "critical" : "warn",
                kind: "navigation",
                label: `${label} (paint)`,
                ms: paintMs,
                ctx: nowCtx,
                meta: { syncMs: round1(syncMs), rpcBurst: token.rpcBurst },
                since: start,
              });
            }
            if (activeNav === token && token.settled) activeNav = null;
            // A team switch opens the team's home in the same paint: the person saw one page.
            if (latestNav === token) sample("screen", paintMs, nowCtx);
            dirty = true;
          }, 0);
        });
      },
      settled() {
        if (token.settled) return;
        token.settled = true;
        const settledMs = Math.max(0, perfClock() - start);
        pushRing(entry.settledSamples, settledMs, MAX_OP_SAMPLES);
        if (settledMs > entry.maxSettledMs) entry.maxSettledMs = settledMs;
        if (token.rpcBurst > entry.rpcBurstMax) entry.rpcBurstMax = token.rpcBurst;
        const nowCtx = workspace ? { ...readContext(), workspace } : readContext();
        addTrail("nav-settled", `${label} (${token.rpcBurst} rpcs)`, settledMs, nowCtx);
        if (settledMs >= THRESHOLDS.navSettledLagMs) {
          recordIncident({
            severity: settledMs >= THRESHOLDS.navSettledCritMs ? "critical" : "warn",
            kind: "navigation",
            label: `${label} (settled)`,
            ms: settledMs,
            ctx: nowCtx,
            meta: { rpcBurst: token.rpcBurst },
            since: start,
          });
        }
        if (activeNav === token) activeNav = null;
        dirty = true;
      },
    };
  }

  /** Tracks the pending workspace switch so `tcRefresh` can mark it settled once Team data arrives. */
  let pendingTeamSwitch = null;
  function markTeamSwitchStart(fromTeam, toTeam) {
    const label = !fromTeam && toTeam ? "workspace:personal->team" : fromTeam && !toTeam ? "workspace:team->personal" : "workspace:team->team";
    const nav = startNav(label, { workspace: toTeam ? "team" : "personal" });
    pendingTeamSwitch = toTeam ? nav : null;
    return nav;
  }
  function markTeamSwitchSettled() {
    if (!pendingTeamSwitch) return;
    const nav = pendingTeamSwitch;
    pendingTeamSwitch = null;
    nav.settled();
  }

  function heartbeatTick() {
    const now = perfClock();
    const elapsed = now - lastTickMono;
    lastTickMono = now;
    if (env.document?.hidden) {
      ignoreNextBeat = true;
      return;
    }
    const ctx = readContext();
    if (ignoreNextBeat) {
      ignoreNextBeat = false;
      lastVisibleContext = ctx;
      return;
    }
    const activeDelta = Math.min(elapsed, 60_000);
    totalActiveMs += activeDelta;
    workspaces[lastVisibleContext.workspace].activeMs += activeDelta;
    pageBucket(lastVisibleContext.page).activeMs += activeDelta;
    lastVisibleContext = ctx;

    const drift = elapsed - HEARTBEAT_MS;
    if (drift >= THRESHOLDS.stallMinMs) recordStall(drift, ctx);
  }

  function startHeartbeat({ skipFirst = false } = {}) {
    if (heartbeatId !== null) return;
    lastTickMono = perfClock();
    lastVisibleContext = readContext();
    ignoreNextBeat = skipFirst;
    heartbeatId = intervalSet(heartbeatTick, HEARTBEAT_MS);
  }

  function stopHeartbeat() {
    if (heartbeatId === null) return;
    intervalClear(heartbeatId);
    heartbeatId = null;
  }

  function handleInteractionEvent(e) {
    if (e.type === "keydown") {
      if (e.repeat || e.isComposing) return;
      if (["Shift", "Control", "Alt", "Meta", "CapsLock"].includes(e.key)) return;
    }
    const now = perfClock();
    const ts = typeof e.timeStamp === "number" && e.timeStamp > 0 && now - e.timeStamp >= 0 && now - e.timeStamp < 5000 ? e.timeStamp : now;
    const ctx = readContext();
    const label = `${e.type}:${describeTarget(e.target)}`;
    const blursBefore = blurs;
    raf(() => {
      timerSet(() => {
        // A native picker the event opened took the window: its frame waited on the person.
        if (blurs !== blursBefore) return;
        recordInteraction(label, perfClock() - ts, ctx);
      }, 0);
    });
  }

  function computeHealth(summary) {
    const activeMin = Math.max(0.25, summary.activeMs / 60_000);
    const stallsPerMin = summary.stalls.count / activeMin;
    const crit = summary.incidentCounts.critical;
    const warn = summary.incidentCounts.warn;
    if (summary.interactions.p95 >= THRESHOLDS.interactionLagMs || summary.stalls.maxMs >= THRESHOLDS.stallCritMs || stallsPerMin >= 4 || crit >= 3) {
      return { grade: "laggy", label: "Laggy" };
    }
    if (summary.interactions.p95 >= THRESHOLDS.interactionWarnMs || summary.stalls.maxMs >= THRESHOLDS.stallWarnMs || stallsPerMin >= 1 || warn >= 3 || summary.syncIpcSlow > 0) {
      return { grade: "degraded", label: "Degraded" };
    }
    if (summary.activeMs < 5000 && crit === 0 && warn === 0) {
      return { grade: "warming", label: "Collecting" };
    }
    return { grade: "healthy", label: "Healthy" };
  }

  function summarizeBucket(b) {
    const activeMin = b.activeMs / 60_000;
    return {
      activeMs: round0(b.activeMs),
      interactions: summarizeSeries(b.interactions, b.interactionCount, { slow: b.interactionSlow, lag: b.interactionLag, max: round1(b.interactionMax) }),
      stalls: { count: b.stalls, severe: b.stallSevere, totalMs: round0(b.stallTotalMs), maxMs: round1(b.stallMaxMs), perMin: activeMin >= 0.1 ? round1(b.stalls / activeMin) : 0 },
      renders: { count: b.renders, totalMs: round0(b.renderTotalMs), slow: b.renderSlow, verySlow: b.renderVerySlow, maxMs: round1(b.renderMaxMs) },
      rpcs: summarizeSeries(b.rpcs, b.rpcCount, { slow: b.rpcSlow, errors: b.rpcErrors, duplicates: b.rpcDuplicates, max: round1(b.rpcMaxMs) }),
      navs: summarizeSeries(b.navs, b.navCount, { slow: b.navSlow, max: round1(b.navMaxMs) }),
      incidents: { warn: b.warnIncidents, critical: b.critIncidents, total: b.warnIncidents + b.critIncidents },
    };
  }

  function readHistory() {
    try {
      const parsed = JSON.parse(storageRead() ?? "null");
      if (parsed && typeof parsed === "object") {
        return {
          sessions: Array.isArray(parsed.sessions) ? parsed.sessions : [],
          incidents: Array.isArray(parsed.incidents) ? parsed.incidents : [],
        };
      }
    } catch {}
    return { sessions: [], incidents: [] };
  }

  function compactSession(snap) {
    return {
      id: snap.sessionId,
      startedAt: snap.startedAt,
      updatedAt: snap.capturedAt,
      activeMs: snap.activeMs,
      grade: snap.health.grade,
      inpP95: snap.interactions.p95,
      inpMax: snap.interactions.max,
      stalls: snap.stalls.count,
      stallMaxMs: snap.stalls.maxMs,
      personalInpP95: snap.workspaces.personal.interactions.p95,
      teamInpP95: snap.workspaces.team.interactions.p95,
      teamStalls: snap.workspaces.team.stalls.count,
      incidents: snap.incidentCounts.total,
      critical: snap.incidentCounts.critical,
    };
  }

  function snapshot() {
    const ctx = readContext();
    const rpcRows = [...rpcs.values()]
      .map((r) => ({
        key: r.key,
        transport: r.transport,
        op: r.op,
        count: r.count,
        errors: r.errors,
        duplicates: r.duplicates,
        slow: r.slow,
        peakInFlight: r.peakInFlight,
        p50: percentile(r.samples, 50),
        p95: percentile(r.samples, 95),
        max: round1(r.maxMs),
        totalMs: round0(r.totalMs),
      }))
      .sort((a, b) => b.p95 - a.p95 || b.max - a.max);

    const renderRows = [...renders.values()]
      .map((r) => ({
        name: r.name,
        count: r.count,
        slow: r.slow,
        verySlow: r.verySlow,
        p50: percentile(r.samples, 50),
        p95: percentile(r.samples, 95),
        max: round1(r.maxMs),
        totalMs: round0(r.totalMs),
      }))
      .sort((a, b) => b.totalMs - a.totalMs || b.max - a.max);

    const navRows = [...navs.values()]
      .map((n) => ({
        label: n.label,
        count: n.count,
        slow: n.slow,
        paintP50: percentile(n.paintSamples, 50),
        paintP95: percentile(n.paintSamples, 95),
        paintMax: round1(n.maxPaintMs),
        syncMax: round1(n.maxSyncMs),
        settledP95: percentile(n.settledSamples, 95),
        settledMax: round1(n.maxSettledMs),
        rpcBurstMax: n.rpcBurstMax,
      }))
      .sort((a, b) => Math.max(b.paintP95, b.settledP95) - Math.max(a.paintP95, a.settledP95));

    const pageRows = [...pages.entries()]
      .map(([name, b]) => ({ page: name, ...summarizeBucket(b) }))
      .sort((a, b) => b.incidents.total - a.incidents.total || b.stalls.totalMs - a.stalls.totalMs || b.interactions.p95 - a.interactions.p95);

    const syncIpcSlow = rpcRows.filter((r) => r.transport === "local-sync").reduce((acc, r) => acc + r.slow, 0);
    const syncIpcMax = rpcRows.filter((r) => r.transport === "local-sync").reduce((acc, r) => Math.max(acc, r.max), 0);
    const dupRpcTotal = rpcRows.reduce((acc, r) => acc + r.duplicates, 0);
    const warnCount = incidents.filter((i) => i.severity === "warn").length;
    const critCount = incidents.filter((i) => i.severity === "critical").length;

    const activeMin = totalActiveMs / 60_000;
    const base = {
      sessionId,
      startedAt,
      capturedAt: wallNow(),
      uptimeMs: round0(perfClock() - startedMono),
      activeMs: round0(totalActiveMs),
      current: ctx,
      domNodes: domNodeCount(),
      tabs: openTabCount(),
      inFlight: inFlightTotal,
      inFlightPeak,
      interactions: summarizeSeries(interactions, interactionCount, { slow: interactionSlow, lag: interactionLag, max: round1(interactionMax) }),
      stalls: { count: stalls.count, severe: stalls.severe, totalMs: round0(stalls.totalMs), maxMs: round1(stalls.maxMs), perMin: activeMin >= 0.1 ? round1(stalls.count / activeMin) : 0 },
      longTasks: { count: longTasks.count, totalMs: round0(longTasks.totalMs), maxMs: round1(longTasks.maxMs) },
      ws: { frames: wsStats.frames, bytes: wsStats.bytes, maxBytes: wsStats.maxBytes, totalMs: round0(wsStats.totalMs), maxMs: round1(wsStats.maxMs), slow: wsStats.slow },
      syncIpcSlow,
      syncIpcMax,
      dupRpcTotal,
      incidentCounts: { warn: warnCount, critical: critCount, total: incidents.length },
      workspaces: {
        personal: summarizeBucket(workspaces.personal),
        team: summarizeBucket(workspaces.team),
      },
      pages: pageRows,
      rpcs: rpcRows,
      renders: renderRows,
      navs: navRows,
      incidents: [...incidents].reverse(),
      history: readHistory(),
    };
    base.health = computeHealth(base);
    return base;
  }

  function persist() {
    if (!dirty) return;
    dirty = false;
    const snap = snapshot();
    const prev = readHistory();
    const entry = compactSession(snap);
    const sessions = [entry, ...prev.sessions.filter((s) => s.id !== sessionId)].slice(0, MAX_SESSIONS);
    const mergedIncidents = [...snap.incidents.map((i) => ({ ...i, sessionId })), ...prev.incidents.filter((i) => i.sessionId !== sessionId)].slice(0, MAX_PERSISTED_INCIDENTS);
    storageWrite(JSON.stringify({ version: 1, sessions, incidents: mergedIncidents }));
  }

  function reset({ includeHistory = false } = {}) {
    startedAt = wallNow();
    startedMono = perfClock();
    lastTickMono = startedMono;
    totalActiveMs = 0;
    workspaces = { personal: emptyBucket(), team: emptyBucket() };
    pages.clear();
    interactions = [];
    interactionCount = interactionSlow = interactionLag = interactionMax = 0;
    stalls = { count: 0, severe: 0, totalMs: 0, maxMs: 0 };
    longTasks = { count: 0, totalMs: 0, maxMs: 0 };
    wsStats = { frames: 0, bytes: 0, maxBytes: 0, totalMs: 0, maxMs: 0, slow: 0, byType: new Map() };
    renders.clear();
    renderWindow = [];
    renderStack = [];
    rpcs.clear();
    navs.clear();
    trail = [];
    incidents = [];
    freezes = [];
    cooldowns.clear();
    dirty = false;
    if (includeHistory) storageWrite(null);
  }

  function install() {
    if (installed) return;
    installed = true;
    const doc = env.document;
    if (doc?.addEventListener) {
      doc.addEventListener("click", handleInteractionEvent, true);
      doc.addEventListener("keydown", handleInteractionEvent, true);
      doc.addEventListener("visibilitychange", () => {
        if (doc.hidden) {
          stopHeartbeat();
          persist();
        } else {
          shownAt = perfClock();
          startHeartbeat({ skipFirst: true });
        }
      });
    }
    if (env.addEventListener) {
      env.addEventListener("pagehide", () => persist());
      // Focus moving into a page frame inside the app blurs the window too, but the window still has it.
      env.addEventListener("blur", () => {
        if (env.document?.activeElement?.tagName !== "IFRAME") blurs++;
      });
    }
    if (typeof env.PerformanceObserver === "function") {
      try {
        observer = new env.PerformanceObserver((list) => {
          for (const entry of list.getEntries()) {
            const dur = entry.duration || 0;
            longTasks.count++;
            longTasks.totalMs += dur;
            if (dur > longTasks.maxMs) longTasks.maxMs = dur;
          }
        });
        observer.observe({ type: "longtask", buffered: false });
      } catch {
        observer = null;
      }
    }
    if (!doc?.hidden) startHeartbeat();
    persistIntervalId = intervalSet(() => {
      if (!doc?.hidden && dirty) persist();
    }, 30_000);
  }

  function destroy() {
    stopHeartbeat();
    if (saveTimer !== null) {
      timerClear(saveTimer);
      saveTimer = null;
    }
    if (persistIntervalId !== null) {
      intervalClear(persistIntervalId);
      persistIntervalId = null;
    }
    observer?.disconnect?.();
    observer = null;
    installed = false;
  }

  function onIncident(fn) {
    listeners.add(fn);
    return () => listeners.delete(fn);
  }

  function onSample(fn) {
    samplers.add(fn);
    return () => samplers.delete(fn);
  }

  return {
    THRESHOLDS,
    install,
    destroy,
    reset,
    persist,
    snapshot,
    onIncident,
    onSample,
    context: readContext,
    recordInteraction,
    recordStall,
    recordRender,
    startRender,
    measureRender,
    startRpc,
    recordWsFrame,
    startNav,
    markTeamSwitchStart,
    markTeamSwitchSettled,
    heartbeatTick,
    describeTarget,
  };
}

const pinnedPerf = createPerfMonitor(globalThis);
globalThis.pinnedPerf = pinnedPerf;
if (typeof document !== "undefined") pinnedPerf.install();

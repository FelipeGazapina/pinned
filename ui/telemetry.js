/** What the app tells pinned's makers: the calls a person made, the pages they opened, how long things
 * took and where pinned's own scripts threw. It goes to the hub over the app's own socket, and only
 * while the hub answers `on`. No field holds text a person wrote or the message of an error. */

/** Strips `error.message` before reading lines so text in a message can't pass for a frame. */
function faultOf(error, home) {
  if (!(error instanceof Error)) return null;
  const stack = String(error.stack ?? "");
  const message = String(error.message ?? "");
  let body = stack;
  if (message) {
    const header = `${error.name || "Error"}: ${message}`;
    if (stack.startsWith(header)) {
      body = stack.slice(header.length);
    } else {
      const firstLineEnd = stack.indexOf("\n");
      const colon = stack.indexOf(": ");
      if (colon >= 0 && (firstLineEnd < 0 || colon < firstLineEnd) && stack.slice(colon + 2).startsWith(message)) {
        body = stack.slice(colon + 2 + message.length);
      }
    }
  }
  const frames = [];
  for (const line of body.split("\n")) {
    const at = line.indexOf(home);
    if (at < 0) continue;
    const spot = /^([\w.-]+\.js)(?:\?[^:]*)?:(\d+)(?::(\d+))?\)?\s*$/.exec(line.slice(at + home.length));
    if (!spot) continue;
    const fn = line
      .slice(0, at)
      .replace(/^\s*at\s+/, "")
      .replace(/[\s(@]+$/, "")
      .replace(/^async(?:\s+|$)/, "")
      .replace(/\s+\[as [^\]]+\]$/, "");
    frames.push({ file: spot[1], function: fn, line: +spot[2], column: spot[3] ? +spot[3] : 0 });
    if (frames.length >= 10) break;
  }
  return frames.length ? { name: String(error.name || "Error"), frames } : null;
}

/** `now` goes on while the machine sleeps, which `performance.now` does not on every system. */
function createTelemetry({ perf, build, home, now = () => Date.now() }) {
  const MAX_ACTS = 200;
  const MAX_VIEWS = 200;
  const MAX_TIMINGS = 150;
  const MAX_FAULTS = 20;
  const TIMINGS_EVERY_MS = 30 * 60_000;
  /** The first ones go sooner, or a short sitting would send none: not every way to quit fires `pagehide`. */
  const FIRST_TIMINGS_MS = 5 * 60_000;
  /** A person who comes back after this long is in a new session, as PostHog counts them. */
  const AWAY_MS = 30 * 60_000;
  /** A clock put right can make a row older than the hub's 32 bits hold, and it would refuse the batch. */
  const MAX_AGO_MS = 2 ** 32 - 1;
  const UNSUPPORTED = /unknown variant|can't answer/i;
  const NOBODY = /not connected to the hub|lost the connection to the hub|the connection to the hub dropped|this connection closed|the hub, which is off|\b(?:is|went) offline\b|\bdid not answer\b|\bstopped answering\b/i;

  let link = null;
  let answer = null;
  let unsub = null;
  let acts = [];
  let views = [];
  let timings = new Map();
  let timingsDue = null;
  let shown = null;
  let shareVersion = 0;
  let seenAt = null;
  let faults = new Map();
  const watchers = new Set();

  const currentStanding = () => answer?.state ?? "unavailable";
  const placeOf = (ctx) => ({ page: ctx.page, team: ctx.workspace === "team" });

  function outcomeOf(ok, error) {
    if (ok) return "ok";
    const text = String(error ?? "");
    if (UNSUPPORTED.test(text)) return "unsupported";
    if (NOBODY.test(text) || hubUnreachable(text)) return "unreachable";
    return "refused";
  }

  function notify(prev) {
    const next = currentStanding();
    if (next === prev) return;
    for (const fn of watchers) {
      try {
        fn(next);
      } catch {}
    }
  }

  function clear() {
    acts = [];
    views = [];
    timings = new Map();
    timingsDue = null;
    shown = null;
    seenAt = null;
    faults = new Map();
  }

  function stopHearing() {
    unsub?.();
    unsub = null;
  }

  function addTiming(key, what, ms, failed) {
    const dur = Math.max(0, Math.round(ms));
    let row = timings.get(key);
    if (!row) {
      if (timings.size >= MAX_TIMINGS) return;
      row = {
        what,
        spread: { count: 0, failed: 0, total_ms: 0, max_ms: 0, over_100: 0, over_200: 0, over_500: 0, over_1000: 0, over_3000: 0 },
      };
      timings.set(key, row);
    }
    const s = row.spread;
    s.count++;
    if (failed) s.failed++;
    s.total_ms += dur;
    if (dur > s.max_ms) s.max_ms = dur;
    for (const step of [100, 200, 500, 1000, 3000]) if (dur > step) s[`over_${step}`]++;
  }

  function markSeen() {
    const at = now();
    if (at - seenAt >= AWAY_MS) {
      answer.session = "";
      ask();
    }
    seenAt = at;
    return at;
  }

  function heard(kind, ms, ctx, call) {
    if (kind === "call") {
      if (call.op === "telemetry" || call.op === "set_telemetry") return;
      // The app asks for the password and sends the same call again.
      if (call.error === LOCKED) return;
      const outcome = outcomeOf(call.ok, call.error);
      if (outcome === "ok" || outcome === "refused") {
        addTiming(`call:${call.via}:${call.op}`, { kind: "call", via: call.via, op: call.op }, ms, outcome === "refused");
      }
      if (answer.acts[call.via].has(call.op) && acts.length < MAX_ACTS) {
        acts.push({ via: call.via, op: call.op, outcome, ms: Math.max(0, Math.round(ms)), place: placeOf(ctx), at: markSeen() });
      }
      return;
    }
    if (kind === "screen") {
      // Settings draws its page again after most changes, and the one it last showed before the one asked for.
      const again = ctx.page.startsWith("settings:") && shown === ctx.page;
      shown = ctx.page;
      if (again) return;
      if (views.length < MAX_VIEWS) views.push({ place: placeOf(ctx), ms: Math.max(0, Math.round(ms)), at: markSeen() });
      return;
    }
    addTiming(`${kind}:${ctx.page}`, { kind, page: ctx.page }, ms, false);
  }

  function caught(error) {
    try {
      if (answer && answer.state !== "on") return;
      const parsed = faultOf(error, home);
      if (!parsed) return;
      const first = parsed.frames[0];
      const key = `${parsed.name}|${first.file}|${first.function}|${first.line}|${first.column}`;
      const existing = faults.get(key);
      if (existing) {
        existing.count++;
        return;
      }
      if (faults.size >= MAX_FAULTS) return;
      faults.set(key, {
        name: parsed.name,
        count: 1,
        page: perf.context().page,
        at: now(),
        frames: parsed.frames,
      });
    } catch {}
  }

  function follow(standing) {
    const prev = currentStanding();
    if (standing.state === "on") {
      const { node, hub, team } = standing.acts;
      answer = { ...standing, acts: { local: new Set(node), remote: new Set(node), hub: new Set(hub), team: new Set(team) } };
      timingsDue ??= now() + FIRST_TIMINGS_MS;
      seenAt ??= now();
      unsub ??= perf.onSample(heard);
    } else {
      answer = { state: standing.state };
      stopHearing();
      clear();
    }
    notify(prev);
  }

  async function hello(hub) {
    if (link && link !== hub) leave();
    link = hub;
    await ask();
  }

  function leave() {
    const prev = currentStanding();
    link = null;
    answer = null;
    stopHearing();
    clear();
    notify(prev);
  }

  const ask = () => say({ session: answer?.session });

  async function say(batch) {
    const hub = link;
    const version = shareVersion;
    const current = () => link === hub && shareVersion === version;
    try {
      const next = await hub.hub({ cmd: "telemetry", batch });
      if (current()) follow(next);
    } catch (err) {
      if (current() && outcomeOf(false, err) === "unsupported") follow({ state: "unavailable" });
    }
  }

  async function flush({ all = false } = {}) {
    if (!link?.online || answer?.state !== "on") return;
    if (!answer.session) return ask();
    const t = now();
    const sendTimings = timings.size > 0 && (all || t >= timingsDue);
    if (!acts.length && !views.length && !faults.size && !sendTimings) return;

    const dated = (rows) => [...rows].map(({ at, ...row }) => ({ ...row, ago_ms: Math.min(MAX_AGO_MS, Math.max(0, Math.round(t - at))) }));
    const batch = {
      session: answer.session,
      build: build(),
      acts: dated(acts),
      views: dated(views),
      timings: sendTimings ? [...timings.values()] : [],
      faults: dated(faults.values()),
    };
    acts = [];
    views = [];
    faults = new Map();
    if (sendTimings) {
      timings = new Map();
      timingsDue = t + TIMINGS_EVERY_MS;
    }
    await say(batch);
  }

  async function share(on) {
    const hub = link;
    if (!hub) throw "not connected to the hub";
    shareVersion++;
    try {
      const next = await hub.hub({ cmd: "set_telemetry", on });
      if (link === hub) follow(next);
    } finally {
      shareVersion++;
    }
  }

  const onChange = (fn) => watchers.add(fn);

  return {
    ask,
    caught,
    flush,
    hello,
    leave,
    share,
    onChange,
    get standing() {
      return currentStanding();
    },
  };
}

if (typeof document !== "undefined") {
  const SYSTEMS = [["ios", /iPhone|iPad|iPod/], ["android", /Android/], ["macos", /Mac/], ["windows", /Windows/], ["linux", /Linux/]];
  const build = () => ({
    version: (document.body.dataset.version ?? "").replace(/^v/, ""),
    shell: globalThis.__TAURI__ ? "desktop" : "web",
    os: SYSTEMS.find(([, agent]) => agent.test(navigator.userAgent))?.[0] ?? "",
  });
  const pinnedTelemetry = createTelemetry({ perf: pinnedPerf, build, home: new URL("./", document.currentScript.src).href });
  globalThis.pinnedTelemetry = pinnedTelemetry;
  addEventListener("error", (e) => pinnedTelemetry.caught(e.error));
  addEventListener("unhandledrejection", (e) => pinnedTelemetry.caught(e.reason));
  addEventListener("pagehide", () => pinnedTelemetry.flush({ all: true }));
  document.addEventListener("visibilitychange", () => document.hidden && pinnedTelemetry.flush());
  setInterval(() => pinnedTelemetry.flush(), 60_000);
}

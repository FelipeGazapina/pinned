import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
const perfSrc = read("perf.js");
const uiSrc = read("gui-performance.js");

function loadPerformancePage({ tauri = {}, backend = null, memory = null, hubReply = null } = {}) {
  const sections = [];
  const clipboard = [];
  const invoked = [];
  const hubCalls = [];
  const perfEl = { onclick: null };
  const store = new Map();
  let mono = 1000;
  let wall = 1770000000000;

  const doc = {
    hidden: false,
    body: { dataset: { version: "0.18.11", team: "on", page: "team-calls" } },
    getElementById: (id) => (id === "performance" ? perfEl : null),
    getElementsByTagName: () => ({ length: 312 }),
    addEventListener: () => {},
  };

  const context = {
    TAURI: tauri,
    APP_LOCALE: "en-US",
    tabs: [{ key: "local:1" }],
    hub: hubReply
      ? {
          online: true,
          hub: async (call) => {
            hubCalls.push(call);
            return hubReply(call);
          },
        }
      : null,
    hubUp: () => !!hubReply,
    page: "performance",
    settingsOpen: () => true,
    settingsSection: (s) => sections.push(s),
    settingsPage: { innerHTML: "" },
    document: doc,
    performance: { now: () => mono },
    Date,
    setTimeout: (fn) => {
      fn();
      return 1;
    },
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
    requestAnimationFrame: (fn) => fn(),
    localStorage: {
      getItem: (k) => (store.has(k) ? store.get(k) : null),
      setItem: (k, v) => store.set(k, String(v)),
      removeItem: (k) => store.delete(k),
    },
    icon: (name) => `<svg data-icon="${name}"></svg>`,
    esc: (text) => String(text ?? "").replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;"),
    navigator: { clipboard: { writeText: async (text) => clipboard.push(text) } },
    invoke: async (cmd, args) => {
      invoked.push([cmd, args]);
      if (cmd === "perf_backend_report") return backend;
      if (cmd === "memory_report") return memory;
      return null;
    },
    console,
  };
  context.globalThis = context;
  vm.createContext(context);
  vm.runInContext(perfSrc, context);
  vm.runInContext(uiSrc, context);

  return {
    context,
    sections,
    clipboard,
    invoked,
    hubCalls,
    perfEl,
    advance: (ms) => {
      mono += ms;
      wall += ms;
    },
  };
}

test("index.html loads perf.js, gui-performance.js and gui-performance.css in order", () => {
  const html = read("index.html");
  assert.ok(html.includes('<script src="perf.js"></script>'));
  assert.ok(html.includes('<script src="gui-performance.js"></script>'));
  assert.ok(html.includes('<link rel="stylesheet" href="gui-performance.css">'));
  assert.ok(html.indexOf('src="perf.js"') < html.indexOf('src="transport.js"'), "perf.js loads before transport.js");
});

test("Performance section registers in Settings for both desktop and web", () => {
  const desktop = loadPerformancePage({ tauri: {} });
  assert.deepEqual(desktop.sections.map((s) => [s.page, s.label, s.icon]), [["performance", "Performance", "gauge"]]);
  const web = loadPerformancePage({ tauri: null });
  assert.deepEqual(web.sections.map((s) => [s.page, s.label, s.icon]), [["performance", "Performance", "gauge"]]);
});

test("Performance page renders KPIs, Personal vs Teams table, bottlenecks, incidents and copies a scrubbed report", async () => {
  const backend = {
    uptime_secs: 600,
    log_ready: true,
    commands: [{ cmd: "tabs", lane: "sync", count: 4, errors: 0, slow: 1, total_ms: 140, p50_ms: 12, p95_ms: 95, max_ms: 95 }],
    slow_calls: [],
    persisted_incidents: [],
  };
  const memory = { bytes: 512 * 1024 * 1024, processes: 5, measure: "physical footprint" };
  const app = loadPerformancePage({ backend, memory });

  // Record a Teams lag incident + duplicate RPC so the page has real findings.
  app.context.pinnedPerf.recordInteraction("click:button[team-switch]", 310);
  const done1 = app.context.pinnedPerf.startRpc("team", "calls");
  const done2 = app.context.pinnedPerf.startRpc("team", "calls");
  app.advance(180);
  done1(true);
  done2(true);

  // Desktop auto-persisted the incident when it fired.
  assert.ok(app.invoked.some(([cmd]) => cmd === "perf_record_incident"));

  await app.sections[0].show();
  const html = app.context.settingsPage.innerHTML;
  for (const expected of [
    "Interaction latency (INP)",
    "Main-thread stalls",
    "Teams workspace",
    "Personal vs Teams workspace",
    "team:calls",
    "1 dup",
    "Auto-captured lag incidents",
    "click:button[team-switch]",
    "Rust IPC (1)",
  ]) {
    assert.ok(html.includes(expected), `page includes ${expected}`);
  }

  // Click Copy report
  const span = { textContent: "Copy report" };
  const copyBtn = { dataset: { perf: "copy" }, querySelector: (sel) => (sel === "span" ? span : null) };
  await app.perfEl.onclick({ target: { closest: (sel) => (sel === "[data-perf]" ? copyBtn : null) } });
  assert.equal(span.textContent, "Copied");
  assert.equal(app.clipboard.length, 1);
  const text = app.clipboard[0];
  assert.ok(text.includes("pinned 0.18.11 (desktop) · Performance Report"));
  assert.ok(text.includes("team: active="));
  assert.ok(text.includes("team:calls:"));
  assert.ok(text.includes("sync:tabs:"));
  assert.ok(text.includes("512.0 MB"));
  assert.ok(!/[<>]/.test(text), "plain text report has no HTML tags");
});

test("critical lag incidents automatically call report_observability for JEV triage and show the filed GitHub issue", async () => {
  const app = loadPerformancePage({
    hubReply: () => ({
      status: "filed",
      signature: "obs-1234abcd",
      classification: "bug",
      probability: 0.93,
      confidence: "sure",
      issue_number: 601,
      issue_url: "https://github.com/FelipeGazapina/pinned/issues/601",
    }),
  });

  app.context.pinnedPerf.recordInteraction("click:button[team-switch]", 620);
  await new Promise((r) => setTimeout(r, 10));

  assert.equal(app.hubCalls.length, 1);
  assert.equal(app.hubCalls[0].cmd, "report_observability");
  assert.equal(app.hubCalls[0].incident.workspace, "team");
  assert.equal(app.hubCalls[0].incident.severity, "critical");

  await app.sections[0].show();
  const html = app.context.settingsPage.innerHTML;
  assert.ok(html.includes("JEV: bug · #601"), "shows filed JEV bug badge");
  assert.ok(html.includes("Open GitHub #601 (observability)"), "shows link to GitHub observability issue");

  const text = app.context.perfReportText(app.context.pinnedPerf.snapshot());
  assert.ok(text.includes("jev=bug issue=#601"), "report text includes JEV classification and issue number");
});

test("auto-triage backs off after a hub error and skips one-off warn incidents", async () => {
  const app = loadPerformancePage({
    hubReply: () => {
      throw new Error("Vercel AI Gateway: 500");
    },
  });

  const slow = app.context.pinnedPerf.startRpc("local-sync", "tabs");
  app.advance(120);
  slow(true);
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(app.hubCalls.length, 0, "one-off warn ipc-sync skips auto-triage");

  app.context.pinnedPerf.recordInteraction("click:button[team-switch]", 620);
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(app.hubCalls.length, 1, "critical incident attempts auto-triage");

  app.context.pinnedPerf.recordInteraction("click:button[other]", 640);
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(app.hubCalls.length, 1, "error backoff suppresses subsequent critical auto-triage");
});

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (file) => readFileSync(new URL(`./${file}`, import.meta.url), "utf8");
const between = (src, from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  assert.ok(start >= 0 && end > start, `missing slice ${from}..${to}`);
  return src.slice(start, end);
};

test("Workers block collapses to one summary line by default and auto-expands when a worker needs you or fails", () => {
  const agents = read("gui-agents.js");
  const model = read("redesign-model.js");
  const context = {
    FINISHED_STATES: new Set(["done", "failed", "stopped"]),
    workersSummary: null,
    workersNow: () => context.rows,
    tickerHtml: () => "10s",
    workersClock: () => "local",
    workerRowHtml: (_, row) => `<div class="worker-row">${row.title}</div>`,
    icon: (name, cls = "") => `<i data-icon="${name}" class="${cls}"></i>`,
    rows: [],
  };
  vm.createContext(context);
  vm.runInContext(
    `${between(model, "function workersSummary", "\nconst hhmm")}\n${between(agents, "function workersBlockHtml", "/** The turn")}\nthis.api = { workersBlockHtml };`,
    context,
  );

  context.rows = [
    { key: "w1", title: "Backoff worker", state: "working", since: 1000 },
    { key: "w2", title: "Tests worker", state: "done", since: 1000 },
  ];
  const collapsed = context.api.workersBlockHtml({}, { open: new Set() }, true);
  assert.match(collapsed, /<section class="workers" data-expanded="false"/);
  assert.match(collapsed, /data-toggle="workers:open" aria-expanded="false"/);

  const opened = context.api.workersBlockHtml({}, { open: new Set(["workers:open"]) }, true);
  assert.match(opened, /<section class="workers" data-expanded="true"/);

  context.rows = [{ key: "w1", title: "Waiting worker", state: "needs", since: 1000 }];
  const urgent = context.api.workersBlockHtml({}, { open: new Set() }, true);
  assert.match(urgent, /<section class="workers" data-expanded="true"/);

  context.rows = [{ key: "w1", title: "Broken worker", state: "failed", since: 1000 }];
  const failed = context.api.workersBlockHtml({}, { open: new Set() }, true);
  assert.match(failed, /<section class="workers" data-expanded="true"/);
});

test("Changed files list for small turns collapses by default and expands on toggle while keeping Open diff direct", () => {
  const timeline = read("gui-timeline.js");
  const context = {
    FLAT_FILES: 8,
    esc: (s) => String(s),
    sum: (arr, k) => arr.reduce((a, b) => a + b[k], 0),
    stat: (a, r) => `+${a} -${r}`,
    fileIconHtml: () => "<i file></i>",
    middle: (p) => p,
    icon: (name, cls = "") => `<i data-icon="${name}" class="${cls}"></i>`,
    fileTree: () => [],
  };
  vm.createContext(context);
  vm.runInContext(`${between(timeline, "function changesHtml", "/** A prompt")}\nthis.api = { changesHtml };`, context);

  const change = {
    ended: 1700000000,
    files: [
      { path: "src/a.ts", added: 10, removed: 2 },
      { path: "src/b.ts", added: 5, removed: 1 },
    ],
  };
  const shut = context.api.changesHtml(change, new Set(), false);
  assert.match(shut, /<section class="changes flat" data-expanded="false"/);
  assert.match(shut, /class="head-toggle" data-toggle="changes:1700000000" aria-expanded="false"/);
  assert.match(shut, /class="open-diff" data-ended="1700000000"/);

  const open = context.api.changesHtml(change, new Set(["changes:1700000000"]), false);
  assert.match(open, /<section class="changes flat" data-expanded="true"/);
  assert.match(open, /aria-expanded="true"/);
});

test("Thread details renders the Session section with duration, cost, turns, tokens, and context usage", () => {
  const composer = read("gui-composer.js");
  const context = {
    esc: (s) => String(s),
    icon: (name) => `<i data-icon="${name}"></i>`,
    headStatsLabel: () => "1h 12m · $4.18",
    headCountsLabel: () => "14 turns · 2.4M in · 52k out",
    contextOf: () => ({ tokens: 184000, max: 1e6, percent: 18.4 }),
    formatPercent: (p) => `${Math.round(p)}%`,
    formatTokens: (n) => (n >= 1e6 ? "1m" : `${Math.round(n / 1000)}k`),
    nWorkers: (n) => `${n} workers`,
  };
  vm.createContext(context);
  vm.runInContext(`${between(composer, "function detailsSessionHtml", "/** Where the thread runs")}\nthis.api = { detailsSessionHtml };`, context);

  const html = context.api.detailsSessionHtml({ view: { work: { workers: 3 } } });
  assert.match(html, /aria-label="Session"/);
  assert.match(html, /data-detail="stats".*1h 12m · \$4\.18.*3 workers incl\./);
  assert.match(html, /data-detail="counts".*14 turns · 2\.4M in · 52k out/);
  assert.match(html, /data-detail="context".*Context 18%.*184k \/ 1m/);
});

test("Desktop header keeps session stats out of the permanent breadcrumb and styles scripts and editor as ghost icon controls", () => {
  const headerCss = read("gui-header.css");
  const composerCss = read("gui-composer.css");
  const timelineCss = read("gui-timeline.css");
  assert.match(headerCss, /#chat-head \.crumb \.stats \{ display: none; \}/);
  assert.match(headerCss, /#chat-head :is\(#scripts-control, #open-in\) \.main \.label \{ display: none; \}/);
  assert.match(composerCss, /#composer-footer \{[^}]*border: 0;[^}]*box-shadow: none;/);
  assert.match(timelineCss, /\.changes\.flat\[data-expanded="false"\] > ul \{ display: none; \}/);
  assert.match(timelineCss, /body\[data-mode="gui"\] #version \{ display: none; \}/);
});

test("Single-Captain reports fold into a single hairline row by default and expand verbatim text on toggle", () => {
  const timeline = read("gui-timeline.js");
  const context = {
    esc: (s) => String(s),
    icon: (name, cls = "") => `<i data-icon="${name}" class="${cls}"></i>`,
    dateOf: () => new Date(1700000000000),
    whenHtml: () => `<time>10:01 AM</time>`,
    markdown: (s) => `<p>${s}</p>`,
    isLongText: () => false,
    userBubbleHtml: () => "",
    reportFoldLabel: () => "1 report · Captain acme-payments",
    reportRowHtml: () => `<div class="report-row"></div>`,
    reportCaptainHtml: () => ({
      mono: `<span class="captain-mono">AP</span>`,
      where: "",
      latest: true,
      chips: `<span class="captain-count needs">1 needs you</span>`,
      review: `<button type="button" class="review">Review</button>`,
    }),
    globalSettings: { group_reports: true },
  };
  vm.createContext(context);
  vm.runInContext(`${between(timeline, "function globalReportsHtml", "/** One Captain")}\nthis.api = { globalReportsHtml };`, context);

  const user = { id: "r4", text: "[pinned] Captain acme-payments (This Mac) [local t1]: PR #418 ready.", at: "2026-12-11T10:01:00Z" };
  const reports = [{ start: 0, project: "acme-payments", machineName: "This Mac", machineId: "local", tabId: "t1", text: "PR #418 ready." }];

  const folded = context.api.globalReportsHtml(user, { open: new Set() }, {}, false, null, reports);
  assert.match(folded, /<section class="reports single" data-expanded="false"/);
  assert.match(folded, /Captain acme-payments/);
  assert.match(folded, /class="review"/);
  assert.doesNotMatch(folded, /PR #418 ready\./, "raw report body stays hidden while folded");
  assert.doesNotMatch(folded, /1 report/, "no duplicate 1 report header");

  const opened = context.api.globalReportsHtml(user, { open: new Set(["reports:r4"]) }, {}, false, null, reports);
  assert.match(opened, /<section class="reports single" data-expanded="true"/);
  assert.match(opened, /class="report-single-body".*PR #418 ready\./);
});

test("Orchestrator scopes Review CTA to the latest report per project, sorts Captains rail by urgency, and stays quiet on unambiguous single-machine routes", () => {
  const orch = read("gui-orchestrator.js");
  const globalSrc = read("global-orchestrator.js");
  const tagsSrc = read("composer-tags.js");
  const globalTab = { key: "local:g", machine: "local", view: { orchestrator_global: true } };
  const payTab = { key: "local:pay", machine: "local", view: { role: "orchestrator", plans: [{ state: "needs_you" }] } };
  const fixTab = { key: "local:fix", machine: "local", view: { role: "orchestrator", plans: [{ state: "fixing" }] } };
  const workTab = { key: "local:work", machine: "local", view: { role: "orchestrator", plans: [{ state: "working" }] } };
  const tabMap = new Map([payTab, fixTab, workTab].map((t) => [t.key, t]));

  const context = {
    queueMicrotask: () => {},
    tabs: [globalTab],
    machines: new Map([["local", { view: { online: true } }]]),
    isGlobalOrchestratorTab: (t) => t?.view?.orchestrator_global === true,
    isPlanCaptain: (t) => t?.view?.role === "orchestrator",
    tabByKey: (k) => tabMap.get(k) ?? null,
    captainCard: (t) => ({ state: t.view.plans[0].state, word: t.view.plans[0].state }),
    planRailStripHtml: () => "",
    captainMonoHtml: (n) => `<span>${n.slice(0, 2)}</span>`,
    MONOGRAM_COLORS: ["#3b82f6"],
    monogram: (n) => n.slice(0, 2).toUpperCase(),
    esc: (s) => String(s),
    threadOf: () => ({
      items: [
        { kind: "user", id: "r-old", at: "t1", text: "[pinned] Captain pay (This Mac) [local pay]: First update" },
        { kind: "user", id: "r-new", at: "t2", text: "[pinned] Captain pay (This Mac) [local pay]: Waiting approval" },
      ],
    }),
    reportBlocks: (text) => (text.includes("Captain pay") ? [{ project: "pay" }] : []),
    composerTagCatalog: () => ({
      projects: [{ slug: "pay", name: "pay", machines: [{ id: "local", slug: "this-mac", name: "This Mac", captain: "working" }] }],
      machines: [{ id: "local", slug: "this-mac", name: "This Mac" }],
      name: "Orchestrator",
    }),
    projectGroups: () => [],
    runningWorkers: () => new Map(),
    phaseOf: () => "working",
    hasProject: () => true,
    groupName: () => "pay",
    machineName: () => "This Mac",
    threadState: () => "needs",
    dayAware: () => "10:00 AM",
    lastSeen: () => null,
    CAPTAIN_STATE_LABELS: { working: "Working", idle: "Idle", none: "No Captain", offline: "Offline" },
  };
  vm.createContext(context);
  const fn = (src, name) => {
    const at = src.search(new RegExp(`^function ${name}\\(`, "m"));
    assert.ok(at >= 0, `missing ${name}`);
    return src.slice(at, src.indexOf("\n}\n", at) + 2);
  };
  vm.runInContext(
    [
      tagsSrc,
      between(globalSrc, "const workersLabel =", "/** One line per machine"),
      between(orch, "function perTask", "/** Every project"),
      `const captainFacts = () => [{ slug: "pay", name: "pay", machine: { id: "local", name: "This Mac" }, path: "/p", captain: "local:pay", state: "working", workers: 1, working: 1, needs: ["local:pay"], reported: null, seen: null }];`,
      fn(orch, "reportCaptainHtml"),
      fn(orch, "orchestratorRoutedHtml"),
      fn(orch, "railHtml"),
      "this.api = { reportCaptainHtml, orchestratorRoutedHtml, railHtml };",
    ].join("\n"),
    context,
  );

  const oldReport = context.api.reportCaptainHtml({ project: "pay" }, "r-old");
  const newReport = context.api.reportCaptainHtml({ project: "pay" }, "r-new");
  assert.equal(oldReport.review, "", "older report drops stale Review CTA");
  assert.match(newReport.review, /class="review"/, "latest report keeps Review CTA");

  assert.equal(context.api.orchestratorRoutedHtml("#pay run migration"), "", "single-machine tagged prompt omits redundant routed line");
  context.machines.set("vps", { view: { online: true } });
  assert.match(context.api.orchestratorRoutedHtml("#pay run migration"), /Routed to Captain pay on This Mac/, "multi-machine setup keeps routed line");

  context.machines.delete("vps");
  const rail = context.api.railHtml([
    { slug: "work", name: "work", machine: { id: "local", name: "This Mac" }, path: "/w", captain: "local:work", state: "working", workers: 1, working: 0, needs: [] },
    { slug: "fix", name: "fix", machine: { id: "local", name: "This Mac" }, path: "/f", captain: "local:fix", state: "working", workers: 1, working: 0, needs: [] },
    { slug: "pay", name: "pay", machine: { id: "local", name: "This Mac" }, path: "/p", captain: "local:pay", state: "working", workers: 1, working: 0, needs: ["local:pay"] },
  ]);
  assert.ok(rail.indexOf("data-captain-project=\"pay\"") < rail.indexOf("data-captain-project=\"fix\""), "needs_you sorts before fixing");
  assert.ok(rail.indexOf("data-captain-project=\"fix\"") < rail.indexOf("data-captain-project=\"work\""), "fixing sorts before working");
  assert.doesNotMatch(rail, /<span class="sub">This Mac/, "single-machine rail omits redundant machine prefix");
});

test("Orchestrator CSS aligns header actions, 48px rail offset, and quiet composer styling", () => {
  const orchCss = read("gui-orchestrator.css");
  assert.match(orchCss, /#chat-head \.crumb \.orchestrator-mark \{[^}]*rgb\(var\(--g-primary-rgb\) \/ 0\.14\)/);
  assert.match(orchCss, /#chat-head \.crumb \.orchestrator-actions button \{[^}]*border: 0;/);
  assert.match(orchCss, /#captains-rail \{[^}]*top: 48px;/);
  assert.match(orchCss, /#composer #tag-hint \{ display: none; \}/);
});

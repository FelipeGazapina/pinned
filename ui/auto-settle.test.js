import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
const here = (value) => JSON.parse(JSON.stringify(value));

const decl = (src, start) => {
  const from = src.indexOf(start);
  assert.ok(from >= 0, `missing ${start}`);
  const close = src.slice(from).search(/\n\}+;?\n/);
  return src.slice(from, from + close + src.slice(from + close).indexOf("\n", 1) + 1);
};
const between = (src, start, end) => {
  const from = src.indexOf(start);
  const to = src.indexOf(end, from);
  assert.ok(from >= 0 && to > from, `missing ${start}..${end}`);
  return src.slice(from, to);
};

const NOW = 1_800_000_000;
const isoAt = (unix) => new Date(unix * 1000).toISOString();

const pure = () => {
  const context = {};
  vm.createContext(context);
  vm.runInContext(
    `${read("auto-settle.js")}\nthis.api = { AUTO_SETTLE_CHOICES, AUTO_SETTLE_DEFAULT_MINUTES, AUTO_SETTLE_NON_WORKFLOW_CONNECTORS, autoSettleLabel, autoSettleOptions, autoSettleMinutes, threadSettlementKind, autoSettleIdleSince, evaluateSettlement, partitionSettled };`,
    context,
  );
  return context.api;
};

const defaultSettings = () => ({
  onMerge: true,
  days: 3,
  keepPrs: false,
  automatedMinutes: 30,
});

const baseFacts = (viewOverrides = {}, factOverrides = {}) => ({
  view: {
    id: "tab-1",
    status: "done",
    running: true,
    updated: NOW - 40 * 60,
    last_message_at: null,
    connector: null,
    role: null,
    orchestrator_global: false,
    compacting: false,
    queued: 0,
    interrupted: false,
    ...viewOverrides,
  },
  now: NOW,
  manualSettledAt: undefined,
  unsettledAt: 0,
  pinned: false,
  noAutoSettle: false,
  turnLive: false,
  delegating: false,
  waiting: false,
  lastPromptAt: 0,
  lastAgentAt: 0,
  prStatuses: [],
  ...factOverrides,
});

function sidebarHarness({ tabs = [], active = null, sideMarks = {}, settingsOverrides = {}, uiOverrides = {}, prs = new Map(), prStatusMap = new Map() } = {}) {
  const sidebarSrc = read("gui-sidebar.js");
  const agentsSrc = read("gui-agents.js");
  const guiSrc = read("gui.js");
  const chatSrc = read("global-chat.js");
  const modelSrc = read("redesign-model.js");
  const storage = {};
  const makeEl = (tag) => ({
    tag,
    className: "",
    dataset: {},
    attributes: {},
    innerHTML: "",
    classList: {
      names: new Set(),
      toggle(name, force) {
        if (force) this.names.add(name);
        else this.names.delete(name);
      },
    },
    setAttribute(k, v) {
      this.attributes[k] = String(v);
    },
  });

  const FakeDate = class extends Date {
    constructor(...args) {
      super(...(args.length ? args : [NOW * 1000]));
    }
    static now() {
      return NOW * 1000;
    }
  };
  const context = {
    Math,
    Date: FakeDate,
    Set,
    Map,
    JSON,
    Number,
    String,
    Array,
    Object,
    tabs,
    active,
    threads: new Map(),
    sideMarks: {
      pins: [],
      order: [],
      settled: {},
      unsettled: {},
      snoozed: {},
      titles: {},
      noAutoSettle: {},
      ...sideMarks,
    },
    firstSeen: new Map(tabs.map((t) => [t.key, NOW - 86400])),
    returnedAt: new Map(),
    foldedThreads: new Set(),
    finishedOpen: new Set(),
    ui: {
      workingOpen: false,
      snoozedOpen: false,
      settledOpen: true,
      settledShown: 10,
      ...uiOverrides,
    },
    isFolded: (tab) => context.foldedThreads.has(context.threadKey(tab)),
    threadOf: (tab) => {
      if (!context.threads.has(tab.key)) {
        context.threads.set(tab.key, {
          items: tab.items ?? [],
          agents: tab.agents ?? [],
        });
      }
      return context.threads.get(tab.key);
    },
    threadKey: (tab) => (tab.view.session ? `session:${tab.view.session}` : tab.key),
    localIdOf: (id) => id,
    statusOf: (tab) => tab.view.status ?? "idle",
    lastActivity: (tab) => Math.max(tab.view.updated ?? 0, ...(tab.agents ?? []).map((a) => Date.parse(a.updated) / 1000 || 0)),
    seenAt: {},
    load: (key) => storage[key] ?? null,
    save: (key, val) => {
      storage[key] = val;
    },
    storeMarks: () => {},
    saveMarks: () => {},
    guiOn: () => true,
    renderSidebar: () => {
      context.renderCalls = (context.renderCalls ?? 0) + 1;
    },
    prsOf: (tab) => prs.get(tab.key) ?? [],
    prStatus: (tab, pr) => prStatusMap.get(pr.url) ?? null,
    isOrchestrator: (tab) => tab.view.role === "orchestrator",
    icon: () => "",
    document: {
      createElement: makeEl,
      getElementById: () => null,
    },
    projectRows: (roots, _kids, branch) => roots.flatMap(branch),
    spawnRow: ({ tab, depth, under, finished, of }) =>
      finished
        ? { kind: "finished", of: of.view.id, count: finished.length, depth }
        : { kind: "row", id: tab.view.id, section: context.api.sectionOf(tab), depth, under },
  };

  vm.createContext(context);
  vm.runInContext(
    [
      read("auto-settle.js"),
      decl(chatSrc, "function waitingKindOf"),
      between(guiSrc, "function hookPhase", "const drawnOf"),
      between(agentsSrc, "const agentsOf", "const agentsWorking"),
      decl(modelSrc, "function threadState"),
      decl(modelSrc, "function turnRuns"),
      between(sidebarSrc, "const nowS = ", "/** The last read"),
      `Object.assign(sideSettings, ${JSON.stringify(settingsOverrides)});`,
      decl(sidebarSrc, "function bindSidebarSettings"),
      between(sidebarSrc, "const sectionOf = ", "function rowTabs"),
      between(sidebarSrc, "function spawnTree", "function toggleFold"),
      between(sidebarSrc, "const sideLook = ", "function projectRows"),
      "this.api = { sideSettings, sideMarks, settled, sectionOf, shelfRows, sidebarSettingsHtml, bindSidebarSettings, threadKey };",
    ].join("\n"),
    context,
  );
  return { context, storage };
}

test("threadSettlementKind classifies workflows, workers, captains, and user sessions", () => {
  const { threadSettlementKind } = pure();
  assert.equal(threadSettlementKind({ connector: "c1", role: null }), "workflow");
  assert.equal(threadSettlementKind({ connector: "wf-7b2e8e91", role: null }), "workflow");
  assert.equal(threadSettlementKind({ connector: null, role: "worker" }), "worker");
  assert.equal(threadSettlementKind({ connector: null, role: "reviewer" }), "worker");
  assert.equal(threadSettlementKind({ connector: "delegate", role: null }), "worker");
  assert.equal(threadSettlementKind({ connector: null, role: null }), "session");
  assert.equal(threadSettlementKind({ connector: "session", role: null }), "session");
  assert.equal(threadSettlementKind({ connector: "captain", role: "orchestrator" }), "session");
  assert.equal(threadSettlementKind({ connector: "c1", role: "orchestrator" }), "session");
  assert.equal(threadSettlementKind({ connector: "c1", orchestrator_global: true }), "session");
  assert.equal(threadSettlementKind({ connector: "mcp:external-1", role: null }), "session");
});

test("idle workflow sessions and Captain workers stay active before 30m and auto-settle at 30m", () => {
  const { evaluateSettlement } = pure();
  const settings = defaultSettings();

  for (const view of [{ connector: "c1" }, { role: "worker" }]) {
    const at29 = evaluateSettlement(baseFacts({ ...view, updated: NOW - 29 * 60 }), settings);
    assert.deepEqual(here(at29), { settled: false, reason: "grace" });

    const at30 = evaluateSettlement(baseFacts({ ...view, updated: NOW - 30 * 60 }), settings);
    assert.deepEqual(here(at30), { settled: true, reason: "idle" });
  }
});

test("restored sessions use last_message_at and sessions with no timestamps stay active", () => {
  const { evaluateSettlement } = pure();
  const settings = defaultSettings();

  const restored = evaluateSettlement(
    baseFacts({ connector: "c1", status: null, asleep: true, updated: null, last_message_at: NOW - 40 * 60 }),
    settings,
  );
  assert.deepEqual(here(restored), { settled: true, reason: "idle" });

  const noTs = evaluateSettlement(
    baseFacts({ connector: "c1", status: null, updated: null, last_message_at: null }),
    settings,
  );
  assert.deepEqual(here(noTs), { settled: false, reason: "no_timestamp" });
});

test("live, delegating, waiting, pinned, and disabled workflows or workers stay active", () => {
  const { evaluateSettlement } = pure();
  const settings = defaultSettings();
  const old = { connector: "c1", updated: NOW - 10 * 3600 };

  assert.deepEqual(here(evaluateSettlement(baseFacts(old, { pinned: true }), settings)), { settled: false, reason: "pinned" });
  assert.deepEqual(here(evaluateSettlement(baseFacts(old, { noAutoSettle: true }), settings)), { settled: false, reason: "disabled" });
  assert.deepEqual(here(evaluateSettlement(baseFacts(old, { turnLive: true }), settings)), { settled: false, reason: "live" });
  assert.deepEqual(here(evaluateSettlement(baseFacts(old, { delegating: true }), settings)), { settled: false, reason: "delegating" });
  assert.deepEqual(here(evaluateSettlement(baseFacts(old, { waiting: true }), settings)), { settled: false, reason: "waiting" });
  assert.deepEqual(here(evaluateSettlement(baseFacts({ role: "worker", updated: NOW - 10 * 3600 }, { waiting: true }), settings)), { settled: false, reason: "waiting" });
});

test("un-settle and later prompts reset the idle countdown cleanly", () => {
  const { evaluateSettlement } = pure();
  const settings = defaultSettings();

  const recentlyUnsettled = evaluateSettlement(
    baseFacts({ connector: "c1", updated: NOW - 2 * 3600 }, { unsettledAt: NOW - 10 * 60 }),
    settings,
  );
  assert.deepEqual(here(recentlyUnsettled), { settled: false, reason: "grace" });

  const agedUnsettled = evaluateSettlement(
    baseFacts({ connector: "c1", updated: NOW - 2 * 3600 }, { unsettledAt: NOW - 35 * 60 }),
    settings,
  );
  assert.deepEqual(here(agedUnsettled), { settled: true, reason: "idle" });

  // A new prompt after an earlier manual settle invalidates the manual settle and starts fresh grace.
  const freshPromptAfterManual = evaluateSettlement(
    baseFacts({ role: "worker", updated: NOW - 5 * 60 }, { manualSettledAt: NOW - 3600, lastPromptAt: NOW - 5 * 60 }),
    settings,
  );
  assert.deepEqual(here(freshPromptAfterManual), { settled: false, reason: "grace" });

  const oldPromptAfterManual = evaluateSettlement(
    baseFacts({ role: "worker", updated: NOW - 35 * 60 }, { manualSettledAt: NOW - 3600, lastPromptAt: NOW - 35 * 60 }),
    settings,
  );
  assert.deepEqual(here(oldPromptAfterManual), { settled: true, reason: "idle" });
});

test("open PRs and keepPrs do not block idle workflows/workers, while merged/closed PRs settle immediately", () => {
  const { evaluateSettlement } = pure();
  const settings = { ...defaultSettings(), keepPrs: true };
  const openPr = [{ state: "open", merged_at: null, closed_at: null }];
  const mergedPr = [{ state: "merged", merged_at: isoAt(NOW - 60), closed_at: null }];

  assert.deepEqual(
    here(evaluateSettlement(baseFacts({ connector: "c1", updated: NOW - 40 * 60 }, { prStatuses: openPr }), settings)),
    { settled: true, reason: "idle" },
  );
  assert.deepEqual(
    here(evaluateSettlement(baseFacts({ role: "worker", updated: NOW - 40 * 60 }, { prStatuses: openPr }), settings)),
    { settled: true, reason: "idle" },
  );
  assert.deepEqual(
    here(evaluateSettlement(baseFacts({ connector: null, updated: NOW - 10 * 86400 }, { prStatuses: openPr }), settings)),
    { settled: false, reason: "open_pr" },
  );
  assert.deepEqual(
    here(evaluateSettlement(baseFacts({ connector: null, updated: NOW - 10 * 86400 }, { prStatuses: [{ state: "merged", merged_at: isoAt(NOW - 11 * 86400) }] }), settings)),
    { settled: false, reason: "keep_prs" },
  );
  assert.deepEqual(
    here(evaluateSettlement(baseFacts({ connector: "c1", updated: NOW - 5 * 60 }, { prStatuses: mergedPr }), settings)),
    { settled: true, reason: "pr" },
  );
});

test("user sessions and Captains ignore automatedMinutes and follow independent settings", () => {
  const { evaluateSettlement } = pure();

  const userAfter2h = evaluateSettlement(baseFacts({ connector: null, updated: NOW - 2 * 3600 }), defaultSettings());
  assert.deepEqual(here(userAfter2h), { settled: false, reason: "grace" });

  const captainAfter2h = evaluateSettlement(baseFacts({ role: "orchestrator", connector: "captain", updated: NOW - 2 * 3600 }), defaultSettings());
  assert.deepEqual(here(captainAfter2h), { settled: false, reason: "grace" });

  const workflowWithUserDaysOff = evaluateSettlement(
    baseFacts({ connector: "c1", updated: NOW - 35 * 60 }),
    { ...defaultSettings(), days: null, automatedMinutes: 30 },
  );
  assert.deepEqual(here(workflowWithUserDaysOff), { settled: true, reason: "idle" });

  const workflowWhenAutomatedOff = evaluateSettlement(
    baseFacts({ connector: "c1", updated: NOW - 10 * 86400 }),
    { ...defaultSettings(), days: 3, automatedMinutes: null },
  );
  assert.deepEqual(here(workflowWhenAutomatedOff), { settled: false, reason: "off" });

  const sessionWhenAutomatedOff = evaluateSettlement(
    baseFacts({ connector: null, updated: NOW - 4 * 86400 }),
    { ...defaultSettings(), days: 3, automatedMinutes: null },
  );
  assert.deepEqual(here(sessionWhenAutomatedOff), { settled: true, reason: "idle" });
});

test("settings UI helpers format choices, custom minutes, and never", () => {
  const { AUTO_SETTLE_CHOICES, autoSettleLabel, autoSettleOptions, autoSettleMinutes } = pure();
  assert.deepEqual(here(AUTO_SETTLE_CHOICES).map(([m]) => m), [null, 10, 30, 60, 120, 1440]);
  assert.equal(autoSettleLabel(1), "After 1 minute");
  assert.equal(autoSettleLabel(45), "After 45 minutes");
  assert.equal(autoSettleLabel(180), "After 3 hours");
  assert.match(autoSettleOptions(30), /<option value="30" selected>After 30 minutes<\/option>/);
  assert.match(autoSettleOptions(45), /<option value="45" selected>After 45 minutes<\/option>/);
  assert.match(autoSettleOptions(null), /<option value="never" selected>Never<\/option>/);
  assert.equal(autoSettleMinutes("never"), null);
  assert.equal(autoSettleMinutes("60"), 60);
});

test("gui-sidebar settled(tab) settles idle workflow and worker tabs while keeping Captains and active workers open", () => {
  const tab = (id, view) => ({ key: `local:${id}`, machine: "local", items: [], agents: [], view: { id, opened: 1, running: true, status: "done", ...view } });
  const tabs = [
    tab("wf-idle", { connector: "c1", updated: NOW - 35 * 60 }),
    tab("wf-restored", { connector: "c2", status: null, asleep: true, updated: null, last_message_at: NOW - 45 * 60 }),
    tab("worker-idle", { role: "worker", updated: NOW - 31 * 60 }),
    tab("worker-working", { role: "worker", status: "working", updated: NOW - 120 * 60 }),
    tab("worker-waiting", { role: "worker", status: "needs-input", interrupted: true, message: "Approve?", updated: NOW - 120 * 60 }),
    tab("captain", { role: "orchestrator", updated: NOW - 120 * 60 }),
  ];
  const { context } = sidebarHarness({ tabs });
  assert.deepEqual(
    tabs.map((t) => [t.view.id, context.api.settled(t)]),
    [
      ["wf-idle", true],
      ["wf-restored", true],
      ["worker-idle", true],
      ["worker-working", false],
      ["worker-waiting", false],
      ["captain", false],
    ],
  );
});

test("shelfRows detaches idle settled workers from Captain to Settled and reattaches them on unsettle", () => {
  const make = (id, opened, view) => ({
    key: `local:${id}`,
    machine: "local",
    items: [],
    agents: [],
    view: { id, opened, running: true, status: "done", ...view },
  });
  const captain = make("cap", 1, { role: "orchestrator", updated: NOW - 40 * 60 });
  const wWorking = make("w-work", 2, { role: "worker", spawned_by: "cap", status: "working", updated: NOW - 60 * 60 });
  const wFresh = make("w-fresh", 3, { role: "worker", spawned_by: "cap", updated: NOW - 5 * 60 });
  const wOld = make("w-old", 4, { role: "worker", spawned_by: "cap", updated: NOW - 40 * 60 });

  const list = [captain, wWorking, wFresh, wOld];
  const { context } = sidebarHarness({ tabs: list });
  const summarize = (rows) =>
    here(
      rows.map((r) =>
        r.tag === "button"
          ? `shelf:${r.dataset.shelf}:${r.innerHTML.match(/<span class="count">(\d+)<\/span>/)?.[1]}`
          : r.kind === "finished"
            ? `finished:${r.of}:${r.count}`
            : `${r.kind}:${r.id}:d${r.depth}:u${r.under}`,
      ),
    );

  // w-old is idle >= 30m so it leaves Captain's Finished group and moves to the Settled shelf.
  assert.deepEqual(summarize(context.api.shelfRows(list)), [
    "row:cap:d0:u2",
    "row:w-work:d1:u0",
    "finished:cap:1",
    "shelf:settled:1",
    "row:w-old:d0:u0",
  ]);

  // Un-settling w-old brings it straight back into Captain's Finished group.
  context.api.sideMarks.unsettled["local:w-old"] = NOW - 60;
  assert.deepEqual(summarize(context.api.shelfRows(list)), [
    "row:cap:d0:u3",
    "row:w-work:d1:u0",
    "finished:cap:2",
  ]);
  delete context.api.sideMarks.unsettled["local:w-old"];

  // When all workers under Captain settle, Captain keeps zero children and all workers sit in Settled.
  wWorking.view.status = "done";
  wFresh.view.updated = NOW - 45 * 60;
  assert.deepEqual(summarize(context.api.shelfRows(list)), [
    "row:cap:d0:u0",
    "shelf:settled:3",
    "row:w-old:d0:u0",
    "row:w-fresh:d0:u0",
    "row:w-work:d0:u0",
  ]);

  // Manually settling a parent while a child worker is still live keeps the child active as a root.
  wWorking.view.status = "working";
  context.api.sideMarks.settled["local:cap"] = NOW - 10;
  assert.deepEqual(summarize(context.api.shelfRows(list)), [
    "row:w-work:d0:u0",
    "shelf:settled:3",
    "row:cap:d0:u0",
    "row:w-old:d0:u0",
    "row:w-fresh:d0:u0",
  ]);
});

test("Organization settings renders automatedMinutes and binds it even when days is null", () => {
  const { context, storage } = sidebarHarness({ settingsOverrides: { days: null } });
  const html = context.api.sidebarSettingsHtml();
  assert.match(html, /id="side-automatedMinutes"/);
  assert.match(html, /<option value="30" selected>After 30 minutes<\/option>/);

  const controls = {};
  const makeControl = (id) => {
    controls[id] = { id, onchange: null };
    return controls[id];
  };
  const root = {
    querySelector: (sel) => {
      const m = /^#side-(.+)$/.exec(sel);
      if (!m || m[1] === "keepPrs" || m[1] === "days") return null;
      return controls[m[1]] ?? makeControl(m[1]);
    },
  };
  context.document.getElementById = (id) => (id === "side-settings" ? root : null);

  context.api.bindSidebarSettings();
  assert.equal(typeof controls.automatedMinutes.onchange, "function", "automatedMinutes must bind even when days is null");
  controls.automatedMinutes.onchange({ target: { value: "60" } });
  assert.equal(context.api.sideSettings.automatedMinutes, 60);
  assert.equal(JSON.parse(storage["gui-sidebar-settings"]).automatedMinutes, 60);
});

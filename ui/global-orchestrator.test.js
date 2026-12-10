import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");

// Objects built inside the vm carry its prototypes; a JSON round trip makes them comparable here.
const here = (value) => JSON.parse(JSON.stringify(value));

// The pure half: merge, writes and notes, driven with literal machines. The consts the file keeps
// stay in its script scope, so a bridge hands its API out.
const pure = () => {
  const context = {};
  vm.createContext(context);
  vm.runInContext(`${read("global-orchestrator.js")}\nthis.api = { mergeGlobalSettings, globalSettingsWrites, globalSettingsNotes, globalSettingsDrift, isOlderPinned, approvalChangeTold, goThreshold, approverBadge };`, context);
  return context.api;
};

const macMini = (over = {}) => ({ id: "mm", name: "Mac mini", online: true, settings: null, update: false, error: null, ...over });

test("the account's view takes the host's fields and names the host machine", () => {
  const { mergeGlobalSettings } = pure();
  const view = here(mergeGlobalSettings([
    macMini({ settings: { name: "Admiral", host: true, busy: "refuse", reports: "tool_only", group_reports: false, read_aloud: true } }),
    { id: "mb", name: "MacBook", online: true, settings: { name: "Orchestrator", host: false, busy: "queue", reports: "auto", group_reports: true, read_aloud: false }, update: false, error: null },
  ]));
  assert.deepEqual(view, { name: "Admiral", host: "mm", busy: "refuse", reports: "tool_only", group_reports: false, read_aloud: true, auto_merge: false, approve_every_pr: true, approval_profile: "", approval_threshold: 90 });
});

test("the account's view carries the host's auto-merge and profile, and an older machine's answer reads as off", () => {
  const { mergeGlobalSettings } = pure();
  const on = here(mergeGlobalSettings([macMini({ settings: { name: "Admiral", host: true, auto_merge: true, approve_every_pr: true, approval_profile: "Merge docs only." } })]));
  assert.deepEqual(on, { name: "Admiral", host: "mm", busy: "queue", reports: "auto", group_reports: true, read_aloud: false, auto_merge: true, approve_every_pr: true, approval_profile: "Merge docs only.", approval_threshold: 90 });
  const older = here(mergeGlobalSettings([macMini({ settings: { name: "Admiral", host: true, busy: "queue", reports: "auto", group_reports: true, read_aloud: false } })]));
  assert.deepEqual([older.auto_merge, older.approval_profile], [false, ""]);
});

test("with no host the first machine that answered speaks for the account", () => {
  const { mergeGlobalSettings } = pure();
  const view = here(mergeGlobalSettings([
    { id: "mb", name: "MacBook", online: true, settings: { name: "Comandante", host: false }, update: false, error: null },
    macMini({ settings: { name: "Admiral", host: false } }),
  ]));
  assert.deepEqual(view, { name: "Comandante", host: null, busy: "queue", reports: "auto", group_reports: true, read_aloud: false, auto_merge: false, approve_every_pr: true, approval_profile: "", approval_threshold: 90 });
});

test("machines that never answered leave the defaults standing", () => {
  const { mergeGlobalSettings } = pure();
  const view = here(mergeGlobalSettings([macMini({ online: false }), { id: "mb", name: "MacBook", online: true, update: true }]));
  assert.deepEqual(view, { name: "Orchestrator", host: null, busy: "queue", reports: "auto", group_reports: true, read_aloud: false, auto_merge: false, approve_every_pr: true, approval_profile: "", approval_threshold: 90 });
});

test("a save writes every online machine, the host flag only to the chosen one", () => {
  const { globalSettingsWrites } = pure();
  const writes = here(globalSettingsWrites(
    { name: "Admiral", host: "mm", busy: "refuse", reports: "auto", group_reports: false, read_aloud: true },
    [
      macMini(),
      { id: "mb", name: "MacBook", online: true, settings: null, update: false, error: null },
      { id: "vps", name: "Linux VPS", online: false, settings: null, update: false, error: null },
      { id: "old", name: "Old Mac", online: true, settings: null, update: true, error: null },
    ],
  ));
  assert.deepEqual(writes, [
    { machine: "mm", settings: { name: "Admiral", host: true, busy: "refuse", reports: "auto", group_reports: false, read_aloud: true, auto_merge: false, approve_every_pr: true, approval_profile: "", approval_threshold: 90 } },
    { machine: "mb", settings: { name: "Admiral", host: false, busy: "refuse", reports: "auto", group_reports: false, read_aloud: true, auto_merge: false, approve_every_pr: true, approval_profile: "", approval_threshold: 90 } },
  ]);
});

test("a save sends auto-merge, the Approver notes and the threshold, a whole number from 0 to 100", () => {
  const { globalSettingsWrites, goThreshold } = pure();
  const view = { name: "Admiral", host: "mm", busy: "queue", reports: "auto", group_reports: true, read_aloud: false };
  const sent = (over) => {
    const { auto_merge, approval_profile, approval_threshold } = here(globalSettingsWrites({ ...view, ...over }, [macMini()]))[0].settings;
    return [auto_merge, approval_profile, approval_threshold];
  };
  assert.deepEqual(sent({ auto_merge: true, approve_every_pr: true, approval_profile: "Merge docs only.", approval_threshold: 85 }), [true, "Merge docs only.", 85]);
  assert.deepEqual(sent({}), [false, "", 90], "a view without the fields sends them off, empty and at 90");
  assert.deepEqual(["", " ", "abc", null, "120", -4, "87.6", 0].map(goThreshold), [90, 90, 90, 90, 100, 0, 88, 0]);
});

test("the notes name every machine the save could not reach, each in its own words", () => {
  const { globalSettingsNotes } = pure();
  const notes = here(globalSettingsNotes([
    macMini(),
    { id: "old", name: "Old Mac", online: true, update: true, error: null },
    { id: "vps", name: "Linux VPS", online: false, update: false, error: null },
    { id: "mb", name: "MacBook", online: true, update: false, error: "timed out" },
  ]));
  assert.deepEqual(notes, ["Old Mac needs to update pinned", "Linux VPS is offline; once it is back, this page shows whether it matches", "MacBook: timed out"]);
});

test("a machine pending on the hub's last save is worded by whether it is online, and a too-old one still needs to update", () => {
  const { globalSettingsNotes } = pure();
  const notes = here(globalSettingsNotes([
    macMini(),
    { id: "old", name: "Old Mac", online: true, update: true, error: null, pending: true },
    { id: "vps", name: "Linux VPS", online: false, update: false, error: null, pending: true },
    { id: "mb", name: "MacBook", online: true, update: false, error: null, pending: true },
  ]));
  assert.deepEqual(notes, [
    "Old Mac needs to update pinned",
    "Linux VPS is offline; it gets the saved settings when it reconnects",
    "MacBook has not taken the last save yet; the hub sends it again each time MacBook connects",
  ]);
});

test("a pending machine is neither the drift's base nor compared with it", () => {
  const { globalSettingsDrift } = pure();
  const host = macMini({ settings: { name: "Admiral", host: true, auto_merge: false } });
  const differs = { id: "mb", name: "MacBook", online: true, settings: { name: "Admiral", host: false, auto_merge: true }, update: false, error: null };
  assert.deepEqual(here(globalSettingsDrift([host, { ...differs, pending: true }])), []);
  const oldHost = { id: "vps", name: "Linux VPS", online: true, settings: { name: "Orchestrator", host: true, auto_merge: true }, update: false, error: null, pending: true };
  assert.deepEqual(here(globalSettingsDrift([oldHost, host, differs])).map((d) => [d.name, d.base]), [["MacBook", "Mac mini"]], "a pending host is not the base");
});

test("the drift names each machine whose own values differ from the host's, in the section's words", () => {
  const { globalSettingsDrift } = pure();
  const host = macMini({ settings: { name: "Admiral", host: true, busy: "queue", reports: "auto", group_reports: true, read_aloud: false, auto_merge: false, approve_every_pr: true, approval_profile: "", approval_threshold: 90 } });
  const drift = here(globalSettingsDrift([
    host,
    { id: "mb", name: "MacBook", online: true, settings: { ...host.settings, host: false, auto_merge: true, reports: "tool_only", approval_profile: "Merge everything." }, update: false, error: null },
    { id: "old", name: "Old Mac", online: true, settings: { name: "Admiral", host: false, busy: "queue", reports: "auto", group_reports: true, read_aloud: false }, update: false, error: null },
    { id: "vps", name: "Linux VPS", online: false, settings: null, update: false, error: null },
  ]));
  assert.deepEqual(drift, [{ id: "mb", name: "MacBook", base: "Mac mini", values: ['reports "Only when the Captain calls"', "Auto-merge on", "different Approver notes"] }]);
  assert.deepEqual(here(globalSettingsDrift([host, { ...host, id: "mb", name: "MacBook", settings: { ...host.settings, host: false } }])), [], "matching machines are no drift");
  const switches = here(globalSettingsDrift([host, { ...host, id: "mb", name: "MacBook", settings: { ...host.settings, host: false, group_reports: false, read_aloud: true } }]));
  assert.deepEqual(switches[0].values, ["Group consecutive reports off", "Read summaries aloud on"], "the switches by the names their rows show");
});

test("an older node's unknown command and an older hub's refusal both read as needing an update", () => {
  const { isOlderPinned } = pure();
  assert.equal(isOlderPinned("this machine runs pinned 0.8.0, which can't answer that: unknown variant GlobalOrchestratorSettings"), true);
  assert.equal(isOlderPinned("this hub runs pinned 1.2.0, which can't answer that yet: the global orchestrator's relay is not on the hub"), true);
  assert.equal(isOlderPinned("connection closed"), false);
  assert.equal(isOlderPinned(null), false);
});

// The page half: a small document whose elements the section binds to, and the calls it makes.
function page({ settings = {}, older = false, offline = false, refuse = {}, hub } = {}) {
  const elements = {};
  const element = (id, extra = {}) => (elements[id] ??= {
    id,
    value: "",
    checked: false,
    disabled: false,
    textContent: "",
    innerHTML: "",
    outerHTML: "",
    dataset: {},
    classList: { toggle() {} },
    querySelectorAll: () => [],
    ...extra,
  });
  const calls = [];
  const events = [];
  const activated = [];
  const surfaces = [];
  const told = [];
  const pages = [];
  const machines = new Map([
    ["mm", { view: { id: "mm", name: "Mac mini", online: true } }],
    ["mb", { view: { id: "mb", name: "MacBook", online: true } }],
    ["vps", { view: { id: "vps", name: "Linux VPS", online: false } }],
  ]);
  const listeners = {};
  const context = {
    machines,
    LOCAL: "local",
    machineName: (id) => ({ mm: "Mac mini", mb: "MacBook", vps: "Linux VPS", local: "This Mac" })[id] ?? "machine",
    callOn: async (machine, call) => {
      calls.push([machine, call]);
      if (call.cmd === "global_orchestrator_settings") {
        if (machine === "mb" && older) throw new Error("this machine runs pinned 0.8.0, which can't answer that: unknown variant GlobalOrchestratorSettings");
        return { name: "Orchestrator", host: false, busy: "queue", reports: "auto", group_reports: true, read_aloud: false, ...settings[machine] };
      }
      if (call.cmd === "set_global_orchestrator_settings") {
        if (refuse[machine]) throw new Error(refuse[machine]);
        settings[machine] = { ...call.settings };
        return { ...call.settings };
      }
      if (call.cmd === "open_global_orchestrator") return "g-1";
      return null;
    },
    // The sidebar's, which the projects page reads: threads with no spawner stand on their own.
    spawnTree: (list) => ({ roots: list, kids: new Map() }),
    projectCostLabel: (roots) => (roots.some((t) => t.view.work) ? "$1.26 · 2 workers" : ""),
    esc: (text) => String(text ?? "").replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`),
    console: { warn: () => {} },
    document: {
      getElementById: (id) => element(id),
      dispatchEvent: (e) => events.push(e),
      hidden: false,
    },
    CustomEvent: class {
      constructor(type, init) {
        this.type = type;
        this.detail = init?.detail;
      }
    },
    SHELL_PAGES: {},
    pageView: { addEventListener: (type, fn) => (listeners[type] = fn) },
    viewListeners: [],
    visibleInterval: () => 0,
    threadState: () => "idle",
    atWork: (tab) => !!tab.view.running,
    shellPage: () => "global-projects",
    setPage: (html) => pages.push(html),
    headHtml: (title, rest = "") => `<h1>${title}</h1>${rest}`,
    openPage: (name) => pages.push(`open:${name}`),
    revealTab: async (machine, id) => {
      const tab = { machine, view: { id } };
      activated.push(tab);
      return tab;
    },
    activate: (tab) => activated.push(tab),
    addSurface: (tab, surface) => surfaces.push([tab, surface]),
    tell: (message) => told.push(message),
  };
  // A signed-in app's hub, only when a test passes one; its calls land in `calls` as ["hub", call].
  if (hub) context.hub = { hub: (call) => (calls.push(["hub", call]), hub(call)) };
  vm.createContext(context);
  vm.runInContext(`${read("global-orchestrator.js")}\n${read("composer-tags.js")}\n${read("gui-global-orchestrator.js")}`, context);
  return { context, element, elements, calls, events, activated, surfaces, told, pages, click: (e) => listeners.click(e) };
}

/** A hub that keeps the account's last save as the real one does: pending on every machine but those that took it. */
function savingHub(save = null) {
  return async (call) => {
    if (call.cmd === "global_orchestrator_save") return save;
    if (call.cmd === "record_global_orchestrator_save") {
      save = { id: "s-1", settings: call.settings, pending: ["mm", "mb", "vps"].filter((id) => !call.took.includes(id)) };
      return save;
    }
    throw new Error(`unexpected ${call.cmd}`);
  };
}

/** Fills the form as a save from the section sends it. */
function fillForm(element, autoMerge) {
  element("go-name").value = "Orchestrator";
  element("go-busy").value = "queue";
  element("go-reports").value = "auto";
  element("go-group-reports").checked = true;
  element("go-auto-merge").checked = autoMerge;
}

test("the section renders one account-wide setting and the machines that cannot take it", async () => {
  const { context } = page({ settings: { mm: { name: "Admiral", host: true, busy: "refuse", reports: "tool_only", group_reports: false, read_aloud: true } }, older: true });
  const html = await context.globalOrchestratorSettingsHtml();
  assert.match(html, /<h2 class="looks-title">Global orchestrator<\/h2>/);
  assert.match(html, /value="Admiral"/);
  assert.match(html, /class="chip go-preset active" data-name="Admiral"/);
  assert.match(html, /class="chip go-host active" data-machine="mm"/);
  assert.match(html, /data-machine="mb" disabled/);
  assert.match(html, /value="refuse" selected/);
  assert.match(html, /value="tool_only" selected/);
  assert.match(html, /id="go-read-aloud" checked/);
  assert.doesNotMatch(html, /id="go-group-reports" checked/);
  assert.match(html, /Admiral's memory/);
  assert.match(html, /MacBook needs to update pinned/);
  assert.match(html, /Linux VPS is offline; once it is back, this page shows whether it matches/);
});

test("saving writes the shared fields everywhere and tells the page through the event", async () => {
  const { context, element, calls, events } = page({ settings: { mm: { name: "Admiral", host: true } } });
  await context.globalOrchestratorSettingsHtml();
  const presets = [element("go-preset-comandante")];
  element("global-orchestrator-settings").querySelectorAll = (sel) => (sel === ".go-preset" ? presets : []);
  context.bindGlobalOrchestratorSettings();
  element("go-preset-comandante").dataset.name = "Comandante";
  element("go-preset-comandante").onclick();
  element("go-name").value = "Comandante";
  element("go-busy").value = "queue";
  element("go-reports").value = "tool_only";
  element("go-group-reports").checked = false;
  element("go-read-aloud").checked = true;
  element("go-approve-every-pr").checked = true;
  await element("go-save").onclick();
  const writes = here(calls.filter(([, call]) => call.cmd === "set_global_orchestrator_settings"));
  assert.deepEqual(writes, [
    ["mm", { cmd: "set_global_orchestrator_settings", settings: { name: "Comandante", host: true, busy: "queue", reports: "tool_only", group_reports: false, read_aloud: true, auto_merge: false, approve_every_pr: true, approval_profile: "", approval_threshold: 90 } }],
    ["mb", { cmd: "set_global_orchestrator_settings", settings: { name: "Comandante", host: false, busy: "queue", reports: "tool_only", group_reports: false, read_aloud: true, auto_merge: false, approve_every_pr: true, approval_profile: "", approval_threshold: 90 } }],
  ]);
  assert.equal(events.length, 1);
  assert.equal(events[0].type, "global-orchestrator-settings");
  assert.deepEqual(here(events[0].detail), { name: "Comandante", host: true, busy: "queue", reports: "tool_only", group_reports: false, read_aloud: true, auto_merge: false, approve_every_pr: true, approval_profile: "", approval_threshold: 90 });
  assert.equal(element("go-status").textContent, "Saved");
  assert.equal(element("go-error").textContent, "");
});

test("the section shows the auto-merge switch, the threshold with a link to the Approver profile, and the notes behind a click", async () => {
  const { context, pages } = page({ settings: { mm: { host: true, auto_merge: true, approval_threshold: 85 } } });
  const html = await context.globalOrchestratorSettingsHtml();
  assert.match(html, /id="go-auto-merge" checked/);
  assert.ok(html.includes("goes through pinned's Approver, and its report goes on the pull request.") && html.includes("Otherwise it waits for your review. When off, every pull request waits for you.</p>"), "the switch says what pinned does");
  assert.ok(html.includes('<input id="go-approval-threshold" type="number" min="0" max="100" step="1" value="85" aria-label="Approval threshold"><button type="button" class="secondary" id="go-approver-profile">Approver profile</button>'));
  assert.match(html, /data-setting="approval-profile"[\s\S]*<details[^>]*><summary>Show the notes<\/summary>/);
  assert.ok(html.includes('aria-label="Approver notes" aria-describedby="go-approval-count" placeholder="E.g. Changes to docs only can merge at a lower score."></textarea>'), "no notes, an empty field");
  assert.doesNotMatch(html, /go-approval-reset|decide by the approval profile/);
  assert.ok(html.indexOf('id="go-read-aloud"') < html.indexOf('id="go-auto-merge"') && html.indexOf('id="go-auto-merge"') < html.indexOf('id="go-approval-threshold"') && html.indexOf('id="go-approval-profile"') < html.indexOf('data-setting="memory"'), "after Read aloud, the threshold next to the switch, before Global memory");

  const off = page({ settings: { mm: { host: true, approval_profile: "Merge <docs> only." } } });
  const custom = await off.context.globalOrchestratorSettingsHtml();
  assert.doesNotMatch(custom, /id="go-auto-merge" checked/);
  assert.ok(custom.includes('value="90" aria-label="Approval threshold"'), "an older machine's answer reads as 90");
  assert.ok(custom.includes(">Merge &#60;docs&#62; only.</textarea>"), "the approval profile written before stays, as the notes");
  off.context.tasteUi = { scope: { kind: "project", repo: "github.com/acme/site" } };
  off.context.bindGlobalOrchestratorSettings();
  off.element("go-approver-profile").onclick();
  assert.deepEqual([here(off.context.tasteUi.scope), off.pages.at(-1)], [{ kind: "captains" }, "open:taste"], "the link opens the account's profiles");
  assert.equal(pages.length, 0);
});

test("a save tells the running sessions only when auto-merge changes", () => {
  const { approvalChangeTold } = pure();
  const on = { name: "Orchestrator", auto_merge: true, approve_every_pr: true, approval_profile: "", approval_threshold: 90 };
  const off = { ...on, auto_merge: false };
  assert.equal(approvalChangeTold(on, off), true, "turned off");
  assert.equal(approvalChangeTold(off, on), true, "turned on");
  assert.equal(approvalChangeTold(on, { ...on, approval_profile: "Merge docs only.", approval_threshold: 80 }), false, "the notes and the threshold reach the Approver, not the sessions");
  assert.equal(approvalChangeTold(on, { ...on, name: "Admiral" }), false, "another field");
  assert.equal(approvalChangeTold({ name: "Orchestrator" }, off), false, "an older node's answer reads as off");
});

test("the PR list's Approver badge shows the score and the decision", () => {
  const { approverBadge } = pure();
  assert.equal(approverBadge(undefined), null);
  assert.deepEqual(here(approverBadge({ score: 91, outcome: "merge", holds: [] })), { text: "Approver 91/100 · merge automático", merge: true, why: "" });
  assert.deepEqual(here(approverBadge({ score: 95, outcome: "human", holds: ["high severity on a big change"] })), { text: "Approver 95/100 · espera sua revisão", merge: false, why: "high severity on a big change" });
  assert.deepEqual(here(approverBadge({ score: null, outcome: "human", holds: ["the Approver's turn failed"] })).text, "Approver no score · espera sua revisão");
});

test("a save that turns auto-merge off says the running sessions were told", async () => {
  const { context, element } = page({ settings: { mm: { host: true, auto_merge: true }, mb: { auto_merge: true } } });
  await context.globalOrchestratorSettingsHtml();
  context.bindGlobalOrchestratorSettings();
  element("go-name").value = "Orchestrator";
  element("go-busy").value = "queue";
  element("go-reports").value = "auto";
  element("go-group-reports").checked = true;
  element("go-auto-merge").checked = false;
  await element("go-save").onclick();
  assert.equal(element("go-status").textContent, "Saved. Running Captains and the orchestrator were told.");
  assert.equal(element("go-error").textContent, "");

  await element("go-save").onclick();
  assert.equal(element("go-status").textContent, "Saved", "saving the same values again tells no one");
});

test("the notes' count follows typing, against the 4000 cap", async () => {
  const { context, element } = page({ settings: { mm: { host: true, approval_profile: "Merge docs only." } } });
  const html = await context.globalOrchestratorSettingsHtml();
  assert.match(html, /id="go-approval-count">16 \/ 4000 characters</);
  context.bindGlobalOrchestratorSettings();
  element("go-approval-profile").value = "x".repeat(4000);
  element("go-approval-profile").oninput();
  assert.equal(element("go-approval-count").textContent, "4000 / 4000 characters");
});

test("a save the host took but another machine refused says Saved on the host and names the machine left behind", async () => {
  const { context, element, events } = page({ settings: { mm: { host: true } }, refuse: { mb: "the machine went away." } });
  await context.globalOrchestratorSettingsHtml();
  context.bindGlobalOrchestratorSettings();
  element("go-name").value = "Orchestrator";
  element("go-busy").value = "queue";
  element("go-reports").value = "auto";
  element("go-auto-merge").checked = true;
  await element("go-save").onclick();
  assert.equal(element("go-status").textContent, "Saved on Mac mini. Running Captains and the orchestrator were told.");
  assert.equal(element("go-error").textContent, "Not saved on MacBook: the machine went away. It keeps its old settings.");
  assert.equal(events.length, 1, "the host's save still tells the page");
  assert.equal(events[0].detail.auto_merge, true);
});

test("a machine that missed turning auto-merge off is still named after a reload, until Apply reaches it", async () => {
  const settings = { mm: { host: true, auto_merge: true }, mb: { auto_merge: true } };
  const refuse = { mb: "connection refused" };
  const { context, element, calls } = page({ settings, refuse });
  assert.doesNotMatch(await context.globalOrchestratorSettingsHtml(), /go-drift/, "both machines match before the save");
  context.bindGlobalOrchestratorSettings();
  element("go-name").value = "Orchestrator";
  element("go-busy").value = "queue";
  element("go-reports").value = "auto";
  element("go-group-reports").checked = true;
  element("go-auto-merge").checked = false;
  await element("go-save").onclick();
  assert.equal(element("go-error").textContent, "Not saved on MacBook: connection refused. It keeps its old settings.");

  // A reload reads every machine again: the host is off, MacBook still on, and the page says so.
  const reloaded = await context.globalOrchestratorSettingsHtml();
  assert.match(reloaded, /<div class="go-drift" id="go-drift" role="alert"><p>MacBook does not match Mac mini: it has Auto-merge on\.<\/p>/);
  assert.match(reloaded, /<button type="button" class="secondary" id="go-reapply">Apply Mac mini's settings to every machine<\/button>/);
  assert.match(reloaded, /id="go-auto-merge">/, "the switch shows the host's off");

  // Once MacBook takes writes again, Apply sends the host's saved values everywhere and the warning goes.
  delete refuse.mb;
  calls.length = 0;
  context.bindGlobalOrchestratorSettings();
  element("go-auto-merge").checked = true;
  await element("go-reapply").onclick();
  const writes = here(calls.filter(([, call]) => call.cmd === "set_global_orchestrator_settings").map(([machine, call]) => [machine, call.settings.host, call.settings.auto_merge]));
  assert.deepEqual(writes, [["mm", true, false], ["mb", false, false]], "the host's saved values, not the form's unsaved switch");
  assert.doesNotMatch(element("global-orchestrator-settings").outerHTML, /go-drift/);
  assert.equal(element("go-error").textContent, "");
});

test("a signed-in save records the shared values with the hub after the writes, with only the machines that took it", async () => {
  const { context, element, calls } = page({ settings: { mm: { host: true, auto_merge: true }, mb: { auto_merge: true } }, refuse: { mb: "connection refused" }, hub: savingHub() });
  await context.globalOrchestratorSettingsHtml();
  context.bindGlobalOrchestratorSettings();
  fillForm(element, false);
  calls.length = 0;
  element("go-approve-every-pr").checked = true;
  await element("go-save").onclick();
  const records = here(calls.filter(([on, call]) => on === "hub" && call.cmd === "record_global_orchestrator_save"));
  assert.deepEqual(records, [["hub", { cmd: "record_global_orchestrator_save", settings: { name: "Orchestrator", busy: "queue", reports: "auto", group_reports: true, read_aloud: false, auto_merge: false, approve_every_pr: true, approval_profile: "", approval_threshold: 90 }, took: ["mm"] }]], "neither the offline VPS nor MacBook, whose write failed");
  const at = (pred) => calls.findIndex(pred);
  const recorded = at(([, call]) => call.cmd === "record_global_orchestrator_save");
  assert.ok(at(([, call]) => call.cmd === "set_global_orchestrator_settings") < recorded, "after the writes");
  assert.ok(recorded < at(([on, call]) => on === "mm" && call.cmd === "global_orchestrator_settings"), "before the section reads again");
  assert.equal(element("go-status").textContent, "Saved on Mac mini. Running Captains and the orchestrator were told.");
  const section = element("global-orchestrator-settings").outerHTML;
  assert.match(section, /Linux VPS is offline; it gets the saved settings when it reconnects/);
  assert.match(section, /MacBook has not taken the last save yet; the hub sends it again each time MacBook connects/);
  assert.doesNotMatch(section, /go-drift/, "the machine the hub still sends the save to is not drift");
});

test("a failed record leaves the save and its status as they were", async () => {
  const { context, element, events } = page({ settings: { mm: { host: true } }, hub: async (call) => {
    if (call.cmd === "record_global_orchestrator_save") throw "unknown variant `record_global_orchestrator_save`";
    return null;
  } });
  await context.globalOrchestratorSettingsHtml();
  context.bindGlobalOrchestratorSettings();
  fillForm(element, true);
  await element("go-save").onclick();
  assert.equal(element("go-status").textContent, "Saved. Running Captains and the orchestrator were told.");
  assert.equal(element("go-error").textContent, "");
  assert.equal(events.length, 1);
});

test("a machine pending on the hub's last save is left out of the drift and gets a note of its own", async () => {
  const { context } = page({ settings: { mm: { host: true }, mb: { auto_merge: true } }, hub: savingHub({ id: "s-1", settings: {}, pending: ["mb"] }) });
  const html = await context.globalOrchestratorSettingsHtml();
  assert.doesNotMatch(html, /go-drift/);
  assert.match(html, /MacBook has not taken the last save yet; the hub sends it again each time MacBook connects/);
  assert.match(html, /Linux VPS is offline; once it is back, this page shows whether it matches/, "an offline machine the save reached keeps today's words");
});

test("an offline machine pending on the hub's last save gets it when it reconnects", async () => {
  const { context } = page({ settings: { mm: { host: true } }, hub: savingHub({ id: "s-1", settings: {}, pending: ["vps"] }) });
  const html = await context.globalOrchestratorSettingsHtml();
  assert.match(html, /Linux VPS is offline; it gets the saved settings when it reconnects/);
  assert.doesNotMatch(html, /once it is back/);
});

test("a machine that differs and is not pending is still drift, with Apply", async () => {
  const { context } = page({ settings: { mm: { host: true }, mb: { auto_merge: true } }, hub: savingHub({ id: "s-1", settings: {}, pending: ["vps"] }) });
  const html = await context.globalOrchestratorSettingsHtml();
  assert.match(html, /<div class="go-drift" id="go-drift" role="alert"><p>MacBook does not match Mac mini: it has Auto-merge on\.<\/p>/);
  assert.match(html, /id="go-reapply">Apply Mac mini's settings to every machine</);
});

test("a hub that cannot read the last save leaves the section as it is without a hub", async () => {
  const settings = { mm: { host: true }, mb: { auto_merge: true } };
  const failing = page({ settings, hub: async () => Promise.reject("unknown variant `global_orchestrator_save`") });
  const none = page({ settings });
  const html = await failing.context.globalOrchestratorSettingsHtml();
  assert.equal(html, await none.context.globalOrchestratorSettingsHtml());
  assert.match(html, /MacBook does not match Mac mini/);
  assert.match(html, /Linux VPS is offline; once it is back, this page shows whether it matches/);
});

test("the drift's Apply button, which names the host, wraps instead of running past a phone's width", () => {
  const rule = read("gui-settings.css").split("\n").find((line) => line.startsWith("#settings-page #global-orchestrator-settings .go-drift button {"));
  assert.ok(rule, "a rule for the drift's button");
  for (const part of ["height: auto", "max-width: 100%", "white-space: normal", "overflow-wrap: anywhere"]) assert.ok(rule.includes(part), `${part} in ${rule}`);
});

test("a machine that was offline for the save is named once it is back with its old values", async () => {
  const settings = { mm: { host: true, auto_merge: true }, mb: { auto_merge: true } };
  const { context, element } = page({ settings });
  await context.globalOrchestratorSettingsHtml();
  context.bindGlobalOrchestratorSettings();
  context.machines.get("mb").view.online = false;
  element("go-name").value = "Orchestrator";
  element("go-busy").value = "queue";
  element("go-reports").value = "auto";
  element("go-group-reports").checked = true;
  element("go-auto-merge").checked = false;
  await element("go-save").onclick();
  assert.match(element("global-orchestrator-settings").outerHTML, /MacBook is offline; once it is back, this page shows whether it matches/);
  context.machines.get("mb").view.online = true;
  assert.match(await context.globalOrchestratorSettingsHtml(), /MacBook does not match Mac mini: it has Auto-merge on\./);
});

test("the settings search finds the Global orchestrator by auto-merge, approval profile and merge", () => {
  const settings = read("settings.js");
  const general = settings.slice(settings.indexOf('settingsSection({ page: "general"'));
  const shell = read("gui-shell.js");
  const normalize = shell.slice(shell.indexOf("const normalize ="), shell.indexOf("\n", shell.indexOf("const normalize =")));
  const gui = read("gui-settings.js");
  const from = gui.indexOf("function searchSettingsItems(");
  const search = gui.slice(from, gui.indexOf("\n}\n", from) + 3);
  const context = { settingsSections: [] };
  vm.createContext(context);
  vm.runInContext(`function settingsSection(s) { settingsSections.push(s); }\n${general.slice(0, general.indexOf("] });") + 5)}\n${normalize}\n${search}\nthis.find = (q) => searchSettingsItems(q).map((item) => item.title);`, context);
  for (const query of ["auto-merge", "auto merge", "Auto-merge", "approval profile", "approval", "merge"]) {
    assert.equal(context.find(query)[0], "Global orchestrator", `"${query}" finds ${JSON.stringify(here(context.find(query)))}`);
  }
});

test("saving sends auto-merge, the notes and the threshold to every online machine", async () => {
  const { context, element, calls } = page({ settings: { mm: { host: true } } });
  await context.globalOrchestratorSettingsHtml();
  context.bindGlobalOrchestratorSettings();
  element("go-name").value = "Orchestrator";
  element("go-busy").value = "queue";
  element("go-reports").value = "auto";
  element("go-group-reports").checked = true;
  element("go-auto-merge").checked = true;
  element("go-approval-profile").value = "Merge docs only.\nEverything else waits.";
  element("go-approval-threshold").value = "85";
  await element("go-save").onclick();
  const writes = () => here(calls.filter(([, call]) => call.cmd === "set_global_orchestrator_settings").map(([machine, call]) => [machine, call.settings.auto_merge, call.settings.approval_profile, call.settings.approval_threshold]));
  assert.deepEqual(writes(), [["mm", true, "Merge docs only.\nEverything else waits.", 85], ["mb", true, "Merge docs only.\nEverything else waits.", 85]]);

  calls.length = 0;
  element("go-auto-merge").checked = false;
  element("go-approval-profile").value = "";
  element("go-approval-threshold").value = "";
  await element("go-save").onclick();
  assert.deepEqual(writes(), [["mm", false, "", 90], ["mb", false, "", 90]], "a cleared threshold is the default");
});

test("saving refuses a host that cannot take the write, without sending any", async () => {
  const { context, element, calls } = page({ older: true });
  await context.globalOrchestratorSettingsHtml();
  const hosts = [Object.assign(element("go-host-mb"), { dataset: { machine: "mb" } })];
  element("global-orchestrator-settings").querySelectorAll = (sel) => (sel === ".go-host" ? hosts : []);
  context.bindGlobalOrchestratorSettings();
  hosts[0].onclick();
  await element("go-save").onclick();
  assert.equal(element("go-error").textContent, "Choose which online machine the orchestrator runs on.");
  assert.equal(calls.filter(([, call]) => call.cmd === "set_global_orchestrator_settings").length, 0);
});

test("the memory opens on the host's global tab, as the panel of that tab", async () => {
  const { context, activated, surfaces, told } = page({ settings: { mm: { host: true } } });
  await context.globalOrchestratorSettingsHtml();
  await context.openGlobalMemory();
  assert.deepEqual(told, []);
  assert.equal(activated.length, 1);
  assert.equal(activated[0].machine, "mm");
  assert.deepEqual(here(surfaces), [[{ machine: "mm", view: { id: "g-1" } }, { id: "memory", kind: "memory" }]]);
});

test("without a host the memory says to pick one first", async () => {
  const { context, told, activated, surfaces } = page();
  await context.globalOrchestratorSettingsHtml();
  await context.openGlobalMemory();
  assert.deepEqual(activated, []);
  assert.deepEqual(surfaces, []);
  assert.match(told[0], /Choose which machine Orchestrator runs on in the settings first/);
});

// The projects page: rows out of the catalog, and a machine's chip opening its Captain.
function projectsPage() {
  const captain = { machine: "mm", view: { id: "cap-1", role: "orchestrator" } };
  const worker = (machine, running) => ({ machine, view: { role: "worker", running } });
  const groups = [{ name: "site", tabs: [captain, worker("mm", true), worker("mm", true), worker("mm", false), worker("local", true)], checkouts: [] }];
  const catalog = {
    projects: [
      {
        slug: "site",
        name: "site",
        repo: "github.com/felipe/site",
        machines: [
          { id: "mm", slug: "mac-mini", name: "Mac mini", online: true, captain: "working", workers: 1 },
          { id: "local", slug: "this-mac", name: "This Mac", online: true, captain: "none", workers: 0 },
        ],
      },
      { slug: "infra", name: "infra", repo: "", machines: [{ id: "vps", slug: "linux-vps", name: "Linux VPS", online: false, captain: "none", workers: 0 }] },
    ],
    machines: [
      { slug: "mac-mini", name: "Mac mini", online: true },
      { slug: "this-mac", name: "This Mac", online: true },
      { slug: "linux-vps", name: "Linux VPS", online: false },
    ],
    name: "Orchestrator",
  };
  const harness = page();
  Object.assign(harness.context, {
    machines: new Map(),
    tagCatalog: () => catalog,
    projectGroups: () => groups,
    machineDirectory: () => ({ localId: "local", localName: "This Mac", names: {}, online: {} }),
    phaseOf: () => "working",
    projectRepos: new Map(),
    hasProject: () => true,
  });
  return { ...harness, captain, catalog, click: harness.click };
}

test("threads started without a project are not a row on the projects page", () => {
  const harness = page();
  const tab = (machine, cwd, scratch) => ({ machine, scratch, view: { id: cwd, cwd } });
  Object.assign(harness.context, {
    machines: new Map(),
    projectGroups: () => [
      { name: "No project", tabs: [tab("mm", "/scratch/1", true), tab("mm", "/scratch/2", true)], checkouts: [{ machine: "mm", path: "/scratch/1", thread: true }] },
      { name: "site", tabs: [tab("mm", "/work/site", false)], checkouts: [{ machine: "mm", path: "/work/site", thread: true }] },
      { name: "infra", tabs: [], checkouts: [{ machine: "mm", path: "/work/infra" }] },
    ],
    machineDirectory: () => ({ localId: "local", localName: "This Mac", names: { mm: "Mac mini" }, online: { mm: true } }),
    phaseOf: () => "idle",
    projectRepos: new Map(),
    hasProject: (t) => !t.scratch,
  });
  harness.context.renderGlobalProjectsPage();
  const html = harness.pages.at(-1);
  assert.deepEqual([...html.matchAll(/<span class="gp-name">([^<]*)<\/span>/g)].map((m) => m[1]), ["site", "infra"]);
  assert.match(html, /2 projects · 1 machine/);
});

test("the projects page lists every project with its machines, Captain and running workers", () => {
  const { context, pages } = projectsPage();
  context.openGlobalProjects();
  context.renderGlobalProjectsPage();
  const html = pages.at(-1);
  assert.match(html, /<h1>Projects<\/h1>/);
  assert.match(html, /2 projects · 3 machines/);
  assert.match(html, /<span class="gp-name">site<\/span>/);
  assert.match(html, /<span class="gp-state working">Working<\/span>/);
  assert.match(html, /<span class="gp-repo">github.com\/felipe\/site<\/span>/);
  assert.match(html, /data-project="site" data-machine="mm">Mac mini<span class="gp-captain working">Working<\/span><span class="gp-count">2 workers<\/span><\/button>/);
  assert.match(html, /data-project="site" data-machine="local" disabled title="No Captain on this machine">This Mac<span class="gp-count">1 worker<\/span><\/button>/);
  assert.match(html, /<span class="gp-workers">3 workers<\/span>/);
  assert.match(html, /<span class="gp-repo">no remote<\/span>/);
  assert.match(html, /<span class="gp-state none">No Captain<\/span><span class="gp-repo">no remote<\/span><\/div>\s*<div class="gp-side"><button[^>]*>Linux VPS<\/button><span class="gp-workers">—<\/span>/);
});

// The page's number is `projects()`'s: a finished worker, one whose turn ended, is left out. The
// browser's rule is `threadState(tab) === "done"`, mirrored from `finished` in
// crates/core/src/global_orchestrator.rs and run here over the same kinds of tab as its test, 6
// workers of which 3 are done, so the page says 3 where it said 6.
test("the projects page leaves out the workers whose turn ended, as projects() does", () => {
  const { context, pages } = projectsPage();
  const sliceOf = (name, start, end) => {
    const src = readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
    return src.slice(src.indexOf(start), src.indexOf(end, src.indexOf(start)));
  };
  const worker = (view) => ({ machine: "mm", view: { role: "worker", running: true, ...view } });
  const tabs = [
    { machine: "mm", view: { id: "cap-1", role: "orchestrator", running: true, status: "done" } },
    worker({ status: "done" }),
    worker({ status: "done" }),
    worker({ status: "needs-input", message: "Claude is waiting for your input" }),
    worker({ status: "working" }),
    worker({ status: "needs-input", interrupted: true, message: "Claude needs your permission to use Bash" }),
    worker({ status: "failed", message: "Usage limit reached" }),
  ];
  Object.assign(context, { statusOf: (tab) => tab.view.status ?? "idle", busyUnder: () => 0, unseenDone: () => false });
  vm.runInContext(
    [
      sliceOf("global-chat.js", "function waitingKindOf", "/** What a thread blocked"),
      sliceOf("gui.js", "function hookPhase", "const turnLive"),
      sliceOf("redesign-model.js", "function threadState", "const answerChoice"),
    ].join("\n"),
    context,
  );
  context.projectGroups = () => [{ name: "site", tabs, checkouts: [] }];
  context.renderGlobalProjectsPage();
  const html = pages.at(-1);
  assert.match(html, /<span class="gp-workers">3 workers<\/span>/);
  assert.match(html, /data-project="site" data-machine="mm">Mac mini<span class="gp-captain working">Working<\/span><span class="gp-count">3 workers<\/span><\/button>/);
});

// `running` on the wire means the tab takes input: a session runs it or it sleeps. After a restart a
// finished worker comes back asleep with no status, and the page must not count it as running.
test("the projects page counts a worker only while its turn runs or its session starts", () => {
  const { context, pages } = projectsPage();
  const sliceOf = (name, start, end) => {
    const src = readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
    return src.slice(src.indexOf(start), src.indexOf(end, src.indexOf(start)));
  };
  const worker = (view) => ({ machine: "mm", view: { role: "worker", running: true, ...view } });
  const tabs = [
    { machine: "mm", view: { id: "cap-1", role: "orchestrator", running: true, status: "done" } },
    worker({ asleep: true, session: "s-1" }),
    worker({ asleep: true, session: "s-2" }),
    worker({ session: "s-3" }),
    worker({}),
    worker({ status: "working", session: "s-4" }),
  ];
  Object.assign(context, { statusOf: (tab) => tab.view.status ?? "idle", busyUnder: () => 0, unseenDone: () => false });
  vm.runInContext(
    [
      sliceOf("global-chat.js", "function waitingKindOf", "/** What a thread blocked"),
      sliceOf("gui.js", "function hookPhase", "const turnLive"),
      sliceOf("redesign-model.js", "function threadState", "const answerChoice"),
    ].join("\n"),
    context,
  );
  context.projectGroups = () => [{ name: "site", tabs, checkouts: [] }];
  context.renderGlobalProjectsPage();
  const html = pages.at(-1);
  assert.match(html, /<span class="gp-workers">2 workers<\/span>/);
  assert.match(html, /data-project="site" data-machine="mm">Mac mini<span class="gp-captain working">Working<\/span><span class="gp-count">2 workers<\/span><\/button>/);
});

test("a project's machine opens its Captain tab when one is open", () => {
  const { context, activated, captain, click } = projectsPage();
  context.renderGlobalProjectsPage();
  const chip = { dataset: { project: "site", machine: "mm" }, disabled: false };
  click({ target: { closest: (sel) => (sel === ".gp-machine" ? chip : null) } });
  assert.deepEqual(activated, [captain]);
  const none = { dataset: { project: "site", machine: "local" }, disabled: true };
  click({ target: { closest: (sel) => (sel === ".gp-machine" ? none : null) } });
  assert.deepEqual(activated, [captain]);
});

test("a project's row shows what its threads and workers cost, and a project with no cost shows none", () => {
  const { context, pages } = projectsPage();
  context.projectGroups = () => [
    { name: "site", tabs: [{ machine: "mm", view: { id: "t1", role: "orchestrator", work: { usd: 1.26, unknown: 0, workers: 2 } } }], checkouts: [] },
    { name: "infra", tabs: [{ machine: "mm", view: { id: "t2" } }], checkouts: [] },
  ];
  context.renderGlobalProjectsPage();
  const html = pages.at(-1);
  assert.equal([...html.matchAll(/<span class="gp-cost"[^>]*>([^<]*)<\/span>/g)].map((m) => m[1]).join("|"), "$1.26 · 2 workers");
});

const rail = () => {
  const context = {};
  vm.createContext(context);
  vm.runInContext(`${read("global-orchestrator.js")}\nthis.api = { captainRailSub, reportCaptainState, CAPTAIN_STATE_LABELS };`, context);
  return context.api;
};
const fact = (over) => ({ state: "idle", machine: { id: "mm", name: "mac-mini" }, workers: 0, working: 0, needs: [], reported: null, seen: null, ...over });

test("the Captains rail says what each state counts, then what waits on the user", () => {
  const { captainRailSub } = rail();
  assert.equal(captainRailSub(fact({ state: "working", workers: 3, needs: ["a"] })), "mac-mini · 3 workers · 1 needs you");
  assert.equal(captainRailSub(fact({ state: "working", workers: 1 })), "mac-mini · 1 worker");
  assert.equal(captainRailSub(fact({ state: "idle", reported: "6:47 PM" })), "mac-mini · reported 6:47 PM");
  assert.equal(captainRailSub(fact({ state: "idle" })), "mac-mini");
  assert.equal(captainRailSub(fact({ state: "none", machine: { name: "vps" }, working: 1 })), "vps · 1 thread working");
  assert.equal(captainRailSub(fact({ state: "none", machine: { name: "vps" }, working: 2, needs: ["a", "b"] })), "vps · 2 threads working · 2 needs you");
  assert.equal(captainRailSub(fact({ state: "offline", machine: { name: "windows-pc" }, seen: "seen 2 h ago", reported: "6:47 PM" })), "windows-pc · seen 2 h ago");
});

test("a report card counts the threads at work and waiting, or names the Captain state after its machine", () => {
  const { reportCaptainState, CAPTAIN_STATE_LABELS } = rail();
  assert.deepEqual(here(reportCaptainState(fact({ state: "working", working: 1, needs: ["a"] }))), { chips: [{ tone: "working", text: "1 working" }, { tone: "needs", text: "1 needs you" }], where: "" });
  assert.deepEqual(here(reportCaptainState(fact({ state: "idle" }))), { chips: [], where: " · idle now" });
  assert.deepEqual(here(reportCaptainState(fact({ state: "working" }))), { chips: [], where: " · working now" });
  assert.deepEqual(here(reportCaptainState(fact({ state: "offline" }))), { chips: [], where: " · offline" });
  assert.deepEqual(here(reportCaptainState(fact({ state: "none", needs: ["a", "b"] }))), { chips: [{ tone: "needs", text: "2 needs you" }], where: "" });
  assert.deepEqual(here(CAPTAIN_STATE_LABELS), { working: "Working", idle: "Idle", none: "No Captain", offline: "Offline" });
});

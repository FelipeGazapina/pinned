import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import * as PinnedGraph from "./graph.js";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
const settingsSrc = read("settings.js");
const bunnySrc = read("bunny.js");
const surfaceSrc = read("agent-surface.js");
const shellSrc = read("gui-shell.js");

const plain = (value) => JSON.parse(JSON.stringify(value));
const flush = () => new Promise((resolve) => setImmediate(resolve));

const fn = (src, name) => {
  const at = src.search(new RegExp(`^(async )?function ${name}\\(`, "m"));
  assert.ok(at >= 0, `${name} is in the source`);
  return src.slice(at, src.indexOf("\n}\n", at) + 2);
};

function element(id) {
  const listeners = {};
  return {
    id,
    listeners,
    addEventListener(type, fn) {
      (listeners[type] ??= []).push(fn);
    },
    dataset: {},
    hidden: false,
    focused: false,
    removed: false,
    innerHTML: "",
    outerHTML: "",
    textContent: "",
    value: "",
    classList: { contains: () => false, add() {}, remove() {}, toggle() {} },
    focus() {
      this.focused = true;
    },
    remove() {
      this.removed = true;
    },
    scrollIntoView() {},
    querySelector: () => null,
    querySelectorAll: () => [],
  };
}

const MEDIA_ZONE = { id: "media-prod", region: "br", pull_url: "https://media.b-cdn.net", key_hint: "…4a9c" };
const BACKUP_ZONE = { id: "backup-eu", region: "de", key_hint: "…8f12" };

function load({ signedIn = true, tauri = false, zones = [], reply = (call) => call, withSurface = false } = {}) {
  const elements = new Map();
  const byId = (id) => {
    if (!elements.has(id)) elements.set(id, element(id));
    return elements.get(id);
  };
  const calls = [];
  const localCalls = [];
  const told = [];
  const context = {
    visibleInterval: () => 0,
    console,
    addEventListener() {},
    setTimeout() {},
    TAURI: tauri,
    LOCAL: "local",
    account: signedIn ? { email: "ana@acme.dev", machine_id: "this-mac" } : null,
    hubUp: () => signedIn,
    hub: signedIn
      ? {
          async hub(call) {
            calls.push(call);
            return reply(call);
          },
        }
      : null,
    async invoke(name, payload) {
      localCalls.push({ name, payload });
      if (name === "local_call") return reply(payload.call);
      return null;
    },
    machines: new Map([["local", { view: { online: true }, hubView: { name: "MacBook" }, projects: [] }]]),
    load: () => null,
    save() {},
    listen() {},
    tilde: (path) => path,
    picker: {},
    active: null,
    guiOn: () => false,
    renderSidebar() {},
    tell: (text) => told.push(text),
    ago: () => "2m",
    clockTime: () => "12:00",
    agentApproval: () => null,
    agentAsking: () => null,
    agentAskingHtml: () => "",
    agentConsentHtml: () => "",
    externalAgentsCardHtml: () => "",
    loadExternalAgents() {},
    convexCardHtml: () => `<div class="card" id="convex"><b>Convex</b></div>`,
    CONVEX_STEP: { tone: "convex", icon: "▤", app: "Convex", title: "Read Convex data", about: "" },
    loadConvexProjects() {},
    icon: (name) => `<svg data-icon="${name}"></svg>`,
    PinnedGraph,
    opened: [],
    async openSettings(name) {
      context.opened.push(name);
    },
    document: {
      body: { dataset: { page: "settings" } },
      getElementById: byId,
      querySelector: () => element(),
      querySelectorAll: () => [],
    },
  };
  context.globalThis = context;
  const scripts = [
    settingsSrc,
    ...(withSurface ? [fn(shellSrc, "openSettings"), surfaceSrc] : []),
    bunnySrc,
    `globalThis.__settings = settings; globalThis.__actions = actions; globalThis.__sections = settingsSections; globalThis.__ui = bunnyUi; globalThis.__setView = (next) => { view = next; }; globalThis.__page = () => page;`,
  ];
  vm.runInNewContext(scripts.join("\n"), context);
  context.__settings.bunny = zones;
  const fire = (type, target) => byId("settings-page").listeners[type].forEach((handler) => handler({ target: { dataset: {}, ...target } }));
  return { context, calls, localCalls, told, byId, fire, listeners: byId("settings-page").listeners };
}

test("empty card renders the Connect form with all 9 regions and Not connected badge, signed in or signed out", () => {
  for (const signedIn of [true, false]) {
    const { context } = load({ signedIn, tauri: !signedIn });
    const html = context.bunnyCardHtml();
    assert.match(html, /<div class="card" id="bunny">/);
    assert.match(html, /data-tone="bunny" data-logo="bunny"><svg viewBox="0 0 24 24">/);
    assert.match(html, /<b>Bunny Storage<\/b>/);
    assert.match(html, /<span class="badge" data-on="false">Not connected<\/span>/);
    assert.match(html, /id="bunny-zone"/);
    assert.match(html, /id="bunny-region"/);
    assert.match(html, /id="bunny-key" type="password"/);
    assert.match(html, /id="bunny-pull-url"/);
    assert.match(html, /data-action="open-bunny-dashboard"/);
    assert.match(html, /data-action="connect-bunny"/);
    for (const [code, label] of [
      ["de", "Frankfurt (DE)"],
      ["uk", "London (UK)"],
      ["ny", "New York (US)"],
      ["la", "Los Angeles (US)"],
      ["sg", "Singapore (SG)"],
      ["se", "Stockholm (SE)"],
      ["br", "São Paulo (BR)"],
      ["jh", "Johannesburg (ZA)"],
      ["syd", "Sydney (AU)"],
    ]) {
      assert.match(html, new RegExp(`<option value="${code}"[^>]*>${label.replace(/[()]/g, "\\$&")}</option>`));
    }
  }
});

test("card sits after Convex on Connectors and is indexed in settings search", () => {
  const { context } = load();
  const html = context.integrationsHtml();
  assert.ok(html.indexOf('id="convex"') < html.indexOf('id="bunny"'));
  const entry = context.__sections.find((s) => s.page === "integrations").search.find((item) => item.title === "Bunny Storage");
  assert.ok(entry);
  assert.equal(entry.id, "bunny");
  assert.ok(Array.isArray(entry.terms));
  assert.match(entry.terms.join(" "), /bunny/);
  assert.match(entry.terms.join(" "), /storage/);
});

test("connect validates empty zone and key before sending any call", async () => {
  const { context, calls, byId } = load();
  await context.__actions["connect-bunny"]();
  assert.equal(byId("bunny-error").textContent, "Enter the Storage Zone name.");
  assert.equal(byId("bunny-zone").focused, true);
  assert.deepEqual(plain(calls), []);

  byId("bunny-zone").value = "media-prod";
  await context.__actions["connect-bunny"]();
  assert.equal(byId("bunny-error").textContent, "Paste the Storage Zone password.");
  assert.equal(byId("bunny-key").focused, true);
  assert.deepEqual(plain(calls), []);
});

test("connecting a zone sends connect_bunny, updates settings, and never leaks the password", async () => {
  const { context, calls, byId, listeners } = load({ reply: () => MEDIA_ZONE });
  byId("bunny-zone").value = " media-prod ";
  byId("bunny-region").value = "br";
  byId("bunny-key").value = "  super-secret-zone-pass-4a9c  ";
  byId("bunny-pull-url").value = " https://media.b-cdn.net ";
  for (const handler of listeners.keydown) handler({ key: "Enter", target: { id: "bunny-key", closest: () => null } });
  await flush();

  assert.deepEqual(plain(calls), [
    {
      cmd: "connect_bunny",
      zone: "media-prod",
      region: "br",
      key: "super-secret-zone-pass-4a9c",
      pull_url: "https://media.b-cdn.net",
    },
  ]);
  assert.deepEqual(plain(context.__settings.bunny), [MEDIA_ZONE]);

  const card = byId("bunny").outerHTML;
  assert.match(card, /<span class="badge" data-on="true">1 connected<\/span>/);
  assert.match(card, /<b>media-prod<\/b>/);
  assert.match(card, /class="badge bunny-region"[^>]*>BR<\/span>/);
  assert.match(card, /<span class="badge" data-on="true">Default<\/span>/);
  assert.match(card, /key …4a9c/);
  assert.match(card, /<code>https:\/\/media\.b-cdn\.net<\/code>/);
  assert.doesNotMatch(card, /super-secret-zone-pass-4a9c/);
  assert.doesNotMatch(card, /data-action="bunny-make-default"/);
});

test("signed out on desktop, connect_bunny routes through local_call", async () => {
  const { context, localCalls, byId } = load({ signedIn: false, tauri: true, reply: () => BACKUP_ZONE });
  byId("bunny-zone").value = "backup-eu";
  byId("bunny-region").value = "de";
  byId("bunny-key").value = "local-zone-pass-8f12";
  byId("bunny-pull-url").value = "";
  await context.__actions["connect-bunny"]();

  assert.deepEqual(plain(localCalls), [
    {
      name: "local_call",
      payload: {
        call: { cmd: "connect_bunny", zone: "backup-eu", region: "de", key: "local-zone-pass-8f12" },
      },
    },
  ]);
  assert.deepEqual(plain(context.__settings.bunny), [BACKUP_ZONE]);
  assert.match(byId("bunny").outerHTML, /Private \(no Pull Zone URL\)/);
});

test("connect failure shows error message under the form", async () => {
  const { context, byId } = load({
    reply: () => {
      throw "Bunny Storage refused the access key for media-prod.";
    },
  });
  byId("bunny-zone").value = "media-prod";
  byId("bunny-region").value = "br";
  byId("bunny-key").value = "wrong-pass";
  await context.__actions["connect-bunny"]();
  assert.equal(byId("bunny-error").textContent, "Bunny Storage refused the access key for media-prod.");
});

test("connecting a second zone and promoting it via Make default reorders zones and updates Default badge", async () => {
  const { context, calls, byId } = load({
    zones: [MEDIA_ZONE],
    reply: (call) => {
      if (call.cmd === "connect_bunny") return BACKUP_ZONE;
      if (call.cmd === "update_bunny") return [BACKUP_ZONE, MEDIA_ZONE];
      return call;
    },
  });
  byId("bunny-zone").value = "backup-eu";
  byId("bunny-region").value = "de";
  byId("bunny-key").value = "pass-8f12";
  byId("bunny-pull-url").value = "";
  await context.__actions["connect-bunny"]();

  assert.deepEqual(plain(calls[0]), { cmd: "connect_bunny", zone: "backup-eu", region: "de", key: "pass-8f12" });
  const twoZonesHtml = byId("bunny").outerHTML;
  assert.match(twoZonesHtml, /<span class="badge" data-on="true">2 connected<\/span>/);
  assert.match(twoZonesHtml, /data-action="bunny-make-default" data-zone="backup-eu">Make default/);
  assert.doesNotMatch(twoZonesHtml, /data-action="bunny-make-default" data-zone="media-prod"/);

  await context.__actions["bunny-make-default"]({ dataset: { zone: "backup-eu" } });
  assert.deepEqual(plain(calls[1]), { cmd: "update_bunny", zone: "backup-eu", make_default: true });
  assert.deepEqual(plain(context.__settings.bunny.map((z) => z.id)), ["backup-eu", "media-prod"]);

  const promotedHtml = byId("bunny").outerHTML;
  assert.ok(promotedHtml.indexOf('data-zone="backup-eu"') < promotedHtml.indexOf('data-zone="media-prod"'));
  assert.match(promotedHtml, /data-action="bunny-make-default" data-zone="media-prod">Make default/);
  assert.doesNotMatch(promotedHtml, /data-action="bunny-make-default" data-zone="backup-eu"/);
});

test("editing and clearing Pull URL calls update_bunny without requiring a password", async () => {
  const { context, calls, byId } = load({
    zones: [MEDIA_ZONE],
    reply: (call) => [{ ...MEDIA_ZONE, pull_url: call.pull_url || undefined }],
  });

  context.__actions["bunny-edit-pull"]({ dataset: { zone: "media-prod" } });
  assert.match(byId("bunny").outerHTML, /id="bunny-edit-pull-input"[^>]*value="https:\/\/media\.b-cdn\.net"/);
  assert.equal(byId("bunny-edit-pull-input").focused, true);

  context.__actions["bunny-cancel-pull"]();
  assert.doesNotMatch(byId("bunny").outerHTML, /id="bunny-edit-pull-input"/);
  assert.deepEqual(plain(calls), []);

  context.__actions["bunny-edit-pull"]({ dataset: { zone: "media-prod" } });
  byId("bunny-edit-pull-input").value = "https://cdn2.b-cdn.net";
  await context.__actions["bunny-save-pull"]({ dataset: { zone: "media-prod" } });

  assert.deepEqual(plain(calls[0]), { cmd: "update_bunny", zone: "media-prod", pull_url: "https://cdn2.b-cdn.net" });
  assert.equal(context.__settings.bunny[0].pull_url, "https://cdn2.b-cdn.net");
  assert.match(byId("bunny").outerHTML, /<code>https:\/\/cdn2\.b-cdn\.net<\/code>/);

  context.__actions["bunny-edit-pull"]({ dataset: { zone: "media-prod" } });
  byId("bunny-edit-pull-input").value = "   ";
  await context.__actions["bunny-save-pull"]({ dataset: { zone: "media-prod" } });

  assert.deepEqual(plain(calls[1]), { cmd: "update_bunny", zone: "media-prod", pull_url: "" });
  assert.equal(context.__settings.bunny[0].pull_url, undefined);
  assert.match(byId("bunny").outerHTML, /Private \(no Pull Zone URL\)/);
});

test("Disconnect takes two clicks and removes the zone from settings.bunny", async () => {
  const { context, calls, byId } = load({ zones: [MEDIA_ZONE, BACKUP_ZONE], reply: () => null });
  const button = { dataset: { zone: "media-prod" }, textContent: "Disconnect" };

  await context.__actions["disconnect-bunny"](button);
  assert.deepEqual(plain(calls), []);
  assert.equal(button.textContent, "Click again to disconnect");

  await context.__actions["disconnect-bunny"](button);
  assert.deepEqual(plain(calls), [{ cmd: "disconnect_bunny", zone: "media-prod" }]);
  assert.deepEqual(plain(context.__settings.bunny), [BACKUP_ZONE]);
  assert.match(byId("bunny").outerHTML, /<span class="badge" data-on="true">1 connected<\/span>/);
});

test("agent approval flow prefills connect_bunny and submits entered key through decide_confirmation", async () => {
  const { context, calls, told, byId } = load({
    withSurface: true,
    reply: async () => ({ decision: "approved", outcome: "done", result: MEDIA_ZONE }),
  });

  assert.equal(context.agentWords("connect_bunny"), "Connect Bunny Storage");
  assert.equal(context.agentWords("update_bunny"), "Update Bunny Storage");
  assert.equal(context.agentWords("disconnect_bunny"), "Disconnect Bunny Storage");

  const confirmation = {
    id: "c-bunny-1",
    at: 1794249424,
    machine: "this-mac",
    machine_name: "MacBook",
    tab: "tab-9",
    title: "Set up media storage",
    role: "worker",
    action: "connect_bunny",
    about: "Connects a Bunny Storage zone.",
    args: { zone: "media-prod", region: "br", pull_url: "https://media.b-cdn.net" },
    request_id: "r-bunny-1",
  };
  context.onAgentConfirmations([confirmation]);
  await context.approveAgentConfirmation("c-bunny-1");

  assert.equal(context.__page(), "integrations");
  assert.equal(byId("bunny-key").focused, true);
  const pageHtml = byId("settings-page").innerHTML;
  assert.match(pageHtml, /id="agent-asking"[^>]*>Asked by “Set up media storage” on MacBook\. Entering the access key here approves it\./);
  assert.match(pageHtml, /id="bunny-zone"[^>]*value="media-prod"/);
  assert.match(pageHtml, /<option value="br" selected>São Paulo \(BR\)<\/option>/);
  assert.match(pageHtml, /id="bunny-pull-url"[^>]*value="https:\/\/media\.b-cdn\.net"/);

  byId("bunny-zone").value = "media-prod";
  byId("bunny-region").value = "br";
  byId("bunny-pull-url").value = "https://media.b-cdn.net";
  byId("bunny-key").value = "secret-from-user-4a9c";
  await context.__actions["connect-bunny"]();

  assert.deepEqual(plain(calls), [
    { cmd: "decide_confirmation", id: "c-bunny-1", approve: true, entered: { key: "secret-from-user-4a9c" } },
  ]);
  assert.deepEqual(plain(context.__settings.bunny), [MEDIA_ZONE]);
  assert.deepEqual(told, ["Approved connect_bunny: done"]);
});

test("agent approval flow matches when connect_bunny omits pull_url", async () => {
  const { context, calls, byId } = load({
    withSurface: true,
    reply: async () => ({ decision: "approved", outcome: "done", result: BACKUP_ZONE }),
  });

  context.onAgentConfirmations([
    {
      id: "c-bunny-2",
      at: 1794249424,
      machine: "this-mac",
      machine_name: "MacBook",
      tab: "tab-10",
      title: "Connect private backup zone",
      role: "worker",
      action: "connect_bunny",
      about: "Connects a Bunny Storage zone.",
      args: { zone: "backup-eu", region: "de" },
      request_id: "r-bunny-2",
    },
  ]);
  await context.approveAgentConfirmation("c-bunny-2");

  byId("bunny-zone").value = "backup-eu";
  byId("bunny-region").value = "de";
  byId("bunny-pull-url").value = "";
  byId("bunny-key").value = "private-zone-pass-8f12";
  await context.__actions["connect-bunny"]();

  assert.deepEqual(plain(calls), [
    { cmd: "decide_confirmation", id: "c-bunny-2", approve: true, entered: { key: "private-zone-pass-8f12" } },
  ]);
  assert.deepEqual(plain(context.__settings.bunny), [BACKUP_ZONE]);
});

function editing(context, step = null) {
  const trigger = { id: "trigger-1", name: "Trigger", position: [0, 0], type: "trigger", watch: { kind: "called" } };
  const draft = { id: "w1", name: "Publish reels", repo: "", folder: "", model: "", effort: "", permissionMode: "", columns: {}, graph: { nodes: step ? [trigger, step] : [trigger], edges: [] } };
  let refreshed = 0;
  context.__setView({ name: "edit", draft, open: step?.id ?? null, graphPick: null });
  context.redraw = () => {};
  context.refresh = () => {
    refreshed += 1;
  };
  return { draft, refreshed: () => refreshed };
}

test("graph newNode, ports, PICKER_TYPES and validate handle bunny-storage", () => {
  PinnedGraph.resetIds(0);
  const trigger = { id: "trigger-1", name: "T", position: [0, 0], type: "trigger", watch: { kind: "called" } };
  const graph = { nodes: [trigger], edges: [] };
  const node = PinnedGraph.newNode("bunny-storage", graph, "trigger-1");
  assert.deepEqual(node, {
    id: "bunny-storage-1",
    name: "Bunny Storage",
    position: [0, 0],
    type: "bunny-storage",
    zone: "",
    prefix: "",
    mode: "read_write",
  });
  assert.deepEqual(PinnedGraph.ports(node), [{ id: PinnedGraph.OUT, label: "" }]);
  assert.equal(PinnedGraph.PICKER_TYPES[PinnedGraph.PICKER_TYPES.indexOf("convex-data") + 1], "bunny-storage");

  const second = PinnedGraph.newNode("bunny-storage", { nodes: [trigger, node], edges: [] }, "trigger-1");
  assert.equal(second.name, "Bunny Storage 2");
  assert.equal(PinnedGraph.validate({ nodes: [trigger, node], edges: [] }, () => true), null);
  assert.match(PinnedGraph.validate({ nodes: [trigger, node, second], edges: [] }, () => true), /Only one Bunny Storage step/);
});

test("workflow add-step menu offers Bunny Storage, summaries and issues reflect config, and panel edits draft live", () => {
  const { context, fire } = load({ zones: [MEDIA_ZONE, BACKUP_ZONE] });
  const { draft } = editing(context);
  context.__setView({ name: "edit", draft, open: null, graphPick: { mode: "append", from: "trigger-1", port: "out", x: 0, y: 0 } });
  const pickerHtml = context.graphPickerHtml(draft, { x: 0, y: 0 }, 800);
  assert.match(pickerHtml, /data-type="bunny-storage"><span class="icon" data-tone="bunny" data-logo="bunny" title="Bunny: Bunny Storage"><svg viewBox="0 0 24 24">/);
  assert.match(pickerHtml, /<b>Bunny Storage<\/b><small>Pins this workflow&#39;s Bunny storage zone, folder prefix and permissions\.<\/small>/);

  const node = { id: "bunny-storage-1", name: "Bunny Storage", position: [230, 0], type: "bunny-storage", zone: "", prefix: "uploads/", mode: "read_write" };
  const summary = (n) => context.graphNodeSummary(n, editing(context, n).draft);
  const issues = (n) => plain(context.graphNodeIssues(n, editing(context, n).draft));

  assert.equal(summary(node), "Default zone · uploads/ · read/write");
  assert.deepEqual(issues(node), []);
  assert.equal(summary({ ...node, zone: "media-prod", prefix: "", mode: "full" }), "media-prod · full");
  assert.equal(summary({ ...node, zone: "", prefix: "", mode: "read_only" }), "Default zone · read only");
  assert.equal(summary({ ...node, mode: "off" }), "Disabled");
  assert.deepEqual(issues({ ...node, mode: "off", zone: "gone-zone" }), []);
  assert.equal(summary({ ...node, zone: "gone-zone" }), "Missing zone");
  assert.deepEqual(issues({ ...node, zone: "gone-zone" }), ["gone-zone is no longer connected. Choose another zone."]);
  assert.equal(summary({ ...node, zone: null, prefix: null }), "Choose a zone");
  assert.deepEqual(issues({ ...node, zone: null, prefix: null }), [
    "Choose the Bunny Storage zone for this step.",
    "Enter the folder prefix for this step.",
  ]);
  assert.deepEqual(issues({ ...node, zone: null, prefix: null, mode: "off" }), []);
  const savedStep = (step) => {
    const { draft } = editing(context, step);
    draft.trigger = { kind: "called" };
    return plain(context.tidy(draft).graph.nodes[1]);
  };
  assert.deepEqual(savedStep({ ...node, zone: null, prefix: null, mode: "off" }), { ...node, zone: "", prefix: "", mode: "off" });
  assert.deepEqual(savedStep(node), node);
  assert.match(
    context.graphNodePanel(editing(context, { ...node, zone: null, prefix: null }).draft),
    /<option value="__bunny_unset__" selected>Choose a storage zone…<\/option>/,
  );
  assert.deepEqual(issues({ ...node, prefix: "../escape" }), ["Prefix cannot contain `..`."]);
  assert.deepEqual(issues({ ...node, prefix: "a//b" }), ["Prefix cannot contain empty segments (`//`)."]);

  const editState = editing(context, node);
  const panelHtml = context.graphNodePanel(editState.draft);
  assert.match(panelHtml, /<select id="bunny-step-zone"><option value="" selected>Account default \(media-prod\)<\/option><option value="media-prod">media-prod \(BR\)<\/option><option value="backup-eu">backup-eu \(DE\)<\/option><\/select>/);
  assert.match(panelHtml, /<input id="bunny-step-prefix" type="text" value="uploads\/"/);
  assert.match(panelHtml, /<select id="bunny-step-mode">.*<option value="read_write" selected>Upload, download &#38; list<\/option>/);

  fire("change", { id: "bunny-step-zone", value: "backup-eu" });
  fire("input", { id: "bunny-step-prefix", value: "workflows/reels/" });
  fire("change", { id: "bunny-step-mode", value: "full" });
  assert.equal(node.zone, "backup-eu");
  assert.equal(node.prefix, "workflows/reels/");
  assert.equal(node.mode, "full");
  assert.equal(editState.refreshed(), 3);

  context.__settings.bunny = [];
  assert.equal(summary({ ...node, zone: "", mode: "read_write" }), "Connect Bunny Storage");
  assert.deepEqual(issues({ ...node, zone: "", mode: "read_write" }), ["Connect Bunny Storage under Connectors."]);
  assert.deepEqual(issues({ ...node, zone: "", prefix: "", mode: "off" }), []);
  assert.match(context.graphNodePanel(editing(context, { ...node, zone: "" }).draft), /data-action="bunny-open-card">Connect Bunny Storage/);
});

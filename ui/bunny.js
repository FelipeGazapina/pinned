/** The Bunny.net Edge Storage connector: its card on the Connectors page and the Bunny Storage
 * workflow step. The hub (or local desktop storage when signed out) keeps each zone's access key;
 * the card only sends what is typed into `#bunny-key`, and every other view shows the key's hint. */

const BUNNY_DASHBOARD = "https://dash.bunny.net/storage";
const BUNNY_REGIONS = [
  ["de", "Frankfurt (DE)"],
  ["uk", "London (UK)"],
  ["ny", "New York (US)"],
  ["la", "Los Angeles (US)"],
  ["sg", "Singapore (SG)"],
  ["se", "Stockholm (SE)"],
  ["br", "São Paulo (BR)"],
  ["jh", "Johannesburg (ZA)"],
  ["syd", "Sydney (AU)"],
];
const BUNNY_MODES = [
  ["read_write", "Upload, download & list"],
  ["full", "Full (incl. delete)"],
  ["read_only", "Read only"],
  ["off", "Disabled for this workflow"],
];
LOGOS.bunny = `<svg viewBox="0 0 24 24"><path fill-rule="evenodd" d="M9.2 2.2c-1.2 0-2 1.2-1.8 3l.6 4.1A6 6 0 0 0 5 14.5C5 18 7.9 21 12 21s7-3 7-6.5a6 6 0 0 0-3-5.2l.6-4.1c.2-1.8-.6-3-1.8-3-1.1 0-1.9 1.1-2.1 2.9l-.3 2.5a7 7 0 0 0-.8 0l-.3-2.5C11.1 3.3 10.3 2.2 9.2 2.2ZM10 13.5a1.2 1.2 0 1 0 0 2.4 1.2 1.2 0 1 0 0-2.4Zm4 0a1.2 1.2 0 1 0 0 2.4 1.2 1.2 0 1 0 0-2.4Z"/></svg>`;

const bunnyUi = { editingPull: null };

const bunnyZones = () => settings.bunny ?? [];
const bunnyRegionLabel = (code) => BUNNY_REGIONS.find(([c]) => c === code)?.[1] ?? String(code ?? "").toUpperCase();
const bunnyModeShort = (mode) => ({ read_write: "read/write", full: "full", read_only: "read only", off: "Disabled" })[mode] ?? "read/write";

function bunnyPrefixIssue(raw) {
  const text = String(raw ?? "").trim();
  if (!text) return null;
  if (/[\\?#\x00-\x1f\x7f]/.test(text)) return "Prefix cannot contain \\, ?, #, or control characters.";
  if (text.includes("//")) return "Prefix cannot contain empty segments (`//`).";
  const trimmed = text.replace(/^\/+/, "").replace(/\/+$/, "");
  if (!trimmed) return null;
  for (const segment of trimmed.split("/")) {
    if (!segment || segment === "." || segment === "..") return `Prefix cannot contain \`${segment || "/"}\`.`;
  }
  return null;
}

function bunnyCardHtml() {
  const list = bunnyZones();
  return `<div class="card" id="bunny">
      <div class="card-head"><span class="logo" data-tone="bunny" data-logo="bunny">${LOGOS.bunny}</span><div><b>Bunny Storage</b><div class="hint">Videos, images and files your agents and workflows can store</div></div>
        <span class="badge" data-on="${list.length > 0}">${list.length ? `${list.length} connected` : "Not connected"}</span></div>
      ${list.length ? `<ul class="agent-list bunny-list">${list.map(bunnyRowHtml).join("")}</ul>` : ""}
      ${bunnyFormHtml()}
    </div>`;
}

function bunnyRowHtml(z, index) {
  const editing = bunnyUi.editingPull === z.id;
  const pullHtml = editing
    ? `<div class="row bunny-pull-edit">
        <input id="bunny-edit-pull-input" type="url" value="${esc(z.pull_url ?? "")}" placeholder="https://media.b-cdn.net (leave blank to clear)" autocomplete="off" spellcheck="false" aria-label="Pull Zone URL">
        <button type="button" class="primary" data-action="bunny-save-pull" data-zone="${esc(z.id)}">Save</button>
        <button type="button" class="secondary" data-action="bunny-cancel-pull">Cancel</button>
      </div>`
    : `<div class="bunny-pull">${z.pull_url ? `<code>${esc(z.pull_url)}</code>` : `<span class="hint">Private (no Pull Zone URL)</span>`}</div>`;
  return `<li class="agent-row bunny-row" data-zone="${esc(z.id)}">
      <div>
        <div class="bunny-meta">
          <b>${esc(z.id)}</b>
          <span class="badge bunny-region" title="${esc(bunnyRegionLabel(z.region))}">${esc(String(z.region ?? "").toUpperCase())}</span>
          ${index === 0 ? `<span class="badge" data-on="true">Default</span>` : ""}
          <span class="hint key-hint">key ${esc(z.key_hint)}</span>
        </div>
        ${pullHtml}
      </div>
      <div class="bunny-actions">
        ${editing ? "" : `<button type="button" class="secondary" data-action="bunny-edit-pull" data-zone="${esc(z.id)}">Edit Pull URL</button>`}
        ${index > 0 ? `<button type="button" class="secondary" data-action="bunny-make-default" data-zone="${esc(z.id)}">Make default</button>` : ""}
        <button type="button" class="secondary" data-action="disconnect-bunny" data-zone="${esc(z.id)}">Disconnect</button>
      </div>
    </li>`;
}

function bunnyFormHtml() {
  const asking = agentAsking("connect_bunny");
  const zone = asking?.args?.zone ?? "";
  const askedRegion = asking?.args?.region;
  const region = BUNNY_REGIONS.some(([code]) => code === askedRegion) ? askedRegion : "de";
  const pullUrl = asking?.args?.pull_url ?? "";
  return `${agentAskingHtml("connect_bunny")}<ol class="steps">
      <li>Open your Storage Zone in Bunny and copy its read/write <b>Password</b> from <i>FTP &amp; API Access</i> (not your Account API Key).
        <button type="button" class="secondary" data-action="open-bunny-dashboard">Open Bunny ↗</button></li>
      <li>Enter the Storage Zone name, region, password, and optional Pull Zone URL.
        <div class="row bunny-fields">
          <input id="bunny-zone" type="text" value="${esc(zone)}" placeholder="Storage Zone name, as media-prod" autocomplete="off" spellcheck="false" aria-label="Storage Zone name">
          <select id="bunny-region" aria-label="Region">${options(BUNNY_REGIONS.map(([code]) => code), bunnyRegionLabel, region)}</select>
        </div>
        <div class="row">
          <input id="bunny-key" type="password" placeholder="Storage Zone password" autocomplete="off" spellcheck="false" aria-label="Storage Zone password">
        </div>
        <div class="row">
          <input id="bunny-pull-url" type="url" value="${esc(pullUrl)}" placeholder="https://media.b-cdn.net (optional)" autocomplete="off" spellcheck="false" aria-label="Pull Zone URL">
          <button type="button" class="primary" data-action="connect-bunny">Connect</button>
        </div></li>
    </ol>
    <p class="error" id="bunny-error"></p>`;
}

function bunnyRedrawCard() {
  const card = document.getElementById("bunny");
  if (card) card.outerHTML = bunnyCardHtml();
}

function bunnyError(e) {
  const line = document.getElementById("bunny-error");
  if (line) line.textContent = String(e?.message ?? e);
}

function bunnyKeep(saved) {
  const list = bunnyZones();
  const at = list.findIndex((z) => z.id === saved.id);
  settings.bunny = at < 0 ? [...list, saved] : list.map((z, i) => (i === at ? saved : z));
  bunnyRedrawCard();
}

async function bunnyOpenCard() {
  await openSettings("integrations");
  document.getElementById("bunny")?.scrollIntoView({ block: "center" });
  document.getElementById("bunny-zone")?.focus();
}

Object.assign(actions, {
  "open-bunny-dashboard": () => (TAURI ? invoke("open_url", { url: BUNNY_DASHBOARD }) : window.open(BUNNY_DASHBOARD, "_blank", "noopener")),
  async "connect-bunny"() {
    const zone = document.getElementById("bunny-zone").value.trim();
    const region = document.getElementById("bunny-region").value;
    const key = document.getElementById("bunny-key").value.trim();
    const pullUrl = document.getElementById("bunny-pull-url").value.trim();
    const missing = [
      [!zone, "bunny-zone", "Enter the Storage Zone name."],
      [!key, "bunny-key", "Paste the Storage Zone password."],
    ].find(([empty]) => empty);
    if (missing) {
      bunnyError(missing[2]);
      return document.getElementById(missing[1])?.focus();
    }
    const asking = agentAsking("connect_bunny");
    const args = { zone, region, key };
    if (pullUrl) args.pull_url = pullUrl;
    // Match an explicit null or empty pull_url in an agent confirmation so agentApproval's `same` check passes.
    else if (asking && (asking.args?.pull_url === null || asking.args?.pull_url === "")) args.pull_url = asking.args.pull_url;
    try {
      const saved = await connectorCall("connect_bunny", args);
      bunnyUi.editingPull = null;
      bunnyKeep(saved);
    } catch (e) {
      bunnyError(e);
    }
  },
  async "bunny-make-default"(button) {
    const { zone } = button.dataset;
    try {
      settings.bunny = await connectorCall("update_bunny", { zone, make_default: true });
      bunnyRedrawCard();
    } catch (e) {
      bunnyError(e);
    }
  },
  "bunny-edit-pull"(button) {
    bunnyUi.editingPull = button.dataset.zone;
    bunnyRedrawCard();
    document.getElementById("bunny-edit-pull-input")?.focus();
  },
  "bunny-cancel-pull"() {
    bunnyUi.editingPull = null;
    bunnyRedrawCard();
  },
  async "bunny-save-pull"(button) {
    const { zone } = button.dataset;
    const pull_url = (document.getElementById("bunny-edit-pull-input")?.value ?? "").trim();
    try {
      settings.bunny = await connectorCall("update_bunny", { zone, pull_url });
      bunnyUi.editingPull = null;
      bunnyRedrawCard();
    } catch (e) {
      bunnyError(e);
    }
  },
  async "disconnect-bunny"(button) {
    if (!armed(button, "Click again to disconnect")) return;
    const { zone } = button.dataset;
    try {
      await connectorCall("disconnect_bunny", { zone });
      settings.bunny = bunnyZones().filter((z) => z.id !== zone);
      if (bunnyUi.editingPull === zone) bunnyUi.editingPull = null;
      bunnyRedrawCard();
    } catch (e) {
      bunnyError(e);
    }
  },
  "bunny-open-card": () => bunnyOpenCard(),
});

const BUNNY_STEP = {
  tone: "bunny",
  icon: "⬡",
  app: "Bunny",
  title: "Bunny Storage",
  about: "Pins this workflow's Bunny storage zone, folder prefix and permissions.",
};

function bunnyStepSummary(node) {
  const mode = node.mode || "read_write";
  if (mode === "off") return "Disabled";
  const zones = bunnyZones();
  if (!zones.length) return "Connect Bunny Storage";
  if (node.zone === null) return "Choose a zone";
  const zone = (node.zone ?? "").trim();
  if (zone && !zones.some((z) => z.id === zone)) return "Missing zone";
  const prefix = node.prefix === null ? "choose folder" : (node.prefix ?? "").trim();
  return [zone || "Default zone", prefix, bunnyModeShort(mode)].filter(Boolean).join(" · ");
}

function bunnyStepIssues(node) {
  const mode = node.mode || "read_write";
  const issues = [];
  const prefixErr = bunnyPrefixIssue(node.prefix);
  if (prefixErr) issues.push(prefixErr);
  if (mode === "off") return issues;
  const zones = bunnyZones();
  if (!zones.length) issues.push("Connect Bunny Storage under Connectors.");
  if (node.zone === null) {
    issues.push("Choose the Bunny Storage zone for this step.");
  } else {
    const zone = (node.zone ?? "").trim();
    if (zones.length && zone && !zones.some((z) => z.id === zone)) {
      issues.push(`${zone} is no longer connected. Choose another zone.`);
    }
  }
  if (node.prefix === null) {
    issues.push("Enter the folder prefix for this step.");
  }
  return issues;
}

const BUNNY_UNSET_ZONE = "__bunny_unset__";
const BUNNY_PREFIX_HINT = "workflows/reels/ (empty = zone root)";
const bunnyOpenNode = () => view.draft?.graph?.nodes?.find((n) => n.id === view.open && graphNodeKind(n) === "bunny-storage") ?? null;

function bunnyStepPanel(node) {
  const zones = bunnyZones();
  const unsetZone = node.zone === null;
  const zone = unsetZone ? BUNNY_UNSET_ZONE : (node.zone ?? "").trim();
  const mode = node.mode || "read_write";
  const ids = [...(unsetZone ? [BUNNY_UNSET_ZONE] : []), "", ...zones.map((z) => z.id)];
  if (!unsetZone && zone && !ids.includes(zone)) ids.push(zone);
  const defaultId = zones[0]?.id;
  const zoneLabel = (id) => {
    if (id === BUNNY_UNSET_ZONE) return "Choose a storage zone…";
    if (!id) return defaultId ? `Account default (${defaultId})` : "Account default";
    const found = zones.find((z) => z.id === id);
    return found ? `${found.id} (${String(found.region ?? "").toUpperCase()})` : `${id} (disconnected)`;
  };
  const connectBanner = !zones.length
    ? `<p class="hint">No Bunny Storage zone is connected yet. Connect one under Connectors, or disable Bunny Storage for this workflow.</p>
       <div class="actions start"><button type="button" class="secondary" data-action="bunny-open-card">Connect Bunny Storage</button></div>`
    : "";
  const prefixPlaceholder = node.prefix === null ? "Type a folder, or / for the whole zone" : BUNNY_PREFIX_HINT;
  return `${connectBanner}<label>Storage Zone <select id="bunny-step-zone">${options(ids, zoneLabel, zone)}</select></label>
    <label>Folder prefix <input id="bunny-step-prefix" type="text" value="${esc(node.prefix ?? "")}" placeholder="${esc(prefixPlaceholder)}" autocomplete="off" spellcheck="false"></label>
    <p class="hint">Limits uploads, downloads, listings and deletes to this folder inside the zone.</p>
    <label>Access <select id="bunny-step-mode">${options(BUNNY_MODES.map(([m]) => m), (m) => BUNNY_MODES.find(([k]) => k === m)?.[1] ?? m, mode)}</select></label>`;
}

settingsPage.addEventListener("change", (e) => {
  if (e.target.id !== "bunny-step-zone" && e.target.id !== "bunny-step-mode") return;
  const node = bunnyOpenNode();
  if (!node) return;
  if (e.target.id === "bunny-step-zone") node.zone = e.target.value === BUNNY_UNSET_ZONE ? null : e.target.value;
  if (e.target.id === "bunny-step-mode") node.mode = e.target.value;
  refresh();
});

settingsPage.addEventListener("input", (e) => {
  if (e.target.id !== "bunny-step-prefix") return;
  const node = bunnyOpenNode();
  if (!node) return;
  if (node.prefix === null && !e.target.value.trim()) return;
  node.prefix = e.target.value;
  e.target.placeholder = BUNNY_PREFIX_HINT;
  refresh();
});

settingsPage.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && e.target.id === "bunny-pull-url") runAction("connect-bunny");
  if (e.target.id === "bunny-edit-pull-input" && bunnyUi.editingPull) {
    if (e.key === "Enter") runAction("bunny-save-pull", { dataset: { zone: bunnyUi.editingPull } });
    if (e.key === "Escape") runAction("bunny-cancel-pull");
  }
});

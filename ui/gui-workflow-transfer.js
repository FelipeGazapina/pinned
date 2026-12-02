/** Shared portable workflow export download and import modal for Personal and Team workspaces. */

const WF_TRIGGER_LABELS = {
  manual: "Manual (Run now)",
  called: "Called by another workflow",
  schedule: "Scheduled (cron)",
  "linear-label": "Linear label",
  "linear-status": "Linear status",
  "linear-assigned": "Linear assigned",
  "slack-mention": "Slack @mention",
  "slack-message": "Slack message",
  observability: "PostHog errors",
};

const wfTransferApi = () => globalThis.PinnedWorkflowTransfer;
const wfTransferEsc = (v) =>
  typeof esc === "function" ? esc(v) : String(v ?? "").replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

let wfTransferState = null;
let wfTransferObserver = null;

function wfTransferCleanup() {
  if (!wfTransferState) return;
  const s = wfTransferState;
  wfTransferState = null;
  s.closed = true;
  if (typeof s.unlisten === "function") {
    try {
      s.unlisten();
    } catch {}
    s.unlisten = null;
  }
}

function wfTransferWatchDialog() {
  if (wfTransferObserver || typeof MutationObserver !== "function" || typeof shellDialog === "undefined" || !shellDialog) return;
  wfTransferObserver = new MutationObserver(() => {
    if (!wfTransferState || shellDialog.querySelector(".wf-import")) return;
    wfTransferCleanup();
  });
  wfTransferObserver.observe(shellDialog, { childList: true });
}

function downloadWorkflowExport(connector, bot = null) {
  const api = wfTransferApi();
  if (!api) return;
  const json = api.formatWorkflowExport(connector, bot);
  const fileName = api.workflowFileName(connector?.name || bot?.name || "");
  const blob = new Blob([json], { type: "application/json" });
  if (typeof TAURI !== "undefined" && TAURI && typeof saveCapture === "function") {
    return saveCapture(fileName, blob, "Workflow");
  }
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = fileName;
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function wfTransferTriggerSummary(trigger) {
  const kind = trigger?.kind ?? "manual";
  const base = WF_TRIGGER_LABELS[kind] ?? kind;
  if (kind === "schedule" && trigger?.schedule?.expr) {
    return `${base}: ${trigger.schedule.expr}${trigger.tz ? ` (${trigger.tz})` : ""}`;
  }
  return base;
}

function wfTransferPreviewHtml(parsed) {
  if (!parsed) return "";
  const nodes = parsed.graph?.nodes ?? [];
  const stepCount = nodes.length ? `${nodes.length} ${nodes.length === 1 ? "node" : "nodes"}` : "Default steps";
  const modelText = `${parsed.model || "Default model"} · ${parsed.effort}`;
  const permissions = new Set([parsed.permissionMode, ...nodes.map((n) => n.permission)].filter(Boolean));
  const rows = [
    ["Name", parsed.name],
    ["Trigger", wfTransferTriggerSummary(parsed.trigger)],
    ["Structure", stepCount],
    ["Model", modelText],
    ["Permissions", [...permissions].map((mode) => PERMISSIONS[mode]).join(" · ")],
  ];
  if (parsed.bot) {
    const parts = [];
    if (parsed.bot.limits) parts.push(`up to ${parsed.bot.limits.minutes} min · $${parsed.bot.limits.usd}`);
    if (parsed.bot.once) parts.push("Runs once, then discarded");
    rows.push(["Bot settings", parts.length ? parts.join(" · ") : "Repeatable"]);
  }
  return `<div class="wf-import-preview" role="status">${rows
    .map(([k, v]) => `<div class="wf-import-row"><span class="wf-import-k">${wfTransferEsc(k)}</span><span class="wf-import-v">${wfTransferEsc(v)}</span></div>`)
    .join("")}</div>`;
}

function wfTransferValidate(s) {
  const api = wfTransferApi();
  if (!api) {
    s.parsed = null;
    s.error = "Workflow import is still loading.";
    return;
  }
  if (!s.json.trim()) {
    s.parsed = null;
    s.error = "";
    return;
  }
  try {
    s.parsed = api.parseWorkflowImport(s.json);
    s.error = "";
  } catch (err) {
    s.parsed = null;
    s.error = err?.message || "Invalid workflow file.";
  }
}

function wfTransferRender() {
  const s = wfTransferState;
  if (!s || typeof shellDialog === "undefined") return;
  const body = shellDialog.querySelector(".wf-import");
  if (!body) return;
  const nameEl = body.querySelector(".wf-import-file-name");
  if (nameEl) nameEl.textContent = s.fileName ?? "Drop a .workflow.json file here";
  const choose = body.querySelector("[data-wf-choose]");
  if (choose) {
    choose.disabled = s.reading;
    choose.textContent = s.reading ? "Reading…" : "Choose file";
  }
  const area = body.querySelector("#wf-import-json");
  if (area && area.value !== s.json) area.value = s.json;
  const preview = body.querySelector(".wf-import-preview-slot");
  if (preview) preview.innerHTML = wfTransferPreviewHtml(s.parsed);
  const errEl = body.querySelector(".wf-import-error");
  if (errEl) errEl.innerHTML = s.error ? `<p class="error" role="alert">${wfTransferEsc(s.error)}</p>` : "";
  const confirm = shellDialog.querySelector("[data-wf-import]");
  if (confirm) confirm.disabled = !s.parsed || s.reading;
}

async function wfTransferLoadFile(file) {
  const s = wfTransferState;
  const api = wfTransferApi();
  if (!s || !file || !api) return;
  if (file.size > api.MAX_WORKFLOW_FILE_BYTES) {
    s.parsed = null;
    s.error = "Workflow file is too large (limit 1 MB).";
    wfTransferRender();
    return;
  }
  const req = ++s.request;
  s.reading = true;
  s.error = "";
  wfTransferRender();
  try {
    const text = await file.text();
    if (s.closed || wfTransferState !== s || req !== s.request) return;
    s.json = text;
    s.fileName = file.name || "workflow.json";
    wfTransferValidate(s);
  } catch {
    if (s.closed || wfTransferState !== s || req !== s.request) return;
    s.parsed = null;
    s.error = "Could not read that file. Paste the JSON below instead.";
  }
  s.reading = false;
  wfTransferRender();
}

function wfTransferBindTauriDrop(s, body) {
  if (typeof TAURI === "undefined" || !TAURI?.webview?.getCurrentWebview) return;
  let webview;
  try {
    webview = TAURI.webview.getCurrentWebview();
  } catch {
    return;
  }
  if (!webview || typeof webview.onDragDropEvent !== "function") return;
  Promise.resolve(
    webview.onDragDropEvent(async ({ payload }) => {
      if (s.closed || wfTransferState !== s) return;
      const zone = body.querySelector(".wf-import-drop");
      if (!zone) return;
      const dpr = globalThis.devicePixelRatio || 1;
      const over =
        !payload?.position ||
        typeof document.elementFromPoint !== "function" ||
        document.elementFromPoint(payload.position.x / dpr, payload.position.y / dpr)?.closest(".wf-import-drop") === zone;
      zone.classList.toggle("over", over && payload?.type !== "drop" && payload?.type !== "leave");
      if (payload?.type !== "drop" || !over || !payload?.paths?.length) return;
      const path = payload.paths[0];
      try {
        const bytes = await invoke("read_dropped", { path });
        const name = String(path).split(/[\\/]/).pop() || "workflow.json";
        await wfTransferLoadFile(new File([bytes], name, { type: "application/json" }));
      } catch (err) {
        if (s.closed || wfTransferState !== s) return;
        s.parsed = null;
        s.error = String(err?.message ?? err ?? "Could not read dropped file.");
        wfTransferRender();
      }
    }),
  ).then((unlisten) => {
    if (typeof unlisten !== "function") return;
    if (s.closed || wfTransferState !== s) {
      try {
        unlisten();
      } catch {}
    } else {
      s.unlisten = unlisten;
    }
  }, () => {});
}

function openWorkflowImportDialog({ target = "personal", onImport } = {}) {
  wfTransferCleanup();
  wfTransferWatchDialog();
  const title = target === "team" ? "Import bot workflow" : "Import workflow";
  const subtitle = "Only basic workflow configuration is imported. Connector, account, repository, machine, and team settings are never imported.";
  const s = { target, onImport, json: "", fileName: null, parsed: null, error: "", reading: false, request: 0, unlisten: null, closed: false };
  wfTransferState = s;

  showDialog(`<div class="dialog-head"><h2>${wfTransferEsc(title)}</h2><p class="muted">${wfTransferEsc(subtitle)}</p></div>
    <div class="dialog-body wf-import">
      <div class="wf-import-drop">
        <div><b>Workflow JSON file</b><p class="muted wf-import-file-name"></p></div>
        <button type="button" class="secondary" data-wf-choose>Choose file</button>
        <input type="file" accept=".json,application/json" hidden>
      </div>
      <div class="wf-import-field">
        <label for="wf-import-json">Or paste workflow JSON</label>
        <textarea id="wf-import-json" rows="7" spellcheck="false" placeholder='{\n  "kind": "pinned-workflow",\n  "version": 1,\n  "name": "My workflow",\n  ...\n}'></textarea>
      </div>
      <div class="wf-import-preview-slot"></div>
      <div class="wf-import-error" aria-live="polite"></div>
    </div>
    <div class="dialog-foot">
      <span class="spacer"></span>
      <button type="button" class="secondary" data-wf-cancel>Cancel</button>
      <button type="button" class="primary" data-wf-import disabled>Import</button>
    </div>`);

  const body = shellDialog.querySelector(".wf-import");
  const foot = shellDialog.querySelector(".dialog-foot");
  const closeAll = () => {
    wfTransferCleanup();
    closeDialog();
  };
  shellDialog.querySelector(".close").onclick = shellDialog.querySelector(".backdrop").onclick = closeAll;

  body.addEventListener("change", (e) => {
    if (!e.target?.matches?.('input[type="file"]')) return;
    const file = e.target.files?.[0];
    e.target.value = "";
    if (file) wfTransferLoadFile(file);
  });
  body.addEventListener("input", (e) => {
    if (e.target?.id !== "wf-import-json") return;
    s.json = e.target.value;
    s.fileName = null;
    wfTransferValidate(s);
    wfTransferRender();
  });
  body.addEventListener("click", (e) => {
    if (e.target.closest?.("[data-wf-choose]")) body.querySelector('input[type="file"]')?.click();
  });
  const setOver = (on) => body.querySelector(".wf-import-drop")?.classList.toggle("over", on);
  body.addEventListener("dragenter", (e) => {
    if (!e.target.closest?.(".wf-import-drop")) return;
    e.preventDefault();
    setOver(true);
  });
  body.addEventListener("dragover", (e) => {
    if (!e.target.closest?.(".wf-import-drop")) return;
    e.preventDefault();
    setOver(true);
  });
  body.addEventListener("dragleave", (e) => {
    const zone = e.target.closest?.(".wf-import-drop");
    if (zone && !zone.contains(e.relatedTarget)) setOver(false);
  });
  body.addEventListener("drop", (e) => {
    if (!e.target.closest?.(".wf-import-drop")) return;
    e.preventDefault();
    setOver(false);
    const file = e.dataTransfer?.files?.[0];
    if (file) wfTransferLoadFile(file);
  });
  foot.addEventListener("click", (e) => {
    const btn = e.target.closest?.("button");
    if (!btn || btn.disabled) return;
    if (btn.hasAttribute("data-wf-cancel")) return closeAll();
    if (btn.hasAttribute("data-wf-import") && s.parsed) {
      const parsed = s.parsed;
      const cb = s.onImport;
      closeAll();
      cb?.(parsed);
    }
  });

  wfTransferBindTauriDrop(s, body);
  wfTransferRender();
  body.querySelector("#wf-import-json")?.focus?.();
}

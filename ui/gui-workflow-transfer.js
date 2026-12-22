/** Shared portable workflow export download and import modal for Personal and Team workspaces. */

const WF_TRIGGER_LABELS = {
  manual: "Manual (Run now)",
  called: "Called by another workflow",
  schedule: "Schedule",
  "linear-label": "Linear label",
  "linear-status": "Linear status",
  "linear-assigned": "Linear assigned",
  "slack-mention": "Slack @mention",
  "slack-message": "Slack message",
  observability: "PostHog errors",
  "github-issue": "GitHub issue",
  "github-pr": "GitHub pull request",
};
const WF_GITHUB_PR_EVENT_LABELS = {
  opened: "PR opened",
  "checks-passed": "all checks passed",
  "checks-failed": "checks failed",
  "changes-requested": "changes requested",
  approved: "approved",
  merged: "merged",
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

async function downloadWorkflowExport(connector, bot = null) {
  const api = wfTransferApi();
  if (!api) return;
  try {
    const json = api.formatWorkflowExport(connector, bot);
    const fileName = api.workflowFileName(connector?.name || bot?.name || "");
    const blob = new Blob([json], { type: "application/json" });
    if (typeof TAURI !== "undefined" && TAURI && typeof saveCapture === "function") {
      await saveCapture(fileName, blob, "Workflow");
      return;
    }
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = fileName;
    document.body.append(link);
    link.click();
    link.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  } catch (err) {
    flash(`Couldn't export: ${err?.message ?? err}`);
  }
}

function wfTransferTriggerSummary(trigger) {
  const kind = trigger?.kind ?? "manual";
  const base = WF_TRIGGER_LABELS[kind] ?? kind;
  if (kind === "schedule" && trigger?.schedule?.expr) {
    return `${base}: ${scheduleApi().describeCron(trigger.schedule.expr)}${zoneNote(trigger)}`;
  }
  if (kind === "github-pr" && trigger?.on) {
    return `${base}: ${WF_GITHUB_PR_EVENT_LABELS[trigger.on] ?? trigger.on}`;
  }
  return base;
}

function wfTransferPreviewHtml(parsed, target) {
  if (!parsed) return "";
  const nodes = parsed.graph?.nodes ?? [];
  const triggers = nodes.filter((n) => n.type === "trigger" && n.watch);
  const hasJoin = nodes.some((n) => n.type === "join");
  const triggerText =
    triggers.length > 1
      ? triggers.map((t) => wfTransferTriggerSummary(t.watch)).join(hasJoin ? " + " : " · ")
      : wfTransferTriggerSummary(parsed.trigger);
  const stepCount = nodes.length ? `${nodes.length} ${nodes.length === 1 ? "node" : "nodes"}` : "Default steps";
  const modelText = `${parsed.model || "Default model"} · ${parsed.effort}`;
  const permissions = new Set([parsed.permissionMode, ...nodes.map((n) => n.permission)].filter(Boolean));
  const rows = [
    ["Name", parsed.name],
    [triggers.length > 1 ? "Triggers" : "Trigger", triggerText],
    ["Structure", stepCount],
    ["Model", modelText],
    ["Permissions", [...permissions].map((mode) => PERMISSIONS[mode]).join(" · ")],
  ];
  if (parsed.bot) {
    const parts = [];
    if (parsed.bot.limits) parts.push(`up to ${parsed.bot.limits.minutes} min · $${parsed.bot.limits.usd}`);
    if (parsed.bot.once) parts.push("Runs once, then discarded");
    if (target === "team") rows.push(["Bot settings", parts.length ? parts.join(" · ") : "Repeatable"]);
    else if (parts.length) rows.push(["Not imported", `${parts.join(" · ")} (only bots have this)`]);
  }
  if (target === "team") {
    const isLinearChange = (kind) => kind === "linear-status" || kind === "linear-assigned";
    const byId = new Map(nodes.map((n) => [n.id, n]));
    const edges = parsed.graph?.edges ?? [];
    const hasLinearChangeJoin = nodes.some((n) => n.type === "join" && edges.some((e) => e.to === n.id && isLinearChange(byId.get(e.from)?.watch?.kind)));
    const triggerKinds = triggers.length ? triggers.map((t) => t.watch.kind) : [parsed.trigger?.kind];
    if (hasLinearChangeJoin) {
      rows.push(["Notice", "A team bot can't join on Linear status or assignee triggers yet; trigger will switch to manual."]);
    } else if (triggerKinds.some(isLinearChange)) {
      rows.push(["Notice", "Linear status and assignee triggers are not active on team workspaces yet; trigger will switch to manual."]);
    }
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
  if (preview) preview.innerHTML = wfTransferPreviewHtml(s.parsed, s.target);
  const errEl = body.querySelector(".wf-import-error");
  if (errEl) errEl.innerHTML = s.error ? `<p class="error" role="alert">${wfTransferEsc(s.error)}</p>` : "";
  const confirm = shellDialog.querySelector("[data-wf-import]");
  if (confirm) confirm.disabled = !s.parsed || s.reading;
}

/** Shows the file `open` answers in the dialog `s`, unless a later file or typing overtook it. */
async function wfTransferLoadFile(s, open) {
  const req = ++s.request;
  s.reading = true;
  s.error = "";
  wfTransferRender();
  let text = "";
  let file = null;
  let error = "";
  try {
    file = await open();
    if (file.size > wfTransferApi()?.MAX_WORKFLOW_FILE_BYTES) error = "Workflow file is too large (limit 1 MB).";
    else text = await file.text();
  } catch (err) {
    error = typeof err === "string" ? err : "Could not read that file. Paste the JSON below instead.";
  }
  if (req !== s.request) return;
  s.reading = false;
  if (error) {
    s.parsed = null;
    s.error = error;
  } else {
    s.json = text;
    s.fileName = file.name || "workflow.json";
    wfTransferValidate(s);
  }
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
      await wfTransferLoadFile(s, async () => new File([await invoke("read_dropped", { path })], String(path).split(/[\\/]/).pop(), { type: "application/json" }));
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
    if (file) wfTransferLoadFile(s, () => file);
  });
  body.addEventListener("input", (e) => {
    if (e.target?.id !== "wf-import-json") return;
    s.request += 1;
    s.reading = false;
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
    if (file) wfTransferLoadFile(s, () => file);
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

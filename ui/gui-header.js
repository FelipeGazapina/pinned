/** The chat header's own parts: the Captain or Worker chip, the time and cost (without the worker
 * count, which the thread's Workers block carries) with the thread's turns and tokens, a worker's Open
 * diff, the layout group's pressed states, and how the header folds as it narrows. */

const roleChipHtml = (tab) =>
  isOrchestrator(tab) && !isGlobalOrchestratorTab(tab) ? `<span class="role-chip">Captain</span>` : tab.view.role === "worker" ? `<span class="role-chip worker">Worker</span>` : "";

/** `statsLabel` without its trailing "N workers", which it adds last when the thread delegated. */
function headStatsLabel(tab) {
  const parts = statsLabel(tab).split(" · ").filter(Boolean);
  return (tab.view.work ? parts.slice(0, -1) : parts).join(" · ");
}
/** The thread's own turns and tokens, as `14 turns · 2.4M in · 52k out`, each left out while unknown. */
function headCountsLabel(tab) {
  const { turns, tokens_in, tokens_out } = tab.view;
  return [turns == null ? "" : `${turns} turn${turns === 1 ? "" : "s"}`, tokens_in == null ? "" : `${delegationTokens(tokens_in)} in`, tokens_out == null ? "" : `${delegationTokens(tokens_out)} out`].filter(Boolean).join(" · ");
}
/** The header's time and cost, then its turns and tokens. */
function headLongLabel(tab) {
  return [headStatsLabel(tab), headCountsLabel(tab)].filter(Boolean).join(" · ");
}
/** The header's time, cost and counts. A phone shows the cost only, so the cost comes twice and the style shows one. */
function headStatsHtml(tab) {
  const label = headLongLabel(tab);
  const work = tab.view.work;
  const title = work ? `Cost of this thread and the ${nWorkers(work.workers)} it started${work.unknown ? `. ${unknownTitle(work.unknown)}` : ""}` : "";
  return label ? `<span class="stats" data-head-stats="${esc(tab.key)}"${title ? ` title="${esc(title)}"` : ""}><span class="long">${esc(label)}</span><span class="usd">${esc(statsLabel(tab, true))}</span></span>` : "";
}
visibleInterval(() => {
  if (!guiOn()) return;
  for (const el of crumbEl.querySelectorAll("[data-head-stats]")) {
    const tab = tabByKey(el.dataset.headStats);
    if (!tab) continue;
    for (const [part, text] of [[".long", headLongLabel(tab)], [".usd", statsLabel(tab, true)]]) {
      const at = el.querySelector(part);
      if (at && at.textContent !== text) at.textContent = text;
    }
  }
  const detailsBtn = document.getElementById("toggle-details");
  if (detailsBtn && active) {
    const stats = headStatsLabel(active);
    const tip = stats ? `Thread details (⇧⌘B) · ${stats}` : "Thread details (⇧⌘B)";
    if (detailsBtn.title !== tip) detailsBtn.title = tip;
  }
  if (active && typeof detailsCard !== "undefined" && !detailsCard.hidden) renderDetails(active);
}, 1000);

/** The global orchestrator's header: its name, where it runs, and its Memory and Way of working.
 * The name keeps the title's menu. */
const ORCHESTRATOR_GLYPH = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="4" y="8" width="16" height="12" rx="2"></rect><path d="M12 8V4"></path><path d="M9 14v2"></path><path d="M15 14v2"></path></svg>`;
function orchestratorCrumbHtml(tab) {
  const name = projectName(tab);
  const host = globalHostMachine();
  const hostOnline = host ? machines.get(host)?.view.online === true : false;
  const where = host && (machines.size > 1 || !hostOnline) ? `Runs on ${machineName(host)} · ${hostOnline ? "all projects" : "offline"}` : "";
  const railBtn = typeof captainsRailClosed === "function" && captainsRailClosed() ? `<button type="button" data-orchestrator-rail>Captains</button>` : "";
  return `<span class="orchestrator-mark">${ORCHESTRATOR_GLYPH}</span><button type="button" class="title" aria-haspopup="menu" aria-label="Thread actions for ${esc(name)}" data-tip="${esc(name)}"><h2 class="text">${esc(name)}</h2>${icon("chevron-down", "chev")}</button>${where ? `<span class="orchestrator-where">${esc(where)}</span>` : ""}${headStatsHtml(tab)}<span class="orchestrator-actions">${railBtn}<button type="button" data-orchestrator-memory>Memory</button><button type="button" data-orchestrator-taste>Way of working</button></span>`;
}

crumbEl.addEventListener("click", (e) => {
  const parent = tabByKey(e.target.closest("[data-parent-thread]")?.dataset.parentThread);
  if (parent) activate(parent);
  if (e.target.closest("[data-orchestrator-rail]") && typeof toggleCaptainsRail === "function") toggleCaptainsRail(false);
  if (e.target.closest("[data-orchestrator-memory]") && active) addSurface(active, { id: "memory", kind: "memory" });
  if (e.target.closest("[data-orchestrator-taste]")) {
    tasteUi.scope = { kind: "captains" };
    openPage("taste");
  }
});

/** A worker's header opens its latest turn's diff, with that turn's line counts once its history is read. */
const openDiffButton = document.getElementById("open-diff");
function renderOpenDiff(tab) {
  const t = tab && threadOf(tab);
  openDiffButton.hidden = !t?.workspace || tab.view.role !== "worker";
  if (openDiffButton.hidden) return;
  const files = t.history?.at(-1)?.files;
  setHtml(openDiffButton, `<span class="label">Open diff</span>${files?.length ? `<span class="add">+${sum(files, "added")}</span><span class="del">-${sum(files, "removed")}</span>` : ""}`);
}
openDiffButton.onclick = () => {
  const tab = active;
  if (!tab) return;
  const turn = threadOf(tab).history?.at(-1);
  if (turn) setDiffState(tab, { scope: "turn", turn: turn.ended });
  openSurface("diff");
};
// The crumb is redrawn when the thread's history arrives, which brings the counts.
new MutationObserver(() => renderOpenDiff(active)).observe(crumbEl, { childList: true });

/** A layout button says whether its pane shows, in `aria-pressed` and its name. */
function setPressed(button, on) {
  const name = button.getAttribute("aria-label")?.replace(/, shown$/, "") ?? "";
  button.setAttribute("aria-pressed", String(on));
  button.setAttribute("aria-label", on ? `${name}, shown` : name);
}

/** Above phone width the header folds in steps while the crumb would lose its title: Open in drops
 * its label, then goes (Thread details and ⌘O keep it), with the scripts menu's chevron; then the
 * other labels drop; then the actions fold into the ⋯ menu; last, the crumb drops its chip and stats.
 * The title gives its room to the stats and the thread's counts first. While they still overrun the
 * crumb with the title at its narrowest the header folds on, up to the ⋯ menu, as long as folding
 * gives the crumb room (the global orchestrator's header has no actions to fold). Stats that overrun
 * it even then are cut short (data-cut). */
const HEAD_FOLDS = 5;
const CRUMB_ROOM = 200;
const chatHeadEl = document.getElementById("chat-head");
function crumbNeed() {
  const items = [...crumbEl.children].filter((el) => !el.classList.contains("parent"));
  const gap = parseFloat(getComputedStyle(crumbEl).columnGap) || 0;
  return items.reduce((n, el) => n + (el.classList.contains("title") ? el.querySelector(".text").scrollWidth + 18 : el.getBoundingClientRect().width), gap * (items.length - 1));
}
let fittingHead = false;
function fitHead() {
  if (fittingHead || narrow(768) || !chatHeadEl.offsetWidth) return;
  fittingHead = true;
  const endRender = globalThis.pinnedPerf?.startRender("fitHead");
  try {
    chatHeadEl.removeAttribute("data-cut");
    const need = Math.min(crumbNeed(), CRUMB_ROOM);
    let fold = 0;
    const foldTo = (step) => (chatHeadEl.dataset.fold = String((fold = step)));
    foldTo(0);
    while (fold < HEAD_FOLDS && crumbEl.clientWidth < need) foldTo(fold + 1);
    const overrun = () => crumbEl.scrollWidth > crumbEl.clientWidth;
    if (fold < HEAD_FOLDS - 1 && overrun()) {
      const [from, width] = [fold, crumbEl.clientWidth];
      foldTo(HEAD_FOLDS - 1);
      const roomier = crumbEl.clientWidth > width;
      foldTo(from);
      while (roomier && fold < HEAD_FOLDS - 1 && overrun()) foldTo(fold + 1);
    }
    chatHeadEl.toggleAttribute("data-cut", overrun());
  } finally {
    fittingHead = false;
    endRender?.();
  }
}
new ResizeObserver(fitHead).observe(chatHeadEl);
// Where the panel turns into an overlay the layout group moves into its tab row, and on a phone the
// drawer's tab row shows only beside a shell.
matchMedia("(max-width: 980px)").addEventListener("change", () => guiOn() && renderPanel());
matchMedia("(max-width: 768px)").addEventListener("change", () => guiOn() && renderDrawer());
new MutationObserver(fitHead).observe(chatHeadEl, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ["hidden"] });

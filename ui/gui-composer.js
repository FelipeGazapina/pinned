Object.assign(ICON_PATHS, {
  lock: `<rect width="18" height="11" x="3" y="11" rx="2" ry="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>`,
  "lock-open": `<rect width="18" height="11" x="3" y="11" rx="2" ry="2"/><path d="M7 11V7a5 5 0 0 1 9.9-1"/>`,
  "pen-line": `<path d="M13 21h8"/><path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/>`,
  "pencil-ruler": `<path d="M13 7 8.7 2.7a2.41 2.41 0 0 0-3.4 0L2.7 5.3a2.41 2.41 0 0 0 0 3.4L7 13"/><path d="m8 6 2-2"/><path d="m18 16 2-2"/><path d="m17 11 4.3 4.3c.94.94.94 2.46 0 3.4l-2.6 2.6c-.94.94-2.46.94-3.4 0L11 17"/><path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/><path d="m15 5 4 4"/>`,
  "loader-circle": `<path d="M21 12a9 9 0 1 1-6.219-8.56"/>`,
  file: `<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/>`,
  bookmark: `<path d="m19 21-7-4-7 4V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2v16z"/>`,
  "git-commit": `<circle cx="12" cy="12" r="3"/><line x1="3" x2="9" y1="12" y2="12"/><line x1="15" x2="21" y1="12" y2="12"/>`,
  "cloud-upload": `<path d="M12 13v8"/><path d="M4 14.899A7 7 0 1 1 15.71 8h1.79a4.5 4.5 0 0 1 2.5 8.242"/><path d="m8 17 4-4 4 4"/>`,
  "cloud-download": `<path d="M12 13v8l-4-4"/><path d="m12 21 4-4"/><path d="M4.393 15.269A7 7 0 1 1 15.71 8h1.79a4.5 4.5 0 0 1 2.436 8.284"/>`,
  star: `<path d="M11.525 2.295a.53.53 0 0 1 .95 0l2.31 4.679a2.123 2.123 0 0 0 1.595 1.16l5.166.756a.53.53 0 0 1 .294.904l-3.736 3.638a2.123 2.123 0 0 0-.611 1.878l.882 5.14a.53.53 0 0 1-.771.56l-4.618-2.428a2.122 2.122 0 0 0-1.973 0L6.396 21.01a.53.53 0 0 1-.77-.56l.881-5.139a2.122 2.122 0 0 0-.611-1.879L2.16 9.795a.53.53 0 0 1 .294-.906l5.165-.755a2.122 2.122 0 0 0 1.597-1.16z"/>`,
  "corner-up-right": `<path d="m15 14 5-5-5-5"/><path d="M4 20v-7a4 4 0 0 1 4-4h12"/>`,
  "chevron-left": `<path d="m15 18-6-6 6-6"/>`,
  "list-todo": `<path d="M13 5h8"/><path d="M13 12h8"/><path d="M13 19h8"/><path d="m3 17 2 2 4-4"/><rect x="3" y="4" width="6" height="6" rx="1"/>`,
  circle: `<circle cx="12" cy="12" r="10"/>`,
  "circle-dot": `<circle cx="12" cy="12" r="10"/><circle cx="12" cy="12" r="1"/>`,
  gauge: `<path d="m12 14 4-4"/><path d="M3.34 19a10 10 0 1 1 17.32 0"/>`,
  "folder-git-2": `<path d="M18 19a5 5 0 0 1-5-5v8"/><path d="M9 20H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H20a2 2 0 0 1 2 2v5"/><circle cx="13" cy="12" r="2"/><circle cx="20" cy="19" r="2"/>`,
});

document.body.insertAdjacentHTML("afterbegin", `<div id="file-icon-sprite" aria-hidden="true">${fileIcons.sprite}</div>`);
/** T3 Code's file-type icon for `path`, or a folder's. */
function fileTypeIcon(path, cls = "") {
  if (path.endsWith("/")) return icon("folder", cls);
  const { symbol, color } = fileIcons.of(path);
  return `<svg class="i ftype ${cls}" viewBox="0 0 16 16" style="color:${color}" aria-hidden="true"><use href="#${symbol}"/></svg>`;
}

const REASONING = { low: "Low", medium: "Medium", high: "High", xhigh: "Extra High", max: "Max", ultracode: "Ultracode", ultrathink: "Ultrathink" };
const ALL_REASONING = Object.keys(REASONING);
const NO_ULTRACODE = ALL_REASONING.filter((e) => e !== "ultracode");
/** Claude's current models for a machine whose pinned doesn't send its own list in `list_accounts`.
 * A newer machine sends every model, legacy ones too, from its Rust catalog. */
const CLAUDE_FALLBACK_MODELS = [
  { slug: "claude-fable-5-2", name: "Claude Fable 5.2", menu: "Fable", efforts: ALL_REASONING, context: 1e6 },
  { slug: "claude-opus-5-5", name: "Claude Opus 5.5", menu: "Opus", efforts: ALL_REASONING, fast: true, context: 1e6 },
  { slug: "claude-sonnet-5-5", name: "Claude Sonnet 5.5", menu: "Sonnet", efforts: NO_ULTRACODE, context: 1e6 },
  { slug: "claude-haiku-5-5", name: "Claude Haiku 5.5", menu: "Haiku", efforts: NO_ULTRACODE, context: 1e6, new: true },
];
/** The OpenCode Go gateway's models and context windows, as a fallback when the machine has
 * not sent its live list in `list_accounts` yet. The machine refreshes the live list from
 * `GET /inference/go/v1/models` in the background, so new gateway models show up without a
 * release. Every one is picked with `--model`, not Claude's own /model menu. */
const OPENCODE_GO_MODELS = [
  { slug: "deepseek-v4.1-flash", name: "DeepSeek V4.1 Flash 1017", provider: "opencode-go", legacy: true, efforts: ["low", "high", "max"], context: 1e6 },
  { slug: "deepseek-v4-pro", name: "DeepSeek V4 Pro", provider: "opencode-go", legacy: true, efforts: ["high", "max"], context: 1e6 },
  { slug: "glm-5.3", name: "GLM-5.3", provider: "opencode-go", legacy: true, efforts: ["low", "high", "max"], context: 1e6 },
  { slug: "grok-4.7", name: "Grok 4.7", provider: "opencode-go", legacy: true, efforts: ["low", "medium", "high", "xhigh"], context: 5e5 },
  { slug: "muse-spark-1.2-contributor", name: "Muse Spark 1.2 Contributor", provider: "opencode-go", legacy: true, efforts: ["low", "medium", "high", "xhigh"], context: 1048576 },
  { slug: "muse-spark-1.3-contributor", name: "Muse Spark 1.3 Contributor", provider: "opencode-go", legacy: true, efforts: ["low", "medium", "high", "xhigh"], context: 1048576 },
  { slug: "glm-5.3-flash", name: "GLM-5.3-Flash", provider: "opencode-go", legacy: true, efforts: ["low", "high", "max"], context: 1e6 },
  { slug: "gpt-5.6-luna", name: "GPT-5.6 Luna", provider: "opencode-go", legacy: true, efforts: ["low", "medium", "high", "xhigh", "max"], context: 1050000 },
  { slug: "gpt-6-luna", name: "GPT-6 Luna", provider: "opencode-go", legacy: true, efforts: ["low", "medium", "high", "xhigh", "max"], context: 1050000 },
  { slug: "claude-haiku-5-5", name: "Claude Haiku 5.5", provider: "opencode-go", legacy: true, efforts: ["low", "medium", "high", "xhigh", "max"], context: 1e6 },
  { slug: "hy3", name: "Hy3", provider: "opencode-go", legacy: true, efforts: ["low", "high"], context: 256000 },
  { slug: "hy4-preview", name: "Hy4 preview", provider: "opencode-go", legacy: true, efforts: ["high"], context: 1024000 },
  { slug: "kimi-k2.7-code", name: "Kimi K2.7 Code", provider: "opencode-go", legacy: true, efforts: [], context: 262144 },
  { slug: "kimi-k3", name: "Kimi K3", provider: "opencode-go", legacy: true, efforts: ["max"], context: 1048576 },
  { slug: "mimo-v2.6-flash", name: "MiMo-V2.6-Flash", provider: "opencode-go", legacy: true, efforts: [], context: 1048576 },
  { slug: "mimo-v2.6-pro", name: "MiMo-V2.6-Pro", provider: "opencode-go", legacy: true, efforts: [], context: 1048576 },
  { slug: "minimax-m3", name: "MiniMax-M3", provider: "opencode-go", legacy: true, efforts: [], context: 1e6 },
  { slug: "minimax-m3.1-flash", name: "MiniMax M3.1 Flash", provider: "opencode-go", legacy: true, efforts: ["low", "medium", "high", "xhigh", "max"], context: 1e6 },
  { slug: "longcat-2.0", name: "LongCat-2.0", provider: "opencode-go", legacy: true, efforts: [], context: 1e6 },
  { slug: "step-5-preview", name: "Step 5 Preview", provider: "opencode-go", legacy: true, efforts: ["low", "medium", "high"], context: 1e6 },
  { slug: "beam-free", name: "Beam Free", provider: "opencode-go", legacy: true, efforts: ["low", "medium", "high", "xhigh", "max"], context: 1048576, free: true },
  { slug: "qwen3.8-max", name: "Qwen3.8 Max", provider: "opencode-go", legacy: true, efforts: ["low", "medium", "xhigh"], context: 1e6 },
  { slug: "qwen3.8-flash", name: "Qwen3.8 Flash", provider: "opencode-go", legacy: true, efforts: ["low", "medium", "xhigh"], context: 1e6 },
  { slug: "qwen3.7-plus", name: "Qwen3.7 Plus", provider: "opencode-go", legacy: true, efforts: [], context: 1e6 },
  { slug: "kimi-k3.1-pro", name: "Kimi K3.1 Pro", provider: "opencode-go", legacy: true, efforts: ["low", "high", "max"], context: 1048576 },
  { slug: "iceman-contributor-free", name: "Iceman Contributor Free", provider: "opencode-go", legacy: true, efforts: [], context: 262144, free: true },
  { slug: "gemini-4-argon", name: "Gemini 4 Argon", provider: "opencode-go", legacy: true, efforts: ["low", "medium", "high"], context: 1048576 },
  { slug: "hy4", name: "Hy4", provider: "opencode-go", legacy: true, efforts: ["high"], context: 1048576 },
  { slug: "longcat-2.5-free", name: "LongCat 2.5 Free", provider: "opencode-go", legacy: true, efforts: [], context: 1e6, free: true },
  { slug: "hy4-flash-free", name: "Hy4 flash Free", provider: "opencode-go", legacy: true, efforts: ["high"], context: 1048576, free: true },
  { slug: "qwen4-max", name: "Qwen4 Max", provider: "opencode-go", legacy: true, efforts: ["low", "high", "xhigh"], context: 1e6 },
];
const ULTRATHINK = "Ultrathink:\n";

/** Claude's permission modes, named and drawn as T3 Code's runtime modes. Plan is T3's separate
 * Build / Plan toggle; in claude it is one more stop of the Shift+Tab cycle. */
const MODES = {
  manual: { label: "Supervised", icon: "lock", hint: "Ask before commands and file changes." },
  accept: { label: "Auto-accept edits", icon: "pen-line", hint: "Auto-approve edits, ask before other actions." },
  auto: { label: "Auto", icon: "sparkles", hint: "Supported providers approve routine actions; others still ask." },
  bypass: { label: "Full access", icon: "lock-open", hint: "Allow commands and edits without prompts." },
  plan: { label: "Plan", icon: "pencil-ruler" },
};
const ACCESS = ["manual", "accept", "auto", "bypass"];

let drafts = {};
try {
  drafts = sessionsOnly(JSON.parse(load("gui-drafts")));
} catch {}
let stash = [];
try {
  stash = JSON.parse(load("gui-stash")) ?? [];
} catch {}
const STASH_MAX = 20;
let sendShortcut = load("gui-send-shortcut") ?? (load("gui-send-mod") === "true" ? "mod-enter" : "enter");
function enterNeedsMod(shortcut, text) {
  return shortcut === "mod-enter" || (shortcut === "mod-enter-multiline" && /\n/.test(text));
}
const needsMod = (text) => enterNeedsMod(sendShortcut, text);
function touchComposer(mq = matchMedia) {
  return mq("(pointer: coarse)").matches || (mq("(any-pointer: coarse)").matches && mq("(max-width: 768px)").matches);
}
function platformEnterMod(e, isMac) {
  return isMac ? e.metaKey : e.ctrlKey;
}
function composerEnterIntent(e, { promptText, shortcut, touch, isMac, working = false }) {
  if (e.key !== "Enter" || e.shiftKey || e.isComposing || e.keyCode === 229) return "none";
  const mod = platformEnterMod(e, isMac);
  if (e.altKey && mod) return "new-thread";
  if (mod && working) return "steer";
  if (touch && !mod) return "newline";
  return !enterNeedsMod(shortcut, promptText) || mod ? "send" : "newline";
}
const SEND_MOD = IS_MAC ? "⌘" : "Ctrl";
const sendShortcutHtml = () => touchComposer()
  ? `<div class="look"><label>Send shortcut</label><p class="meta">Enter adds a new line here. ${SEND_MOD} + Enter on a hardware keyboard sends, and the send button does too.</p></div>`
  : `<div class="look"><label for="send-shortcut">Send shortcut</label><p class="meta">Choose when Enter sends a prompt or inserts a new line</p>
  <select id="send-shortcut">${[["enter", "Enter"], ["mod-enter-multiline", `${SEND_MOD} + Enter for multiline prompts`], ["mod-enter", `${SEND_MOD} + Enter always`]].map(([v, l]) => `<option value="${v}"${sendShortcut === v ? " selected" : ""}>${l}</option>`).join("")}</select></div>`;
function bindSendShortcut() {
  const select = settingsPage.querySelector("#send-shortcut");
  if (!select) return;
  select.onchange = (e) => {
    sendShortcut = e.target.value;
    save("gui-send-shortcut", sendShortcut);
    if (active) renderComposer(active);
  };
}

/** The thread has text or files in its composer that weren't sent. */
const hasDraft = (tab) => !!(drafts[threadKey(tab)]?.trim() || threadOf(tab).attachments?.length);
onRekey((from, to) => {
  if (!(from in drafts)) return;
  drafts[to] = drafts[from];
  delete drafts[from];
  save("gui-drafts", JSON.stringify(drafts));
});
function saveDraft(tab, text) {
  if (text.trim()) drafts[threadKey(tab)] = text;
  else delete drafts[threadKey(tab)];
  save("gui-drafts", JSON.stringify(drafts));
}

const composerNote = document.getElementById("composer-note");
let composerNoteTimer;
function showComposerNote(text, error = false) {
  clearTimeout(composerNoteTimer);
  queuedNoteFor = null;
  composerNote.textContent = text;
  composerNote.toggleAttribute("data-error", error);
  composerNote.hidden = !text;
  if (error) composerNoteTimer = setTimeout(() => (composerNote.hidden = true), 6000);
}

/** What claude's menu asks: a permission, which typed text declines; its plan, which typed text
 * refines; or a question, which typed text answers when it has a free-text option. */
function menuKind(menu) {
  const lines = menu.question.split("\n");
  if (menu.options.some((o) => /^Tell (Claude|Antigravity) what to change/.test(o.head))) return "plan";
  return lines.length > 1 && /proceed|allow|make this edit|permission/i.test(lines.at(-1)) ? "approval" : "question";
}
const declineOption = (menu) => menuKind(menu) === "approval" && menu.options.findLast((o) => /^No\b/.test(o.head));
const freeOption = (menu) => menuKind(menu) !== "approval" && menu.options.find((o) => /^(Type something|Tell (Claude|Antigravity) what to change)/.test(o.head));

/** The prompt says it is personal while a team is current: a thread here is the person's own, not the team's. */
function placeholderFor(tab, t) {
  const text = promptText(tab, t);
  return typeof teamsNow !== "undefined" && teamsNow !== null ? `Personal · ${text}` : text;
}

/** The prompt says what its Send does while claude waits on an approval or a plan. */
function promptText(tab, t) {
  const menu = tab.menu;
  const desk = matchMedia("(min-width: 769px)").matches;
  if (menu && menuKind(menu) === "approval") {
    if (!declineOption(menu)) return "Choose an option above";
    if (desk) return "Or type what it should do instead. Sending declines the command.";
    return menu.amend ? "Send feedback to decline this request" : "Send a message to decline and redirect the agent";
  }
  if (menu && menuKind(menu) === "plan") return "Add feedback to refine the plan, or leave this blank to implement it";
  if (menu) return freeOption(menu) ? "Type your own answer, or leave this blank to use the selected option" : "Choose an option above";
  if (machines.get(tab.machine)?.view.online === false) return "Ask for changes, send follow-ups, or attach images";
  if (!tab.view.running) return `${tab.startError || `${agentOf(tab)} isn't running.`} ${touchComposer() ? "Use the send button" : "Press Enter"} to start it.`;
  const captain = tab.view.role === "orchestrator" && !tab.view.orchestrator_global;
  if (!desk) return captain ? "Message the Captain" : "Ask anything, @tag files/folders, $use skills, or / for commands";
  if (captain) return "Message the Captain. It keeps working while you type.";
  return "Ask anything, @ files, $ skills, / commands";
}

/** Send's icon, title and whether it can send, which follow what is typed. */
function renderSend(tab) {
  const t = tab && threadOf(tab);
  const working = !!tab && phaseOf(tab) === "working";
  const empty = !prompt.value.trim() && !t?.attachments?.length;
  composer.dataset.working = working;
  composer.dataset.empty = empty;
  const send = document.getElementById("send");
  const blocked = tab && sendBlocked(tab);
  const spinning = composer.dataset.sending === "true" || blocked === "Connecting" || blocked === "Preparing worktree";
  setHtml(send, icon(spinning ? "loader-circle" : working && !empty ? "list-plus" : "arrow-up"));
  composer.dataset.spinning = spinning;
  send.disabled = !!blocked;
  const touch = touchComposer();
  const keys = touch || needsMod(prompt.value) ? `${SEND_MOD}Enter` : "Enter";
  const compacting = tab && compactOffer(tab) && !t.keepHistory;
  const keyHint = keys ? ` (${keys})` : "";
  send.title = blocked || (composer.dataset.sending === "true" ? "Submitting message" : compacting ? `Summarize ${formatTokens(compactOffer(tab))} tokens of history, then send` : working ? `Queue message${keys === `${SEND_MOD}Enter` ? "" : keyHint}` : `Send${keyHint}`);
  prompt.enterKeyHint = touch || needsMod(prompt.value) ? "enter" : "send";
  send.setAttribute("aria-label", send.title);
  const steerButton = document.getElementById("steer");
  steerButton.disabled = !!blocked || spinning;
  steerButton.title = `Send now: interrupt the turn and send it (${SEND_MOD}Enter)`;
  steerButton.setAttribute("aria-label", steerButton.title);
}

function renderComposer(tab) {
  if (composer.dataset.tab !== (tab?.key ?? "")) switchDraft(tab);
  if (tab && tab.mode === undefined) tab.mode = terminalMode(tab);
  if (tab && tab.traits === undefined) tab.traits = traitsOn(screenLines(tab));
  const t = tab && threadOf(tab);
  renderSend(tab);
  document.getElementById("chat").dataset.hero = !!tab && t.loaded && !t.items.length && !(t.agents ?? []).length && !tab.menu && !tab.dialog && !terminalOnly(tab);
  renderApproval(tab);
  composer.dataset.asking = !approval.hidden && approval.dataset.kind === "approval";
  if (typeof renderWorkerBanner === "function") renderWorkerBanner();
  renderBanners(tab);
  renderTasks(tab);
  renderLimitNote(tab);
  renderPills(tab);
  rest();
  renderAttachments(t);
  renderMirror();
  renderStash();
  renderControls(tab);
  renderContext(tab);
  renderCompactPill(tab);
  renderGitAction(tab);
  renderScripts(tab);
  renderDetails(tab);
  renderDrawer();
  if (tab) drainIdle(tab);
  if (typeof renderComposerChip === "function") renderComposerChip(tab);
  if (typeof syncPhoneAsk === "function") syncPhoneAsk();
  const footer = document.getElementById("composer-footer");
  if (!tab) return setHtml(footer, "");
  const pr = prOf(tab);
  const ws = t.workspace;
  setHtml(footer, `${workspaceHtml(tab)}
    <span class="spacer"></span>
    ${prBadge(tab, "button", pr)}
    ${ws?.branch ? `<button type="button" class="branch" title="${esc(ws.branch)} · ${bindingLabel("composer.branch") ?? ""}">${icon("git-branch")}<span>${middle(ws.branch, 24)}</span>${icon("chevron-down", "chev")}</button>` : ""}`);
  hostControls();
  renderHero(tab);
  const placeholder = placeholderFor(tab, t);
  if (prompt.placeholder === placeholder) return;
  prompt.placeholder = placeholder;
  // A phone's one-line prompt grows to the lines its placeholder wraps to.
  if (narrow(768) && !prompt.value) fitPrompt();
}
document.addEventListener("teams:changed", () => active && renderComposer(active));
const PROMPT_MAX_HEIGHT = 208;
function fitPrompt() {
  if (composer.dataset.resting === "true" || composer.dataset.slim === "true") return;
  delete prompt.dataset.overflow;
  prompt.style.height = "auto";
  const scroll = prompt.scrollHeight;
  if (!scroll) {
    prompt.style.height = "";
    return;
  }
  prompt.style.height = `${Math.min(scroll, PROMPT_MAX_HEIGHT)}px`;
  if (scroll > PROMPT_MAX_HEIGHT) prompt.dataset.overflow = "true";
}

/** A turn a usage limit stopped continues by itself when it lifts, or now under another signed-in account. */
function renderLimitNote(tab) {
  const note = document.getElementById("limit-note");
  const at = tab?.view.resume_at;
  note.hidden = !at;
  if (!at) return;
  const time = new Date(at * 1000).toLocaleTimeString(APP_LOCALE, { hour: "2-digit", minute: "2-digit" });
  const buttons = switchTargets(tab).map((a) => `<button type="button" class="outline" data-switch-account="${esc(a.id)}">Continue under ${esc(a.name)}</button>`);
  setHtml(note, `<span>${icon("circle-alert")}${esc(accountName(tab.machine, tab.view.account))} hit its usage limit. This thread continues by itself at ${esc(time)}.</span>${buttons.join("")}`);
}

document.getElementById("limit-note").onclick = (e) => {
  const button = e.target.closest("[data-switch-account]");
  if (button && active) switchAccount(active, button.dataset.switchAccount);
};

function switchDraft(tab) {
  composer.dataset.tab = tab?.key ?? "";
  prompt.value = (tab && drafts[threadKey(tab)]) ?? "";
  if (typeof dictationRetarget === "function") dictationRetarget();
  if (tab) threadOf(tab).recall = null;
  if (tab?.view.running) fetchList(tab, "commands");
  composerMenu.hidden = true;
  fitPrompt();
}

function watchMenu(tab) {
  let queued = false;
  tab.term.onWriteParsed(() => {
    if (queued || !guiOn()) return;
    queued = true;
    requestAnimationFrame(() => {
      queued = false;
      const lines = screenLines(tab);
      const models = modelMenuOn(lines);
      if (models) learnModelMenu(tab, lines, models);
      const menu = tab.answering ? null : menuOn(lines);
      const dialog = menu || tab.answering ? null : terminalDialog(tab);
      // claude hides its mode line and effort marks while a menu or a dialog is up.
      const covered = menu || dialog || tab.answering;
      const mode = modeOn(lines) ?? (covered ? tab.mode ?? null : null);
      const traits = traitsOn(lines) ?? (covered ? tab.traits ?? null : null);
      const startError = tab.view.running ? "" : startErrorOn(lines);
      if (dialog !== (tab.dialog ?? null)) {
        const opened = !tab.dialog;
        tab.dialog = dialog;
        if (tab === active) {
          renderDialog(tab, opened);
          renderComposer(tab);
        }
      }
      if (JSON.stringify([menu, mode, traits, startError]) === JSON.stringify([tab.menu ?? null, tab.mode ?? null, tab.traits ?? null, tab.startError ?? ""])) return;
      tab.menu = menu;
      tab.mode = mode;
      tab.traits = traits;
      tab.startError = startError;
      if (startError && tab === active && prompt.value.trim()) showComposerNote(startError, true);
      // Shift+Tab passes other modes on its way to the one picked; only where it stops counts.
      if (mode && mode !== "plan" && !tab.cycling) threadOf(tab).access = mode;
      if (tab === active) renderComposer(tab);
      renderSidebar();
    });
  });
}

const ARROW_DOWN = "\x1b[B";
const ARROW_UP = "\x1b[A";
const SHIFT_TAB = "\x1b[Z";
const writeTo = (tab, data) => callOn(tab.machine, { cmd: "write_input", tab: tab.view.id, data });
/** Presses Esc until claude's dialog closes, a few times at most for one opened from another. Keys
 * typed into a dialog would move its cursor or pick an entry instead of reaching the prompt. */
async function closeClaudeDialog(tab) {
  for (let i = 0; i < 3 && terminalDialog(tab); i++) {
    await writeTo(tab, "\x1b");
    await until(() => !terminalDialog(tab), 1000);
  }
  return !terminalDialog(tab);
}
const arrowsTo = (menu, n) => {
  const from = menu.options.find((o) => o.chosen)?.n ?? 1;
  return (n > from ? ARROW_DOWN : ARROW_UP).repeat(Math.abs(n - from));
};
async function until(test, ms = 1500) {
  for (const end = Date.now() + ms; !test(); ) {
    if (Date.now() > end) return false;
    await new Promise((r) => setTimeout(r, 40));
  }
  return true;
}

/** Waits until `test` holds on two reads at least 100 ms apart, so one frame without a menu while claude
 * redraws does not count as the menu being gone. False after `ms`. */
async function untilStays(test, ms) {
  for (const end = Date.now() + ms; ; ) {
    if (!(await until(test, Math.max(0, end - Date.now())))) return false;
    await new Promise((r) => setTimeout(r, 100));
    if (test()) return true;
  }
}

/** Redraws what shows `tab`'s ask once it changed: the composer only when `tab` is the open thread,
 * since an ask answered from elsewhere must leave the open thread's draft and card alone. */
function redrawAsk(tab) {
  if (tab === active) renderComposer(tab);
  renderSidebar();
}

/** Whether two menus read off a screen are the same ask: its question, command and options. */
const sameMenu = (a, b) => !!a && !!b && JSON.stringify([a.question, a.box, a.options.map((o) => o.label)]) === JSON.stringify([b.question, b.box, b.options.map((o) => o.label)]);
const answeredKey = (menu) => (menu ? JSON.stringify([menu.question, menu.box]) : "");
/** A redraw that never comes frees an answered menu after this long, so it cannot lock the thread. */
const ANSWERED_MS = 15000;

/** Keeps `tab` answering from now until `menu`, which it answered, leaves its screen. Until then no
 * surface draws that menu and no tap sends it a second key, which would land on whatever claude
 * draws next. */
function holdAnswered(tab, menu) {
  const key = answeredKey(menu);
  tab.answered?.release(false);
  tab.answering = true;
  tab.menu = null;
  let timer = null;
  let parsed = null;
  const hold = {
    key,
    release(redraw = true) {
      if (tab.answered !== hold) return;
      tab.answered = null;
      clearTimeout(timer);
      parsed?.dispose();
      tab.answering = false;
      if (!redraw) return;
      tab.menu = terminalMenu(tab);
      redrawAsk(tab);
    },
  };
  tab.answered = hold;
  timer = setTimeout(() => hold.release(), ANSWERED_MS);
  parsed = tab.term.onWriteParsed(() => answeredKey(terminalMenu(tab)) !== key && hold.release());
  if (answeredKey(terminalMenu(tab)) !== key) hold.release();
  return hold;
}

/** Whether the menu the open thread drew is still the one on its screen; if not, draws the new one,
 * so a tap on the old one's Approve never picks the new one's. */
function drawnMenuShown(tab) {
  const menu = terminalMenu(tab);
  if (sameMenu(tab.menu, menu)) return true;
  tab.menu = tab.answering ? null : menu;
  redrawAsk(tab);
  return false;
}

function chooseOption(tab, n, label) {
  const menu = terminalMenu(tab);
  if (menu?.options[n - 1]?.label !== label || tab.answered?.key === answeredKey(menu)) {
    if (!tab.answering) tab.menu = menu;
    redrawAsk(tab);
    return null;
  }
  const hold = holdAnswered(tab, menu);
  redrawAsk(tab);
  return writeTo(tab, arrowsTo(menu, n) + "\r").catch((e) => {
    hold.release();
    throw e;
  });
}

/** Answers claude's menu with `text`. A question takes it as its free-text option. A permission is
 * declined with it: claude 2.1 opens a line for it with Tab on "No"; an older one declines on "No"
 * and takes the text as the next prompt. */
async function answerWith(tab, text) {
  const menu = terminalMenu(tab);
  const option = menu && (freeOption(menu) || declineOption(menu));
  if (!option || tab.answered?.key === answeredKey(menu)) return false;
  const line = text.replace(/\s*\n\s*/g, " ");
  const shown = () => terminalMenu(tab)?.options[option.n - 1]?.head.includes(line.slice(0, 20));
  tab.answering = true;
  tab.menu = null;
  redrawAsk(tab);
  let sent = false;
  try {
    await writeTo(tab, arrowsTo(menu, option.n));
    await until(() => terminalMenu(tab)?.options.find((o) => o.chosen)?.n === option.n);
    if (menuKind(menu) !== "approval" || menu.amend) {
      if (menuKind(menu) === "approval") {
        await writeTo(tab, "\t");
        await until(() => terminalMenu(tab)?.amend === false);
      }
      await writeTo(tab, line);
      await until(shown);
      await writeTo(tab, "\r");
    } else {
      await writeTo(tab, "\r");
      // Keys typed into a menu that stayed up could pick one of its options.
      if (!(await until(() => !terminalMenu(tab), 4000))) {
        if (tab === active) showComposerNote(`${agentOf(tab)}'s menu didn't close. Your message is still here.`, true);
        return false;
      }
      await callOn(tab.machine, { cmd: "prompt", tab: tab.view.id, text });
    }
    sent = true;
  } finally {
    if (sent) holdAnswered(tab, menu);
    else tab.answering = false;
  }
  return true;
}

/** A plan's Approve picks the highlighted option when it is a "Yes", as a tap on it would, else the first "Yes". */
const planApprove = (menu) => {
  if (menuKind(menu) !== "plan") return undefined;
  const highlighted = menu.options.find((o) => o.chosen);
  return highlighted && /^Yes\b/.test(highlighted.head) ? highlighted : menu.options.find((o) => /^Yes\b/.test(o.head));
};

/** The first of `selector`'s elements that is drawn: a phone's sheet, not the card hidden under it. */
const visibleOf = (selector) => [...document.querySelectorAll(selector)].find((el) => el.getClientRects().length > 0);

/** The note typed under a plan's options, or undefined when no field is open. A note belongs to the plan
 * menu it was typed under: once that menu has left the screen or changed, the field closes, and the text
 * it held is handed back by noteLeft. A frame without a menu while the tab answers is not that. */
function approveNoteOf(tab) {
  const t = threadOf(tab);
  if (typeof t.approveNote !== "string") return undefined;
  const menu = terminalMenu(tab);
  if (!menu && tab.answering) return t.approveNote;
  if (!sameMenu(t.approveNoteMenu, menu)) {
    const left = t.approveNote.trim();
    clearApproveNote(t);
    if (left) noteLeft(tab, left, menu);
  }
  return t.approveNote;
}

/** The first 60 characters of `text`, with an ellipsis when it was cut. */
const noteExcerpt = (text) => (text.length > 60 ? `${text.slice(0, 60)}…` : text);

/** A note typed in a field whose menu left or changed. When the menu now up is another plan, the note stays in
 * the field, bound to it. Under any other menu it is shown and never put in the composer, where Enter would
 * answer that menu with it. With no menu up it goes back to an empty composer, and is shown otherwise. */
function noteLeft(tab, text, menu) {
  const t = threadOf(tab);
  if (menu && menuKind(menu) === "plan") {
    Object.assign(t, { approveNote: text, approveNoteMenu: menu, approveError: `${agentOf(tab)}'s menu changed. Check your note before you approve.` });
    return;
  }
  if (menu) {
    showComposerNote(`${agentOf(tab)}'s menu changed. Your note was not sent: ${noteExcerpt(text)}`, true);
    return;
  }
  if (tab === active && !prompt.value.trim()) {
    prompt.value = text;
    saveDraft(tab, text);
    autosize();
    showComposerNote(`${agentOf(tab)}'s menu closed. Your note is back in the message box.`, true);
    return;
  }
  showComposerNote(`${agentOf(tab)}'s menu closed. Your note was not sent: ${noteExcerpt(text)}`, true);
}

/** Drops the field's state: its note, the menu it was typed under, its error and the label it drew. */
function clearApproveNote(t) {
  Object.assign(t, { approveNote: null, approveNoteMenu: null, approveError: null, approveLabel: null });
}

/** The field's markup. It depends only on whether the field is open: the text, Approve's label and whether
 * Approve is on, and the error, are set on the live elements by syncApproveNote. */
function approveNoteField(tab) {
  if (typeof approveNoteOf(tab) !== "string") return "";
  return `<div class="approve-note"><input type="text" placeholder="Note for ${agentOf(tab)}, sent after approval" aria-label="Note sent after approval" autocomplete="off" enterkeyhint="send" data-approve-note-input><button type="button" class="primary" data-approve-note-send></button><button type="button" class="ghost" data-approve-note-cancel>Cancel</button><p class="approve-note-error" role="alert" data-approve-note-error hidden></p></div>`;
}

/** Sets the live parts of every open note field: the typed text, Approve's label, whether Approve is on, and
 * the error. A render that leaves the markup as it was never touches the input, so focus and IME survive. */
function syncApproveNote(tab) {
  if (tab !== active) return;
  const t = threadOf(tab);
  const note = t.approveNote ?? "";
  const label = t.approveLabel ? `Approve: ${t.approveLabel}` : "Approve";
  for (const field of document.querySelectorAll(".approve-note")) {
    const input = field.querySelector("[data-approve-note-input]");
    const send = field.querySelector("[data-approve-note-send]");
    const error = field.querySelector("[data-approve-note-error]");
    if (input && input.value !== note) input.value = note;
    if (send) Object.assign(send, { disabled: !note.trim() || !t.approveLabel, textContent: label, title: label });
    if (error) Object.assign(error, { textContent: t.approveError ?? "", hidden: !t.approveError });
  }
}

/** Takes Approve's label from the plan on screen, then draws the open fields. */
function drawApproveNote(tab) {
  const menu = terminalMenu(tab);
  threadOf(tab).approveLabel = (menu && planApprove(menu)?.head) || null;
  syncApproveNote(tab);
}

/** Opens the note line under a plan's options, or closes it: the cursor goes into the field, or back on Approve with note. */
function openApproveNote(tab, open) {
  const t = threadOf(tab);
  if (open) Object.assign(t, { approveNote: "", approveNoteMenu: terminalMenu(tab), approveError: null });
  else clearApproveNote(t);
  renderComposer(tab);
  if (open) drawApproveNote(tab);
  setTimeout(() => visibleOf(open ? "[data-approve-note-input]" : "[data-approve-note]")?.focus());
}

/** The field's events, on the desktop card and on the phone's sheet alike. Enter and Approve send the note,
 * Esc and Cancel close the field, and typing keeps its text. Returns the send's promise when it sends. */
function approveNoteEvent(tab, e) {
  const el = e.target;
  if (e.type === "click" && el.closest?.("[data-approve-note]")) {
    openApproveNote(tab, true);
    return true;
  }
  if (e.type === "click" && el.closest?.("[data-approve-note-cancel]")) {
    openApproveNote(tab, false);
    return true;
  }
  if (e.type === "click" && el.closest?.("[data-approve-note-send]")) return approveWithNote(tab, threadOf(tab).approveNote ?? "");
  if (e.type === "input" && el.matches?.("[data-approve-note-input]")) {
    const t = threadOf(tab);
    t.approveNote = el.value;
    t.approveError = null;
    syncApproveNote(tab);
    return true;
  }
  if (e.type === "keydown" && el.matches?.("[data-approve-note-input]")) {
    if (e.key === "Escape") {
      e.preventDefault();
      openApproveNote(tab, false);
      return true;
    }
    // Enter during an IME composition is the IME's; a plain Enter here does not reach the prompt.
    if (e.key === "Enter" && !e.shiftKey && !e.isComposing && e.keyCode !== 229) {
      e.preventDefault();
      return approveWithNote(tab, threadOf(tab).approveNote ?? "");
    }
  }
  return false;
}

/** Approves claude's plan with a note: types the plan's Approve option as a tap on it would, then sends the
 * note as the next message once claude's menu has closed. The note never goes into the menu, so it cannot
 * pick "Tell Claude what to change". A note that does not go out stays where it can be sent again. */
async function approveWithNote(tab, note) {
  const t = threadOf(tab);
  const text = note.trim();
  if (!text || tab.answering) return false;
  const menu = terminalMenu(tab);
  const yes = menu && planApprove(menu);
  if (!yes) return keepNote(tab, text, `${agentOf(tab)}'s menu is gone`);
  const why = sendBlocked(tab);
  if (why) return keepNote(tab, text, why);
  // The choice Approve shows is the one it types: a choice that moved since the field drew types nothing.
  const moved = () => {
    Object.assign(t, { approveLabel: yes.head, approveError: `${agentOf(tab)}'s menu changed. Check the choice, then Approve.` });
    syncApproveNote(tab);
    return false;
  };
  if (t.approveLabel !== yes.head) return moved();
  t.approveError = null;
  const picked = chooseOption(tab, yes.n, yes.label);
  if (!picked) return moved();
  // The note now lives in this call: the field is gone with the menu, so a redraw cannot take it.
  clearApproveNote(t);
  try {
    await picked;
  } catch (e) {
    return keepNote(tab, text, e?.message ?? String(e));
  }
  // A slow Enter (a remote machine) closes the menu late. The hold stays on until it has: releasing it
  // would let a second Approve type arrows and Enter while the first is in transit.
  if (!(await untilStays(() => !terminalMenu(tab), ANSWERED_MS))) return keepNote(tab, text, `${agentOf(tab)}'s menu didn't close`);
  await sendNote(tab, text);
  return true;
}

/** Sends `text` as the user's next message the way send() does while claude works: a row in the thread at once
 * unless it is a slash command, then the prompt. claude queues the prompt when it is busy, and the row says so. */
async function sendNote(tab, text) {
  const t = threadOf(tab);
  try {
    if (!(await closeClaudeDialog(tab))) return keepNote(tab, text, "Claude's dialog didn't close");
  } catch (e) {
    return keepNote(tab, text, e?.message ?? String(e));
  }
  const row = text.startsWith("/") ? null : raisePending(tab, t, text);
  try {
    await callOn(tab.machine, { cmd: "prompt", tab: tab.view.id, text });
    if (row) markSent(tab, row);
  } catch (e) {
    const msg = e?.message ?? String(e);
    if (LOST.test(msg)) {
      if (row) row.state = "unconfirmed";
      else showComposerNote(msg, true);
    } else {
      dropPending(tab, t, row);
      keepNote(tab, text, msg);
    }
  }
  if (active === tab) renderThread();
  setTimeout(() => fetchThread(tab), 300);
}

/** A note that did not go out. While a plan's menu is up it stays in the field, with the reason, so Enter
 * there cannot send it into the menu. Otherwise it goes back to an empty composer, or says it was not sent. */
function keepNote(tab, text, why) {
  const t = threadOf(tab);
  const menu = terminalMenu(tab);
  const sentence = /[.!?]$/.test(why) ? why : `${why}.`;
  if (menu && menuKind(menu) === "plan") {
    Object.assign(t, { approveNote: text, approveNoteMenu: menu, approveError: `${sentence} Your note is still here.` });
    if (tab === active) redrawAsk(tab);
    drawApproveNote(tab);
    return false;
  }
  if (menu) {
    showComposerNote(`${sentence} Your note was not sent: ${noteExcerpt(text)}`, true);
    return false;
  }
  if (tab === active && !prompt.value.trim()) {
    prompt.value = text;
    saveDraft(tab, text);
    autosize();
    showComposerNote(`${sentence} Your note is back in the message box.`, true);
    return false;
  }
  if (tab !== active && !hasDraft(tab)) {
    saveDraft(tab, text);
    return false;
  }
  showComposerNote(`${sentence} Your note was not sent: ${noteExcerpt(text)}`, true);
  return false;
}

/** claude's row of question tabs over a set of questions, "←  ☐ Color  ☒ Sizes  ✔ Submit  →":
 * each header, and whether it is answered. */
const TAB_ROW = /^←\s+(.*?)\s+→\s*$/;
function questionTabsOf(text) {
  const row = text.match(TAB_ROW);
  const items = row ? [...row[1].matchAll(/([☐☒✔])\s(.+?)(?=\s{2,}[☐☒✔]|$)/g)].filter((m) => m[1] !== "✔") : [];
  return items.length ? { headers: items.map((m) => m[2].trim()), answered: items.map((m) => m[1] === "☒") } : null;
}
/** The tabs over the tab's menu, and the one shown, which claude draws on a background; one past
 * the last question is its review of the answers. An earlier set's row can stay on the screen above
 * a later single question, so only a menu that holds a row has tabs. */
function questionTabs(tab) {
  if (!tab.menu?.question.split("\n").some((l) => TAB_ROW.test(l))) return null;
  const buffer = tab.term.buffer.active;
  for (let y = buffer.baseY + tab.term.rows - 1; y >= buffer.baseY; y--) {
    const line = buffer.getLine(y);
    const text = line?.translateToString(true) ?? "";
    const tabs = questionTabsOf(text);
    if (!tabs) continue;
    const marks = [...text].flatMap((c, x) => ("☐☒✔".includes(c) ? [x] : []));
    const at = marks.findIndex((x) => line.getCell(x) && !line.getCell(x).isBgDefault());
    return { ...tabs, at: Math.max(0, at) };
  }
  return null;
}
const multiSelect = (menu) => menu.options.some((o) => /^\[[ ✔]\]/.test(o.head));
const ticked = (o) => /^\[✔\]/.test(o.head) || /\s✔$/.test(o.head);

/** claude heads a permission menu with what it wants to run, such as "Bash command", then a
 * description and its own tips, the command in a dashed box, and the question last, such as "Do you
 * want to proceed?". A question's options each have a description under them; T3 Code shows it
 * with its header, a 1-9 hint or a check per option, and the tab it is on out of all. */
function renderApproval(tab) {
  const menu = !tab?.answering && tab?.menu;
  approval.hidden = !menu;
  if (!menu) {
    if (tab) approveNoteOf(tab);
    return (approval.dataset.key = "");
  }
  const kind = menuKind(menu);
  const tabs = kind === "question" ? questionTabs(tab) : null;
  const t = threadOf(tab);
  const since = waitingKindOf(tab.view) === "needs_input" && tab.view.updated ? tab.view.updated * 1000 : null;
  const key = JSON.stringify([tab.key, menu, tabs, t.picking ?? null, t.collapsed ?? null, since, typeof approveNoteOf(tab) === "string"]);
  if (approval.dataset.key === key) return drawApproveNote(tab);
  approval.dataset.key = key;
  const lines = menu.question.split("\n").filter((l) => !TAB_ROW.test(l));
  const permission = kind === "approval";
  approval.dataset.kind = permission ? "approval" : "input";
  if (kind === "question") return renderQuestion(tab, menu, tabs, lines);
  delete approval.dataset.collapsed;
  const label = kind === "plan" ? "Plan ready" : /command/i.test(lines[0]) ? "Command approval" : /file|edit/i.test(lines[0]) ? "File change approval" : "Permission approval";
  if (permission) return renderPermission(menu, lines, label, since);
  const options = menu.options.map((o) => `<button type="button" data-option="${o.n}" class="choice"${o.chosen ? " data-chosen" : ""}${o.n <= 9 ? ` data-key="${o.n}"` : ""}><span class="label">${esc(o.head)}</span>${o.more ? `<span class="about">${esc(o.more)}</span>` : ""}</button>`);
  const note = planApprove(menu) && typeof approveNoteOf(tab) !== "string" ? `<button type="button" class="outline" data-approve-note>Approve with note</button>` : "";
  approval.innerHTML = `${icon("circle-alert", "lead")}<div class="body"><p class="kind">${esc(label)}</p>
      <p class="what">${esc(menu.question)}</p><div class="options choices">${options.join("")}</div>${approveNoteField(tab)}</div>
    <div class="actions">${note}<button type="button" data-show-terminal class="outline">Terminal</button></div>`;
  drawApproveNote(tab);
}

/** T3 Code's answers to a permission, each one the option of claude's menu that means it: Approve
 * is its first "Yes", Decline its "No", Always allow the "Yes" that stops it asking, and Cancel its
 * Esc. Claude's other options, such as "Yes, and switch to auto mode", stay in the "…" menu. */
function approvalChoices(menu) {
  const accept = menu.options.find((o) => /^Yes\b/.test(o.head));
  const always = menu.options.find((o) => o !== accept && /^Yes\b/.test(o.head) && /always|don't ask again|during this session/i.test(o.label));
  const decline = declineOption(menu) || null;
  return { accept, decline, always, rest: menu.options.filter((o) => ![accept, always, decline].includes(o)) };
}
/** As T3 Code's approval panel: what is asked, the command or file, and why, then Decline,
 * Approve and "…" at its right. */
function renderPermission(menu, lines, label, since) {
  const question = lines.at(-1);
  const middle = lines.slice(1, -1).filter((l) => !/^Tip:/.test(l));
  const detail = menu.box || middle.join("\n");
  const about = menu.box ? middle.join("\n") : "";
  const { accept, decline, always } = approvalChoices(menu);
  const waiting = since ? `<span class="waiting">Waiting <span class="ticker" data-since="${since}">${durationLabel(Math.max(0, Date.now() - since) / 1000)}</span></span>` : "";
  // Above phone width the card is a column with Always allow and Show in terminal beside the answers.
  approval.innerHTML = `${icon("shield", "lead")}<div class="body"><p class="kind">${esc(label)}</p>${waiting}
      ${detail ? `<pre tabindex="0">${esc(detail)}</pre>` : ""}${about ? `<p class="about">${esc(about)}</p>` : ""}${/^Do you want to proceed\?$/.test(question) ? "" : `<p class="about">${esc(question)}</p>`}</div>
    <div class="answer-row"><div class="actions">${decline ? `<button type="button" class="outline" data-approval="decline">Decline</button>` : ""}${accept ? `<button type="button" class="primary" data-approval="accept">Approve</button>` : ""}
      <button type="button" class="outline icon" data-approval-more aria-label="More approval options" title="More approval options">${icon("ellipsis", "dots")}${icon("chevron-down", "chev")}</button></div>
    <div class="extra">${always ? `<button type="button" class="outline always" data-approval="always" title="${esc(always.label)}"><span>${esc(always.head)}</span></button>` : ""}<button type="button" class="ghost" data-show-terminal>Show in terminal</button></div></div>`;
}
const composerTickers = () => {
  for (const ticker of composer.querySelectorAll(".ticker[data-since]")) ticker.textContent = durationLabel(Math.max(0, Date.now() - Number(ticker.dataset.since)) / 1000);
};
visibleInterval(composerTickers, 1000);
function approvalMore(tab, anchor) {
  const menu = tab.menu;
  const { always, rest } = approvalChoices(menu);
  const pick = (o) => () => tab.menu === menu && chooseOption(tab, o.n, o.label);
  const entries = [{ label: "Cancel", run: () => tab.menu === menu && cancelMenu(tab) }];
  if (always) entries.push(/session/i.test(always.label) ? { label: "Always allow this session", run: pick(always) } : { label: "Always allow", hint: always.label, run: pick(always) });
  entries.push(...rest.map((o) => ({ label: o.label, run: pick(o) })), { rule: true }, { label: "Show in terminal", run: () => toggleDrawer(true) });
  openMenu(anchor, entries, "approval");
  const box = composerMenu.offsetParent.getBoundingClientRect();
  const at = anchor.getBoundingClientRect();
  Object.assign(composerMenu.style, { left: "", right: `${Math.max(0, box.right - at.right)}px`, top: "", bottom: `${box.bottom - at.top + 4}px` });
}
function cancelMenu(tab) {
  tab.menu = null;
  redrawAsk(tab);
  return writeTo(tab, "\x1b");
}
function renderQuestion(tab, menu, tabs, lines) {
  const t = threadOf(tab);
  const review = tabs && tabs.at >= tabs.headers.length;
  const own = !tabs && lines[0]?.match(/^[☐☒✔]\s+(.+)$/);
  const header = review ? "Review your answers" : tabs ? tabs.headers[tabs.at] : own ? own[1] : "Question";
  const question = (own ? lines.slice(1) : review ? lines.filter((l) => !/^Review your answers$/.test(l)) : lines).join("\n").trim();
  const multi = multiSelect(menu);
  const collapsed = t.collapsed === header;
  approval.toggleAttribute("data-collapsed", collapsed);
  const count = tabs && !review ? `<span class="q-count">${tabs.at + 1}/${tabs.headers.length}</span>` : "";
  const options = menu.options.map((o) => {
    const on = t.picking === o.n || ticked(o);
    const label = o.head.replace(/^\[[ ✔]\]\s*/, "").replace(/\s✔$/, "");
    return `<button type="button" data-option="${o.n}" class="choice"${o.chosen ? " data-chosen" : ""}${on ? " data-picked" : ""}${o.n <= 9 && !on ? ` data-key="${o.n}"` : ""}><span class="label">${esc(label)}</span>${o.more ? `<span class="about">${esc(o.more)}</span>` : ""}${on ? icon("check", "tick") : ""}</button>`;
  });
  approval.innerHTML = `${icon("message-circle-question", "lead")}<div class="body">
      <div class="q-head" data-toggle role="button" tabindex="0" aria-expanded="${!collapsed}"><span class="q-header">${esc(header)}</span>${collapsed ? `<span class="q-text">${esc(question.split("\n")[0])}</span>` : ""}
        <span class="spacer"></span>${count}${icon("chevron-down", "q-chev")}<button type="button" data-dismiss class="icon" aria-label="Dismiss question without answering" title="Dismiss question without answering">${icon("x")}</button></div>
      <div class="q-body"><p class="what">${esc(question)}</p>${multi ? `<p class="q-multi">Select one or more options.</p>` : ""}<div class="options choices">${options.join("")}</div></div></div>
    <div class="actions"><button type="button" data-show-terminal class="outline">Terminal</button></div>`;
}

/** Picks option `n` the way T3 Code does: a multi-select option toggles; a single one shows its
 * check, then answers 200ms later. */
function pickOption(tab, n) {
  const menu = tab.menu;
  const option = menu?.options[n - 1];
  if (!option) return;
  if (multiSelect(menu)) return writeTo(tab, `${arrowsTo(menu, n)} `);
  const t = threadOf(tab);
  t.picking = n;
  renderComposer(tab);
  // Every render reads the menu off the screen again as a new object, so the pick holds while the
  // option is still there; chooseOption checks its label on the screen before it types.
  setTimeout(() => {
    t.picking = null;
    if (tab.menu?.options[n - 1]?.label === option.label) chooseOption(tab, n, option.label);
  }, 200);
}

approval.addEventListener("click", (e) => {
  const tab = active;
  if (!tab) return;
  const answer = e.target.closest("[data-approval]");
  if ((answer || e.target.closest("[data-option]")) && tab.menu && menuKind(tab.menu) !== "question" && !drawnMenuShown(tab)) return;
  if (answer && tab.menu) {
    const choice = approvalChoices(tab.menu)[answer.dataset.approval];
    if (answer.dataset.approval === "decline" && prompt.value.trim()) return send();
    return choice && chooseOption(tab, choice.n, choice.label);
  }
  if (e.target.closest("[data-approval-more]") && tab.menu) return composerMenu.hidden || composerMenu.dataset.kind !== "approval" ? approvalMore(tab, e.target.closest("[data-approval-more]")) : (composerMenu.hidden = true);
  const option = e.target.closest("[data-option]");
  if (option && tab.menu) {
    if (menuKind(tab.menu) === "question") return pickOption(tab, Number(option.dataset.option));
    return chooseOption(tab, Number(option.dataset.option), tab.menu.options[option.dataset.option - 1]?.label);
  }
  if (e.target.closest("[data-dismiss]") && tab.menu) return cancelMenu(tab);
  if (e.target.closest("[data-toggle]")) {
    const t = threadOf(tab);
    const header = approval.querySelector(".q-header")?.textContent;
    t.collapsed = t.collapsed === header ? null : header;
    return renderComposer(tab);
  }
  if (e.target.closest("[data-show-terminal]")) toggleDrawer(true);
});

// The plan's note field, on the card: approveNoteEvent takes what is its own.
for (const type of ["click", "input", "keydown"]) approval.addEventListener(type, (e) => active && approveNoteEvent(active, e));

// A question's options, and the plan's, take 1-9 while the prompt is empty, as T3 Code's do.
window.addEventListener("keydown", (e) => {
  const menu = active?.menu;
  if (!guiOn() || !menu || menuKind(menu) === "approval" || e.metaKey || e.ctrlKey || e.altKey || !/^[1-9]$/.test(e.key)) return;
  if (e.target.closest?.("input, textarea, [contenteditable], #terms") && !(e.target === prompt && !prompt.value)) return;
  const option = menu.options[e.key - 1];
  if (!option) return;
  e.preventDefault();
  if (menuKind(menu) === "question") pickOption(active, option.n);
  else chooseOption(active, option.n, option.label);
}, true);

/** The send slot while claude asks, as T3 Code's: Previous and Next question / Submit for its
 * questions, Refine or Implement for its plan. */
const pillActions = document.getElementById("pill-actions");
function renderPills(tab) {
  const menu = tab && !tab.answering && tab.menu;
  const kind = menu && menuKind(menu);
  const compact = composer.dataset.compact === "true";
  let html = "";
  if (kind === "question") {
    const tabs = questionTabs(tab);
    const n = tabs?.headers.length ?? 1;
    const at = tabs?.at ?? 0;
    const last = at >= n - 1;
    const label = last ? (compact ? "Submit" : n > 1 ? "Submit answers" : "Submit answer") : compact ? "Next" : "Next question";
    const previous = at > 0 ? (compact ? `<button type="button" class="outline round-sm" data-q="previous" aria-label="Previous question">${icon("chevron-left")}</button>` : `<button type="button" class="outline" data-q="previous">Previous</button>`) : "";
    html = `${previous}<button type="button" class="pill" data-q="${last ? "submit" : "next"}">${label}</button>`;
  } else if (kind === "plan") {
    html = prompt.value.trim() || threadOf(tab).attachments?.length
      ? `<button type="button" class="pill" data-plan="refine">Refine</button>`
      : `<span class="split"><button type="button" class="pill" data-plan="implement">Implement</button><button type="button" class="pill more" data-plan="more" aria-label="Implementation actions">${icon("chevron-down")}</button></span>`;
  }
  composer.dataset.pills = !!html;
  pillActions.hidden = !html;
  if (pillActions.dataset.html !== html) {
    pillActions.dataset.html = html;
    pillActions.innerHTML = html;
  }
}
pillActions.addEventListener("click", (e) => {
  const tab = active;
  const b = e.target.closest("button");
  if (!tab || !b) return;
  if (b.dataset.q) return questionStep(tab, b.dataset.q);
  if (b.dataset.plan === "more") return openMenu(b, [{ label: "Implement in a new thread", run: () => implementInNewThread(tab) }], "plan");
  send();
});

/** Moves through claude's questions: back a tab, on to the next, or answers and submits, picking
 * "Submit answers" on its review tab for a set of them. */
async function questionStep(tab, step) {
  const menu = tab.menu;
  if (!menu) return;
  const tabs = questionTabs(tab);
  if (step === "previous") return writeTo(tab, "\x1b[D");
  const text = expandChips(tab, prompt.value).trim();
  if (tabs && tabs.at >= tabs.headers.length) {
    const submit = menu.options.find((o) => /^Submit answers/.test(o.head));
    return submit && chooseOption(tab, submit.n, submit.label);
  }
  if (text && freeOption(menu)) {
    if (await answerWith(tab, text)) clearComposer(tab);
  } else if (multiSelect(menu) || (tabs && tabs.answered[tabs.at])) await writeTo(tab, "\x1b[C");
  else {
    const chosen = menu.options.find((o) => o.chosen);
    if (chosen) await chooseOption(tab, chosen.n, chosen.label);
  }
  if (step !== "submit" || !tabs) return;
  if (!(await until(() => { const shown = questionTabs(tab); return shown && shown.at >= shown.headers.length && terminalMenu(tab); }, 3000))) return;
  const review = terminalMenu(tab);
  const submit = review.options.find((o) => /^Submit answers/.test(o.head));
  if (submit) chooseOption(tab, submit.n, submit.label);
}

/** T3 Code's "Implement in a new thread": claude's plan menu closes here, and a new thread in the
 * project gets the plan to implement. */
async function implementInNewThread(tab) {
  const plan = [...threadOf(tab).items].reverse().find((i) => i.kind === "tool" && i.name === "ExitPlanMode")?.detail || tab.menu?.box;
  if (!plan) return showComposerNote(`${agentOf(tab)}'s plan isn't in the thread yet.`, true);
  await writeTo(tab, "\x1b");
  await newThreadIn(tab);
  const next = active;
  if (next === tab) return;
  const ready = () => next.view.running && (terminalMode(next) || screenLines(next).some((l) => /^[>❯]$/.test(l.trim())));
  if (!(await until(ready, 15000))) return showComposerNote(`${agentOf(next)} didn't start in the new thread.`, true);
  const title = plan.match(/^#+\s+(.+)$/m)?.[1]?.trim();
  sideMarks.titles[threadKey(next)] = title ? `Implement ${title}` : "Implement plan";
  saveMarks();
  await callOn(next.machine, { cmd: "prompt", tab: next.view.id, text: `PLEASE IMPLEMENT THIS PLAN:\n${plan.trim()}` });
  setTimeout(() => fetchThread(next), 400);
  renderSidebar();
}

/** T3 Code's notices over the composer: the front one attached to it, the rest behind a cap that
 * shows them on hover or a tap. */
const composerBanners = Object.assign(document.createElement("div"), { id: "composer-banners", hidden: true });
approval.before(composerBanners);
const bannerDismissed = new Set();
let bannersOpen = false;
let restoringBranch = null;
/** The usage limit that stopped the thread's turn, from the reset time claude wrote, or from its
 * message when it wrote none, such as for a monthly spend limit. */
function limitBanner(tab) {
  if (phaseOf(tab) !== "failed") return null;
  const at = tab.view.resume_at;
  const last = threadOf(tab).items.findLast((i) => i.kind === "error" || i.kind === "user");
  if (!at && !(last?.kind === "error" && /hit your .*limit|usage limit/i.test(last.text))) return null;
  const key = threadKey(tab);
  const snoozed = at && sideMarks.snoozed[key]?.until === at;
  const actions = at && at > (tab.view.updated ?? 0) ? `<button type="button" class="ghost" data-banner-act="resume">${tab.view.held ? "Resume at reset" : "Cancel auto-resume"}</button>${snoozed ? "" : `<button type="button" class="ghost" data-banner-act="snooze"${at <= Date.now() / 1000 ? " disabled" : ""}>Snooze until reset</button>`}` : "";
  return { id: `limit:${at}`, variant: "warning", icon: "gauge", title: esc("Usage limit reached"), description: esc(at ? `Resets ${new Date(at * 1000).toLocaleString(APP_LOCALE)}` : "Reset time unavailable; retry manually"), actions };
}
/** As T3 Code: the local checkout moved off the branch the thread last ran on. */
function branchBanner(tab) {
  const t = threadOf(tab);
  const ws = t.workspace;
  if (!ws?.branch || ws.worktree || !t.branch || t.branch === ws.branch) return null;
  const id = `branch:${threadKey(tab)}:${t.branch}:${ws.branch}`;
  if (bannerDismissed.has(id)) return null;
  const busy = ["working", "delegating"].includes(phaseOf(tab)) || !!tab.menu || restoringBranch === tab;
  return {
    id, variant: "info", icon: "git-branch", dismiss: "Dismiss branch change notice",
    title: `<span class="muted">Branch changed from</span><code title="This thread last ran on ${esc(t.branch)}. Sending will continue on ${esc(ws.branch)}.">${esc(t.branch)}</code>`,
    actions: `<button type="button" class="ghost" data-banner-act="restore"${busy ? " disabled" : ""}>${restoringBranch === tab ? "Restoring..." : "Restore branch"}</button>`,
  };
}
const bannerHtml = (b, attached) => `<div class="banner${attached ? " attached" : ""}" role="alert" data-banner="${esc(b.id)}" data-variant="${b.variant}">${icon(b.icon, "lead")}<span class="content"><span class="title">${b.title}</span>${b.description ? `<span class="description">${b.description}</span>` : ""}</span>
    ${b.actions || b.dismiss ? `<span class="actions">${b.actions ?? ""}${b.dismiss ? `<button type="button" class="ghost icon" data-banner-act="dismiss" aria-label="${esc(b.dismiss)}" title="${esc(b.dismiss)}">${icon("x")}</button>` : ""}</span>` : ""}</div>`;
function renderBanners(tab) {
  const items = tab ? [limitBanner(tab), branchBanner(tab)].filter(Boolean) : [];
  // Warnings go in front, as T3 Code orders them.
  items.sort((a, b) => (a.variant === "warning" ? 0 : 1) - (b.variant === "warning" ? 0 : 1));
  if (items.length < 2) bannersOpen = false;
  composerBanners.hidden = !items.length;
  const [front, ...rest] = items;
  const html = !front ? "" : `${rest.length ? `<div class="stack${bannersOpen ? " open" : ""}"><button type="button" class="peek" data-banner-act="peek" aria-label="Show other notices" aria-expanded="${bannersOpen}"></button><div class="others" role="group" aria-label="Other notices">${rest.map((b) => bannerHtml(b, false)).join("")}</div></div>` : ""}${bannerHtml(front, true)}`;
  if (composerBanners.dataset.html !== html) {
    composerBanners.dataset.html = html;
    composerBanners.innerHTML = html;
  }
  composer.dataset.banners = items.length > 0;
}
composerBanners.addEventListener("pointerenter", (e) => e.pointerType !== "touch" && composerBanners.querySelector(".stack") && !bannersOpen && ((bannersOpen = true), renderBanners(active)));
composerBanners.addEventListener("pointerleave", (e) => e.pointerType !== "touch" && bannersOpen && ((bannersOpen = false), renderBanners(active)));
composerBanners.addEventListener("click", async (e) => {
  const tab = active;
  const b = e.target.closest("[data-banner-act]");
  if (!tab || !b || b.disabled) return;
  const act = b.dataset.bannerAct;
  if (act === "peek") {
    bannersOpen = !bannersOpen;
    return renderBanners(tab);
  }
  if (act === "dismiss") {
    bannerDismissed.add(b.closest("[data-banner]").dataset.banner);
    return renderBanners(tab);
  }
  if (act === "snooze") return snooze(tab, tab.view.resume_at);
  if (act === "resume") {
    b.disabled = true;
    b.textContent = "Saving...";
    await callOn(tab.machine, { cmd: "auto_resume", tab: tab.view.id, on: !!tab.view.held }).catch((err) => showComposerNote(`Could not change auto-resume: ${err}`, true));
    return refreshTabs(tab.machine);
  }
  if (act === "restore") restoreBranch(tab);
});
/** Switches the checkout back to the thread's branch, asking first while it has changes, as T3 Code does. */
async function restoreBranch(tab) {
  const t = threadOf(tab);
  const branch = t.branch;
  if (t.git?.dirty && !(await confirmRestore(branch))) return;
  restoringBranch = tab;
  renderBanners(tab);
  try {
    await callOn(tab.machine, { cmd: "checkout", tab: tab.view.id, branch, create: false });
  } catch (err) {
    showComposerNote(String(err), true);
  } finally {
    restoringBranch = null;
    Object.assign(t, { workspaceFor: null, gitFor: null });
    await fetchWorkspace(tab);
    if (tab === active) renderComposer(tab);
  }
}
function confirmRestore(branch) {
  composerSheet.innerHTML = `<form class="sheet" role="alertdialog" aria-label="Switch to ${esc(branch)}?"><h2>Switch to <code>${esc(branch)}</code>?</h2><p class="about">You have uncommitted changes. They'll carry over to the other branch, or block the switch if they conflict.</p>
    <footer><span class="spacer"></span><button type="button" class="outline" data-answer="">Cancel</button><button type="button" class="primary" data-answer="yes">Switch branch</button></footer></form>`;
  composerSheet.hidden = false;
  return new Promise((resolve) => {
    composerSheet.querySelector("form").onclick = (e) => {
      const b = e.target.closest("[data-answer]");
      if (!b) return;
      closeSheet();
      resolve(!!b.dataset.answer);
    };
  });
}

/** T3 Code's Tasks tab under the notices: the list claude keeps with TodoWrite, while its turn runs
 * or until every step is done, its current step and progress, and the whole list when opened. */
const composerDock = Object.assign(document.createElement("div"), { id: "composer-dock" });
const tasksTab = Object.assign(document.createElement("div"), { id: "composer-tasks", hidden: true });
approval.after(composerDock);
composerDock.append(tasksTab, document.getElementById("stash"));
let tasksOpen = false;
function tasksOf(tab) {
  const t = threadOf(tab);
  const todos = t.todos;
  if (!todos?.steps.length) return null;
  const since = t.items.findLast((i) => i.kind === "user")?.at ?? "";
  const live = phaseOf(tab) === "working" && todos.at >= since;
  if (!live && todos.steps.every((s) => s.status === "completed")) return null;
  const done = todos.steps.filter((s) => s.status === "completed").length;
  const current = todos.steps.find((s) => s.status === "in_progress") ?? todos.steps.find((s) => s.status === "pending") ?? todos.steps.at(-1);
  return { steps: todos.steps, done, total: todos.steps.length, step: current.step, live };
}
const TASK_ICONS = { completed: "check", in_progress: "circle-dot", pending: "circle" };
const TASK_LABELS = { completed: "Completed", in_progress: "Running", pending: "Pending" };
function renderTasks(tab) {
  const tasks = tab && approval.hidden ? tasksOf(tab) : null;
  if (!tasks) tasksOpen = false;
  tasksTab.hidden = !tasks;
  const segments = tasks && tasks.total > 1 && tasks.total <= 10 ? `<span class="segments" aria-hidden="true">${tasks.steps.map((s) => `<span data-status="${s.status}"></span>`).join("")}</span>` : "";
  const html = !tasks ? "" : `<button type="button" class="row" data-tasks-toggle aria-expanded="${tasksOpen}" aria-label="${tasksOpen ? "Collapse tasks" : "Tasks"}: ${tasks.done} of ${tasks.total} complete. Current task: ${esc(tasks.step)}">
      ${icon("list-todo", "lead")}<span class="name">Tasks</span><span class="current">${esc(tasks.step)}</span><span class="count${tasks.done >= tasks.total ? " done" : ""}">${tasks.done}/${tasks.total}</span>${segments}${icon("chevron-down", `chev${tasksOpen ? "" : " up"}`)}</button>
    ${tasksOpen ? `<ul class="steps" role="list" aria-label="Task list. ${tasks.done} of ${tasks.total} complete.">${tasks.steps.map((s) => `<li data-status="${s.status}">${icon(TASK_ICONS[s.status], "lead")}<span class="text"><span class="sr-only">${TASK_LABELS[s.status]}: </span>${esc(s.step)}</span><span class="when">${s.status === "in_progress" && tasks.live ? "now" : ""}</span></li>`).join("")}</ul>` : ""}`;
  if (tasksTab.dataset.html !== html) {
    tasksTab.dataset.html = html;
    tasksTab.innerHTML = html;
  }
  tasksTab.toggleAttribute("data-open", tasksOpen);
}
tasksTab.addEventListener("pointerdown", (e) => e.target.closest("[data-tasks-toggle]") && e.preventDefault());
tasksTab.addEventListener("click", (e) => {
  if (!e.target.closest("[data-tasks-toggle]") || !active) return;
  tasksOpen = !tasksOpen;
  renderTasks(active);
});

/** With the thread scrolled up and a one-line prompt not being typed in, the composer rests as one
 * row, as T3 Code's does, to show more of the thread. Like T3's, it comes to rest on a scroll, not
 * on a blur: pressing Send takes the focus, and a blur would move Send out from under the press.
 * A phone keeps the full box, as Phone-Thread draws it. */
let composerPressed = false;
function rest() {
  // Read only when it decides: reading the scroll lays the page out, and typing never rests.
  const away = () => threadView.scrollHeight - threadView.scrollTop - threadView.clientHeight > 40;
  const t = active && threadOf(active);
  const typing = document.activeElement === prompt || prompt.value.includes("\n");
  const phone = narrow(768);
  // A lane narrowed by the side panel rests as one row with the model, the mic and Send. A press in
  // the composer, or a menu open from it, holds the row or the full box, so what it points at stays put.
  const slim = composerPressed || !composerMenu.hidden ? composer.dataset.slim === "true" : !phone && composer.dataset.compact === "true" && !!t && !typing && approval.hidden && !t.attachments?.length && document.getElementById("chat").dataset.hero !== "true";
  const resting = !phone && !slim && !!t && !typing && approval.hidden && composerMenu.hidden && !t.attachments?.length && away();
  const changed = composer.dataset.slim !== String(slim) || composer.dataset.resting !== String(resting);
  if (composer.dataset.slim !== String(slim)) composer.dataset.slim = slim;
  if (composer.dataset.resting !== String(resting)) composer.dataset.resting = resting;
  hostControls();
  if (changed && !slim && !resting) {
    fitPrompt();
    if (composer.dataset.chips === "true") renderMirror();
  }
}
const BOX_NON_PROMPT = "button, a, input, select, textarea, label, [role='button'], #composer-menu, #tag-popover, #context-card, #attachments, #prompt-blocks";
const composerBox = composer.querySelector(".box");
composerBox.addEventListener("mousedown", (e) => {
  if (e.button !== 0 || e.target === prompt || e.target.closest(BOX_NON_PROMPT)) return;
  e.preventDefault();
  prompt.focus();
});
composerBox.addEventListener("click", (e) => {
  if (e.target === prompt || e.target.closest(BOX_NON_PROMPT)) return;
  if (window.getSelection?.()?.toString()) return;
  if (document.activeElement !== prompt) prompt.focus();
});
let pressTimer;
const releasePress = (ms) => {
  clearTimeout(pressTimer);
  pressTimer = setTimeout(() => {
    composerPressed = false;
    rest();
  }, ms);
};
composer.addEventListener("pointerdown", () => (composerPressed = true), true);
// A tap's click can come a task after its pointerup, so the click lets go, or a moment later.
for (const end of ["pointerup", "pointercancel"]) window.addEventListener(end, () => composerPressed && releasePress(400), true);
window.addEventListener("click", () => composerPressed && releasePress(0), true);
prompt.addEventListener("blur", () => setTimeout(rest, 0));
/** A resting composer hands its controls to the context strip under it, as T3 Code's does. */
const composerControls = composer.querySelector(".controls");
function hostControls() {
  const controls = composerControls;
  const footer = document.getElementById("composer-footer");
  const host = composer.dataset.resting === "true" && footer.querySelector(".spacer");
  if (host && controls.parentElement !== footer) host.before(controls);
  else if (!host && controls.parentElement !== composer.querySelector(".tools")) composer.querySelector(".tools").prepend(controls);
}
threadView.addEventListener("scroll", rest, { passive: true });
prompt.addEventListener("focus", rest);

function autosize() {
  fitPrompt();
  if (active) renderComposer(active);
}
/** The parts of the composer that follow what is typed. A keystroke draws only these. */
function renderTyped(tab) {
  fitPrompt();
  if (!tab) return;
  renderSend(tab);
  renderPills(tab);
  renderCompactPill(tab);
  rest();
  renderMirror();
  // "ultrathink" typed or deleted turns the effort label, on the desktop's button and the phone's chip.
  if (effortLabel(tab) === drawnEffort) return;
  renderControls(tab);
  if (typeof renderComposerChip === "function") renderComposerChip(tab);
}
prompt.addEventListener("input", () => {
  if (active) {
    saveDraft(active, prompt.value);
    const t = threadOf(active);
    if (t.recall !== null && prompt.value !== recallable(active)[t.recall]) t.recall = null;
  }
  renderTyped(active);
  clearQueuedNote();
  showTrigger();
  tagDismissed = false;
  showTagPopover();
});
prompt.addEventListener("keydown", (e) => {
  if (e.isComposing || e.keyCode === 229) return;
  if (tagKey(e)) return e.preventDefault();
  if (isTrigger() && triggerKey(e)) return e.preventDefault();
  if (deleteChip(e)) return e.preventDefault();
  if (promptCodeKey(e)) return e.preventDefault();
  const enter = composerEnterIntent(e, { promptText: prompt.value, shortcut: sendShortcut, touch: touchComposer(), isMac: IS_MAC, working: !!active && phaseOf(active) === "working" });
  if (enter === "new-thread") {
    e.preventDefault();
    return sendAndNewThread();
  }
  if (enter === "steer") {
    e.preventDefault();
    steer();
  } else if (enter === "send") {
    e.preventDefault();
    send();
  } else if (e.key === "Escape" && active && phaseOf(active) === "working" && !prompt.value) {
    e.preventDefault();
    stop();
  } else if ((e.key === "ArrowUp" || e.key === "ArrowDown") && !e.shiftKey && !e.altKey && !e.metaKey && !e.ctrlKey && recall(e.key === "ArrowUp" ? -1 : 1)) {
    e.preventDefault();
  } else if (e.key === "Tab" && e.shiftKey && active?.view.running && !active.menu && !active.dialog) {
    e.preventDefault();
    writeTo(active, SHIFT_TAB);
  }
});
document.getElementById("send").onclick = () => send();
document.getElementById("steer").onclick = () => steer();
document.getElementById("stop").onclick = () => stop();
// Keeping focus in the prompt on button press stops a phone keyboard from closing and moving the button out from under the tap before click fires.
composer.querySelector(".tools").addEventListener("mousedown", (e) => {
  if (e.button === 0 && e.target.closest("button")) e.preventDefault();
});

/** The thread's prompts, oldest first, without a prompt repeated right after itself. */
const recallable = (tab) => threadOf(tab).items.filter((i) => i.kind === "user" && i.text.trim()).map((i) => i.text).filter((text, i, all) => text !== all[i - 1]);

/** Steps through the thread's prompts, as T3 Code does: only from an empty prompt or one recalled,
 * with the caret on its first line going up or its last going down, and nothing attached. */
function recall(step) {
  const tab = active;
  if (!tab) return false;
  const t = threadOf(tab);
  const sent = recallable(tab);
  const at = t.recall ?? null;
  if (!sent.length || t.attachments?.length || (at === null ? prompt.value !== "" : prompt.value !== sent[at])) return false;
  if (step < 0 ? prompt.value.slice(0, prompt.selectionStart).includes("\n") : prompt.value.slice(prompt.selectionEnd).includes("\n")) return false;
  if (at === null && step > 0) return false;
  const next = at === null ? sent.length - 1 : at + step;
  if (next < 0) return true;
  t.recall = next < sent.length ? next : null;
  prompt.value = t.recall === null ? "" : sent[t.recall];
  prompt.setSelectionRange(prompt.value.length, prompt.value.length);
  autosize();
  return true;
}

// Typing into a menu would filter its options or pick one, so the prompt waits for an answer.
function waitsOnMenu(tab) {
  if (!tab.menu) return false;
  approval.animate([{ transform: "translateX(-4px)" }, { transform: "translateX(4px)" }, { transform: "none" }], 180);
  return true;
}

async function send() {
  const tab = active;
  if (!tab) return toggleProjects();
  // Sending ends a dictation session and keeps everything said so far.
  if (typeof dictationOnSend === "function") dictationOnSend();
  if (!tab.view.running) {
    // Typing something else in a thread still offering to continue leaves the old turn undone.
    if ((prompt.value.trim() || threadOf(tab).attachments?.length) && resumeOffered(tab)) await declineResume(tab);
    return startTab(tab);
  }
  if (tab.answering || composer.dataset.sending === "true") return;
  const t = threadOf(tab);
  const files = t.attachments ?? [];
  const text = [expandChips(tab, prompt.value).trim(), ...files.map((f) => f.text ?? escapePath(f.path))].filter(Boolean).join(" ");
  if (tab.menu && menuKind(tab.menu) === "question" && !files.length) {
    const tabs = questionTabs(tab);
    return questionStep(tab, !tabs || tabs.at >= tabs.headers.length - 1 ? "submit" : "next");
  }
  if (tab.menu) {
    const menu = tab.menu;
    const chosen = menu.options.find((o) => o.chosen);
    if (!text && freeOption(menu) && chosen && chosen !== freeOption(menu)) return chooseOption(tab, chosen.n, chosen.label);
    if (!text || files.length || !(await answerWith(tab, text))) return waitsOnMenu(tab);
    return clearComposer(tab);
  }
  if (!text || sendBlocked(tab)) return;
  // The words as typed, before attachment paths; a slash command writes no prompt to wait for.
  const typed = expandChips(tab, prompt.value).trim();
  const waiting = typed && !files.length ? pendingMatch(t, typed) : null;
  if (waiting) {
    clearComposer(tab);
    showComposerNote("Already queued.");
    queuedNoteFor = waiting.id;
    return;
  }
  tab.prompts = (tab.prompts ?? 0) + 1;
  const draft = prompt.value;
  const chips = { ...chipsOf(tab) };
  const compactFirst = !!compactOffer(tab) && !t.keepHistory && !/^\/compact\b/.test(text);
  composer.dataset.sending = "true";
  if (!(await closeClaudeDialog(tab))) {
    delete composer.dataset.sending;
    return showComposerNote("Claude's dialog didn't close. Your message is still here.", true);
  }
  clearComposer(tab, false);
  const row = typed && !typed.startsWith("/") ? raisePending(tab, t, typed) : null;
  try {
    // claude takes the message typed while it compacts as the next prompt.
    if (compactFirst) await callOn(tab.machine, { cmd: "prompt", tab: tab.view.id, text: "/compact" });
    await callOn(tab.machine, { cmd: "prompt", tab: tab.view.id, text });
    if (row) markSent(tab, row);
    for (const f of files) if (f.url) URL.revokeObjectURL(f.url);
  } catch (e) {
    // The socket dropped after the machine may have typed it: the draft stays gone, and the row asks.
    if (row && LOST.test(String(e))) {
      row.state = "unconfirmed";
      for (const f of files) if (f.url) URL.revokeObjectURL(f.url);
    } else {
      dropPending(tab, t, row);
      Object.assign(t, { attachments: files });
      Object.assign(chipsOf(tab), chips);
      saveDraft(tab, draft);
      if (active === tab) prompt.value = draft;
      showComposerNote(String(e), true);
    }
  } finally {
    delete composer.dataset.sending;
    autosize();
  }
  if (row && active === tab) renderThread();
  setTimeout(() => fetchThread(tab), 300);
}

/** The hub link dropping with a call out: the message may or may not have reached the machine. */
const LOST = /lost the connection to the hub/;
/** A pending row older than this no longer blocks the same words, so a prompt claude dropped can go again. */
const PENDING_GUARD_MS = 120_000;
let pendingSeq = 0;

/** The pending row still waiting for `text`, so a second send would type it twice. */
const pendingMatch = (t, text) => t.pending?.find((p) => squashed(p.text) === squashed(text) && Date.now() - p.at < PENDING_GUARD_MS);

/** The row whose "Already queued." the composer shows, if it still does. */
let queuedNoteFor = null;

/** Takes the "Already queued." note down: the row it names settled or was dropped (`ids`), or the
 * draft changed (no `ids`). Any other note stays. */
function clearQueuedNote(ids) {
  if (queuedNoteFor === null || (ids && !ids.includes(queuedNoteFor))) return;
  showComposerNote("");
}

/** The prompt call went through: the row is a message in claude's hands, and drawn again as stale
 * if the transcript still lacks it after PENDING_STALE_MS on an idle tab. */
function markSent(tab, row) {
  row.sent = true;
  row.sentAt = Date.now();
  setTimeout(() => active === tab && threadOf(tab).pending?.includes(row) && renderThread(), PENDING_STALE_MS + 50);
}

/** Shows `text` as sent at once, in the thread, until the transcript has it. */
function raisePending(tab, t, text) {
  const row = { id: `pending:${++pendingSeq}`, text, at: Date.now(), state: "sending", sent: false };
  t.pending = [...(t.pending ?? []), row];
  if (active === tab) renderThread();
  return row;
}

function dropPending(tab, t, row) {
  if (!row) return;
  t.pending = (t.pending ?? []).filter((p) => p !== row);
  clearQueuedNote([row.id]);
  if (active === tab) renderThread();
}

/** "Send again" on a pending row: types its words once more, whatever the row's guard says. */
async function sendAgain(tab, id) {
  const t = threadOf(tab);
  const row = t.pending?.find((p) => p.id === id);
  if (!row || row.again) return;
  const why = sendBlocked(tab);
  if (why) return showComposerNote(why, true);
  Object.assign(row, { again: true, state: "sending", sent: false, at: Date.now() });
  if (active === tab) renderThread();
  try {
    await callOn(tab.machine, { cmd: "prompt", tab: tab.view.id, text: row.text });
    markSent(tab, row);
  } catch (e) {
    row.state = "unconfirmed";
    row.sent = false;
    if (!LOST.test(String(e))) showComposerNote(String(e), true);
  } finally {
    row.again = false;
  }
  if (active === tab) renderThread();
  setTimeout(() => fetchThread(tab), 300);
}

/** Why Send can't go now, in T3 Code's words: the hub link is down, or the machine is offline. */
function sendBlocked(tab) {
  if (threadOf(tab).preparing) return "Preparing worktree";
  if (tab.machine !== LOCAL && document.body.dataset.hub === "offline") return "Connecting";
  if (machines.get(tab.machine)?.view.online === false) return "Environment disconnected";
  return null;
}

/** The working line Claude Code and Codex show until Esc has ended the turn. */
const INTERRUPTIBLE = /esc to interrupt/i;

/** Send now: ends the running turn with Esc, as steering in the terminal does, then sends the prompt
 * at once instead of queueing it. Anything else, an open menu or an idle thread, is a plain send. */
async function steer() {
  const tab = active;
  if (!tab || tab.menu || phaseOf(tab) !== "working") return send();
  if ((!prompt.value.trim() && !threadOf(tab).attachments?.length) || composer.dataset.sending === "true") return;
  const why = sendBlocked(tab);
  if (why) return showComposerNote(why, true);
  const working = () => {
    try {
      return screenLines(tab).some((l) => INTERRUPTIBLE.test(l));
    } catch {
      return false;
    }
  };
  await writeTo(tab, "\x1b");
  await until(() => !working(), 3000);
  // A thread opened meanwhile has its own draft, which this Send now must not send.
  if (active === tab) await send();
}

/** T3 Code's ⌘⌥Enter: sends the prompt, then opens a new thread in the same project. */
async function sendAndNewThread() {
  const tab = active;
  if (!tab || (!prompt.value.trim() && !threadOf(tab).attachments?.length)) return;
  await send();
  if (active === tab && !prompt.value.trim()) newThreadIn(tab);
}

function clearComposer(tab, revoke = true) {
  const t = threadOf(tab);
  if (revoke) for (const f of t.attachments ?? []) if (f.url) URL.revokeObjectURL(f.url);
  t.attachments = [];
  t.recall = null;
  saveDraft(tab, "");
  if (tab === active) {
    prompt.value = "";
    autosize();
  }
}

// Esc ends the turn but leaves background agents and workflows running, so claude's ctrl+x ctrl+k
// stops them first. Their "stopped by the user" notices then wake claude for a turn of its own,
// which a second Esc ends, unless a prompt went out to that thread in between: `tab.prompts` counts
// the prompts the page sent it.
const KILL_AGENTS = "\x18\x0b";
async function stop(tab = active) {
  if (!tab) return;
  const sent = tab.prompts ?? 0;
  for (const keys of [KILL_AGENTS, KILL_AGENTS, "\x1b"]) {
    await writeTo(tab, keys);
    await new Promise((r) => setTimeout(r, 300));
  }
  await new Promise((r) => setTimeout(r, 1200));
  if ((tab.prompts ?? 0) === sent) writeTo(tab, "\x1b");
}

const escapePath = (p) => p.replace(/[^\w@%+=:,./-]/g, "\\$&");

/** Files attached to the thread show above the prompt and go out as escaped paths with it,
 * which claude reads as attachments. */
function insertPaths(paths, files = [], tab = active) {
  if (!tab) return;
  const t = threadOf(tab);
  t.attachments = [...(t.attachments ?? []), ...paths.map((path, i) => ({
    path,
    name: files[i]?.name ?? path.split(/[\\/]/).pop(),
    url: files[i]?.type.startsWith("image/") ? URL.createObjectURL(files[i]) : null,
    size: files[i]?.size ?? null,
    file: files[i] ?? null,
  }))];
  if (tab === active) {
    renderComposer(active);
    prompt.focus();
  }
  renderSidebar();
}
document.getElementById("composer-attach").onclick = () => document.getElementById("attach").click();
// A picture pasted into the composer joins the strip above it, on this machine too, where the
// terminal view instead hands claude the clipboard with Ctrl+V.
window.addEventListener("paste", (e) => {
  const types = [...(e.clipboardData?.types ?? [])];
  if (!guiOn() || !active || e.target !== prompt || types.includes("text/plain") || !types.includes("Files")) return;
  e.preventDefault();
  e.stopImmediatePropagation();
  attachFiles(active, [...e.clipboardData.files]);
}, true);

const attachmentsRow = document.getElementById("attachments");
const formatSize = (n) => (n == null ? "" : n < 1024 ? `${n} B` : n < 1024 ** 2 ? `${(n / 1024).toFixed(1).replace(/\.0$/, "")} KB` : `${(n / 1024 ** 2).toFixed(1).replace(/\.0$/, "")} MB`);
/** As T3 Code shows them: pictures as 64px tiles that open full size, other files as rows. */
function renderAttachments(t) {
  const files = t?.attachments ?? [];
  attachmentsRow.hidden = !files.length;
  const key = JSON.stringify(files.map((f) => [f.path, f.name]));
  if (attachmentsRow.dataset.key === key) return;
  attachmentsRow.dataset.key = key;
  const tiles = files.map((f, i) => [f, i]).filter(([f]) => f.url);
  const rows = files.map((f, i) => [f, i]).filter(([f]) => !f.url);
  attachmentsRow.innerHTML = `${tiles.length ? `<div class="tiles">${tiles.map(([f, i]) => `<span class="tile" title="${esc(f.path)}"><button type="button" class="zoom" data-zoom="${i}" aria-label="Preview ${esc(f.name)}"><img src="${esc(f.url)}" alt="${esc(f.name)}"></button>
      <button type="button" class="remove" data-remove="${i}" aria-label="Remove ${esc(f.name)}" title="Remove ${esc(f.name)}">${icon("x")}</button></span>`).join("")}</div>` : ""}
    ${rows.length ? `<div class="rows">${rows.map(([f, i]) => `<div class="file" title="${esc(f.path)}">${f.icon ? icon(f.icon) : fileTypeIcon(f.name)}<button type="button" class="name" data-preview="${i}"${f.file ? "" : " disabled"}>${esc(f.name)}</button>
      <span class="size">${formatSize(f.size)}</span>${f.action ? `<button type="button" class="remove" data-attachment-action="${i}" aria-label="${esc(f.action.label)}" title="${esc(f.action.label)}">${icon(f.action.icon)}</button>` : ""}<button type="button" class="remove" data-remove="${i}" aria-label="Remove ${esc(f.name)}" title="Remove ${esc(f.name)}">${icon("x")}</button></div>`).join("")}</div>` : ""}`;
}
const filePreview = Object.assign(document.createElement("div"), { id: "file-preview", hidden: true });
document.body.append(filePreview);
/** T3 Code's preview of an attached file: its text, or a note that it can't be shown. */
async function previewFile(f) {
  const text = f.size <= 1 << 20 ? await f.file.text().catch(() => null) : null;
  const shown = text !== null && !/\u0000/.test(text.slice(0, 4096));
  filePreview.innerHTML = `<div class="sheet" role="dialog" aria-label="${esc(f.name)}"><header>${fileTypeIcon(f.name)}<span class="name">${esc(f.name)}</span><span class="size">${formatSize(f.size)}</span>
      <button type="button" class="icon" data-close aria-label="Close">${icon("x")}</button></header>${shown ? `<pre>${esc(text)}</pre>` : `<p class="none">No preview for this file.</p>`}</div>`;
  filePreview.hidden = false;
}
filePreview.onclick = (e) => (e.target === filePreview || e.target.closest("[data-close]")) && (filePreview.hidden = true);
window.addEventListener("keydown", (e) => e.key === "Escape" && !filePreview.hidden && ((filePreview.hidden = true), e.stopPropagation()), true);
attachmentsRow.addEventListener("click", (e) => {
  const t = active && threadOf(active);
  const zoom = e.target.closest("[data-zoom]");
  if (zoom && t) return zoomImage(t.attachments[zoom.dataset.zoom].url);
  const preview = e.target.closest("[data-preview]");
  if (preview && t) return previewFile(t.attachments[preview.dataset.preview]);
  const remove = e.target.closest("[data-remove]");
  if (!remove || !t) return;
  const [gone] = t.attachments.splice(Number(remove.dataset.remove), 1);
  if (gone?.url) URL.revokeObjectURL(gone.url);
  renderComposer(active);
  prompt.focus();
});

const composerMenu = document.getElementById("composer-menu");
/** Opens a menu of `entries` above `anchor`: rows `{ label, hint, run, cls, icon, checked, badge,
 * remove }`, and `{ heading }`, `{ note }` and `{ rule: true }` between them. */
function openMenu(anchor, entries, kind = "") {
  composerMenu.dataset.kind = kind;
  composerMenu.replaceChildren(...entries.map((entry) => menuRow(entry)));
  composerMenu.hidden = false;
  placeMenu(anchor);
}
function menuRow({ label, hint, run, cls, icon: name, checked, remove, disabled, badge, heading, note, rule }, menu = composerMenu) {
  if (heading || note || rule) return Object.assign(document.createElement(rule ? "hr" : "p"), { className: heading ? "heading" : note ? "note" : "rule", textContent: heading ?? note ?? "" });
  const b = document.createElement("button");
  b.type = "button";
  b.className = `${cls ?? ""}${checked ? " checked" : ""}`;
  b.disabled = !!disabled;
  b.innerHTML = `${name ? icon(name, "lead") : ""}<span class="text"><span class="label">${esc(label)}${badge ? `<span class="badge">${esc(badge)}</span>` : ""}</span>${hint ? `<span class="hint">${esc(hint)}</span>` : ""}</span>
    ${checked ? icon("check", "check") : ""}${remove ? `<span class="remove" title="Delete">${icon("x")}</span>` : ""}`;
  b.onclick = (e) => {
    menu.hidden = true;
    if (remove && e.target.closest(".remove")) return remove();
    run();
  };
  return b;
}
function placeMenu(anchor) {
  composerMenu.style.top = composerMenu.style.bottom = "";
  const box = composerMenu.offsetParent?.getBoundingClientRect();
  const at = anchor.getBoundingClientRect();
  if (!box) return;
  composerMenu.style.left = "";
  composerMenu.style.right = "";
  const left = at.left - box.left;
  if (left + composerMenu.offsetWidth > box.width) composerMenu.style.right = "0px";
  else composerMenu.style.left = `${Math.max(0, left)}px`;
}
window.addEventListener("mousedown", (e) => {
  const keeps = isTrigger() ? "#composer-menu, #prompt" : "#composer-menu, #model-button, #composer-chip, #more-button, #mode-button, #traits-button, #stash, #composer-footer .branch, #composer-footer .where, [data-hero-project], [data-approval-more]";
  if (!composerMenu.hidden && !e.target.closest(keeps)) composerMenu.hidden = true;
}, true);
window.addEventListener("keydown", (e) => {
  if (composerMenu.hidden || e.key !== "Escape" || isTrigger()) return;
  composerMenu.hidden = true;
  e.preventDefault();
  e.stopPropagation();
  prompt.focus();
}, true);

function sendSlash(tab, text) {
  if (!tab || waitsOnMenu(tab)) return false;
  (async () => {
    if (!(await closeClaudeDialog(tab))) throw "Claude's dialog didn't close.";
    await callOn(tab.machine, { cmd: "prompt", tab: tab.view.id, text });
    setTimeout(() => fetchThread(tab), 400);
  })().catch((e) => showComposerNote(String(e), true));
  return true;
}

/** Runs `run` once claude takes a command: now while it waits for a prompt, else when the turn
 * or its menu ends, as T3 Code applies a pick to the next turn. */
function whenIdle(tab, run) {
  const t = threadOf(tab);
  if (phaseOf(tab) !== "working" && !tab.menu && !tab.answering && !t.onIdle?.length) return run();
  (t.onIdle ??= []).push(run);
  showComposerNote(`This applies once ${agentOf(tab)} finishes the turn.`);
}
function drainIdle(tab) {
  const t = threadOf(tab);
  if (!t.onIdle?.length || t.draining || phaseOf(tab) === "working" || tab.menu || tab.answering) return;
  t.draining = true;
  showComposerNote("");
  (async () => {
    while (t.onIdle.length) await t.onIdle.shift()();
  })().finally(() => (t.draining = false));
}

/** Opens claude's own `command` menu with the banner held back, lets `steer` answer it once
 * `open` sees it on the screen, and waits for it to close. */
async function throughMenu(tab, command, open, steer) {
  tab.answering = true;
  tab.menu = null;
  renderComposer(tab);
  try {
    await callOn(tab.machine, { cmd: "prompt", tab: tab.view.id, text: command });
    if (!(await until(() => open(screenLines(tab)), 5000))) throw `claude didn't open ${command}`;
    await steer(open(screenLines(tab)));
    if (!(await until(() => !open(screenLines(tab)), 3000))) throw `claude's ${command} menu didn't close`;
    return true;
  } catch (e) {
    if (open(screenLines(tab))) await writeTo(tab, "\x1b");
    showComposerNote(String(e), true);
    return false;
  } finally {
    tab.answering = false;
    tab.menu = terminalMenu(tab);
    if (tab === active) renderComposer(tab);
    renderSidebar();
    setTimeout(() => fetchThread(tab), 400);
  }
}

function modelName(tab) {
  const t = threadOf(tab);
  return t.picked ?? t.items.findLast((i) => i.kind === "model")?.name ?? "Default";
}
/** Claude's models as the machine's catalog lists them, newest first. `menu` names the row of
 * claude's own /model menu that picks one for the session alone; a model it doesn't list restarts
 * claude with --model. A machine with the live OpenCode Go list sends it in `account.models`,
 * so new gateway models show up without a T3 Code release; the static list is only the fallback. */
const modelsForAccount = (account) => (account?.models?.length ? account.models : account?.auth === "opencode-go" ? OPENCODE_GO_MODELS : account?.provider === "antigravity" ? [] : CLAUDE_FALLBACK_MODELS);
/** Claude's models where no account is at hand: the active machine's, else any machine's. */
function claudeModels() {
  const listed = (m) => m?.accounts?.find((a) => a.provider === "claude" && a.auth !== "opencode-go" && a.models?.length)?.models;
  return listed(machines.get(active?.machine)) ?? [...machines.values()].map(listed).find(Boolean) ?? CLAUDE_FALLBACK_MODELS;
}
/** OpenCode Go's models where no account is at hand, for the way-of-working page. */
function goModels() {
  const listed = (m) => m?.accounts?.find((a) => a.provider === "claude" && a.auth === "opencode-go" && a.models?.length)?.models;
  return listed(machines.get(active?.machine)) ?? [...machines.values()].map(listed).find(Boolean) ?? OPENCODE_GO_MODELS;
}
/** The models Google serves the Antigravity accounts, none where no machine has one signed in. */
function antigravityModels() {
  const listed = (m) => m?.accounts?.find((a) => a.provider === "antigravity" && a.models?.length)?.models;
  return listed(machines.get(active?.machine)) ?? [...machines.values()].map(listed).find(Boolean) ?? [];
}
/** Hands claude's /model menu on `tab`'s screen to its machine, which keeps the models it names,
 * so one Claude Code adds shows up without a pinned release. Each menu goes once per machine. */
function learnModelMenu(tab, lines, menu) {
  const m = machines.get(tab.machine);
  const seen = menu.options.map((o) => o.head).join("\n");
  if (!m || m.modelMenuSeen === seen) return;
  m.modelMenuSeen = seen;
  callOn(tab.machine, { cmd: "learn_model_menu", lines }).then((models) => {
    for (const a of m.accounts ?? []) if (a.provider === "claude" && a.auth !== "opencode-go") a.models = models;
    if (!composerMenu.hidden && composerMenu.dataset.kind === "models" && active) renderModels(active);
  }, () => {});
}
const modelsFor = (tab) => modelsForAccount(accountOf(tab.machine, tab.view.account));
const modelOf = (tab) => {
  const name = modelName(tab);
  return modelsFor(tab).find((m) => m.name === name || m.slug === name || m.name === `Claude ${name}`) ?? null;
};
/** The signed-in accounts the model picker can run under: every one, where one of another provider
 * starts a new session told the conversation (`startsOver`). The global Orchestrator keeps to its own,
 * and so does a conversation on an older machine, which starts no new session for it. */
function modelAccounts(tab) {
  const targets = switchTargets(tab, tab.view.holds_conversation !== undefined);
  const accounts = (machines.get(tab.machine)?.accounts ?? []).filter((a) => a.id === tab.view.account || targets.includes(a));
  if (!accounts.length) return [{ id: DEFAULT_ACCOUNT, name: "Claude Code", auth: "login", provider: "claude", provider_name: "Claude Code", signed_in: true }];
  return accounts.sort((a, b) => Number(b.id === tab.view.account) - Number(a.id === tab.view.account));
}
/** Whether a pick of `account` leaves the thread's conversation: another provider can't resume it, so
 * it starts a new session there that is told the conversation as text. */
const startsOver = (tab, account) => holdsConversation(tab) && account.provider !== conversationProvider(tab);
/** The company whose servers get what `account`'s sessions are told. */
const companyOf = (account) => (account?.auth === "opencode-go" ? "OpenCode" : account?.provider === "antigravity" ? "Google" : "Anthropic");
const providerLabel = (account) => {
  if (account.auth === "opencode-go") return "OpenCode Go";
  const provider = account.provider === "antigravity" ? "Antigravity" : "Claude";
  return account.builtin || account.id === DEFAULT_ACCOUNT ? provider : `${provider} · ${account.name}`;
};
/** Claude's /model menu: the numbered rows under "Select model", ❯ on the chosen one. Its effort
 * and fast mode lines under the rows keep `menuOn` from reading it. */
function modelMenuOn(lines) {
  if (!/Esc to cancel/.test(lines.findLast((l) => l.trim()) ?? "")) return null;
  const top = lines.findLastIndex((l) => /^\s*Select model\s*$/.test(l));
  const rows = top < 0 ? [] : lines.slice(top + 1).map((l) => l.match(/^\s*(❯)?\s*(\d+)\.\s+(.*)$/)).filter(Boolean);
  return rows.length ? { options: rows.map((m) => ({ n: Number(m[2]), head: m[3].trim(), chosen: !!m[1] })) } : null;
}

/** A model T3 Code lists is picked from claude's /model menu with "s", for this session alone,
 * since Enter there saves it as every session's default. The machine sets a model no such menu
 * names, or one from another account. */
async function pickModel(tab, model, account) {
  if (!model || !account) return;
  composerMenu.hidden = true;
  const same = account.id === tab.view.account;
  if (same && modelOf(tab) === model) return;
  const done = (ok) => {
    if (!ok) return;
    threadOf(tab).picked = account.auth === "opencode-go" ? model.name : model.name.replace(/^Claude /, "");
    if (tab === active) renderComposer(tab);
  };
  const setModel = (extra) => {
    refit(tab);
    return callOn(tab.machine, { cmd: "set_model", tab: tab.view.id, model: model.slug, cols: tab.term.cols, rows: tab.term.rows, account: account.id, ...extra })
      .then(() => refreshTabs(tab.machine))
      .then(() => done(true), (e) => showComposerNote(String(e), true));
  };
  if (startsOver(tab, account)) {
    const from = accountOf(tab.machine, tab.view.conversation_account ?? tab.view.account);
    const ok = await confirmAction(
      `Continue on ${esc(account.provider_name)}?`,
      `${esc(account.provider_name)} can't resume a conversation of ${esc(from?.provider_name ?? "Claude Code")}. A new session starts there with ${esc(model.name)}. Its first prompt is what was said in this conversation, up to its last 30,000 characters, sent from ${companyOf(from)} to ${companyOf(account)}.`,
      "Continue there",
    );
    if (!ok) return focusInput();
    // Sent now, not when the turn ends: the machine refuses it while the agent works, and the note says so.
    return setModel({ new_conversation: true });
  }
  if (!same || !model.menu) return whenIdle(tab, () => setModel({}));
  whenIdle(tab, async () =>
    done(await throughMenu(tab, "/model", modelMenuOn, async (menu) => {
      const option = menu.options.find((o) => o.head.split(/\s/)[0] === model.menu);
      if (!option) throw `claude's /model menu has no ${model.menu}`;
      await writeTo(tab, arrowsTo(menu, option.n));
      await until(() => modelMenuOn(screenLines(tab))?.options.find((o) => o.chosen)?.n === option.n);
      await writeTo(tab, "s");
    })),
  );
}

let modelFavorites = [];
try {
  modelFavorites = JSON.parse(load("gui-model-favorites")) ?? [];
} catch {}
const modelPicker = { provider: "", search: "", legacy: false, highlight: 0 };

/** T3 Code's model picker: a provider rail with Favorites and every signed-in Claude Code or
 * OpenCode Go account, a search, and the models with their NEW badge, a check on the current one
 * and a star. */
function openModels(anchor) {
  const tab = active;
  if (!tab) return;
  const loaded = machines.get(tab.machine)?.accounts;
  const missing = tab.view.account !== DEFAULT_ACCOUNT && !accountOf(tab.machine, tab.view.account);
  if (!loaded || missing) {
    composerMenu.hidden = false;
    composerMenu.dataset.kind = "models";
    composerMenu.innerHTML = `<p class="none">Loading models…</p>`;
    placeMenu(anchor);
    accountsOf(tab.machine, true).then(() => {
      if (active !== tab || composerMenu.hidden) return;
      if (tab.view.account !== DEFAULT_ACCOUNT && !accountOf(tab.machine, tab.view.account)) {
        composerMenu.innerHTML = `<p class="none">Account is not available on this machine.</p>`;
        return;
      }
      openModels(anchor);
    }).catch((e) => {
      composerMenu.innerHTML = `<p class="none">${esc(String(e))}</p>`;
    });
    return;
  }
  const accounts = modelAccounts(tab);
  const current = accounts.find((a) => a.id === tab.view.account) ?? accounts[0];
  Object.assign(modelPicker, { provider: current?.id ?? "favorites", search: "", highlight: 0, legacy: !!modelOf(tab)?.legacy });
  composerMenu.dataset.kind = "models";
  const providers = accounts.map((a) => {
    return `<button type="button" data-provider="${esc(a.id)}" title="${esc(`${a.name} · ${a.provider_name}`)}" aria-label="${esc(`${a.name}, ${a.provider_name}`)}">${icon(accountIcon(a))}</button>`;
  }).join("");
  composerMenu.innerHTML = `<nav class="providers" aria-label="Providers"><button type="button" data-provider="favorites" title="Favorites" aria-label="Favorites">${icon("star")}</button><span class="rule"></span>${providers}</nav>
    <div class="pane"><input class="search" placeholder="Search models..." autocomplete="off" spellcheck="false"><div class="list" role="listbox"></div></div>`;
  composerMenu.hidden = false;
  placeMenu(anchor);
  const search = composerMenu.querySelector(".search");
  search.oninput = () => {
    Object.assign(modelPicker, { search: search.value.trim().toLowerCase(), highlight: 0 });
    renderModels(tab);
  };
  search.onkeydown = (e) => {
    const rows = [...composerMenu.querySelectorAll(".list [data-row]")];
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      modelPicker.highlight = (modelPicker.highlight + (e.key === "ArrowDown" ? 1 : -1) + rows.length) % rows.length;
      renderModels(tab);
    } else if (e.key === "Enter") {
      e.preventDefault();
      rows[modelPicker.highlight]?.click();
    } else if (e.key === "Escape") {
      composerMenu.hidden = true;
      prompt.focus();
    } else if (e.key === "ArrowLeft" && !search.value) composerMenu.querySelector(`[data-provider="${modelPicker.provider}"]`)?.focus();
    e.stopPropagation();
  };
  composerMenu.querySelector(".providers").onclick = (e) => {
    const b = e.target.closest("[data-provider]");
    if (!b) return;
    Object.assign(modelPicker, { provider: b.dataset.provider, highlight: 0 });
    renderModels(tab);
    search.focus();
  };
  composerMenu.querySelector(".list").onclick = (e) => {
    const fav = e.target.closest("[data-fav]");
    if (fav) {
      const slug = fav.dataset.fav;
      modelFavorites = modelFavorites.includes(slug) ? modelFavorites.filter((s) => s !== slug) : [...modelFavorites, slug];
      save("gui-model-favorites", JSON.stringify(modelFavorites));
      return renderModels(tab);
    }
    const row = e.target.closest("[data-row]");
    if (!row) return;
    if (row.dataset.row === "legacy") {
      modelPicker.legacy = !modelPicker.legacy;
      return renderModels(tab);
    }
    const account = accountOf(tab.machine, row.dataset.account);
    pickModel(tab, modelsForAccount(account).find((m) => m.slug === row.dataset.row), account);
  };
  renderModels(tab);
  search.focus();
}

function renderModels(tab) {
  const { provider, search, legacy, highlight } = modelPicker;
  const accounts = modelAccounts(tab);
  for (const b of composerMenu.querySelectorAll("[data-provider]")) b.setAttribute("aria-pressed", b.dataset.provider === provider);
  const current = modelOf(tab);
  const selected = accounts.find((a) => a.id === provider) ?? accounts.find((a) => a.id === tab.view.account) ?? accounts[0];
  const models = modelsForAccount(selected);
  const row = (m, account) => {
    const checked = account.id === tab.view.account && !!current && (m.slug === current.slug || m.name === current.name);
    const favorited = modelFavorites.includes(m.slug);
    return `<div class="model${m.free ? " is-free" : ""}" data-row="${esc(m.slug)}" data-account="${esc(account.id)}" role="option"><div class="text"><div class="name"><span>${esc(m.name)}</span>${m.free ? `<span class="free" aria-label="Free model">Free</span>` : ""}${m.new ? `<span class="new" aria-label="New model">New</span>` : ""}</div>
      <div class="sub">${icon(accountIcon(account))}<span>${esc(providerLabel(account))}</span></div></div>${checked ? icon("check", "check") : ""}
      <button type="button" class="fav${favorited ? " on" : ""}" data-fav="${esc(m.slug)}" aria-label="${favorited ? "Remove from favorites" : "Add to favorites"}" title="${favorited ? "Remove from favorites" : "Add to favorites"}">${icon("star")}</button></div>`;
  };
  // A model id can exist under two providers or auths. Prefer the tab's own account for repetition.
  const grouped = () => {
    const found = new Map();
    for (const account of accounts) for (const model of modelsForAccount(account)) {
      const key = `${account.provider}:${account.auth}:${model.slug}`;
      if (!found.has(key) || account.id === tab.view.account) found.set(key, { model, account });
    }
    return [...found.values()];
  };
  let rows;
  if (search) rows = grouped().filter(({ model }) => `${model.name} ${model.slug}`.toLowerCase().includes(search)).map(({ model, account }) => row(model, account));
  else if (provider === "favorites") rows = grouped().filter(({ model }) => modelFavorites.includes(model.slug)).map(({ model, account }) => row(model, account));
  else if (selected?.auth === "opencode-go") {
    const favored = (m) => modelFavorites.includes(m.slug);
    rows = [...models.filter(favored), ...models.filter((m) => !favored(m))].map((m) => row(m, selected));
  } else {
    const favored = (m) => modelFavorites.includes(m.slug);
    const shown = [...models.filter(favored), ...models.filter((m) => !favored(m) && !m.legacy)];
    const old = models.filter((m) => m.legacy && !favored(m));
    rows = shown.map((m) => row(m, selected));
    if (old.length) rows.push(`<div class="model legacy" data-row="legacy" role="option" aria-expanded="${legacy}"><div class="text"><div class="name">Legacy models</div><div class="sub"><span>${old.length} models</span></div></div>${icon("chevron-right", "chev")}</div>`);
    if (legacy) rows.push(...old.map((m) => row(m, selected)));
  }
  const list = composerMenu.querySelector(".list");
  list.innerHTML = rows.join("") || `<p class="none">${provider === "favorites" && !search ? "Star a model to keep it here." : "No models found"}</p>`;
  const lit = list.querySelectorAll("[data-row]")[Math.min(highlight, list.querySelectorAll("[data-row]").length - 1)];
  lit?.classList.add("highlight");
  lit?.scrollIntoView({ block: "nearest" });
  markModelJumps(list);
}
document.getElementById("model-button").onclick = (e) => (composerMenu.hidden || composerMenu.dataset.kind !== "models" ? openModels(e.currentTarget) : (composerMenu.hidden = true));
onGuiKey("m", () => document.getElementById("model-button").click(), { shift: true });

/** Claude's effort marks by its prompt box, such as "◐ medium · ultracode · /effort", and
 * "↯ /fast" on its rule while fast mode is on. */
function traitsOn(lines) {
  const bottom = lines.filter((l) => l.trim()).slice(-8);
  const at = bottom.findLastIndex((l) => MARK.test(l));
  if (at < 0) return null;
  const [, effort, more] = bottom[at].match(MARK);
  return { effort, ultracode: more.includes("ultracode"), fast: /↯ \/fast/.test(bottom[at + 1] ?? "") };
}
const MARK = /[○◐●◉◈] (low|medium|high|xhigh|max)((?: · [\w-]+)*?) · \/effort/;
/** Claude's /effort menu: its levels, the one its ▲ points at, and whether Ultracode is on. */
function effortMenuOn(lines) {
  if (!/Esc to cancel/.test(lines.findLast((l) => l.trim()) ?? "")) return null;
  const row = lines.findLastIndex((l) => /^\s*low\s+medium\b/.test(l));
  if (row < 1 || !lines[row - 1].includes("▲")) return null;
  const levels = [...lines[row].matchAll(/\b(low|medium|high|xhigh|max)\b/g)];
  const arrow = lines[row - 1].indexOf("▲");
  const off = (m) => Math.abs(m.index + m[1].length / 2 - arrow);
  const at = levels.reduce((best, m, i) => (off(m) < off(levels[best]) ? i : best), 0);
  return { levels: levels.map((m) => m[1]), at, ultracode: /Ultracode\s+on\b/.test(lines[row - 1]) };
}

const ultrathinking = () => prompt.value.startsWith(ULTRATHINK);
/** "ultrathink" typed in the prompt itself, which claude reads as the deepest thinking. */
const ultrathinkInText = () => /\bultrathink\b/i.test(ultrathinking() ? prompt.value.slice(ULTRATHINK.length) : prompt.value);
function traitsLabel(tab) {
  const traits = tab.traits;
  if (!traits) return null;
  const effort = ultrathinking() || ultrathinkInText() ? "Ultrathink" : traits.ultracode ? "Ultracode" : REASONING[traits.effort];
  return traits.fast ? `${effort} Fast` : effort;
}
const effortChoice = (tab) => (ultrathinking() || ultrathinkInText() ? "ultrathink" : tab.traits?.ultracode ? "ultracode" : tab.traits?.effort);

/** Ultrathink goes into the prompt as T3 Code puts it; the rest go through claude's /effort menu
 * with "s", which sets them for this session alone, as T3 Code keeps them per thread. Antigravity's
 * /effort takes the level and is for its session alone as it is. */
function pickEffort(tab, effort) {
  const t = threadOf(tab);
  if (effort === "ultrathink") {
    if (!ultrathinking()) prompt.value = ULTRATHINK + prompt.value;
    saveDraft(tab, prompt.value);
    return autosize();
  }
  if (ultrathinking()) {
    prompt.value = prompt.value.slice(ULTRATHINK.length);
    saveDraft(tab, prompt.value);
    autosize();
  }
  const level = effort === "ultracode" ? "xhigh" : effort;
  const ultracode = effort === "ultracode";
  if (tab.traits?.effort === level && tab.traits.ultracode === ultracode) return;
  if (agentOf(tab) === "Antigravity") return whenIdle(tab, () => sendSlash(tab, `/effort ${level}`));
  whenIdle(tab, () =>
    throughMenu(tab, "/effort", effortMenuOn, async (menu) => {
      const to = menu.levels.indexOf(level);
      if (to < 0) throw `${modelName(tab)} has no ${REASONING[level]} effort`;
      await writeTo(tab, (to > menu.at ? "\x1b[C" : "\x1b[D").repeat(Math.abs(to - menu.at)));
      await until(() => effortMenuOn(screenLines(tab))?.at === to);
      if (menu.ultracode !== ultracode) {
        await writeTo(tab, "\t");
        await until(() => effortMenuOn(screenLines(tab))?.ultracode === ultracode);
      }
      await writeTo(tab, "s");
    }),
  );
  t.effortAsked = effort;
}
/** Fast mode, which claude's /fast turns on for the session and keeps as the default for new ones. */
function pickFast(tab, on) {
  if (!!tab.traits?.fast === on) return;
  whenIdle(tab, async () => {
    await callOn(tab.machine, { cmd: "prompt", tab: tab.view.id, text: `/fast ${on ? "on" : "off"}` });
    await until(() => !!traitsOn(screenLines(tab))?.fast === on, 4000);
  });
}

/** The Reasoning and Fast Mode groups, as T3 Code's traits menu and its "…" menu list them. */
function traitEntries(tab) {
  const model = modelOf(tab);
  const claude = agentOf(tab) === "Claude";
  const efforts = model?.efforts ?? (claude ? ALL_REASONING : []);
  const chosen = effortChoice(tab);
  const locked = ultrathinkInText() && !ultrathinking();
  const entries = [];
  if (efforts.length) {
    entries.push({ heading: "Reasoning" });
    if (locked) entries.push({ note: 'Your prompt contains "ultrathink" in the text. Remove it to change this option.' });
    entries.push(...efforts.map((e) => ({
      label: REASONING[e],
      badge: claude && e === "medium" ? "Default" : "",
      hint: e === "ultracode" ? "xhigh effort plus multi-agent workflow orchestration" : "",
      checked: chosen === e,
      disabled: locked,
      run: () => pickEffort(tab, e),
    })));
  }
  if (model?.fast ?? (!model && claude)) {
    if (entries.length) entries.push({ rule: true });
    entries.push({ heading: "Fast Mode" }, ...[true, false].map((on) => ({ label: on ? "On" : "Off", checked: !!tab.traits?.fast === on, run: () => pickFast(tab, on) })));
  }
  return entries;
}
const traitsButton = document.getElementById("traits-button");
traitsButton.onclick = (e) => {
  if (active && !composerMenu.hidden && composerMenu.dataset.kind === "traits") return (composerMenu.hidden = true);
  if (active?.traits) openMenu(e.currentTarget, traitEntries(active), "traits");
};
onGuiKey("e", () => {
  if (!traitsButton.closest("[hidden]") && getComputedStyle(traitsButton).display !== "none") traitsButton.click();
  else if (active?.traits) document.getElementById("more-button").click();
}, { shift: true });

const modeButton = document.getElementById("mode-button");
const planToggle = document.getElementById("plan-toggle");
/** The model the composer names: the thread's own, else the one its parent's delegate_task started it on. */
function chipModel(tab) {
  const own = modelName(tab);
  const parent = own === "Default" && parentOf(tab);
  return (parent && modelLabel(delegatedModels(parent).get(tab.view.id))) || own;
}
const tagHint = document.getElementById("tag-hint");
/** The effort the controls name for a running thread, which "ultrathink" in the prompt turns. */
const effortLabel = (tab) => (tab?.view.running && traitsLabel(tab)) || null;
/** The effort label renderControls drew last, so a keystroke redraws the controls only when it turns. */
let drawnEffort = null;
function renderControls(tab) {
  tagHint.hidden = !tab || !isGlobalOrchestratorTab(tab);
  const t = tab && threadOf(tab);
  const name = tab ? chipModel(tab) : "Default";
  const modelButton = document.getElementById("model-button");
  // An unchanged label is left alone: rewriting it swaps the node a press landed on, and WebKit then drops the click.
  const nameEl = modelButton.querySelector(".name");
  if (nameEl.textContent !== name) nameEl.textContent = name;
  const mark = accountIcon(tab && accountOf(tab.machine, tab.view.account));
  const markEl = modelButton.querySelector(".i");
  if (!markEl.classList.contains(mark)) markEl.outerHTML = icon(mark);
  modelButton.title = `${name} · ${bindingLabel("modelPicker.toggle") ?? ""}`;
  const label = (drawnEffort = effortLabel(tab));
  const traitsBlock = document.getElementById("traits-block");
  traitsBlock.hidden = !label || !traitEntries(tab).length;
  // A plain effort level reads "High effort" above phone width; the word is drawn by the stylesheet.
  const level = label && label === REASONING[tab.traits.effort];
  if (!traitsBlock.hidden) setHtml(traitsButton, `${icon("brain")}<span class="name"${level ? ` data-unit="effort"` : ""}>${esc(label)}</span>${icon("chevron-down")}`);
  traitsButton.setAttribute("aria-label", label ? (level ? `${label} effort` : label) : "Reasoning");
  const mode = tab?.view.running && MODES[tab.mode] && tab.mode;
  document.getElementById("mode-block").hidden = !mode;
  document.getElementById("more-button").hidden = !(tab?.view.running && (mode || label)) || composer.dataset.compact !== "true";
  if (!mode) return;
  const access = mode === "plan" ? t.access ?? "manual" : mode;
  const shown = JSON.stringify([access, mode]);
  if (modeButton.dataset.mode === shown) return;
  modeButton.dataset.mode = shown;
  modeButton.innerHTML = `${icon(MODES[access].icon)}<span class="name">${esc(MODES[access].label)}</span>${icon("chevron-down")}`;
  modeButton.title = `${MODES[access].hint} (${bindingLabel("composer.mode") ?? ""})`;
  const plan = mode === "plan";
  for (const seg of planToggle.children) {
    const on = (seg.dataset.planSeg === "plan") === plan;
    seg.setAttribute("aria-pressed", on);
    seg.title = seg.dataset.planSeg === "plan" ? "Plan mode" : "Build mode";
    if (!seg.firstChild) seg.innerHTML = seg.dataset.planSeg === "plan" ? `${icon("pencil-ruler")}<span class="name">Plan</span>` : `${icon("bot")}<span class="name">Build</span>`;
  }
}
const accessEntries = (tab) => {
  const mode = tab.mode === "plan" ? threadOf(tab).access ?? "manual" : tab.mode;
  return ACCESS.map((m) => ({ ...MODES[m], checked: mode === m, run: () => pickAccess(tab, m) }));
};
modeButton.onclick = (e) => {
  if (!composerMenu.hidden && composerMenu.dataset.kind === "access") return (composerMenu.hidden = true);
  if (active?.mode) openMenu(e.currentTarget, accessEntries(active), "access");
};
/** Build | Plan: the other segment switches. A phone shows only the current one, which switches. */
planToggle.onclick = (e) => {
  const seg = e.target.closest("[data-plan-seg]");
  if (!seg || !active) return;
  if ((seg.dataset.planSeg === "plan") !== (active.mode === "plan") || narrow(768)) togglePlan(active);
};
onGuiKey("a", () => {
  if (document.getElementById("mode-block").hidden) return;
  if (composer.dataset.compact === "true") document.getElementById("more-button").click();
  else modeButton.click();
}, { shift: true });

/** Full access needs claude restarted with permission checks off; the other modes are stops of
 * its Shift+Tab cycle. Picked while in Plan, a mode waits for the return to Build, as in T3 Code. */
async function pickAccess(tab, m) {
  const t = threadOf(tab);
  if (m === "bypass" && !tab.view.bypass) return setBypass(tab, true);
  if (tab.mode === "plan" && m !== "bypass") {
    t.access = m;
    return renderComposer(tab);
  }
  await pickMode(tab, m);
}
function togglePlan(tab) {
  pickMode(tab, tab.mode === "plan" ? threadOf(tab).access ?? "manual" : "plan");
}

/** Presses Shift+Tab, which cycles claude's mode, until the screen shows `want`, or the cycle comes
 * round without it. */
async function pickMode(tab, want) {
  if (waitsOnMenu(tab)) return;
  tab.cycling = true;
  const seen = new Set();
  while (terminalMode(tab) !== want && !seen.has(terminalMode(tab)) && !tab.menu) {
    const was = terminalMode(tab);
    seen.add(was);
    await writeTo(tab, SHIFT_TAB);
    if (!(await until(() => terminalMode(tab) !== was))) break;
  }
  tab.cycling = false;
  tab.mode = terminalMode(tab) ?? tab.mode;
  if (tab.mode && tab.mode !== "plan") threadOf(tab).access = tab.mode;
  if (tab === active) renderComposer(tab);
}

/** T3 Code folds Traits, Mode and Access into "…" once the composer is too narrow for them. */
document.getElementById("more-button").onclick = (e) => {
  const tab = active;
  if (!tab) return;
  if (!composerMenu.hidden && composerMenu.dataset.kind === "more") return (composerMenu.hidden = true);
  const traits = tab.traits ? traitEntries(tab) : [];
  const entries = traits.length ? [...traits, { rule: true }] : [];
  if (tab.mode) {
    const plan = tab.mode === "plan";
    entries.push({ heading: "Mode" }, { label: "Chat", checked: !plan, run: () => plan && togglePlan(tab) }, { label: "Plan", checked: plan, run: () => !plan && togglePlan(tab) });
    entries.push({ rule: true }, { heading: "Access" }, ...accessEntries(tab).map(({ label, checked, run }) => ({ label, checked, run })));
  }
  openMenu(e.currentTarget, entries, "more");
};
let lastBoxWidth = 0;
new ResizeObserver(([entry]) => {
  const width = entry.contentRect.width;
  composer.dataset.compact = width < 620;
  composer.dataset.narrow = width < 640;
  if (active) renderControls(active);
  rest();
  if (width !== lastBoxWidth) {
    lastBoxWidth = width;
    if (composer.dataset.resting !== "true" && composer.dataset.slim !== "true") {
      fitPrompt();
      if (composer.dataset.chips === "true") renderMirror();
    }
  }
}).observe(composerBox);

const formatTokens = (n) => (n < 1000 ? `${Math.round(n)}` : n < 10_000 ? `${(n / 1000).toFixed(1).replace(/\.0$/, "")}k` : n < 999_500 ? `${Math.round(n / 1000)}k` : `${(n / 1e6).toFixed(1).replace(/\.0$/, "")}m`);
const formatPercent = (p) => (p < 10 ? `${p.toFixed(1).replace(/\.0$/, "")}%` : `${Math.round(p)}%`);
/** How full the context window is after the last answer, as T3 Code's ring shows it. */
function contextOf(tab) {
  const context = threadOf(tab).context;
  if (!context) return null;
  const max = modelOf(tab)?.context ?? 1e6;
  return { ...context, max, percent: Math.min(100, (context.tokens / max) * 100) };
}
const contextMeter = document.getElementById("context-meter");
function renderContext(tab) {
  const context = tab && contextOf(tab);
  contextMeter.hidden = !context;
  if (!context) return;
  const circumference = 2 * Math.PI * 9.75;
  contextMeter.dataset.over = context.percent > 90;
  contextMeter.setAttribute("aria-label", `Context window ${formatPercent(context.percent)} used`);
  contextMeter.innerHTML = `<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9.75" class="track"/><circle cx="12" cy="12" r="9.75" class="used" stroke-dasharray="${circumference}" stroke-dashoffset="${circumference * (1 - context.percent / 100)}"/></svg>`;
  if (!contextCard.hidden) renderContextCard(tab);
}
const contextCard = Object.assign(document.createElement("div"), { id: "context-card", hidden: true });
composer.querySelector(".box").append(contextCard);
function renderContextCard(tab) {
  const context = contextOf(tab);
  if (!context) return (contextCard.hidden = true);
  const busy = phaseOf(tab) === "working" || !!tab.menu;
  contextCard.innerHTML = `<div class="head"><span class="title">Context Window</span><span class="value">${formatPercent(context.percent)}<span class="dot">·</span>${formatTokens(context.tokens)}/${formatTokens(context.max)}</span></div>
    <div class="bar" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${Math.round(context.percent)}" aria-label="Context window usage"><span style="width:${context.percent}%"></span></div>
    <p class="note">Context for ${esc(modelName(tab))} compacts automatically when needed.</p>
    <button type="button" class="outline" data-compact${busy ? " disabled" : ""}>${icon("minimize-2")}Compact context</button>${busy ? `<p class="note">Wait for ${agentOf(tab)} to finish the turn.</p>` : ""}`;
  contextCard.hidden = false;
}
let contextTimer;
const showContextCard = (on, wait) => {
  clearTimeout(contextTimer);
  contextTimer = setTimeout(() => (on && active ? renderContextCard(active) : (contextCard.hidden = true)), wait);
};
for (const el of [contextMeter, contextCard]) {
  el.addEventListener("pointerenter", (e) => e.pointerType === "mouse" && showContextCard(true, 150));
  el.addEventListener("pointerleave", (e) => e.pointerType === "mouse" && showContextCard(false, 150));
}
contextMeter.onclick = () => (contextCard.hidden ? active && renderContextCard(active) : (contextCard.hidden = true));
contextCard.onclick = (e) => {
  if (!e.target.closest("[data-compact]") || !active) return;
  contextCard.hidden = true;
  sendSlash(active, "/compact");
};
window.addEventListener("mousedown", (e) => !contextCard.hidden && !e.target.closest("#context-card, #context-meter") && (contextCard.hidden = true), true);

/** The offer threshold of `machine`'s compaction settings, which its `machines` entry keeps as
 * `compaction`. The first look asks the machine once; until it answers, and after a failed ask
 * until it comes back online, it counts as the default. Its answer redraws the active tab's composer. */
function compactThreshold(machine) {
  const m = machines.get(machine);
  if (!m) return undefined;
  if (m.compaction === undefined) {
    m.compaction = null;
    callOn(machine, { cmd: "compaction_settings" }).then((settings) => {
      if (m.compaction !== null) return;
      m.compaction = settings;
      if (active?.machine === machine) renderComposer(active);
    }, () => {});
  }
  return m.compaction?.offer_tokens;
}
/** T3 Code offers to compact a long conversation first once claude's prompt cache has gone cold,
 * so the next turn doesn't read the whole history again at full price. */
function compactOffer(tab) {
  const context = contextOf(tab);
  if (!context || tab.menu || phaseOf(tab) === "working") return null;
  return compactOfferTokens(context, compactThreshold(tab.machine), Date.now());
}
const compactPill = document.getElementById("compact-pill");
function renderCompactPill(tab) {
  const tokens = tab && !/^\/compact\b/.test(prompt.value.trim()) && compactOffer(tab);
  compactPill.hidden = !tokens;
  if (!tokens) return;
  const keep = !!threadOf(tab).keepHistory;
  compactPill.dataset.keep = keep;
  compactPill.setAttribute("aria-pressed", !keep);
  compactPill.setAttribute("aria-label", `Compact ${formatTokens(tokens)} tokens of history before sending`);
  compactPill.title = `${keep ? `Next send keeps all ${formatTokens(tokens)} tokens.\nClick to compact first` : `Next send compacts ${formatTokens(tokens)} tokens first.\nClick to keep full history`}`;
  compactPill.innerHTML = `${icon("minimize-2")}${keep ? "Full" : "Compact"}<span>${formatTokens(tokens)}</span>`;
}
compactPill.onclick = () => {
  if (!active) return;
  const t = threadOf(active);
  t.keepHistory = !t.keepHistory;
  renderComposer(active);
};

/** The last read of the machines' compaction settings: `{ machines, view }`. */
let compactionSettings = { machines: [], view: mergeCompaction([]) };
/** Reads `compaction_settings` from every online machine that is not a box, keeping each answer
 * where `compactThreshold` reads it. A machine that is too old to answer is marked `update`, and one
 * that failed carries its `error`. */
async function readCompaction() {
  const list = await Promise.all(
    [...machines.entries()]
      .filter(([, m]) => !m.view.upstash_box)
      .map(async ([id, m]) => {
        const machine = { id, name: machineName(id), online: m.view.online === true, settings: null, update: false, error: null };
        if (!machine.online) return machine;
        try {
          machine.settings = m.compaction = await callOn(id, { cmd: "compaction_settings" });
        } catch (e) {
          if (isOlderPinned(e)) machine.update = true;
          else machine.error = String(e?.message ?? e);
        }
        return machine;
      }),
  );
  return { machines: list, view: mergeCompaction(list) };
}
/** The General page's Compaction section: from what context size the composer offers to compact. */
function compactionSettingsHtml() {
  return `<section id="compaction-settings"><h2 class="looks-title">Compaction</h2>
    <div class="side-setting" data-setting="offer"><div><label for="compaction-offer">Offer to compact</label><p class="meta">When a thread's context reaches this size and it has sat idle for over an hour, the composer offers to summarize its history before your next message.</p></div>
    <select id="compaction-offer" aria-label="Offer to compact">${compactionOptions(compactionSettings.view.offer_tokens)}</select></div>
    <p class="error" id="compaction-error"></p></section>`;
}
function bindCompactionSettings() {
  const select = document.getElementById("compaction-offer");
  if (!select) return;
  const error = document.getElementById("compaction-error");
  select.onchange = async () => {
    const view = { offer_tokens: compactionChoice(select.value) };
    const live = compactionSettings.machines.map((m) => ({ ...m, online: machines.get(m.id)?.view.online === true }));
    const writes = compactionWrites(view, live);
    // Each machine's answer is what its composer offers from now on.
    const write = (w) => callOn(w.machine, { cmd: "set_compaction_settings", settings: w.settings }).then((saved) => {
      const m = machines.get(w.machine);
      if (m) m.compaction = saved;
    });
    const results = await Promise.allSettled(writes.map(write));
    const failed = results.filter((r) => r.status === "rejected");
    error.textContent = !writes.length ? "No machine is online to take this." : failed.length ? `Couldn't save on ${failed.length} of ${writes.length} machines: ${failed[0].reason?.message ?? failed[0].reason}` : "";
    if (writes.length > failed.length) compactionSettings.view = view;
    if (active) renderComposer(active);
  };
}
/** The machines answer after General is up, and what they hold replaces what the section showed. */
function refreshCompactionSettings() {
  readCompaction().then((read) => {
    compactionSettings = read;
    if (active) renderComposer(active);
    const section = document.getElementById("compaction-settings");
    if (!section || !settingsOpen() || page !== "general") return;
    section.outerHTML = compactionSettingsHtml();
    bindCompactionSettings();
  }, () => {});
}

const listsOf = new Map();
/** The tab's slash commands or files, kept until `fresh` asks the machine again. */
function fetchList(tab, cmd, fresh = false) {
  const key = `${cmd} ${tab.key} ${tab.view.cwd}`;
  if (fresh || !listsOf.has(key)) listsOf.set(key, callOn(tab.machine, { cmd, tab: tab.view.id }).catch(() => (listsOf.delete(key), [])));
  return listsOf.get(key);
}

const TRIGGER_KINDS = ["slash", "mention", "skill", "pr"];
const isTrigger = () => TRIGGER_KINDS.includes(composerMenu.dataset.kind) && !composerMenu.hidden;
/** What the word before the caret asks for, as T3 Code's triggers read it: `/` at the start,
 * `@` files and folders, `$` skills, `#` pull requests. */
function triggerAt() {
  const before = prompt.value.slice(0, prompt.selectionStart);
  const slash = prompt.selectionStart === prompt.value.length ? prompt.value.match(/^\/(\S*)$/)?.[1] : undefined;
  if (slash !== undefined) return { kind: "slash", query: slash };
  const word = before.match(/(?:^|\s)([@$#])([^\s@$#]*)$/);
  if (!word) return null;
  const kind = { "@": "mention", $: "skill", "#": "pr" }[word[1]];
  if (kind === "pr" && word[2] && !/^[\p{L}\p{N}][\p{L}\p{N}_-]*$/u.test(word[2])) return null;
  if (kind === "skill" && /^\d/.test(word[2])) return null;
  return { kind, query: word[2] };
}
const TRIGGER_EMPTY = { slash: "No matching command.", mention: "No matching files or folders.", skill: "No skills found. Try / to browse provider commands.", pr: "No matching pull requests." };

/** `/` at the start of the prompt lists claude's commands and skills, and `@` before the caret the
 * folder's files and folders, each filtered as more is typed, as T3 Code's trigger menus do. */
async function showTrigger() {
  const tab = active;
  const trigger = tab && !tab.menu && !blockAt(prompt.value.split("\n"), caretLine(prompt.value, prompt.selectionStart)) && triggerAt();
  // In the global orchestrator `@` and `#` are machines and projects, which the tag popover lists.
  if (!trigger || (isGlobalOrchestratorTab(tab) && ["mention", "pr"].includes(trigger.kind))) {
    if (isTrigger()) composerMenu.hidden = true;
    return;
  }
  const value = prompt.value;
  const { kind } = trigger;
  const query = trigger.query.toLowerCase();
  const cmd = { slash: "commands", mention: "files", skill: "commands", pr: "pr_list" }[kind];
  let list = await fetchList(tab, cmd, query === "");
  if (active !== tab || prompt.value !== value) return;
  if (kind === "skill") list = list.filter((c) => c.skill);
  const score = { slash: slashScore, mention: fileScore, skill: slashScore, pr: prScore }[kind];
  const ranked = list
    .map((item) => ({ item, score: score(item, query) }))
    .filter((r) => r.score !== null)
    .sort((a, b) => a.score - b.score)
    .slice(0, 60)
    .map((r) => r.item);
  composerMenu.dataset.kind = kind;
  composerMenu.replaceChildren(...(ranked.length ? ranked.map((item, i) => {
    const b = document.createElement("button");
    b.type = "button";
    b.classList.toggle("highlight", i === 0);
    if (kind === "slash") {
      b.dataset.pick = `/${item.name}`;
      b.innerHTML = `<span class="name">/${esc(item.name)}</span><span class="about">${esc(item.description)}</span>${item.source !== "builtin" ? `<span class="source">${esc(item.skill ? "skill" : item.source)}</span>` : ""}`;
    } else if (kind === "skill") {
      b.dataset.pick = `$${item.name}`;
      b.innerHTML = `${icon("sparkles", "lead")}<span class="name">${esc(item.name)}</span><span class="about">${esc(item.description)}</span><span class="source">${esc(item.source === "builtin" ? "system" : item.source)} skill</span>`;
    } else if (kind === "pr") {
      b.dataset.pick = `#${item.number}`;
      b.dataset.url = item.url;
      b.innerHTML = `${icon(PR_STATE_ICONS[prMenuState(item)], `lead pr-${prMenuState(item)}`)}<span class="name">#${item.number}</span><span class="about">${esc(item.title)}</span>`;
    } else {
      b.dataset.pick = `@${item}`;
      const [dir, base] = item.replace(/\/$/, "").match(/^(.*\/)?([^/]*)$/).slice(1);
      b.innerHTML = `${fileTypeIcon(item, "lead")}<span class="name">${esc(base)}</span><span class="about">${esc(dir ?? "")}</span>`;
    }
    b.onmousedown = (e) => e.preventDefault();
    b.onclick = () => pickTrigger(b.dataset.pick, b.dataset.url);
    return b;
  }) : [Object.assign(document.createElement("p"), { className: "none", textContent: TRIGGER_EMPTY[kind] })]));
  composerMenu.hidden = false;
  composerMenu.style.left = composerMenu.style.right = composerMenu.style.top = composerMenu.style.bottom = "";
}
const prMenuState = (pr) => (pr.isDraft ? "draft" : (pr.state ?? "").toLowerCase());
const PR_STATE_ICONS = { open: "git-pull-request", draft: "git-pull-request", merged: "git-merge", closed: "git-pull-request" };
function prScore(pr, query) {
  if (!query) return 0;
  if (String(pr.number).startsWith(query)) return 1;
  const title = pr.title.toLowerCase();
  if (title.startsWith(query)) return 2;
  return title.includes(query) || pr.headRefName?.toLowerCase().includes(query) ? 3 : null;
}
/** Ranks a command for `/query` as T3 Code does: its name exactly, then by prefix, at a word
 * boundary, anywhere, then its description. */
function slashScore(c, query) {
  if (!query) return 0;
  const name = c.name.toLowerCase();
  const about = c.description.toLowerCase();
  if (name === query) return 0;
  if (name.startsWith(query)) return 2;
  if (["-", "_", "/", ":"].some((mark) => name.includes(mark + query))) return 4;
  if (name.includes(query)) return 6;
  if (about.startsWith(query)) return 22;
  if (about.includes(` ${query}`)) return 24;
  return about.includes(query) ? 26 : null;
}
/** A path ranks by its last part, then anywhere in it, shallower first. */
function fileScore(path, query) {
  const lower = path.toLowerCase();
  const base = lower.replace(/\/$/, "").split("/").pop();
  const depth = path.split("/").length / 100;
  if (!query) return depth;
  if (base.startsWith(query)) return 2 + depth;
  if (base.includes(query)) return 4 + depth;
  return lower.includes(query) ? 6 + depth : null;
}
/** Puts `pick` in place of the `/` or `@` word before the caret. */
/** Puts `pick` in place of the trigger word before the caret. A file, skill or pull request goes in
 * as a chip: a short word the composer draws as T3 Code's chip and sends as what it stands for. */
function pickTrigger(pick, url) {
  composerMenu.hidden = true;
  const at = prompt.selectionStart;
  const start = pick.startsWith("/") ? 0 : prompt.value.slice(0, at).search(/[@$#][^\s@$#]*$/);
  let word = pick;
  if (active && !pick.startsWith("/") && !pick.endsWith("/")) {
    const chips = chipsOf(active);
    const value = pick.startsWith("@") ? pick.slice(1) : pick.startsWith("$") ? pick.slice(1) : url;
    const kind = { "@": "mention", $: "skill", "#": "pr" }[pick[0]];
    if (kind === "mention") {
      const base = `@${value.split("/").pop()}`;
      word = chips[base] && chips[base].value !== value ? pick : base;
    }
    chips[word] = { kind, value };
  }
  const insert = pick.endsWith("/") ? pick : `${word} `;
  prompt.value = prompt.value.slice(0, start) + insert + prompt.value.slice(at);
  prompt.setSelectionRange(start + insert.length, start + insert.length);
  if (active) saveDraft(active, prompt.value);
  autosize();
  prompt.focus();
  if (pick.endsWith("/")) showTrigger();
}
let chipsSaved = {};
try {
  chipsSaved = sessionsOnly(JSON.parse(load("gui-chips")));
} catch {}
onRekey((from, to) => {
  if (!(from in chipsSaved)) return;
  chipsSaved[to] = chipsSaved[from];
  delete chipsSaved[from];
  save("gui-chips", JSON.stringify(chipsSaved));
});
const chipsOf = (tab) => (chipsSaved[threadKey(tab)] ??= {});
const CHIP_WORD = /(^|\s)([@$#][^\s]+)(?=\s|$)/g;
/** The chips the prompt still holds, keeping the saved ones in step with the text. */
function liveChips(tab) {
  const chips = chipsOf(tab);
  const words = new Set([...prompt.value.matchAll(CHIP_WORD)].map((m) => m[2]));
  for (const word of Object.keys(chips)) if (!words.has(word)) delete chips[word];
  if (!Object.keys(chips).length) delete chipsSaved[threadKey(tab)];
  save("gui-chips", JSON.stringify(chipsSaved));
  return chips;
}
/** What claude gets for the prompt: a file chip's whole path, a skill as its slash command, a
 * pull request as its URL. */
function expandChips(tab, text) {
  const chips = chipsOf(tab);
  return text.replace(CHIP_WORD, (whole, space, word) => {
    const chip = chips[word];
    if (!chip) return whole;
    return space + (chip.kind === "mention" ? `@${chip.value}` : chip.kind === "skill" ? `/${chip.value}` : chip.value);
  });
}
const mirror = Object.assign(document.createElement("div"), { id: "prompt-mirror", ariaHidden: "true" });
prompt.before(mirror);
const CHIP_ICONS = { skill: "sparkles", pr: "git-pull-request" };
/** The textarea can't draw chips or code blocks, so a copy of its text under it does, line for line
 * and letter for letter: each chip's sigil swapped for its icon, each code block framed and
 * highlighted. The textarea's own text turns transparent above it. */
function renderMirror() {
  const tab = active;
  const chips = tab ? liveChips(tab) : {};
  const lines = prompt.value.split("\n");
  const blocks = promptBlocks(lines);
  const catalog = isGlobalOrchestratorTab(tab) && prompt.value.trim() ? composerTagCatalog() : null;
  renderTagRoute(catalog);
  const tagging = !!catalog && hasTags(prompt.value);
  const known = tagging && { project: new Set(catalog.projects.map((p) => p.slug)), machine: new Set(catalog.machines.map((m) => m.slug)) };
  const paint = (text) => (tagging ? tagLineHtml(text, known, esc) : esc(text));
  const on = (Object.keys(chips).length > 0 || blocks.length > 0 || tagging) && composer.dataset.composing !== "true";
  composer.dataset.chips = on;
  if (!on) {
    mirror.innerHTML = "";
    blockPickers.innerHTML = "";
    return;
  }
  const line = (text) => {
    let html = "";
    let last = 0;
    for (const m of text.matchAll(CHIP_WORD)) {
      const chip = chips[m[2]];
      if (!chip) continue;
      const at = m.index + m[1].length;
      html += paint(text.slice(last, at));
      const mark = chip.kind === "mention" ? fileTypeIcon(chip.value) : icon(CHIP_ICONS[chip.kind]);
      html += `<span class="chip ${chip.kind}"><span class="sigil">${esc(m[2][0])}${mark}</span>${esc(m[2].slice(1))}</span>`;
      last = at + m[2].length;
    }
    return `<div class="pl">${html}${paint(text.slice(last)) || "\u200b"}</div>`;
  };
  let html = "";
  let next = 0;
  for (const b of blocks) {
    html += lines.slice(next, b.open).map(line).join("");
    const code = lines.slice(b.open + 1, b.close ?? lines.length);
    const lang = languageOf(b.info);
    const colored = highlightLines(code, (languageEntry(lang)?.id ?? lang.toLowerCase()) || null);
    html += `<div class="pblock"><div class="pl fence fence-open">${esc(lines[b.open])}</div>${code.map((c, i) => `<div class="pl code">${c ? colored[i] : "\u200b"}</div>`).join("")}${b.close === null ? "" : `<div class="pl fence">${esc(lines[b.close])}</div>`}</div>`;
    next = (b.close ?? lines.length - 1) + 1;
  }
  mirror.innerHTML = html + lines.slice(next).map(line).join("");
  Object.assign(mirror.style, { top: `${prompt.offsetTop}px`, left: `${prompt.offsetLeft}px`, width: `${prompt.clientWidth}px`, height: `${prompt.clientHeight}px` });
  mirror.scrollTop = prompt.scrollTop;
  renderBlockPickers(blocks);
}
document.addEventListener("highlighter", () => active && renderMirror());

const tagPopover = Object.assign(document.createElement("div"), { id: "tag-popover", hidden: true });
composer.querySelector(".box").append(tagPopover);
const tagRoute = Object.assign(document.createElement("div"), { id: "tag-route", hidden: true });
document.getElementById("composer-footer").after(tagRoute);
let tagHi = 0;
let tagList = [];
let tagDismissed = false;
let tagRouteHtml = "";

/** Every project of the account grouped as the sidebar groups them, and every machine, named
 * as the hub names them. */
function composerTagCatalog() {
  const directory = machineDirectory();
  directory.localName = machines.get(LOCAL)?.hubView?.name ?? directory.localName;
  return tagCatalog({ groups: projectGroups(true), directory, phase: phaseOf, repoAt: (machine, path) => projectRepos.get(`${machine}:${path}`) });
}

/** Hides the tag popover and forgets its options. */
function closeTagPopover() {
  tagPopover.hidden = true;
  tagList = [];
}

/** `#` or `@` at the caret lists projects or machines above the composer, in the global
 * orchestrator tab only. Esc keeps it closed until the text changes. */
function showTagPopover() {
  const token = !tagDismissed && isGlobalOrchestratorTab(active) ? tagTokenAt(prompt.value, prompt.selectionStart) : null;
  if (!token) return closeTagPopover();
  if (tagPopover.hidden) tagHi = 0;
  tagList = tagOptions(token, composerTagCatalog());
  tagHi = Math.min(tagHi, Math.max(0, tagList.length - 1));
  tagPopover.innerHTML = composerTagPopoverHtml(token, tagList, tagHi, esc);
  tagPopover.hidden = false;
  tagPopover.querySelectorAll("button").forEach((button, i) => {
    button.onpointerdown = button.onmousedown = (e) => e.preventDefault();
    button.onclick = () => insertComposerTag(tagList[i].slug);
  });
  tagPopover.querySelector(".highlight")?.scrollIntoView({ block: "nearest" });
}

/** Puts the chosen tag in place of the partial one at the caret, as typing it would. */
function insertComposerTag(slug) {
  const next = insertTagText(prompt.value, prompt.selectionStart, slug);
  if (!next) return;
  prompt.value = next.text;
  prompt.setSelectionRange(next.caret, next.caret);
  prompt.dispatchEvent(new Event("input"));
}

/** The popover's share of a keydown; true when it took the key. */
function tagKey(e) {
  if (tagPopover.hidden || e.shiftKey || e.altKey || e.metaKey || e.ctrlKey) return false;
  const typed = tagTokenAt(prompt.value, prompt.selectionStart)?.query === tagList[tagHi]?.slug;
  const step = tagPopoverKey(e.key, { open: true, count: tagList.length, hi: tagHi, typed });
  tagHi = step.hi;
  if (step.action === "move") showTagPopover();
  if (step.action === "insert") insertComposerTag(tagList[tagHi].slug);
  if (step.action === "close") {
    tagDismissed = true;
    closeTagPopover();
  }
  return step.handled;
}
prompt.addEventListener("keyup", (e) => /^(Arrow(Left|Right)|Home|End)$/.test(e.key) && showTagPopover());
prompt.addEventListener("click", showTagPopover);
prompt.addEventListener("blur", closeTagPopover);

/** One row per paragraph under the composer saying where it goes; a machine button writes
 * `@slug` into that paragraph. It never blocks sending. */
function renderTagRoute(catalog) {
  const rows = catalog ? routePreview(prompt.value, catalog) : [];
  if (!rows.length) closeTagPopover();
  tagRoute.hidden = !rows.length;
  // Rebuilt only when it changes: renderComposer runs on every render, and a button swapped
  // under a press loses the click.
  const html = composerRoutingHtml(rows, esc);
  if (html === tagRouteHtml) return;
  tagRouteHtml = html;
  tagRoute.innerHTML = html;
  tagRoute.querySelectorAll("[data-machine]").forEach((button) => {
    button.onclick = () => {
      prompt.value = tagParagraph(prompt.value, Number(button.closest("[data-index]").dataset.index), button.dataset.machine);
      prompt.focus();
      prompt.setSelectionRange(prompt.value.length, prompt.value.length);
      prompt.dispatchEvent(new Event("input"));
    };
  });
}

/** T3 Code's code blocks in the prompt: a fence on a line of its own opens one, closed by a fence
 * of the same kind or by the end of the prompt. The textarea keeps the fences as typed, which is the
 * markdown claude gets; the copy under it draws the block framed and highlighted, with the language
 * picker on the fence line. */
const PROMPT_LANGUAGES = [["", "Plain text"], ["bash", "Bash"], ["c", "C"], ["cpp", "C++"], ["csharp", "C#"], ["css", "CSS"], ["dart", "Dart"], ["diff", "Diff"], ["dockerfile", "Dockerfile"], ["elixir", "Elixir"], ["go", "Go"], ["graphql", "GraphQL"], ["haskell", "Haskell"], ["html", "HTML"], ["java", "Java"], ["javascript", "JavaScript"], ["json", "JSON"], ["jsx", "JSX"], ["kotlin", "Kotlin"], ["lua", "Lua"], ["markdown", "Markdown"], ["php", "PHP"], ["powershell", "PowerShell"], ["python", "Python"], ["r", "R"], ["ruby", "Ruby"], ["rust", "Rust"], ["scala", "Scala"], ["scss", "SCSS"], ["sql", "SQL"], ["svelte", "Svelte"], ["swift", "Swift"], ["toml", "TOML"], ["tsx", "TSX"], ["typescript", "TypeScript"], ["vue", "Vue"], ["xml", "XML"], ["yaml", "YAML"], ["zig", "Zig"]].map(([id, label]) => ({ id, label }));
const LANGUAGE_ALIASES = { cs: "csharp", "c++": "cpp", js: "javascript", md: "markdown", py: "python", rb: "ruby", rs: "rust", sh: "bash", shell: "bash", ts: "typescript", yml: "yaml" };
/** A file name of each language, for its icon. */
const LANGUAGE_FILES = { bash: "a.sh", c: "a.c", cpp: "a.cpp", csharp: "a.cs", css: "a.css", dart: "a.dart", diff: "a.diff", dockerfile: "Dockerfile", elixir: "a.ex", go: "a.go", graphql: "a.graphql", haskell: "a.hs", html: "a.html", java: "a.java", javascript: "a.js", json: "a.json", jsx: "a.jsx", kotlin: "a.kt", lua: "a.lua", markdown: "a.md", php: "a.php", powershell: "a.ps1", python: "a.py", r: "a.r", ruby: "a.rb", rust: "a.rs", scala: "a.scala", scss: "a.scss", sql: "a.sql", svelte: "a.svelte", swift: "a.swift", toml: "a.toml", tsx: "a.tsx", typescript: "a.ts", vue: "a.vue", xml: "a.xml", yaml: "a.yaml", zig: "a.zig" };
const languageOf = (info) => info.trim().split(/\s+/, 1)[0] ?? "";
const languageEntry = (lang) => {
  const id = lang === "text" ? "" : LANGUAGE_ALIASES[lang.toLowerCase()] ?? lang.toLowerCase();
  return PROMPT_LANGUAGES.find((l) => l.id === id) ?? null;
};
const languageLabel = (lang) => languageEntry(lang)?.label ?? lang;
/** The info string with `language` in place of its first word; plain text clears it unless more follows. */
function withLanguage(info, language) {
  const rest = info.slice(languageOf(info).length + (/^\s*/.exec(info)[0].length));
  if (language) return `${language}${rest}`;
  return rest.trim() ? `text${rest}` : "";
}
const OPENING_FENCE = /^(`{3,}|~{3,})([^\n]*)$/;
const closes = (line, fence) => {
  const run = /^(`{3,}|~{3,})[ \t]*$/.exec(line)?.[1];
  return !!run && run[0] === fence[0] && run.length >= fence.length;
};
/** The prompt's code blocks by line: where each opens, its fence and info string, and the line that
 * closes it, or none when it runs to the end. A fence opens a block only once a line follows it. */
function promptBlocks(lines) {
  const blocks = [];
  for (let i = 0; i < lines.length - 1; i++) {
    const open = OPENING_FENCE.exec(lines[i]);
    if (!open || (open[1][0] === "`" && open[2].includes("`"))) continue;
    let end = i + 1;
    while (end < lines.length && !closes(lines[end], open[1])) end++;
    blocks.push({ open: i, close: end < lines.length ? end : null, fence: open[1], info: open[2] });
    i = end;
  }
  return blocks;
}
/** The block the caret's line is in, from its fence through its closing one. */
function blockAt(lines, line) {
  return promptBlocks(lines).find((b) => line >= b.open && line <= (b.close ?? lines.length - 1)) ?? null;
}
const caretLine = (text, at) => text.slice(0, at).split("\n").length - 1;

/** The language buttons sit on the fence lines, over the textarea. */
const blockPickers = Object.assign(document.createElement("div"), { id: "prompt-blocks" });
prompt.after(blockPickers);
function renderBlockPickers(blocks) {
  const fences = [...mirror.querySelectorAll(".pl.fence-open")];
  blockPickers.innerHTML = blocks.map((b, i) => {
    const lang = languageOf(b.info);
    const id = languageEntry(lang)?.id ?? lang;
    return `<button type="button" class="block-lang" data-block="${i}" aria-label="Code language: ${esc(languageLabel(lang) || "Plain text")}">${fileTypeIcon(LANGUAGE_FILES[id] ?? "a.txt")}<span>${esc(languageLabel(lang) || "Plain text")}</span>${icon("chevron-down")}</button>`;
  }).join("");
  Object.assign(blockPickers.style, { top: `${prompt.offsetTop}px`, left: `${prompt.offsetLeft}px`, width: `${prompt.clientWidth}px`, height: `${prompt.clientHeight}px` });
  const top = mirror.getBoundingClientRect().top;
  [...blockPickers.children].forEach((b, i) => fences[i] && (b.style.top = `${fences[i].getBoundingClientRect().top - top}px`));
}
blockPickers.addEventListener("mousedown", (e) => e.target.closest(".block-lang") && e.preventDefault());
blockPickers.addEventListener("click", (e) => {
  const b = e.target.closest(".block-lang");
  if (b && active) openLanguages(b, Number(b.dataset.block));
});
/** T3 Code's language picker: a searchable list, each language with its file icon and a check on the current one. */
function openLanguages(anchor, index) {
  const block = promptBlocks(prompt.value.split("\n"))[index];
  if (!block) return;
  const lang = languageOf(block.info);
  const current = languageEntry(lang)?.id ?? lang;
  const items = PROMPT_LANGUAGES.some((l) => l.id === current) ? PROMPT_LANGUAGES : [{ id: current, label: current }, ...PROMPT_LANGUAGES];
  composerMenu.dataset.kind = "languages";
  composerMenu.innerHTML = `<input class="search" placeholder="Search languages" aria-label="Search languages" autocomplete="off" spellcheck="false"><div class="list" role="listbox"></div>`;
  composerMenu.hidden = false;
  const box = composerMenu.offsetParent.getBoundingClientRect();
  const at = anchor.getBoundingClientRect();
  Object.assign(composerMenu.style, { right: "", left: `${Math.max(0, at.left - box.left)}px`, top: "", bottom: `${box.bottom - at.top + 4}px` });
  const search = composerMenu.querySelector(".search");
  const list = () => {
    const needle = search.value.trim().toLowerCase();
    const shown = needle ? items.filter((l) => l.label.toLowerCase().includes(needle) || l.id.includes(needle)) : items;
    composerMenu.querySelector(".list").innerHTML = shown.map((l, i) => `<button type="button" data-lang="${esc(l.id)}" role="option"${i === 0 ? ` class="highlight"` : ""}>${fileTypeIcon(LANGUAGE_FILES[l.id] ?? "a.txt", "lead")}<span class="label">${esc(l.label)}</span>${l.id === current ? icon("check", "check") : ""}</button>`).join("") || `<p class="none">No matching languages.</p>`;
  };
  list();
  search.oninput = list;
  search.onkeydown = (e) => {
    const rows = [...composerMenu.querySelectorAll("[data-lang]")];
    const at = rows.findIndex((r) => r.classList.contains("highlight"));
    if (e.key === "Escape") {
      composerMenu.hidden = true;
      prompt.focus();
    } else if (e.key === "Enter") rows[at]?.click();
    else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      rows[at]?.classList.remove("highlight");
      const next = rows[(at + (e.key === "ArrowDown" ? 1 : -1) + rows.length) % rows.length];
      next?.classList.add("highlight");
      next?.scrollIntoView({ block: "nearest" });
    } else return;
    e.stopPropagation();
  };
  composerMenu.querySelector(".list").onclick = (e) => {
    const row = e.target.closest("[data-lang]");
    if (!row) return;
    composerMenu.hidden = true;
    if (row.dataset.lang !== current) setBlockLanguage(index, row.dataset.lang);
    else prompt.focus();
  };
  search.focus();
}
/** Rewrites the block's fence for `language`, then puts the caret at the end of its code, as T3 Code does. */
function setBlockLanguage(index, language) {
  const lines = prompt.value.split("\n");
  const block = promptBlocks(lines)[index];
  if (!block) return;
  lines[block.open] = `${block.fence}${withLanguage(block.info, language)}`;
  const last = (block.close ?? lines.length) - 1;
  prompt.value = lines.join("\n");
  const caret = lines.slice(0, last + 1).join("\n").length;
  prompt.focus();
  prompt.setSelectionRange(caret, caret);
  prompt.dispatchEvent(new Event("input"));
}

/** Enter and Tab in a code block, as in T3 Code's: Enter on a fence line opens a closed block with
 * the caret in it, Enter in a block keeps the line's indent, on its closing fence leaves it, and
 * after two blank lines at the end of an open one closes it; Tab indents and Shift+Tab outdents. */
function promptCodeKey(e) {
  if ((e.key !== "Enter" && e.key !== "Tab") || e.metaKey || e.ctrlKey || e.altKey || e.isComposing) return false;
  const text = prompt.value;
  const [from, to] = [prompt.selectionStart, prompt.selectionEnd];
  const lines = text.split("\n");
  const at = caretLine(text, from);
  const block = blockAt(lines, at);
  const lineStart = text.lastIndexOf("\n", from - 1) + 1;
  const lineEnd = text.indexOf("\n", from) < 0 ? text.length : text.indexOf("\n", from);
  const replace = (start, end, insert, caret = start + insert.length) => {
    prompt.setRangeText(insert, start, end, "end");
    prompt.setSelectionRange(caret, caret);
    prompt.dispatchEvent(new Event("input"));
    return true;
  };
  if (e.key === "Tab") {
    if (!block || at === block.open || at === block.close) return false;
    if (!e.shiftKey && from === to) return replace(from, to, "  ");
    const end = text.indexOf("\n", Math.max(from, to - 1)) < 0 ? text.length : text.indexOf("\n", Math.max(from, to - 1));
    const original = text.slice(lineStart, end).split("\n");
    const next = original.map((l) => (e.shiftKey ? (l.startsWith("  ") ? l.slice(2) : l.replace(/^[\t ]/, "")) : l ? `  ${l}` : l));
    const firstDelta = next[0].length - original[0].length;
    const joined = next.join("\n");
    prompt.setRangeText(joined, lineStart, end, "preserve");
    prompt.setSelectionRange(Math.max(lineStart, from + firstDelta), Math.max(lineStart, to + joined.length - original.join("\n").length));
    prompt.dispatchEvent(new Event("input"));
    return true;
  }
  if (e.shiftKey || from !== to) return false;
  if (!block) {
    const open = OPENING_FENCE.exec(text.slice(lineStart, lineEnd));
    if (!open || from !== lineEnd || (open[1][0] === "`" && open[2].includes("`"))) return false;
    return replace(from, from, `\n\n${open[1]}`, from + 1);
  }
  if (at === block.close && from === lineEnd) return replace(from, from, "\n");
  if (block.close === null && from === text.length && /\n[ \t]*\n[ \t]*$/.test(text.slice(0, from)) && at > block.open + 2) {
    const trailing = /\n[ \t]*\n[ \t]*$/.exec(text)[0];
    return replace(from - trailing.length, from, `\n${block.fence}\n`);
  }
  return replace(from, from, `\n${/^[ \t]*/.exec(text.slice(lineStart, from))[0]}`);
}

prompt.addEventListener("scroll", () => {
  mirror.scrollTop = prompt.scrollTop;
  if (blockPickers.childElementCount) renderBlockPickers(promptBlocks(prompt.value.split("\n")));
});
prompt.addEventListener("compositionstart", () => {
  composer.dataset.composing = "true";
  renderMirror();
});
prompt.addEventListener("compositionend", () => {
  delete composer.dataset.composing;
  renderMirror();
});
/** Backspace right after a chip takes the whole chip, as T3 Code's atomic chips go. */
function deleteChip(e) {
  if (e.key !== "Backspace" || !active || prompt.selectionStart !== prompt.selectionEnd) return false;
  const before = prompt.value.slice(0, prompt.selectionStart);
  const word = before.match(/(?:^|\s)([@$#][^\s]+)$/)?.[1];
  if (!word || !chipsOf(active)[word]) return false;
  const start = prompt.selectionStart - word.length;
  prompt.setRangeText("", start, prompt.selectionStart, "end");
  prompt.dispatchEvent(new Event("input"));
  return true;
}

function triggerKey(e) {
  const enter = composerEnterIntent(e, { promptText: prompt.value, shortcut: sendShortcut, touch: touchComposer(), isMac: IS_MAC });
  if (enter === "new-thread" || (enter === "send" && platformEnterMod(e, IS_MAC))) {
    composerMenu.hidden = true;
    return false;
  }
  const rows = [...composerMenu.querySelectorAll("[data-pick]")];
  const at = rows.findIndex((r) => r.classList.contains("highlight"));
  if (e.key === "Escape") composerMenu.hidden = true;
  else if ((e.key === "Enter" || e.key === "Tab") && !e.shiftKey) {
    const typed = rows[at] && prompt.value === rows[at].dataset.pick;
    if (rows[at] && (!typed || (e.key === "Enter" && touchComposer()))) pickTrigger(rows[at].dataset.pick, rows[at].dataset.url);
    else if (e.key === "Enter") return !(composerMenu.hidden = true);
  } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    const next = rows[(at + (e.key === "ArrowDown" ? 1 : -1) + rows.length) % rows.length];
    rows[at]?.classList.remove("highlight");
    next?.classList.add("highlight");
    next?.scrollIntoView({ block: "nearest" });
  } else return false;
  return true;
}

document.getElementById("stash").insertAdjacentHTML("afterbegin", icon("bookmark"));
function renderStash() {
  const badge = document.getElementById("stash");
  badge.hidden = !stash.length || !approval.hidden;
  badge.querySelector(".count").textContent = stash.length;
}
/** ⌘S sets the draft aside, as T3 Code's stash does, and the Stash tab above the composer brings it back. */
function stashDraft() {
  const tab = active;
  const text = prompt.value.trim();
  if (!tab || (!text && !threadOf(tab).attachments?.length)) return;
  const files = (threadOf(tab).attachments ?? []).map(({ path, name }) => ({ path, name }));
  stash = [{ text, files, at: Date.now() }, ...stash].slice(0, STASH_MAX);
  save("gui-stash", JSON.stringify(stash));
  clearComposer(tab);
  const badge = document.getElementById("stash");
  renderStash();
  badge.classList.remove("pulse");
  void badge.offsetWidth;
  badge.classList.add("pulse");
}
onGuiKey("s", stashDraft);
document.getElementById("stash").onclick = (e) => {
  openMenu(e.currentTarget, stash.map((entry, i) => ({
    label: entry.text.split("\n")[0].slice(0, 80) || entry.files.map((f) => f.name).join(", "),
    hint: ago(entry.at / 1000) === "now" ? "just now" : `${ago(entry.at / 1000)} ago`,
    run: () => {
      if (!active) return;
      if (prompt.value.trim()) stash.push({ text: prompt.value.trim(), files: [], at: Date.now() });
      stash.splice(stash.indexOf(entry), 1);
      save("gui-stash", JSON.stringify(stash));
      const t = threadOf(active);
      t.attachments = [...(t.attachments ?? []), ...(entry.files ?? []).map((f) => ({ ...f, url: null }))];
      prompt.value = entry.text;
      saveDraft(active, entry.text);
      autosize();
      prompt.focus();
    },
    remove: () => {
      stash.splice(i, 1);
      save("gui-stash", JSON.stringify(stash));
      renderStash();
    },
  })), "stash");
};

/** Whether the thread's workspace can still change, as in T3 Code: until its first prompt goes out. */
const workspaceOpen = (tab) => tab.view.running && (!tab.view.connector || tab.view.connector === "session") && !threadOf(tab).items.some((i) => i.kind === "user") && !tab.menu && phaseOf(tab) !== "working";
/** The most recently active other thread of the project that works in a worktree, which T3 Code
 * offers as "Previous worktree". */
function previousWorktree(tab) {
  const ws = threadOf(tab).workspace;
  const others = tabs.filter((o) => o !== tab && o.machine === tab.machine && threadOf(o).workspace?.worktree && threadOf(o).workspace.project === ws?.project && o.view.cwd !== tab.view.cwd);
  const latest = others.sort((a, b) => (b.view.updated ?? 0) - (a.view.updated ?? 0))[0];
  return latest && { path: latest.view.cwd, branch: threadOf(latest).workspace.branch };
}
function workspaceLabel(tab, open) {
  const t = threadOf(tab);
  if (!t.workspace?.worktree) return { label: open ? "Current checkout" : "Local checkout", icon: "folder" };
  if (open && t.madeWorktree === tab.view.cwd) return { label: "New worktree", icon: "folder-git-2" };
  return { label: open ? "Current worktree" : "Worktree", icon: "folder-git" };
}
/** The context strip's left end, as T3 Code's: where the thread runs, a menu until it starts. A
 * thread on another machine shows that machine, its workspace as a second icon. */
function workspaceHtml(tab) {
  const open = workspaceOpen(tab);
  const { label, icon: name } = workspaceLabel(tab, open);
  const remote = tab.machine !== LOCAL;
  // Above phone width the strip names the machine, then the workspace, in words (.host, .ws-label).
  const content = `${icon("monitor", remote ? "" : "desk")}<span class="ws-icon" title="${esc(label)}">${icon(name)}</span><span class="label">${esc(remote ? machineName(tab.machine) : label)}</span><span class="host">${esc(machineName(tab.machine))}</span><span class="ws-label">${esc(label)}</span>`;
  return open
    ? `<button type="button" class="where" title="${esc(tab.view.cwd)} · ${bindingLabel("composer.workspace") ?? ""}">${content}${icon("chevron-down", "chev")}</button>`
    : `<span class="where" title="${esc(tab.view.cwd)}">${content}</span>`;
}
/** T3 Code's run context menu: the machines it can run on, and Current checkout, New worktree or
 * the previous worktree. */
function openWorkspace(anchor) {
  const tab = active;
  if (!tab || !workspaceOpen(tab)) return;
  const t = threadOf(tab);
  const ws = t.workspace;
  const entries = [{ heading: "Run on" }, ...onlineMachines().map((m) => ({ label: machineName(m), icon: "monitor", checked: m === tab.machine, run: () => m !== tab.machine && runOn(tab, m) }))];
  if (ws?.repo) {
    const previous = previousWorktree(tab);
    const fresh = t.madeWorktree === tab.view.cwd;
    entries.push({ rule: true }, { heading: "Workspace" },
      { label: ws.worktree && !fresh ? "Current worktree" : "Current checkout", icon: ws.worktree && !fresh ? "folder-git" : "folder", checked: !fresh, run: () => fresh && setWorkspace(tab, null) },
      { label: "New worktree", icon: "folder-git-2", checked: fresh, run: () => !fresh && setWorkspace(tab, "new") });
    if (previous) entries.push({ label: previous.branch ? `Previous worktree (${previous.branch})` : "Previous worktree", icon: "folder-git", run: () => setWorkspace(tab, previous.path) });
  }
  openMenu(anchor, entries, "workspace");
}
/** T3 Code's Run on picker (⌘⇧H): the machines alone, where the composer is wide enough to show it
 * apart from the workspace; a narrow one has the combined menu. */
function openHosts(anchor) {
  const tab = active;
  if (!tab || !anchor || !workspaceOpen(tab)) return;
  if (composer.offsetWidth < 768) return anchor.click();
  openMenu(anchor, [{ heading: "Run on" }, ...onlineMachines().map((m) => ({ label: machineName(m), icon: "monitor", checked: m === tab.machine, run: () => m !== tab.machine && runOn(tab, m) }))], "hosts");
}
/** Moves an unstarted thread to a new worktree, another, or the project's checkout; claude starts
 * over there. Send waits meanwhile, as T3 Code's does while it prepares a worktree. */
async function setWorkspace(tab, worktree) {
  const t = threadOf(tab);
  t.preparing = true;
  renderComposer(tab);
  refit(tab);
  try {
    const cwd = await callOn(tab.machine, { cmd: "set_workspace", tab: tab.view.id, worktree, cols: tab.term.cols, rows: tab.term.rows });
    t.madeWorktree = worktree === "new" ? cwd : null;
    tab.view = { ...tab.view, cwd };
    Object.assign(t, { workspaceFor: null, gitFor: null });
    await fetchWorkspace(tab);
    if (worktree === "new") runSetupScripts(tab);
  } catch (e) {
    showComposerNote(String(e), true);
  } finally {
    t.preparing = false;
    if (tab === active) renderComposer(tab);
  }
}
/** Runs an unstarted thread on another machine: the same project there, found or cloned by its
 * origin, in a new thread that takes this one's place. */
async function runOn(tab, machine) {
  const remote = await callOn(tab.machine, { cmd: "git_remote", path: threadOf(tab).workspace?.project ?? tab.view.cwd }).catch(() => null);
  if (!remote) return showComposerNote("This project has no origin to find it by on another machine.", true);
  try {
    const folder = await callOn(machine, { cmd: "clone", repo: remote });
    if (tab.view.role === "orchestrator") {
      const id = await callOn(machine, { cmd: "open_orchestrator", path: folder });
      const opened = await revealTab(machine, id);
      if (tab.view.bypass && !opened.view.bypass) await setBypass(opened, true);
      else if (!opened.view.running) await startTab(opened);
    } else {
      await openRemote(machine, folder, tab.view.bypass);
    }
    closeTab(tab);
  } catch (e) {
    showComposerNote(String(e), true);
  }
}
const pickPreviousWorktree = () => {
  const tab = active;
  const previous = tab && workspaceOpen(tab) && previousWorktree(tab);
  if (previous) setWorkspace(tab, previous.path);
};
onGuiKey("x", () => document.querySelector("#composer-footer button.where")?.click(), { shift: true });
onGuiKey("h", () => openHosts(document.querySelector("#composer-footer button.where")), { shift: true });
onGuiKey("l", pickPreviousWorktree, { shift: true });

/** T3 Code's empty-thread headline, "What should we build in <project>?", whose project opens a
 * new thread in another one; a thread without a project asks "What should we work on?" over its
 * project picker. */
const heroHead = Object.assign(document.createElement("div"), { id: "hero-head" });
composer.prepend(heroHead);
function renderHero(tab) {
  const on = document.getElementById("chat").dataset.hero === "true";
  heroHead.hidden = !on;
  if (!on) return;
  const name = projectName(tab);
  const html = threadOf(tab).workspace?.scratch
    ? `<h1>What should we work on?</h1><p><button type="button" class="project picker" data-hero-project>No project${icon("chevron-down")}</button></p>`
    : `<h1><span class="ask">What should we build<span class="q">?</span><span class="in"> in</span></span>
      <span class="where"><button type="button" class="project" data-hero-project title="${esc(name)}">${esc(name)}${icon("chevron-down")}</button><span class="in">?</span></span></h1>
    <p><button type="button" class="scratch" data-hero-scratch>or start without a project</button></p>`;
  if (heroHead.dataset.html !== html) {
    heroHead.dataset.html = html;
    heroHead.innerHTML = html;
  }
}
heroHead.addEventListener("click", (e) => {
  if (e.target.closest("[data-hero-scratch]")) return newThreadWithoutProject();
  const trigger = e.target.closest("[data-hero-project]");
  if (trigger) openHeroProjects(trigger);
});
/** Opens a thread in the machine's folder for threads without a project, as T3 Code's Scratch. */
async function openScratchTab(machine) {
  const id = await callOn(machine, { cmd: "open_scratch", bypass: false }).catch((e) => (/unknown variant/.test(String(e)) ? callOn(machine, { cmd: "open_tab", path: null, bypass: false }) : Promise.reject(e)));
  await refreshTabs(machine);
  const tab = tabByKey(keyOf(machine, id));
  activate(tab);
  await startTab(tab);
  return tab;
}
async function openHeroProjects(anchor) {
  const tab = active;
  if (!tab) return;
  composerMenu.dataset.kind = "projects";
  composerMenu.innerHTML = `<input class="search" placeholder="Search projects..." aria-label="Search projects" autocomplete="off" spellcheck="false"><div class="list"><p class="none">Loading projects…</p></div>`;
  composerMenu.hidden = false;
  const box = composerMenu.offsetParent.getBoundingClientRect();
  const at = anchor.getBoundingClientRect();
  composerMenu.style.right = "";
  composerMenu.style.left = `${Math.max(0, at.left - box.left + at.width / 2 - 144)}px`;
  composerMenu.style.top = `${at.bottom - box.top + 6}px`;
  composerMenu.style.bottom = "auto";
  const search = composerMenu.querySelector(".search");
  search.focus();
  const projects = await callOn(tab.machine, { cmd: "list_projects" }).catch(() => []);
  const current = threadOf(tab).workspace?.project ?? tab.view.cwd;
  let directory;
  const list = () => {
    directory = machineDirectory();
    const needle = search.value.trim().toLowerCase();
    const shown = projects.filter((p) => p.name.toLowerCase().includes(needle));
    const rows = shown.map((p) => {
      const here = PinnedProjects.sessionOn([{ machine: tab.machine, path: p.path }], directory);
      return `<button type="button" data-path="${esc(here.path)}">${projectIcon(p.name)}<span class="row"><span class="label">${esc(p.name)}</span><span class="where" title="${esc(here.label)}">${esc(here.label)}</span></span>${here.path === current ? icon("check", "check") : ""}</button>`;
    });
    if (!needle) rows.push(`<button type="button" data-add>${icon("folder-plus", "lead")}<span class="label">Add project</span></button>`);
    composerMenu.querySelector(".list").innerHTML = rows.join("") || `<p class="none">No matching projects.</p>`;
  };
  list();
  search.oninput = list;
  search.onkeydown = (e) => {
    if (e.key === "Escape") composerMenu.hidden = true;
    else if (e.key === "Enter") composerMenu.querySelector(".list button")?.click();
  };
  composerMenu.querySelector(".list").onclick = async (e) => {
    const row = e.target.closest("button");
    if (!row) return;
    composerMenu.hidden = true;
    if (row.dataset.add !== undefined) return addProject();
    const here = PinnedProjects.sessionOn([{ machine: tab.machine, path: row.dataset.path }], directory);
    if (here.path === current) return;
    const empty = !threadOf(tab).items.length && !hasDraft(tab);
    try {
      if (here.machine === LOCAL) await openTab(LOCAL, here.path);
      else await openRemote(here.machine, here.path, false);
      if (empty) closeTab(tab);
    } catch (err) {
      showComposerNote(String(err), true);
    }
  };
}

/** The branch picker: the folder's branches, searchable, and a new branch named as typed. git
 * switches the folder claude works in, so the machine refuses while a turn runs. */
async function openBranches(anchor) {
  const tab = active;
  if (!tab) return;
  composerMenu.dataset.kind = "branches";
  composerMenu.innerHTML = `<input class="search" placeholder="Search refs..." autocomplete="off" spellcheck="false"><div class="refs"><p class="none">Loading refs…</p></div>`;
  composerMenu.hidden = false;
  composerMenu.style.left = composerMenu.style.top = composerMenu.style.bottom = "";
  composerMenu.style.right = "0px";
  const search = composerMenu.querySelector(".search");
  search.focus();
  let git;
  try {
    git = await callOn(tab.machine, { cmd: "branches", tab: tab.view.id });
  } catch (e) {
    composerMenu.querySelector(".refs").innerHTML = `<p class="none">${esc(String(e))}</p>`;
    return;
  }
  threadOf(tab).git = git;
  const delegating = phaseOf(tab) === "delegating";
  const busy = phaseOf(tab) === "working" || !!tab.menu || !!tab.dialog || delegating;
  // A fresh worktree, as T3 Code's draft one, picks the ref it starts from, which may be the remote's.
  const base = threadOf(tab).madeWorktree === tab.view.cwd && workspaceOpen(tab);
  const current = git.refs.find((r) => r.current)?.name;
  let fromRemote = false;
  const list = () => {
    const needle = search.value.trim();
    const shown = git.refs.filter((r) => r.name.toLowerCase().includes(needle.toLowerCase())).slice(0, 80);
    const pr = needle.match(/^#?(\d+)$/)?.[1] ?? (/^https:\/\/\S+\/pull\/\d+/.test(needle) ? needle : null);
    const fresh = needle && !pr && !git.refs.some((r) => r.name === needle);
    const rows = shown.map((r) => `<button type="button" data-ref="${esc(r.name)}"${(r.current && !base) || r.worktree || busy ? " disabled" : ""}>${icon("git-branch", "lead")}<span class="label">${middle(r.name, 32)}</span>
      ${r.current ? `<span class="badge">current</span>` : r.worktree ? `<span class="badge">worktree</span>` : r.remote ? `<span class="badge">remote</span>` : r.name === git.default ? `<span class="badge">default</span>` : ""}</button>`);
    if (pr) rows.unshift(`<button type="button" data-pr-checkout="${esc(pr)}"${busy ? " disabled" : ""}>${icon("git-pull-request", "lead")}<span class="label">Checkout PR ${/^\d+$/.test(pr) ? `#${pr}` : esc(pr)}</span></button>`);
    if (fresh) rows.push(`<button type="button" data-create="${esc(needle)}"${busy ? " disabled" : ""}>${icon("plus", "lead")}<span class="label">Create new ref "${esc(needle)}"</span></button>`);
    composerMenu.querySelector(".refs").innerHTML = (busy ? `<p class="none">${delegating ? `${agentOf(tab)}'s agents are working. Switch branches when they finish.` : `${agentOf(tab)} is working. Switch branches when the turn ends.`}</p>` : "") + (rows.join("") || `<p class="none">No refs found.</p>`)
      + (base ? `<label class="from-remote"><span>Start from remote</span><input type="checkbox" role="switch"${fromRemote ? " checked" : ""}></label>` : "");
    const toggle = composerMenu.querySelector(".from-remote input");
    if (toggle) toggle.onchange = () => (fromRemote = toggle.checked);
  };
  list();
  search.oninput = list;
  search.onkeydown = (e) => {
    if (e.key === "Escape") {
      composerMenu.hidden = true;
      prompt.focus();
    } else if (e.key === "Enter") composerMenu.querySelector(".refs button:not([disabled])")?.click();
  };
  composerMenu.querySelector(".refs").onclick = async (e) => {
    const row = e.target.closest("[data-ref], [data-create], [data-pr-checkout]");
    if (!row || row.disabled) return;
    composerMenu.hidden = true;
    const create = !!row.dataset.create;
    const ref = git.refs.find((r) => r.name === row.dataset.ref);
    const name = create ? row.dataset.create : row.dataset.prCheckout ? `PR ${row.dataset.prCheckout}` : ref.remote ? ref.name.slice(ref.name.indexOf("/") + 1) : ref.name;
    try {
      if (row.dataset.prCheckout) await callOn(tab.machine, { cmd: "checkout_pr", tab: tab.view.id, pr: row.dataset.prCheckout });
      else if (base && !create) await callOn(tab.machine, { cmd: "checkout", tab: tab.view.id, branch: current, create: true, from: fromRemote && !ref.remote ? `origin/${ref.name}` : ref.name });
      else await callOn(tab.machine, { cmd: "checkout", tab: tab.view.id, branch: name, create });
      showComposerNote(base && !create && !row.dataset.prCheckout ? `Starting from ${fromRemote && !ref.remote ? `origin/${ref.name}` : ref.name}` : `Switched to ${name}`);
      setTimeout(() => showComposerNote(""), 2500);
    } catch (err) {
      showComposerNote(String(err), true);
    }
    Object.assign(threadOf(tab), { workspaceFor: null, gitFor: null });
    fetchWorkspace(tab);
    prompt.focus();
  };
}
document.getElementById("composer-footer").addEventListener("click", (e) => {
  const where = e.target.closest("button.where");
  if (where) return composerMenu.hidden || composerMenu.dataset.kind !== "workspace" ? openWorkspace(where) : (composerMenu.hidden = true);
  const branch = e.target.closest(".branch");
  if (branch) return composerMenu.hidden || composerMenu.dataset.kind !== "branches" ? openBranches(branch) : (composerMenu.hidden = true);
  const pr = e.target.closest("[data-pr]");
  if (pr && active) e.metaKey || e.ctrlKey ? openOutside(pr.dataset.pr) : openPr(active, pr.dataset.pr);
});
onGuiKey("g", () => document.querySelector("#composer-footer .branch")?.click(), { shift: true });

/** The header's Git action, as T3 Code's: a quick action picked from the branch's state, which runs
 * git and gh here, commits with a message a headless claude writes, and a menu of the rest. */
function quickAction(git, workspace, hasPr) {
  if (gitRun) return { label: "Commit", disabled: true, hint: "Git action in progress." };
  if (!workspace?.repo) return { label: "Initialize Git", action: "init", icon: "git-branch-plus" };
  if (!git) return { label: "Commit", disabled: true, hint: "Git status is unavailable." };
  const branch = git.refs.find((r) => r.current)?.name;
  const isDefault = branch === git.default;
  if (!branch || git.detached) return { label: "Commit", disabled: true, hint: "Create and checkout a ref before pushing or opening a PR." };
  const ahead = git.ahead > 0;
  const behind = git.behind > 0;
  if (git.dirty) {
    if (!git.upstream && !git.remote) return { label: "Commit", action: "commit" };
    if (hasPr || isDefault) return { label: "Commit and push", action: "commit_push" };
    return { label: "Commit, push and PR", action: "commit_push_pr" };
  }
  if (!git.upstream) {
    if (!git.remote) return { label: "Publish repository", action: "publish" };
    if (!ahead && !(git.ahead_of_default > 0)) return hasPr ? { label: "Commit", disabled: true, hint: "Branch is up to date. No action needed." } : { label: "Push", disabled: true, hint: "No local commits to push." };
    if (hasPr || isDefault) return { label: "Push", action: isDefault ? "commit_push" : "push" };
    return { label: "Push and create PR", action: "create_pr" };
  }
  if (ahead && behind) return { label: "Sync ref", disabled: true, hint: "Branch has diverged from upstream. Rebase/merge first." };
  if (behind) return { label: "Pull", action: "pull" };
  if (ahead) return hasPr || isDefault ? { label: "Push", action: isDefault ? "commit_push" : "push" } : { label: "Push and create PR", action: "create_pr" };
  if (hasPr) return { label: "Commit", disabled: true, hint: "Branch is up to date. No action needed." };
  if ((git.ahead_of_default ?? 0) > 0 && !isDefault) return { label: "Create PR", action: "create_pr" };
  return { label: "Commit", disabled: true, hint: "Branch is up to date. No action needed." };
}
const GIT_ICONS = { commit: "git-commit", commit_push: "cloud-upload", push: "cloud-upload", commit_push_pr: "github", create_pr: "github", pull: "cloud-download", publish: "cloud-upload", init: "git-branch-plus" };
/** The steps an action runs, each with the label T3 Code shows while it does. */
const GIT_STEPS = {
  commit: ["message", "commit"],
  commit_push: ["message", "commit", "push"],
  commit_push_pr: ["message", "commit", "push", "create_pr"],
  push: ["push"],
  create_pr: ["push", "create_pr"],
  pull: ["pull"],
  init: ["init"],
};
const STEP_LABELS = { message: "Generating commit message...", commit: "Committing...", push: "Pushing...", create_pr: "Creating pull request...", pull: "Pulling latest changes...", init: "Initializing...", publish: "Publishing repository..." };
let gitRun = null;
const gitAction = document.getElementById("git-action");
function renderGitAction(tab) {
  const t = tab && threadOf(tab);
  renderOpenDiff(tab);
  // A worker's header shows Open diff in its place; Thread details keeps the Git action.
  gitAction.hidden = !t?.workspace || tab.view.role === "worker";
  if (!t?.workspace) return;
  const key = JSON.stringify([tab.key, tab.view.cwd, t.workspace.branch, statusOf(tab)]);
  if (t.gitFor !== key && t.workspace.repo) {
    t.gitFor = key;
    callOn(tab.machine, { cmd: "branches", tab: tab.view.id }).then((git) => {
      t.git = git;
      if (tab === active) renderGitAction(tab);
    }, () => (t.git = null));
  }
  const main = gitAction.querySelector(".main");
  const more = gitAction.querySelector(".more");
  if (gitRun?.tab === tab) {
    main.disabled = true;
    main.dataset.action = "";
    main.title = gitRun.status;
    setHtml(main, `${icon("loader-circle", "spin")}<span class="progress">${esc(gitRun.status)}</span><span class="elapsed">${Math.floor((Date.now() - gitRun.at) / 1000)}s</span>`);
    more.hidden = true;
    return renderDetails(tab);
  }
  const quick = quickAction(t.git, t.workspace, !!prOf(tab));
  // As T3 Code's: a disabled quick action says why in a popover under it.
  main.disabled = !!quick.disabled && !quick.hint;
  if (quick.disabled) main.setAttribute("aria-disabled", "true");
  else main.removeAttribute("aria-disabled");
  if (quick.disabled && quick.hint) Object.assign(main.dataset, { tip: quick.hint, tipSide: "bottom", tipDelay: "300" });
  else for (const k of ["tip", "tipSide", "tipDelay"]) delete main.dataset[k];
  main.dataset.action = quick.disabled ? "" : quick.action ?? "";
  main.removeAttribute("title");
  setHtml(main, `${icon(GIT_ICONS[quick.action] ?? "git-commit")}<span class="label">${esc(quick.label)}</span>`);
  more.hidden = !t.workspace.repo;
  renderDetails(tab);
}
visibleInterval(() => gitRun && active === gitRun.tab && renderGitAction(active), 1000);
function gitMenuEntries(tab) {
  const git = threadOf(tab).git;
  if (!git) return [{ note: "Reading the branch…" }];
  const busy = !!gitRun;
  const branch = git.refs.find((r) => r.current)?.name;
  const hasPr = !!prOf(tab);
  const canPush = !busy && branch && !git.behind && git.ahead > 0 && (git.upstream || git.remote);
  const canPr = !busy && branch && !hasPr && (git.ahead_of_default ?? git.ahead) > 0 && !git.behind && (git.upstream || git.remote);
  const entries = [{ label: "Commit", icon: "git-commit", disabled: busy || !git.dirty, title: !git.dirty ? "No changes to commit." : "", run: () => openCommitDialog(tab) }];
  if (git.remote) {
    entries.push({ label: "Push", icon: "cloud-upload", disabled: !canPush, title: canPush ? "" : git.behind ? "Behind upstream. Pull/rebase first." : "No local commits to push.", run: () => runGitAction(tab, "push") });
    if (!hasPr) entries.push({ label: "Create PR", icon: "github", disabled: !canPr, title: canPr ? "" : "Push commits that the default branch lacks first.", run: () => runGitAction(tab, "create_pr") });
  } else entries.push({ label: "Publish repository...", icon: "cloud-upload", run: () => openPublishDialog(tab) });
  if (git.detached) entries.push({ note: "Detached HEAD: create and check out a branch to enable push and pull request actions." });
  else if (git.behind > 0) entries.push({ note: "Behind upstream. Pull/rebase first." });
  return entries;
}
gitAction.querySelector(".main").onclick = (e) => {
  const tab = active;
  const action = e.currentTarget.dataset.action;
  if (!tab || !action) return;
  if (action === "publish") return openPublishDialog(tab);
  runGitAction(tab, action);
};
gitAction.querySelector(".more").onclick = (e) => {
  const tab = active;
  if (!tab) return;
  if (!headerMenu.hidden && headerMenu.dataset.kind === "git") return (headerMenu.hidden = true);
  openHeaderMenu(e.currentTarget, gitMenuEntries(tab), "git");
};

/** Runs the steps of `action` in order, showing each as T3 Code does, and says how it went. */
async function runGitAction(tab, action, { message = "", files = [] } = {}) {
  if (gitRun) return;
  const git = threadOf(tab).git;
  const branch = git?.refs.find((r) => r.current)?.name;
  if (["push", "commit_push", "commit_push_pr", "create_pr"].includes(action) && branch && branch === git.default) {
    const answer = await confirmDefault(action, branch);
    if (!answer) return;
    if (answer === "branch") {
      try {
        await callOn(tab.machine, { cmd: "checkout", tab: tab.view.id, branch: `pinned/feature-${Date.now().toString(36)}`, create: true });
      } catch (e) {
        return showComposerNote(String(e), true);
      }
    }
  }
  gitRun = { tab, status: "", at: Date.now() };
  let url = null;
  try {
    for (const step of GIT_STEPS[action]) {
      if (step === "message" && message) continue;
      gitRun.status = STEP_LABELS[step];
      if (tab === active) renderGitAction(tab);
      const answer = await callOn(tab.machine, { cmd: "git", tab: tab.view.id, step: step === "message" ? { step, files } : step === "commit" ? { step, message, files } : { step } });
      if (step === "message") message = answer;
      if (step === "create_pr") url = answer;
    }
    showComposerNote(url ? `Opened ${url}` : { pull: "Pulled the latest changes.", init: "Initialized a git repository." }[action] ?? (action.includes("push") ? "Pushed." : "Committed."));
    setTimeout(() => showComposerNote(""), 10_000);
  } catch (e) {
    showComposerNote(String(e), true);
  } finally {
    gitRun = null;
    Object.assign(threadOf(tab), { gitFor: null, workspaceFor: null });
    fetchWorkspace(tab);
    if (tab === active) renderGitAction(tab);
  }
}
/** T3 Code asks before it pushes to the default branch, and offers a feature ref instead. */
function confirmDefault(action, branch) {
  const commits = action.startsWith("commit");
  const suffix = ` on "${branch}". You can continue on this ref or create a feature ref and run the same action there.`;
  const copy = action === "push" || action === "commit_push"
    ? commits ? ["Commit & push to default ref?", `This action will commit and push changes${suffix}`, `Commit & push to ${branch}`] : ["Push to default ref?", `This action will push local commits${suffix}`, `Push to ${branch}`]
    : commits ? ["Commit, push & create PR from default ref?", `This action will commit, push, and create a pull request${suffix}`, "Commit, push & create PR"] : ["Create PR from default ref?", `This action will create a pull request${suffix}`, "Create PR"];
  composerSheet.innerHTML = `<form class="sheet" role="alertdialog" aria-label="${esc(copy[0])}"><h2>${esc(copy[0])}</h2><p class="about">${esc(copy[1])}</p>
    <footer><span class="spacer"></span><button type="button" class="outline" data-answer="">Cancel</button><button type="button" class="outline" data-answer="branch">Create feature ref</button><button type="button" class="primary" data-answer="continue">${esc(copy[2])}</button></footer></form>`;
  composerSheet.hidden = false;
  return new Promise((resolve) => {
    composerSheet.querySelector("form").onclick = (e) => {
      const b = e.target.closest("[data-answer]");
      if (!b) return;
      closeSheet();
      resolve(b.dataset.answer || null);
    };
  });
}

/** T3 Code's commit dialog: the branch, the changed files to include, and an optional message. */
function openCommitDialog(tab) {
  const git = threadOf(tab).git;
  if (!git) return;
  const branch = git.refs.find((r) => r.current)?.name ?? "(detached)";
  composerSheet.innerHTML = `<form class="sheet" role="dialog" aria-label="Commit changes"><h2>Commit changes</h2><p class="about">Review and confirm your commit. Leave the message blank to auto-generate one.</p>
    <dl class="facts"><dt>Branch</dt><dd>${esc(branch)}${branch === git.default ? ` <span class="warn">Default branch</span>` : ""}</dd><dt>Files</dt><dd><ul class="files">${git.changed.map((f, i) => `<li><label><input type="checkbox" name="file" value="${i}" checked>${fileTypeIcon(f)}<span>${esc(f)}</span></label></li>`).join("") || "<li>none</li>"}</ul></dd></dl>
    <label class="field"><span>Commit message (optional)</span><textarea name="message" rows="3" placeholder="Leave empty to auto-generate"></textarea></label>
    <footer><span class="spacer"></span><button type="button" class="outline" data-cancel>Cancel</button><button type="button" class="outline" data-new-branch>Commit on new branch</button><button type="submit" class="primary">Commit</button></footer></form>`;
  composerSheet.hidden = false;
  const form = composerSheet.querySelector("form");
  const chosen = () => [...form.querySelectorAll("[name=file]:checked")].map((b) => git.changed[b.value]);
  const commit = async (onNewBranch) => {
    const files = chosen();
    if (!files.length) return;
    closeSheet();
    const message = form.elements.message.value.trim();
    if (onNewBranch) {
      const name = `pinned/${(message || "changes").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 40) || "changes"}`;
      try {
        await callOn(tab.machine, { cmd: "checkout", tab: tab.view.id, branch: name, create: true });
      } catch (e) {
        return showComposerNote(String(e), true);
      }
    }
    runGitAction(tab, "commit", { message, files: files.length === git.changed.length ? [] : files });
  };
  form.onchange = () => {
    const none = !chosen().length;
    for (const b of form.querySelectorAll("[type=submit], [data-new-branch]")) b.disabled = none;
  };
  form.querySelector("[data-cancel]").onclick = closeSheet;
  form.querySelector("[data-new-branch]").onclick = () => commit(true);
  form.onsubmit = (e) => {
    e.preventDefault();
    commit(false);
  };
  form.elements.message.focus();
}
/** T3 Code's Publish repository dialog: a GitHub repository made with gh, pushed as origin. */
function openPublishDialog(tab) {
  const name = projectName(tab);
  composerSheet.innerHTML = `<form class="sheet" role="dialog" aria-label="Publish repository"><h2>Publish repository</h2><p class="about">Create a GitHub repository for this project and push it as origin.</p>
    <label class="field"><span>Repository</span><input name="name" value="${esc(name)}" autocomplete="off"></label>
    <label class="switch-row"><span>Public</span><input type="checkbox" role="switch" name="public"></label>
    <p class="error" hidden></p>
    <footer><span class="spacer"></span><button type="button" class="outline" data-cancel>Cancel</button><button type="submit" class="primary">Publish</button></footer></form>`;
  composerSheet.hidden = false;
  const form = composerSheet.querySelector("form");
  form.querySelector("[data-cancel]").onclick = closeSheet;
  form.onsubmit = async (e) => {
    e.preventDefault();
    closeSheet();
    if (gitRun) return;
    gitRun = { tab, status: STEP_LABELS.publish, at: Date.now() };
    renderGitAction(tab);
    try {
      await callOn(tab.machine, { cmd: "git", tab: tab.view.id, step: { step: "publish", name: form.elements.name.value.trim(), public: form.elements.public.checked } });
      showComposerNote("Published the repository.");
    } catch (err) {
      showComposerNote(String(err), true);
    } finally {
      gitRun = null;
      threadOf(tab).gitFor = null;
      renderGitAction(tab);
    }
  };
}

function toggleDrawer(open = !ui.drawer) {
  ui.drawer = open;
  document.body.dataset.drawer = open ? "open" : "closed";
  renderDrawer();
  if (open && active) refit(active);
  focusInput();
}
document.getElementById("toggle-terminal").onclick = () => toggleDrawer();
onGuiKey("j", () => toggleDrawer());

const DRAWER_MIN = 180;
const setDrawerHeight = (px) => {
  const room = document.getElementById("workspace").clientHeight;
  const height = Math.round(Math.max(DRAWER_MIN, room ? Math.min(px, room * 0.75) : px));
  document.documentElement.style.setProperty("--drawer-height", `${height}px`);
  return height;
};
setDrawerHeight(Number(load("gui-drawer-height")) || 280);
const drawerResize = Object.assign(document.createElement("span"), { id: "drawer-resize", title: "Drag to resize" });
document.getElementById("terms").prepend(drawerResize);
drawerResize.onpointerdown = (down) => {
  down.preventDefault();
  drawerResize.setPointerCapture(down.pointerId);
  const bottom = document.getElementById("workspace").getBoundingClientRect().bottom;
  document.body.classList.add("resizing-rows");
  drawerResize.onpointermove = (e) => setDrawerHeight(bottom - e.clientY);
  drawerResize.onpointerup = drawerResize.onpointercancel = (e) => {
    drawerResize.onpointermove = drawerResize.onpointerup = drawerResize.onpointercancel = null;
    document.body.classList.remove("resizing-rows");
    save("gui-drawer-height", String(setDrawerHeight(bottom - e.clientY)));
    if (active) refit(active);
  };
};
drawerResize.ondblclick = () => {
  save("gui-drawer-height", String(setDrawerHeight(280)));
  if (active) refit(active);
};

/** The header title opens the thread's menu under it, as T3 Code's does. The desktop app's native menu
 * takes the input while it is up, so there a click waits half a second for a double-click to rename. */
let titleClick;
crumbEl.addEventListener("click", (e) => {
  const title = e.target.closest("button.title");
  clearTimeout(titleClick);
  if (!active || !title || e.detail > 1) return;
  const tab = active;
  const open = () => {
    const at = title.getBoundingClientRect();
    if (tab === active && title.isConnected) showMenu(rowMenuItems(tab), { x: at.left, y: at.bottom + 4 });
  };
  if (!TAURI?.menu || e.detail === 0 || e.target.closest(".chev")) return open();
  titleClick = setTimeout(open, 500);
});
crumbEl.addEventListener("dblclick", () => clearTimeout(titleClick));

Object.assign(ICON_PATHS, {
  play: `<polygon points="6 3 20 12 6 21 6 3"/>`,
  "flask-conical": `<path d="M14 2v6a2 2 0 0 0 .245.96l5.51 10.08A2 2 0 0 1 18 22H6a2 2 0 0 1-1.755-2.96l5.51-10.08A2 2 0 0 0 10 8V2"/><path d="M6.453 15h11.094"/><path d="M8.5 2h7"/>`,
  "list-checks": `<path d="m3 17 2 2 4-4"/><path d="m3 7 2 2 4-4"/><path d="M13 6h8"/><path d="M13 12h8"/><path d="M13 18h8"/>`,
  bug: `<path d="m8 2 1.88 1.88"/><path d="M14.12 3.88 16 2"/><path d="M9 7.13v-1a3.003 3.003 0 1 1 6 0v1"/><path d="M12 20c-3.3 0-6-2.7-6-6v-3a4 4 0 0 1 4-4h4a4 4 0 0 1 4 4v3c0 3.3-2.7 6-6 6"/><path d="M12 20v-9"/><path d="M6.53 9C4.6 8.8 3 7.1 3 5"/><path d="M6 13H2"/><path d="M3 21c0-2.1 1.7-3.9 3.8-4"/><path d="M20.97 5c0 2.1-1.6 3.8-3.5 4"/><path d="M22 13h-4"/><path d="M17.2 17c2.1.1 3.8 1.9 3.8 4"/>`,
  "square-menu": `<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M7 8h10"/><path d="M7 12h10"/><path d="M7 16h10"/>`,
  "git-branch-plus": `<path d="M6 3v12"/><path d="M18 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6z"/><path d="M6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6z"/><path d="M15 6a9 9 0 0 0-9 9"/><path d="M18 15v6"/><path d="M21 18h-6"/>`,
  "triangle-alert": `<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3"/><path d="M12 9v4"/><path d="M12 17h.01"/>`,
});

/** T3 Code's project actions: scripts kept per project, run in a terminal of the drawer. */
const SCRIPT_ICONS = { play: ["Play", "play"], test: ["Test", "flask-conical"], lint: ["Lint", "list-checks"], configure: ["Configure", "wrench"], build: ["Build", "hammer"], debug: ["Debug", "bug"] };
const scriptIcon = (name) => icon(SCRIPT_ICONS[name]?.[1] ?? "play");
const scriptLabel = (s) => {
  const roles = [...(s.runOnWorktreeCreate ? ["setup"] : []), ...(s.runOnSettle ? ["on settle"] : [])];
  return roles.length ? `${s.name} (${roles.join(", ")})` : s.name;
};
const scriptsOf = new Map();
/** The scripts of the tab's project, `{ scripts, file }`, asked of its machine once and kept. */
function projectScripts(tab, fresh = false) {
  const key = `${tab.machine}:${threadOf(tab).workspace?.project ?? tab.view.cwd}`;
  if (fresh || !scriptsOf.has(key)) {
    scriptsOf.set(key, { scripts: [], file: [], loading: true });
    callOn(tab.machine, { cmd: "project_scripts", tab: tab.view.id }).then((got) => {
      scriptsOf.set(key, got);
      if (active === tab) renderScripts(tab);
    }, () => scriptsOf.set(key, { scripts: [], file: [] }));
  }
  return scriptsOf.get(key);
}
async function saveScripts(tab, scripts) {
  await callOn(tab.machine, { cmd: "save_project_scripts", tab: tab.view.id, scripts });
  scriptsOf.set(`${tab.machine}:${threadOf(tab).workspace?.project ?? tab.view.cwd}`, { ...projectScripts(tab), scripts });
  renderScripts(tab);
}
const primaryScript = (scripts) => scripts.find((s) => !s.runOnWorktreeCreate && !s.runOnSettle) ?? scripts.find((s) => !s.runOnSettle) ?? null;
const importable = ({ scripts, file }) => file.filter((f) => !scripts.some((s) => s.command === f.command || s.name.toLowerCase() === f.name.toLowerCase()));

const scriptsControl = document.getElementById("scripts-control");
function renderScripts(tab) {
  // A worker's header keeps Open in and Open diff; its scripts stay in Thread details.
  const known = tab && guiOn() && tab.view.running && tab.view.role !== "worker" && threadOf(tab).workspace && projectScripts(tab);
  scriptsControl.hidden = !known || known.loading;
  if (scriptsControl.hidden) return;
  const primary = primaryScript(known.scripts);
  const html = primary
    ? `<button type="button" class="main outline" data-run="${esc(primary.id)}" data-tip="Run ${esc(primary.name)}" aria-label="Run ${esc(primary.name)}">${scriptIcon(primary.icon)}<span class="label">Run ${esc(primary.name)}</span></button><button type="button" class="pick outline" aria-label="Script actions">${icon("chevron-down")}</button>`
    : known.scripts.length || importable(known).length
      ? `<button type="button" class="main outline solo" data-scripts-menu aria-label="Project actions">${icon("wrench")}<span class="label">Actions</span>${icon("chevron-down")}</button>`
      : `<button type="button" class="main outline solo" data-add-script aria-label="Add action" data-tip="Add action">${icon("plus")}<span class="label">Add action</span></button>`;
  if (scriptsControl.dataset.html !== html) {
    scriptsControl.dataset.html = html;
    scriptsControl.innerHTML = html;
  }
  renderDetails(tab);
}
/** The scripts menu, as T3 Code's: each script with its shortcut and a gear to edit it, the ones
 * t3.json offers to import, then "Add action". */
function scriptEntries(tab) {
  const known = projectScripts(tab);
  const rows = known.scripts.map((s) => ({ html: `${scriptIcon(s.icon)}<span class="label">${esc(scriptLabel(s))}</span>${s.keybinding ? `<kbd>${esc(shortcutLabel(s.keybinding))}</kbd>` : ""}<span role="button" class="gear" data-edit="${esc(s.id)}" aria-label="Edit ${esc(s.name)}" title="Edit ${esc(s.name)}">${icon("settings")}</span>`, run: () => runScript(tab, s) }));
  const imports = importable(known);
  if (imports.length) {
    if (rows.length) rows.push({ rule: true });
    rows.push({ heading: "From t3.json" }, ...imports.map((f) => ({ html: `${scriptIcon(f.icon)}<span class="label">${esc(f.name)}</span><span class="end">${icon("download")}</span>`, run: () => importScript(tab, f) })));
  }
  rows.push({ html: `${icon("plus")}<span class="label">Add action</span>`, run: () => openScriptEditor(tab) });
  return rows;
}
function openScriptsMenu(anchor) {
  const tab = active;
  if (!tab) return;
  const menu = document.getElementById("header-menu");
  if (!menu.hidden && menu.dataset.kind === "scripts") return (menu.hidden = true);
  openHeaderMenu(anchor, scriptEntries(tab), "scripts");
}
scriptsControl.addEventListener("click", (e) => {
  const tab = active;
  if (!tab) return;
  const run = e.target.closest("[data-run]");
  if (run) return runScript(tab, projectScripts(tab).scripts.find((s) => s.id === run.dataset.run));
  if (e.target.closest("[data-add-script]")) return openScriptEditor(tab);
  if (e.target.closest(".pick, [data-scripts-menu]")) openScriptsMenu(e.target.closest("button"));
});
async function importScript(tab, f) {
  const known = projectScripts(tab);
  await saveScripts(tab, [...known.scripts, { ...f, id: scriptId(f.name, known.scripts), icon: f.icon ?? "play" }]).catch((e) => showComposerNote(String(e), true));
}
function scriptId(name, scripts) {
  const base = name.trim().toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 32) || "script";
  let id = base;
  for (let n = 2; scripts.some((s) => s.id === id); n++) id = `${base}-${n}`;
  return id;
}

/** The header's own menus, opened under their button. */
const headerMenu = document.getElementById("header-menu");
function openHeaderMenu(anchor, entries, kind) {
  headerMenu.dataset.kind = kind;
  headerMenu.replaceChildren(...entries.map((entry) => {
    if (entry.heading || entry.rule || entry.note) return Object.assign(document.createElement(entry.rule ? "hr" : "p"), { className: entry.heading ? "heading" : entry.note ? "note" : "rule", textContent: entry.heading ?? entry.note ?? "" });
    const b = document.createElement("button");
    b.type = "button";
    b.disabled = !!entry.disabled;
    // As T3 Code's: a disabled item says why in a popover at its left, or under it on a touch screen.
    if (entry.disabled && entry.title) {
      const why = Object.assign(document.createElement("span"), { className: "why" });
      Object.assign(why.dataset, { tip: entry.title, tipSide: "left", tipDelay: "300" });
      why.append(b);
      if (matchMedia("(pointer: coarse)").matches) why.append(Object.assign(document.createElement("p"), { className: "note", textContent: entry.title }));
      b.innerHTML = entry.html ?? `${entry.icon ? icon(entry.icon) : ""}<span class="label">${esc(entry.label)}</span>`;
      return why;
    }
    b.innerHTML = entry.html ?? `${entry.icon ? icon(entry.icon) : ""}<span class="label">${esc(entry.label)}</span>`;
    b.onclick = (e) => {
      const edit = e.target.closest("[data-edit]");
      headerMenu.hidden = true;
      if (edit) return openScriptEditor(active, projectScripts(active).scripts.find((s) => s.id === edit.dataset.edit));
      entry.run();
    };
    return b;
  }));
  headerMenu.hidden = false;
  const r = anchor.getBoundingClientRect();
  headerMenu.style.top = `${r.bottom + 4}px`;
  headerMenu.style.left = `${Math.max(8, Math.min(r.right - headerMenu.offsetWidth, innerWidth - headerMenu.offsetWidth - 8))}px`;
}
window.addEventListener("mousedown", (e) => !headerMenu.hidden && !e.target.closest("#header-menu, #scripts-control, #git-action, #details-card") && (headerMenu.hidden = true), true);
window.addEventListener("keydown", (e) => {
  if (e.key !== "Escape" || headerMenu.hidden) return;
  headerMenu.hidden = true;
  e.stopPropagation();
}, true);

/** T3 Code's Add / Edit Action dialog, and the other dialogs of the header. */
const composerSheet = Object.assign(document.createElement("div"), { id: "composer-dialog", hidden: true });
document.body.append(composerSheet);
const closeSheet = () => (composerSheet.hidden = true);
composerSheet.addEventListener("mousedown", (e) => e.target === composerSheet && closeSheet());
window.addEventListener("keydown", (e) => e.key === "Escape" && !composerSheet.hidden && (closeSheet(), e.stopPropagation()), true);
function openScriptEditor(tab, script = null) {
  if (!tab) return;
  let chosenIcon = script?.icon ?? "play";
  let keybinding = script?.keybinding ?? "";
  const toggle = (name, label, on, off = false) => `<label class="switch-row${off ? " off" : ""}"><span>${label}</span><input type="checkbox" role="switch" name="${name}"${on ? " checked" : ""}${off ? " disabled" : ""}></label>`;
  composerSheet.innerHTML = `<form class="sheet" role="dialog" aria-label="${script ? "Edit Action" : "Add Action"}">
    <h2>${script ? "Edit Action" : "Add Action"}</h2><p class="about">Actions are project-scoped commands you can run from the top bar or keybindings.</p>
    <label class="field"><span>Name</span><span class="row"><button type="button" class="icon-pick outline" aria-label="Choose icon">${scriptIcon(chosenIcon)}</button><input name="name" placeholder="Test" autocomplete="off" value="${esc(script?.name ?? "")}"></span></label>
    <div class="icons" hidden>${Object.entries(SCRIPT_ICONS).map(([id, [label]]) => `<button type="button" data-icon="${id}"${id === chosenIcon ? ` class="on"` : ""}>${scriptIcon(id)}<span>${label}</span></button>`).join("")}</div>
    <label class="field"><span>Keybinding</span><input name="keybinding" placeholder="Press shortcut" readonly value="${esc(keybinding ? shortcutLabel(keybinding) : "")}"><small>Press a shortcut. Use <code>Backspace</code> to clear. Shortcuts are environment-wide. Projects using the same action share its shortcut.</small></label>
    <label class="field"><span>Command</span><textarea name="command" placeholder="bun test" rows="3">${esc(script?.command ?? "")}</textarea></label>
    <label class="field"><span>Preview URL (optional)</span><input name="previewUrl" placeholder="http://localhost:5173" autocomplete="off" value="${esc(script?.previewUrl ?? "")}"><small>Open this URL in the in-app preview when this action runs.</small></label>
    ${toggle("runOnWorktreeCreate", "Run automatically on worktree creation", script?.runOnWorktreeCreate)}
    ${toggle("wait", "Wait for it to finish before the agent starts", script?.runOnWorktreeCreate && script?.async === false, !script?.runOnWorktreeCreate)}
    ${toggle("runOnSettle", "Run in the thread's worktree when the thread settles", script?.runOnSettle)}
    ${toggle("autoOpenPreview", "Open preview automatically when this action runs", script?.autoOpenPreview, !script?.previewUrl)}
    <p class="error" hidden></p>
    <footer>${script ? `<button type="button" class="danger-outline" data-delete>Delete</button>` : ""}<span class="spacer"></span><button type="button" class="outline" data-cancel>Cancel</button><button type="submit" class="primary">${script ? "Save changes" : "Save action"}</button></footer></form>`;
  composerSheet.hidden = false;
  const form = composerSheet.querySelector("form");
  form.elements.name.focus();
  const sync = () => {
    form.elements.wait.disabled = !form.elements.runOnWorktreeCreate.checked;
    form.elements.wait.closest(".switch-row").classList.toggle("off", form.elements.wait.disabled);
    form.elements.autoOpenPreview.disabled = !form.elements.previewUrl.value.trim();
    form.elements.autoOpenPreview.closest(".switch-row").classList.toggle("off", form.elements.autoOpenPreview.disabled);
  };
  form.oninput = sync;
  form.querySelector(".icon-pick").onclick = () => (form.querySelector(".icons").hidden = !form.querySelector(".icons").hidden);
  form.querySelector(".icons").onclick = (e) => {
    const b = e.target.closest("[data-icon]");
    if (!b) return;
    chosenIcon = b.dataset.icon;
    form.querySelector(".icon-pick").innerHTML = scriptIcon(chosenIcon);
    for (const o of form.querySelectorAll("[data-icon]")) o.classList.toggle("on", o === b);
    form.querySelector(".icons").hidden = true;
  };
  form.elements.keybinding.onkeydown = (e) => {
    if (e.key === "Tab") return;
    e.preventDefault();
    if (e.key === "Backspace" || e.key === "Delete") keybinding = "";
    else if (!["Meta", "Control", "Shift", "Alt"].includes(e.key)) keybinding = [(IS_MAC ? e.metaKey : e.ctrlKey) && "mod", e.shiftKey && "shift", e.altKey && "alt", (e.altKey ? e.code.replace(/^(Key|Digit)/, "") : e.key).toLowerCase()].filter(Boolean).join("+");
    form.elements.keybinding.value = keybinding ? shortcutLabel(keybinding) : "";
  };
  form.querySelector("[data-cancel]").onclick = closeSheet;
  form.querySelector("[data-delete]")?.addEventListener("click", (e) => {
    const b = e.currentTarget;
    if (!b.dataset.armed) {
      b.dataset.armed = "true";
      b.textContent = `Delete action "${script.name}"?`;
      return;
    }
    closeSheet();
    saveScripts(tab, projectScripts(tab).scripts.filter((s) => s.id !== script.id)).catch((err) => showComposerNote(String(err), true));
  });
  form.onsubmit = async (e) => {
    e.preventDefault();
    const name = form.elements.name.value.trim();
    const command = form.elements.command.value.trim();
    const error = form.querySelector(".error");
    error.hidden = !!(name && command);
    if (!name || !command) return (error.textContent = !name ? "Name is required." : "Command is required.");
    const previewUrl = form.elements.previewUrl.value.trim();
    const scripts = projectScripts(tab).scripts;
    const next = {
      id: script?.id ?? scriptId(name, scripts),
      name,
      command,
      icon: chosenIcon,
      runOnWorktreeCreate: form.elements.runOnWorktreeCreate.checked,
      ...(form.elements.runOnWorktreeCreate.checked && form.elements.wait.checked ? { async: false } : {}),
      runOnSettle: form.elements.runOnSettle.checked,
      ...(previewUrl ? { previewUrl, autoOpenPreview: form.elements.autoOpenPreview.checked } : {}),
      ...(keybinding ? { keybinding } : {}),
    };
    // A script that takes over setup or settling releases it from the others, as in T3 Code.
    const others = scripts.filter((s) => s.id !== next.id).map((s) => ({ ...s, ...(next.runOnWorktreeCreate ? { runOnWorktreeCreate: false } : {}), ...(next.runOnSettle ? { runOnSettle: false } : {}) }));
    try {
      await saveScripts(tab, script ? scripts.map((s) => (s.id === script.id ? next : others.find((o) => o.id === s.id))) : [...others, next]);
      closeSheet();
    } catch (err) {
      error.hidden = false;
      error.textContent = String(err);
    }
  };
}
const shortcutLabel = (binding) => binding.split("+").map((k) => ({ mod: IS_MAC ? "⌘" : "Ctrl+", shift: IS_MAC ? "⇧" : "Shift+", alt: IS_MAC ? "⌥" : "Alt+" })[k] ?? k.toUpperCase()).join("");
// A script's own shortcut runs it in the active thread's project.
window.addEventListener("keydown", (e) => {
  const tab = active;
  if (!guiOn() || !tab || !(IS_MAC ? e.metaKey : e.ctrlKey) || settingsOpen() || !composerSheet.hidden) return;
  const pressed = ["mod", e.shiftKey && "shift", e.altKey && "alt", (e.altKey ? e.code.replace(/^(Key|Digit)/, "") : e.key).toLowerCase()].filter(Boolean).join("+");
  const script = projectScripts(tab).scripts?.find((s) => s.keybinding === pressed);
  if (!script) return;
  e.preventDefault();
  e.stopImmediatePropagation();
  runScript(tab, script);
}, true);

/** The terminal drawer's tabs: claude's own session, and a shell for each script run, which T3
 * Code opens for a project action. */
const drawerTabs = Object.assign(document.createElement("nav"), { id: "drawer-tabs" });
document.getElementById("terms").prepend(drawerTabs);
const scriptShells = [];
async function runScript(tab, script, cwd = null, group = null) {
  if (!tab || !script) return;
  if (script.previewUrl && script.autoOpenPreview && tab === active) {
    setBrowserUrl(script.previewUrl);
    openPanel("browser");
  }
  toggleDrawer(true);
  const el = Object.assign(document.createElement("div"), { className: "term shell" });
  document.getElementById("terms").append(el);
  const term = new Terminal({ ...terminalLook(), cursorBlink: true, allowTransparency: true, theme: { background: "#00000000" } });
  const fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  term.open(el);
  const shell = { tab, name: script.name, el, term, fit, id: null, done: null, group };
  group?.members.push(shell);
  shell.done = new Promise((resolve) => (shell.exited = resolve));
  scriptShells.push(shell);
  showDrawerView(tab, shell);
  fit.fit();
  try {
    shell.id = await callOn(tab.machine, { cmd: "open_shell", tab: tab.view.id, cols: term.cols, rows: term.rows });
    await machines.get(tab.machine).transport.attach(shell.id, { write: (bytes) => feed(term, bytes), reset: () => term.reset() });
    term.onData((data) => callOn(tab.machine, { cmd: "write_input", tab: shell.id, data }));
    // A shell drops what is typed before its prompt is up.
    await until(() => term.buffer.active.getLine(term.buffer.active.cursorY + term.buffer.active.baseY)?.translateToString(true).trim(), 5000);
    await callOn(tab.machine, { cmd: "write_input", tab: shell.id, data: `${cwd ? `cd ${escapePath(cwd)} && ` : ""}${script.command}\r` });
  } catch (e) {
    term.write(`\r\n\x1b[31m[could not run ${script.name}: ${e}]\x1b[0m\r\n`);
  }
  return shell;
}
function closeShell(shell) {
  scriptShells.splice(scriptShells.indexOf(shell), 1);
  shell.el.remove();
  shell.term.dispose();
  shell.exited();
  if (shell.id) callOn(shell.tab.machine, { cmd: "close_shell", shell: shell.id }).catch(() => {});
  const t = threadOf(shell.tab);
  const group = shell.group?.members;
  group?.splice(group.indexOf(shell), 1);
  if (t.drawerShell === shell) t.drawerShell = group?.at(-1) ?? null;
  if (group?.length === 1) group[0] ? (group[0].group = null) : (t.claudeGroup = null);
  renderDrawer();
}
/** Shows claude's terminal or a script's shell in the drawer, and the tabs to switch them. */
function showDrawerView(tab, shell) {
  threadOf(tab).drawerShell = shell;
  renderDrawer();
}
function renderDrawer() {
  const tab = active;
  const own = scriptShells.filter((s) => s.tab === tab);
  const open = tab && document.body.dataset.drawer === "open";
  const shown = open ? threadOf(tab).drawerShell ?? null : null;
  const group = open ? (shown ? shown.group : threadOf(tab).claudeGroup) : null;
  const visible = group?.members ?? [shown];
  for (const s of scriptShells) s.el.hidden = !visible.includes(s);
  // Above phone width the drawer always has its tab row; a phone shows it only beside a shell.
  const phone = narrow(768);
  if (tab) layoutSplit([tab.el, ...own.map((s) => s.el)], group && group.members.map((s) => s?.el ?? tab.el), group?.vertical, !phone ? 44 : own.length ? 38 : 6);
  if (tab && tab.el.hidden !== !visible.includes(null) && guiOn()) {
    tab.el.hidden = !visible.includes(null);
    if (!tab.el.hidden) refit(tab);
  } else if (tab && group && visible.includes(null) && (outgrown(tab) || tab.sent === null)) refit(tab);
  for (const s of visible) {
    if (!s) continue;
    s.fit.fit();
    const size = `${s.term.cols}x${s.term.rows}`;
    if (!s.id || s.sent === size) continue;
    s.sent = size;
    callOn(tab.machine, { cmd: "resize_pty", tab: s.id, cols: s.term.cols, rows: s.term.rows }).catch(() => {
      if (s.sent === size) s.sent = undefined;
    });
  }
  setPressed(document.getElementById("toggle-terminal"), !!open);
  drawerTabs.hidden = !own.length && phone;
  const html = drawerTabs.hidden ? "" : `<button type="button" data-shell=""${shown ? "" : " aria-pressed=\"true\""}>${icon(accountIcon(tab && accountOf(tab.machine, tab.view.account)))}<span>${tab ? agentOf(tab) : "Claude"}</span></button>${own.map((s, i) => `<span class="shell-tab"><button type="button" data-shell="${i}"${s === shown ? " aria-pressed=\"true\"" : ""}>${icon("terminal")}<span class="dot"></span><span>${esc(s.name)}</span></button><button type="button" class="close" data-close-shell="${i}" aria-label="Close ${esc(s.name)}" title="Close ${esc(s.name)}">${icon("x")}</button></span>`).join("")}
    <button type="button" class="act new" data-drawer-act="new" aria-label="New terminal" title="New terminal">${icon("plus")}</button><span class="spacer"></span>
    <button type="button" class="act" data-drawer-act="split" title="Split the terminal">Split</button><button type="button" class="act hide" data-drawer-act="hide" aria-label="Hide terminal" title="Hide terminal (⌘J)">${icon("x")}</button>`;
  setHtml(drawerTabs, html);
}
/** Whether the thread's terminal no longer fits its place on this screen. Every render of the
 * drawer asks, so a tab list that reports another device's size for the pty sends it none back:
 * two devices would resize each other without end. */
function outgrown(tab) {
  if (!tab.term.element) return true;
  const dims = tab.fit.proposeDimensions();
  return dims?.cols !== tab.term.cols || dims?.rows !== tab.term.rows;
}
/** T3 Code's split terminals: a group's terminals share the drawer side by side, or stacked when `vertical`. */
function layoutSplit(all, members, vertical, top) {
  for (const el of all) {
    for (const side of ["top", "bottom", "left", "right"]) el.style[side] = "";
    el.classList.remove("split-next", "vertical");
  }
  if (!members || members.length < 2) return;
  const n = members.length;
  members.forEach((el, i) => {
    const [start, end, a, b] = vertical ? ["top", "bottom", top, 4] : ["left", "right", 8, 4];
    el.style[start] = `calc(${a}px + (100% - ${a + b}px) * ${i} / ${n})`;
    el.style[end] = `calc(${b}px + (100% - ${a + b}px) * ${n - 1 - i} / ${n})`;
    el.classList.toggle("split-next", i > 0);
    el.classList.toggle("vertical", !!vertical);
  });
}
drawerTabs.addEventListener("click", (e) => {
  const tab = active;
  const own = scriptShells.filter((s) => s.tab === tab);
  const close = e.target.closest("[data-close-shell]");
  if (close) return closeShell(own[close.dataset.closeShell]);
  const act = e.target.closest("[data-drawer-act]")?.dataset.drawerAct;
  if (act === "hide") return toggleDrawer(false);
  if (act === "new") return runScript(tab, nextTerminal(tab)).then((shell) => shell?.term.focus());
  if (act === "split") {
    // A split goes beside the terminal the drawer shows, as ⌘D does beside the focused one.
    (threadOf(tab).drawerShell?.term ?? tab.term).focus();
    return splitDrawerTerminal(false);
  }
  const pick = e.target.closest("[data-shell]");
  if (pick) showDrawerView(tab, pick.dataset.shell === "" ? null : own[pick.dataset.shell]);
});

/** T3 Code runs a project's setup script in a worktree as it is made for a thread; one that must
 * finish first holds Send, as T3 holds the agent. */
async function runSetupScripts(tab) {
  const setup = projectScripts(tab).scripts.find((s) => s.runOnWorktreeCreate);
  if (!setup) return;
  // The shell echoes what it is given, so the mark it prints when done is spelled differently there.
  const shell = await runScript(tab, { ...setup, command: setup.async === false ? `${setup.command}; printf 'pinned%sdone\\n' -setup-` : setup.command });
  if (setup.async !== false || !shell) return;
  const t = threadOf(tab);
  t.preparing = true;
  renderComposer(tab);
  await new Promise((resolve) => {
    const seen = shell.term.onWriteParsed(() => {
      const buffer = shell.term.buffer.active;
      for (let y = 0; y < buffer.length; y++) if (buffer.getLine(y)?.translateToString(true).trim() === "pinned-setup-done") return (seen.dispose(), resolve());
    });
    shell.done.then(resolve);
  });
  t.preparing = false;
  if (tab === active) renderComposer(tab);
}
// T3 Code runs a project's settle script in a thread's worktree when the thread settles.
const settledSeen = new Set();
let settleWatching = false;
setInterval(() => {
  if (!guiOn()) return;
  for (const tab of tabs) {
    const key = threadKey(tab);
    const now = !!sideMarks.settled[key];
    if (settleWatching && now && !settledSeen.has(key) && threadOf(tab).workspace?.worktree) {
      const script = projectScripts(tab).scripts?.find((s) => s.runOnSettle);
      if (script) runScript(tab, script, tab.view.cwd);
    }
    if (now) settledSeen.add(key);
    else settledSeen.delete(key);
  }
  settleWatching = true;
}, 1000);

/** The header's Open button shows the chosen editor's own icon, and its menu each editor's, as
 * T3 Code's picker does. */
// gui-panel.js, which owns the Open button and its menu, runs after this file.
addEventListener("DOMContentLoaded", () => {
const openInMain = openIn.querySelector(".main");
new MutationObserver(() => {
  const id = openInMain.dataset.editor;
  if (!id || openInMain.dataset.icon === id) return;
  openInMain.dataset.icon = id;
  openInMain.querySelector("svg")?.remove();
  openInMain.insertAdjacentHTML("afterbegin", editorIcon(id) || icon("square-arrow-out-up-right"));
}).observe(openInMain, { attributes: true, attributeFilter: ["data-editor"] });
new MutationObserver(() => {
  if (panelMenu.hidden || menuAnchor !== openIn.querySelector(".pick") || panelMenu.dataset.editors === "true") return;
  panelMenu.dataset.editors = "true";
  const list = active ? editorsOn(active.machine) : [];
  for (const b of panelMenu.querySelectorAll("button[data-i]")) {
    const editor = list.find((e) => e.name === b.querySelector(".label")?.textContent);
    if (editor) b.querySelector(":scope > svg, :scope > .i")?.replaceWith(Object.assign(document.createElement("span"), { className: "editor-mark", innerHTML: editorIcon(editor.id) }));
  }
}).observe(panelMenu, { childList: true, attributes: true, attributeFilter: ["hidden"] });
new MutationObserver(() => panelMenu.hidden && delete panelMenu.dataset.editors).observe(panelMenu, { attributes: true, attributeFilter: ["hidden"] });
});

/** T3 Code's thread details (⌘⇧B): the thread's workspace, editor and project actions, then its
 * branch, Git action and pull requests, in a card under the header. */
const detailsButton = document.getElementById("toggle-details");
detailsButton.innerHTML = icon("square-menu");
const detailsCard = Object.assign(document.createElement("aside"), { id: "details-card", ariaLabel: "Thread details", hidden: true });
document.getElementById("chat").append(detailsCard);
function toggleDetails(open = detailsCard.hidden) {
  detailsCard.hidden = !open || !active;
  detailsButton.setAttribute("aria-pressed", !detailsCard.hidden);
  if (!detailsCard.hidden) renderDetails(active);
}
detailsButton.onclick = () => toggleDetails();
onGuiKey("b", () => toggleDetails(), { shift: true });
window.addEventListener("mousedown", (e) => !detailsCard.hidden && !e.target.closest("#details-card, #toggle-details, #head-more, #header-menu, #composer-menu, #panel-menu, #composer-dialog") && toggleDetails(false), true);
window.addEventListener("keydown", (e) => e.key === "Escape" && !detailsCard.hidden && headerMenu.hidden && composerSheet.hidden && (toggleDetails(false), e.stopPropagation()), true);
/** Session telemetry moved out of the chat header into Thread details: duration, cost, turns,
 * tokens and context usage, all one click away via ⇧⌘B without crowding the thread title. */
function detailsSessionHtml(tab) {
  const stats = typeof headStatsLabel === "function" ? headStatsLabel(tab) : "";
  const counts = typeof headCountsLabel === "function" ? headCountsLabel(tab) : "";
  const ctx = typeof contextOf === "function" ? contextOf(tab) : null;
  const line = (detail, glyph, label, dim = "") => `<div class="row static" data-detail="${detail}">${glyph}<span class="label">${esc(label)}</span>${dim ? `<span class="dim">${esc(dim)}</span>` : ""}</div>`;
  const rows = [
    stats ? line("stats", icon("clock"), stats, tab.view.work ? `${nWorkers(tab.view.work.workers)} incl.` : "") : "",
    counts ? line("counts", icon("hash"), counts) : "",
    ctx ? line("context", icon("gauge"), `Context ${formatPercent(ctx.percent)}`, `${formatTokens(ctx.tokens)} / ${formatTokens(ctx.max)}`) : "",
  ].filter(Boolean);
  return rows.length ? `<section aria-label="Session">${rows.join("")}</section>` : "";
}
/** Where the thread runs, which the sidebar row's hover card says with a mouse and this says on any
 * screen: its machine, an Upstash Box's age and cost, and its account with the provider behind it. */
function detailsRunsOnHtml(tab) {
  const account = tab.view.account ?? DEFAULT_ACCOUNT;
  const named = accountOf(tab.machine, account);
  const provider = named?.auth === "opencode-go" ? PROVIDERS["opencode-go"] : PROVIDERS[named?.provider] ?? PROVIDERS.claude;
  const box = tab.machine !== LOCAL && isBoxMachine(tab.machine) ? boxInfo.get(tab.machine) ?? null : null;
  const budget = box?.budget_usd != null ? ` of $${box.budget_usd.toFixed(2)}` : "";
  const boxText = box ? `${boxAgeText(box.age_secs)} online · $${boxSpent(box).toFixed(2)}${budget}` : tab.machine !== LOCAL && boxDown.has(tab.machine) ? "Box cost unavailable" : "";
  const line = (detail, glyph, label, dim = "") => `<div class="row static" data-detail="${detail}">${glyph}<span class="label">${esc(label)}</span>${dim ? `<span class="dim">${esc(dim)}</span>` : ""}</div>`;
  return `<section aria-label="Runs on">
      ${line("machine", icon("monitor"), machineName(tab.machine))}
      ${boxText ? line("box", icon("server"), boxText) : ""}
      ${line("account", icon(accountIcon(named)), accountName(tab.machine, account), provider)}
    </section>`;
}

function renderDetails(tab) {
  if (detailsCard.hidden || !tab) return;
  const t = threadOf(tab);
  const ws = t.workspace;
  const open = workspaceOpen(tab);
  const where = workspaceLabel(tab, open);
  const editor = editorFor(tab.machine);
  const known = ws && projectScripts(tab);
  const primary = known && primaryScript(known.scripts);
  const quick = quickAction(t.git, ws, !!prOf(tab));
  const prs = [...new Map(t.items.filter((i) => i.kind === "pr").map((p) => [p.url, p])).values()];
  const row = (attrs, inner, chevron = false) => `<button type="button" class="row${/ class="more"/.test(attrs) ? " more" : ""}"${attrs.replace(' class="more"', "")}>${inner}${chevron ? icon("chevron-down", "chev") : ""}</button>`;
  const split = (main, more) => `<div class="split-row">${main}<span class="seam"></span>${more}</div>`;
  const html = `${detailsSessionHtml(tab)}${detailsRunsOnHtml(tab)}<section aria-label="Workspace">
      ${row(` data-act="workspace"${open ? "" : " disabled"} title="${esc(tab.view.cwd)}"`, `${icon(tab.machine !== LOCAL ? "monitor" : where.icon)}<span class="label">${esc(tab.machine !== LOCAL ? `${machineName(tab.machine)} · ${where.label}` : where.label)}</span>`, open)}
      ${editor ? split(row(` data-act="open-in"`, `<span class="editor-mark">${editorIcon(editor.id) || icon("square-arrow-out-up-right")}</span><span class="label">Open in ${esc(editor.name)}</span>`), row(` data-act="editors" class="more" aria-label="Choose the editor"`, icon("chevron-down"))) : ""}
      ${known && !known.loading ? primary ? split(row(` data-act="run" title="Run ${esc(primary.name)}"`, `${scriptIcon(primary.icon)}<span class="label">${esc(primary.name)}</span>`), row(` data-act="scripts" class="more" aria-label="Script actions"`, icon("chevron-down")))
        : known.scripts.length || importable(known).length ? row(` data-act="scripts" aria-label="Project actions"`, `${icon("wrench")}<span class="label">Actions</span>`, true)
        : row(` data-act="add-script"`, `${icon("plus")}<span class="label">Add project script</span>`) : ""}
    </section>
    ${ws?.repo || ws ? `<section aria-label="Version Control">
      ${ws.branch ? row(` data-act="branch"`, `${icon("git-branch")}<span class="label branch">${middle(ws.branch, 28)}</span>`, true) : ""}
      ${split(row(` data-act="git"${quick.disabled || gitRun ? " disabled" : ""} title="${esc(quick.hint ?? quick.label)}"`, `${icon(gitRun ? "loader-circle" : GIT_ICONS[quick.action] ?? "git-commit", gitRun ? "spin" : "")}<span class="label">${esc(gitRun?.tab === tab ? gitRun.status : quick.label)}</span>`), ws.repo ? row(` data-act="git-menu" class="more" aria-label="Git actions"`, icon("chevron-down")) : "")}
      ${prs.map((p) => row(` data-act="pr" data-url="${esc(p.url)}"`, `${icon("git-pull-request")}<span class="label">#${p.number}</span><span class="dim">${esc(p.repo)}</span>`)).join("")}
    </section>` : ""}`;
  // Each editor icon numbers its own ids, so the card compares what it shows without them.
  const key = html.replace(/ed\d+-/g, "");
  if (detailsCard.dataset.html !== key) {
    detailsCard.dataset.html = key;
    detailsCard.innerHTML = html;
  }
}
detailsCard.addEventListener("click", (e) => {
  const tab = active;
  const b = e.target.closest("[data-act]");
  if (!tab || !b || b.disabled) return;
  const act = b.dataset.act;
  if (act === "workspace") openWorkspace(document.querySelector("#composer-footer button.where") ?? b);
  else if (act === "open-in") openInEditor();
  else if (act === "editors") openHeaderMenu(b, editorsOn(tab.machine).map((ed) => ({ html: `<span class="editor-mark">${editorIcon(ed.id)}</span><span class="label">${esc(ed.name)}</span>${ed.id === editorFor(tab.machine)?.id ? icon("check", "end") : ""}`, run: () => (save(`gui-editor:${tab.machine}`, ed.id), renderOpenIn(tab), renderDetails(tab)) })), "editors");
  else if (act === "run") runScript(tab, primaryScript(projectScripts(tab).scripts));
  else if (act === "scripts") openHeaderMenu(b, scriptEntries(tab), "scripts");
  else if (act === "add-script") openScriptEditor(tab);
  else if (act === "branch") document.querySelector("#composer-footer .branch")?.click();
  else if (act === "git") gitAction.querySelector(".main").click();
  else if (act === "git-menu") openHeaderMenu(b, gitMenuEntries(tab), "git");
  else if (act === "pr") openPr(tab, b.dataset.url);
});

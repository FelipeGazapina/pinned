const threadList = document.getElementById("thread-list");
const threadView = document.getElementById("thread");
const composer = document.getElementById("composer");
const prompt = document.getElementById("prompt");
const approval = document.getElementById("approval");
const panelBody = document.getElementById("panel-body");

const guiOn = () => document.body.dataset.mode === "gui";
const POLL_MS = 1200;
const THREAD_READ_GAP_MS = 100;
/** The items a thread opens on, its newest, and each page read back before them as the reader
 * scrolls up: a few screens of turns, so a long conversation opens without reading all of it. */
const THREAD_PAGE = 300;
const narrow = (px) => matchMedia(`(max-width: ${px}px)`).matches;

const threads = new Map();
const threadOf = (tab) => {
  if (!threads.has(tab.key)) threads.set(tab.key, { machine: tab.machine, session: null, next: 0, items: [], loaded: false, workspace: null, history: null, open: new Set() });
  return threads.get(tab.key);
};

/** What the page saves about a thread goes under its claude session once the machine reports one,
 * since tab ids start over when the app does. */
const threadKey = (tab) => (tab.view.session ? `session:${tab.view.session}` : tab.key);
const rekeys = [];
const onRekey = (move) => rekeys.push(move);
/** A tab's session changed, so what was saved under its old key moves to the new one. */
const rekeyThread = (from, to) => rekeys.forEach((move) => move(from, to));
/** Saved entries of a past run under a tab id would land on whichever thread gets that id next. */
const sessionsOnly = (saved) => Object.fromEntries(Object.entries(saved ?? {}).filter(([k]) => k.startsWith("session:")));

let seenAt = {};
try {
  seenAt = sessionsOnly(JSON.parse(load("gui-seen")));
} catch {}
onRekey((from, to) => {
  if (!(from in seenAt)) return;
  seenAt[to] = seenAt[from];
  delete seenAt[from];
  storeMarks("gui-seen");
});

const ui = {
  get panel() {
    return shownSurface(active)?.kind;
  },
  get panelOpen() {
    return panelOf(active).open;
  },
  sidebarOpen: !narrow(768),
  drawer: false,
  search: "",
  project: load("gui-project") ?? "",
  settledOpen: load("gui-settled-open") === "true",
  diffScope: "turn",
  diffTurn: null,
  diffView: load("gui-diff-view") === "split" ? "split" : "unified",
  diffWrap: load("gui-diff-wrap") !== "false",
  diffHideSpace: load("gui-diff-whitespace") !== "false",
  diffTree: load("gui-diff-tree") === "true",
  collapsed: new Set(),
  seenFiles: new Set(),
  treeClosed: new Set(),
  commentAt: null,
};

function setMode(mode) {
  document.body.dataset.mode = mode;
  save("mode", mode);
  if (mode === "terminal") {
    if (active) refit(active);
  } else {
    renderGui();
    readFollowedThreads();
  }
  focusInput();
  if (TAURI) fitWindowTo(mode).catch(console.warn);
}

async function fitWindowTo(mode) {
  const size = (await win.innerSize()).toLogical(await win.scaleFactor());
  let sizes = {};
  try {
    sizes = JSON.parse(load("view-sizes")) ?? {};
  } catch {}
  sizes[mode === "gui" ? "terminal" : "gui"] = { width: size.width, height: size.height };
  const want = sizes[mode] ?? (mode === "gui" ? { width: Math.max(size.width, 1180), height: Math.max(size.height, 760) } : size);
  const fit = { width: Math.min(want.width, screen.availWidth - 40), height: Math.min(want.height, screen.availHeight - 40) };
  sizes[mode] = fit;
  save("view-sizes", JSON.stringify(sizes));
  if (Math.round(fit.width) !== Math.round(size.width) || Math.round(fit.height) !== Math.round(size.height)) await win.setSize(new TAURI.dpi.LogicalSize(fit.width, fit.height));
}

const ago = (unix) => {
  if (!unix) return "";
  const s = Math.max(0, Date.now() / 1000 - unix);
  if (s < 60) return "now";
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h`;
  return `${Math.floor(s / 86400)}d`;
};
/** The global orchestrator's folder is not a project: its tab shows the orchestrator's own name (global-chat.js), not the folder's. */
const projectName = (tab) => (typeof isGlobalTab === "function" && isGlobalTab(tab) ? globalSettings.name : threadOf(tab).workspace?.scratch ? "No project" : (threadOf(tab).workspace?.project ?? tab.view.cwd).split(/[\\/]/).filter(Boolean).pop() || "/");
/** A thread holding only its newest pages has its first prompt from the machine. */
const firstPrompt = (tab) => ((threadOf(tab).start > 0 && threadOf(tab).opening) || threadOf(tab).items.find((i) => i.kind === "user")?.text)?.split("\n")[0];
const threadTitle = (tab) => sideMarks.titles[threadKey(tab)] || tab.view.title || firstPrompt(tab) || "New thread";
/** `text` as a head that CSS truncates and its last 8 characters, once it is longer than `over`. */
/** Puts `html` in `el` unless it is already there. A redraw that rewrites a control swaps the node a press
 * landed on, and WebKit then drops the click, so controls that redraw on every render draw through this. */
const drawnHtml = new WeakMap();
function setHtml(el, html) {
  if (drawnHtml.get(el) === html && el.isConnected) return;
  drawnHtml.set(el, html);
  el.innerHTML = html;
}
const middle = (text, over = 14) => (text.length > over ? `<span class="head">${esc(text.slice(0, -8))}</span><span class="tail">${esc(text.slice(-8))}</span>` : `<span class="head">${esc(text)}</span>`);
const prOf = (tab) => threadOf(tab).items.findLast((i) => i.kind === "pr");
/** claude's hooks report no answer to a permission menu, so a permission notice with no menu on
 * screen means the turn went on. It sends "waiting for your input" a while after a turn ends. */
function hookPhase(tab) {
  if (tab.menu) return "asking";
  const status = statusOf(tab);
  const message = tab.view.message ?? "";
  if (status !== "needs-input") return status;
  if (/permission/i.test(message)) return "working";
  return /waiting for your input/i.test(message) ? "done" : "input";
}
/** Agents and worker threads outlive the turn that started them, so the thread is in progress while one runs. */
function phaseOf(tab) {
  const phase = hookPhase(tab);
  return ["done", "idle"].includes(phase) && busyUnder(tab) ? "delegating" : phase;
}
const turnLive = (tab) => ["working", "asking", "input"].includes(phaseOf(tab));
const unseenDone = (tab) => phaseOf(tab) === "done" && tab !== active && lastActivity(tab) > (seenAt[threadKey(tab)] ?? 0);

const drawnOf = (t) => JSON.stringify([t.session, t.loaded, t.unsupported, t.error, t.items.length, t.todos, t.context, t.branch, t.agentsKey, t.pending?.map((p) => p.id), t.room?.status, t.room?.seats]);

/** A prompt's text with its whitespace collapsed, so a message claude joined or re-wrapped still matches. */
const squashed = (text) => String(text ?? "").replace(/\s+/g, " ").trim();

/** Drops the prompts shown as sent but not yet in the transcript once a new user or steer item holds
 * their text. claude may join queued prompts into one item, so "holds" is "contains". */
function settlePending(t, items) {
  if (!t.pending?.length) return;
  const said = items.filter((i) => i.kind === "user" || i.kind === "steer").map((i) => squashed(i.text));
  if (!said.length) return;
  const gone = t.pending.filter((p) => said.some((text) => text.includes(squashed(p.text))));
  if (!gone.length) return;
  t.pending = t.pending.filter((p) => !gone.includes(p));
  clearQueuedNote(gone.map((p) => p.id));
}

async function fetchThread(tab) {
  const t = threadOf(tab);
  if (t.fetching) {
    t.again = true;
    return;
  }
  t.fetching = true;
  try {
    do {
      const wait = (t.readAt ?? -Infinity) + THREAD_READ_GAP_MS - performance.now();
      if (wait > 0) await new Promise((resolve) => setTimeout(resolve, wait));
      t.again = false;
      t.readAt = performance.now();
      const before = drawnOf(t);
      const from = t.next;
      // A thread opens on its newest page, read back from the end; then it reads on from there.
      const ask = (from) => ({ cmd: "thread", tab: tab.view.id, from, ...(from ? {} : { limit: THREAD_PAGE }) });
      let page = await readOn(tab, ask(from));
      // The thread started over while this read was out: what came back follows a place it left.
      if (t.next !== from) {
        t.again = true;
        continue;
      }
      t.error = null;
      if (!page.session && t.session) return;
      if (page.reset) Object.assign(t, { items: [], todos: null, branch: null, context: null, room: null, resets: (t.resets ?? 0) + 1 });
      if (page.session !== t.session) {
        const restart = t.next > 0;
        Object.assign(t, { session: page.session, items: [], next: 0, history: null, todos: null, branch: null, context: null, room: null });
        if (restart) page = await readOn(tab, ask(0));
      }
      // Where the items held start, for the page before them. A machine on an older pinned sends them all.
      if (!t.next || page.reset) Object.assign(t, { start: t.next ? 0 : page.start ?? 0, opening: page.opening ?? null, olderError: null });
      t.unsupported = false;
      const grew = page.items.length > 0 || !t.loaded;
      if (page.items.some((i) => i.kind === "model")) t.picked = null;
      if (page.context) t.context = page.context;
      if (page.todos) t.todos = page.todos;
      if (page.branch) t.branch = page.branch;
      t.items.push(...page.items);
      if (typeof takeRoom === "function") takeRoom(t, page.room);
      settlePending(t, page.items);
      t.next = page.next;
      t.loaded = true;
      takeAgents(t, page.agents);
      if ((page.reset || drawnOf(t) !== before) && guiOn()) {
        if (tab === active) markThreadSeen(tab);
        if (typeof scheduleGuiDraw === "function") {
          scheduleGuiDraw({ sidebar: true, thread: tab === active });
        } else {
          if (tab === active) {
            if (terminalOnly(tab)) renderTerminalOnly();
            else renderThread();
          }
          renderSidebar();
        }
      }
      if (grew && t.session && !t.history && tab === active) fetchHistory(tab);
    } while (t.again);
  } catch (e) {
    t.unsupported = /unknown variant|can't answer/.test(String(e));
    t.loaded = t.unsupported;
    t.error = String(e);
    if (tab === active && guiOn()) {
      if (terminalOnly(tab)) renderTerminalOnly();
      else if (t.unsupported) renderUnsupported();
      else renderThread();
    }
  } finally {
    t.fetching = false;
    if (tab !== active && !followed(tab)) lightenThreads();
  }
}

/** At most this many thread and workspace reads go to one machine at once. The app opening on many
 * tabs asks for all of them; the rest wait their turn, the shown tab's first. A read asked again
 * while the same one waits is that one. While the same one is out, it goes once more after it:
 * what it asks may have changed since it left. A read out this long gives its place up, so reads
 * that never answer do not hold the rest back; it is still answered when its answer comes. */
const READS_AT_ONCE = 4;
const READ_HOLD_MS = 10_000;
const readQueues = new Map();

function readOn(tab, call) {
  const queue = readQueues.get(tab.machine) ?? readQueues.set(tab.machine, { out: new Set(), waiting: [] }).get(tab.machine);
  const key = JSON.stringify(call);
  const same = queue.waiting.find((read) => read.key === key);
  if (same) return same.answer;
  const read = { tab, call, key };
  read.answer = new Promise((resolve, reject) => Object.assign(read, { resolve, reject }));
  queue.waiting.push(read);
  sendReads(tab.machine, queue);
  return read.answer;
}

function sendReads(machine, queue) {
  while (queue.out.size < READS_AT_ONCE) {
    const ready = queue.waiting.filter((read) => !queue.out.has(read.key));
    const read = ready.find((r) => r.tab === active) ?? ready[0];
    if (!read) break;
    queue.waiting.splice(queue.waiting.indexOf(read), 1);
    queue.out.add(read.key);
    let holding = true;
    const free = () => {
      if (!holding) return;
      holding = false;
      queue.out.delete(read.key);
      sendReads(machine, queue);
    };
    const holdEnds = setTimeout(free, READ_HOLD_MS);
    const settle = (answer) => (value) => {
      clearTimeout(holdEnds);
      answer(value);
      free();
    };
    callOn(machine, read.call).then(settle(read.resolve), settle(read.reject));
  }
  if (!queue.out.size && !queue.waiting.length) readQueues.delete(machine);
}

/** Threads that keep their whole transcript after they leave the screen, so going back to one is
 * instant: the few shown last, while together they hold no more than this much of transcript. */
const WHOLE_THREADS = 6;
const WHOLE_BYTES = 16 << 20;
/** WebKit keeps the memory a dropped transcript held, where Chromium gives it back. There a
 * thread never shown keeps its first read: dropping it frees nothing, and showing the thread
 * would read it a second time, which leaves more behind. */
const KEEPS_FREED_MEMORY = /AppleWebKit/.test(navigator.userAgent) && !/Chrom(e|ium)\//.test(navigator.userAgent);
let shownClock = 0;
let lastShown = null;
/** What is still asked of a thread off screen: the sidebar's titles, pull requests, dates and
 * search, and the composer's model. Tool calls, their results, reasoning and pictures are four
 * fifths of a transcript, and only the thread view draws them. */
const KEPT_OFF_SCREEN = new Set(["user", "steer", "text", "error", "note", "pr", "model", "compaction", "fork"]);
/** Drops the rest from every thread off screen that is not among those and has no turn or agent
 * running. A thread never shown is one of them once its first read gave the sidebar its lines,
 * where that frees memory. */
function lightenThreads() {
  const shown = tabs.filter((tab) => threadOf(tab).shownAt && !threadOf(tab).light).sort((a, b) => threadOf(b).shownAt - threadOf(a).shownAt).slice(0, WHOLE_THREADS);
  let bytes = 0;
  const whole = shown.filter((tab, i) => (bytes += threadOf(tab).next - (threadOf(tab).start ?? 0)) <= WHOLE_BYTES || i === 0);
  for (const tab of tabs) {
    const t = threadOf(tab);
    if (t.light || !t.loaded || t.fetching || followed(tab) || whole.includes(tab) || (KEEPS_FREED_MEMORY && !t.shownAt)) continue;
    t.items = t.items.filter((item) => KEPT_OFF_SCREEN.has(item.kind)).map((item) => (item.pictures ? { ...item, pictures: [] } : item));
    // The turns built for the thread view hold every item they were built from.
    Object.assign(t, { light: true, history: null, gitDiff: null, turnCache: null });
  }
}

function onThreadEvent(machine, event) {
  const tab = tabByKey(keyOf(machine, event.tab));
  if (tab && followed(tab) && guiOn() && !document.hidden && document.body?.dataset?.page !== "settings") fetchThread(tab);
}

/** Reads the page before the oldest items the thread holds and puts it in front of them, since the
 * reader scrolled up to it. Its turns show at once, above the ones on screen. */
function fetchOlder(tab) {
  const t = threadOf(tab);
  if (t.olderRead) return t.olderRead;
  if (!(t.start > 0) || !t.loaded || t.light) return Promise.resolve();
  const [session, before] = [t.session, t.start];
  Object.assign(t, { fetchingOlder: true, olderError: null });
  t.olderRead = (async () => {
    try {
      const page = await callOn(tab.machine, { cmd: "thread", tab: tab.view.id, from: 0, limit: THREAD_PAGE, before });
      if (t.session !== session || t.start !== before || page.start == null) return;
      // The transcript was replaced: the thread is read again from its newest page.
      if (page.reset) return Object.assign(t, { items: [], next: 0, loaded: false, start: 0 });
      const held = turnsFor(t).length;
      Object.assign(t, { items: [...page.items, ...t.items], start: page.start, readBack: true });
      if (typeof takeRoom === "function") takeRoom(t, page.room, true);
      t.limit = (t.limit ?? TURNS_SHOWN) + turnsFor(t).length - held;
    } catch (e) {
      t.olderError = String(e);
    } finally {
      Object.assign(t, { fetchingOlder: false, olderRead: null });
      if (tab === active && guiOn()) {
        if (!t.loaded) fetchThread(tab);
        renderThread();
      }
    }
  })();
  // Drawn once the read is out, so the draw finds it and asks for no second one.
  if (tab === active && guiOn()) renderThread();
  return t.olderRead;
}

/** Reads pages back until `found()` holds or the thread's start is read: a link to an old message,
 * or a search through the whole thread. */
async function olderUntil(tab, found) {
  const t = threadOf(tab);
  while (!found() && t.start > 0) {
    const before = t.start;
    await fetchOlder(tab);
    if (t.start === before) return;
  }
}

async function fetchWorkspace(tab) {
  const t = threadOf(tab);
  const cwd = tab.view.cwd;
  if (t.workspaceFor === cwd) return;
  t.workspaceFor = cwd;
  const workspace = await readOn(tab, { cmd: "workspace", tab: tab.view.id }).catch(() => null);
  // A tab opened on a remote machine starts in its home folder and moves; the older answer loses.
  if (t.workspaceFor !== cwd) return;
  t.workspace = workspace;
  if (!t.workspace) t.workspaceFor = null;
  if (!guiOn()) return;
  if (typeof scheduleGuiDraw === "function") scheduleGuiDraw({ sidebar: true, thread: tab === active });
  else {
    renderSidebar();
    if (tab === active) renderThread();
  }
  if (tab === active && !t.history) fetchHistory(tab);
}

async function fetchHistory(tab) {
  const t = threadOf(tab);
  if (!t.session || !t.workspace || t.fetchingHistory) return;
  t.fetchingHistory = true;
  const session = t.session;
  const turns = await callOn(tab.machine, { cmd: "project_history", path: t.workspace.project, session }).catch(() => null);
  t.fetchingHistory = false;
  if (t.session !== session || !turns) return;
  t.history = turns.reverse();
  if (tab === active && guiOn()) {
    renderThread();
    if (ui.panelOpen && ui.panel === "diff") renderPanel();
  }
}

const statusBeforeRender = new Map();

/** Every render reads every tab's screen, so a screen the reader trips on reads as nothing, logged
 * once per tab, and never stops the other tabs from drawing. */
const screenTrips = new WeakSet();
function screenRead(tab, read) {
  try {
    return read(tab);
  } catch (e) {
    if (!screenTrips.has(tab)) console.warn(`Couldn't read ${tab.key}'s screen`, e);
    screenTrips.add(tab);
    return null;
  }
}

let pendingGui = null;
let pendingGuiRaf = 0;

function clearPendingGuiDraw() {
  if (pendingGuiRaf && typeof cancelAnimationFrame === "function") cancelAnimationFrame(pendingGuiRaf);
  pendingGuiRaf = 0;
  pendingGui = null;
}

function scheduleGuiDraw({ sidebar = false, thread = false, composer = false } = {}) {
  if (typeof requestAnimationFrame !== "function") {
    if (sidebar) renderSidebar({ repaintThread: !thread });
    if (thread && active) {
      if (terminalOnly(active)) renderTerminalOnly();
      else if (threadOf(active).unsupported) renderUnsupported();
      else renderThread();
    }
    if (composer && active) renderComposer(active);
    return;
  }
  if (!pendingGui) {
    pendingGui = { sidebar: false, thread: false, composer: false };
    pendingGuiRaf = requestAnimationFrame(() => {
      const draw = pendingGui;
      pendingGuiRaf = 0;
      pendingGui = null;
      if (!draw || !guiOn()) return;
      if (draw.sidebar) renderSidebar({ repaintThread: !draw.thread });
      if (draw.thread && active) {
        if (terminalOnly(active)) renderTerminalOnly();
        else if (threadOf(active).unsupported) renderUnsupported();
        else renderThread();
      }
      if (draw.composer && active) renderComposer(active);
    });
  }
  pendingGui.sidebar ||= sidebar;
  pendingGui.thread ||= thread;
  pendingGui.composer ||= composer;
}

function renderGui() {
  for (const tab of tabs) {
    const finished = statusBeforeRender.get(tab.key) === "working" && statusOf(tab) !== "working";
    statusBeforeRender.set(tab.key, statusOf(tab));
    // The turn's last lines are in the transcript by now; read them before its changes, which attach to the newest turn.
    if (finished) {
      Object.assign(threadOf(tab), { history: null, workspaceFor: null, gitDiff: null });
      fetchThread(tab);
    }
  }
  for (const key of statusBeforeRender.keys()) if (!tabByKey(key)) statusBeforeRender.delete(key);
  if (!guiOn()) return;
  document.body.dataset.sidebar = ui.sidebarOpen ? "open" : "closed";
  // The shown tab asks first, so its reads are not queued behind every other tab's.
  for (const tab of active ? [active, ...tabs.filter((other) => other !== active)] : tabs) {
    let t = threadOf(tab);
    // A thread kept while its machine was offline comes back to a new tab, whose terminal is
    // watched anew. It is read again only if the tab came back on another conversation, or on one
    // that went on meanwhile.
    if (t.away) {
      const same = t.tabView?.session === tab.view.session && t.tabView?.last_message_at === tab.view.last_message_at;
      if (same) t.watching = false;
      else {
        threads.delete(tab.key);
        t = threadOf(tab);
      }
    }
    Object.assign(t, { away: false, tabView: tab.view });
    if (!t.watching) {
      t.watching = true;
      watchMenu(tab);
    }
    tab.menu = tab.answering ? null : screenRead(tab, terminalMenu);
    if (terminalOnly(tab)) {
      if (tab.view.program !== "sign-in" && !threadOf(tab).loaded) fetchThread(tab);
      continue;
    }
    tab.dialog = tab.menu || tab.answering ? null : screenRead(tab, terminalDialog);
    // What a thread dropped while it was off screen is read again from its start.
    if (tab === active && t.light) Object.assign(t, { items: [], next: 0, loaded: false, light: false });
    if (!t.loaded) fetchThread(tab);
    fetchWorkspace(tab);
    if (tab === active && !t.history) fetchHistory(tab);
  }
  // A machine gone offline takes its tabs away. Their threads wait for the first list of its tabs
  // after it is back, which comes after it shows online, so its return does not read them all again.
  for (const [key, t] of threads) {
    if (tabByKey(key)) continue;
    if (machines.get(t.machine)?.listed === false) t.away = true;
    else threads.delete(key);
  }
  if (active !== lastShown) {
    lastShown = active;
    if (active) threadOf(active).shownAt = ++shownClock;
    lightenThreads();
    // What was drawn for the thread that left is not drawn again, and was most of what these held.
    rendered.clear();
    highlighted.clear();
  }
  markThreadSeen(active);
  noteVisit();
  clearPendingGuiDraw();
  renderSidebar({ repaintThread: false });
  const only = !!active && terminalOnly(active);
  document.getElementById("chat").dataset.terminalOnly = only;
  if (only) renderTerminalOnly();
  else if (active && threadOf(active).unsupported) renderUnsupported();
  else renderThread();
  renderPanel();
  publishThreadWatch();
}

const followed = (tab) =>
  !(terminalOnly(tab) && tab.view.program === "sign-in") && (tab === active || turnLive(tab) || phaseOf(tab) === "delegating" || terminalOnly(tab));
const threadsVisible = () => guiOn() && !document.hidden && document.body?.dataset?.page !== "settings";

const sentWatch = new Map();
let watchGeneration = 0;

function publishThreadWatch() {
  const wanted = new Map();
  if (threadsVisible()) {
    for (const tab of tabs) if (followed(tab)) wanted.set(tab.machine, [...(wanted.get(tab.machine) ?? []), tab.view.id]);
  }
  for (const machine of sentWatch.keys()) if (!machines.has(machine)) sentWatch.delete(machine);
  const generation = watchGeneration;
  for (const machine of new Set([...sentWatch.keys(), ...wanted.keys()])) {
    const ids = wanted.get(machine) ?? [];
    const key = [...ids].sort().join(",");
    const before = sentWatch.get(machine);
    if ((before ?? "") === key) continue;
    if (key) sentWatch.set(machine, key);
    else sentWatch.delete(machine);
    callOn(machine, { cmd: "watch_threads", tabs: ids }).catch(() => {
      if (watchGeneration !== generation || sentWatch.get(machine) !== (key || undefined)) return;
      if (before === undefined) sentWatch.delete(machine);
      else sentWatch.set(machine, before);
    });
  }
}

function forgetThreadWatch() {
  sentWatch.clear();
  watchGeneration++;
}

function readFollowedThreads() {
  if (!threadsVisible()) return;
  for (const tab of tabs) if (followed(tab)) fetchThread(tab);
}

// `visibleInterval` also runs this as the page becomes visible, so a nudge dropped while it was hidden is read then.
visibleInterval(() => {
  publishThreadWatch();
  readFollowedThreads();
}, POLL_MS);
visibleInterval(() => guiOn() && renderSidebar(), 60 * 1000);
visibleInterval(() => guiOn() && refreshBoxInfo(), 60 * 1000);
document.addEventListener("visibilitychange", () => {
  markThreadSeen(active);
  publishThreadWatch();
});

function stepThread(step) {
  const order = rowTabs();
  const i = order.indexOf(active);
  if (order.length > 1) activate(order[(i + step + order.length) % order.length]);
}

/** T3 Code's keybindings (packages/shared/src/keybindings.ts) for the commands the app view has.
 * `mod` is ⌘ on a Mac and Ctrl elsewhere, and `when` reads `guiContext()`. ⌘1-9 jump on the web
 * too, where T3 Code leaves them to the browser. */
const DEFAULT_KEYBINDINGS = [
  { key: "mod+b", command: "sidebar.toggle" },
  { key: "mod+[", command: "navigation.back", when: "!terminalFocus" },
  { key: "mod+]", command: "navigation.forward", when: "!terminalFocus" },
  { key: "mod+j", command: "terminal.toggle" },
  { key: "mod+alt+b", command: "rightPanel.toggle" },
  { key: "mod+shift+b", command: "threadPanel.toggle", when: "!terminalFocus" },
  { key: "mod+t", command: "rightPanel.new", when: "rightPanelOpen && !terminalFocus" },
  { key: "mod+d", command: "terminal.split", when: "terminalFocus" },
  { key: "mod+shift+d", command: "terminal.splitVertical", when: "terminalFocus" },
  { key: "mod+n", command: "terminal.new", when: "terminalFocus" },
  { key: "mod+w", command: "terminal.close", when: "terminalFocus" },
  { key: "mod+w", command: "rightPanel.close", when: "!terminalFocus" },
  { key: "mod+shift+t", command: "view.reopenClosed" },
  { key: "mod+d", command: "diff.toggle", when: "!terminalFocus" },
  { key: "mod+shift+j", command: "preview.toggle" },
  { key: "mod+k", command: "commandPalette.toggle", when: "!terminalFocus" },
  { key: "mod+p", command: "filePicker.toggle", when: "!terminalFocus" },
  { key: "mod+shift+f", command: "projectSearch.toggle", when: "!terminalFocus" },
  { key: "mod+u", command: "usage.open", when: "!terminalFocus" },
  { key: "mod+alt+a", command: "theme.select", when: "!terminalFocus" },
  { key: "mod+alt+shift+a", command: "appearance.cycle", when: "!terminalFocus" },
  { key: "mod+alt+shift+t", command: "themeEditor.toggle" },
  { key: "mod+s", command: "composer.stash", when: "!terminalFocus" },
  { key: "mod+n", command: "chat.new", when: "!terminalFocus" },
  { key: "mod+shift+o", command: "chat.new", when: "!terminalFocus" },
  { key: "mod+shift+n", command: "chat.newLocal", when: "!terminalFocus" },
  { key: "mod+alt+n", command: "chat.newWithoutProject", when: "!terminalFocus" },
  { key: "mod+f", command: "chat.find", when: "!terminalFocus && !previewFocus" },
  { key: "mod+alt+f", command: "sidebar.search", when: "!terminalFocus" },
  { key: "mod+shift+m", command: "modelPicker.toggle", when: "!terminalFocus" },
  { key: "mod+shift+h", command: "composer.host", when: "!terminalFocus" },
  { key: "mod+shift+e", command: "composer.effort", when: "!terminalFocus" },
  { key: "mod+shift+a", command: "composer.mode", when: "!terminalFocus" },
  { key: "mod+shift+x", command: "composer.workspace", when: "!terminalFocus" },
  { key: "mod+shift+g", command: "composer.branch", when: "!terminalFocus" },
  { key: "mod+shift+l", command: "composer.previousWorktree", when: "!terminalFocus" },
  { key: "mod+shift+k", command: "pullRequest.copyNumber", when: "!terminalFocus" },
  { key: "mod+o", command: "editor.openFavorite" },
  { key: "mod+shift+[", command: "thread.previous" },
  { key: "mod+shift+]", command: "thread.next" },
  { key: "mod+shift+c", command: "thread.copyReference", when: "!terminalFocus" },
  { key: "mod+shift+s", command: "thread.settle", when: "!terminalFocus" },
  { key: "mod+shift+p", command: "thread.pin", when: "!terminalFocus" },
  ...[1, 2, 3, 4, 5, 6, 7, 8, 9].map((n) => ({ key: `mod+${n}`, command: `thread.jump.${n}`, when: "!modelPickerOpen" })),
  ...[1, 2, 3, 4, 5, 6, 7, 8, 9].map((n) => ({ key: `mod+${n}`, command: `modelPicker.jump.${n}`, when: "modelPickerOpen" })),
];

const SHIFTED_KEYS = { "!": "1", "@": "2", "#": "3", $: "4", "%": "5", "^": "6", "&": "7", "*": "8", "(": "9", ")": "0", "~": "`", _: "-", "+": "=", "{": "[", "}": "]", "|": "\\", ":": ";", '"': "'", "<": ",", ">": ".", "?": "/" };
const CODE_KEYS = { Backquote: "`", Backslash: "\\", BracketLeft: "[", BracketRight: "]", Comma: ",", Equal: "=", Minus: "-", Period: ".", Quote: "'", Semicolon: ";", Slash: "/" };
for (let n = 0; n < 10; n++) CODE_KEYS[`Digit${n}`] = String(n);

/** `"mod+shift+["` as `{ key, mod, meta, ctrl, shift, alt }`, or null. */
function parseShortcut(value) {
  const tokens = String(value).toLowerCase().split("+").map((t) => t.trim());
  if (tokens.at(-1) === "") {
    while (tokens.at(-1) === "") tokens.pop();
    tokens.push("+");
  }
  const sc = { key: null, mod: false, meta: false, ctrl: false, shift: false, alt: false };
  for (const t of tokens) {
    if (!t) return null;
    if (t === "cmd" || t === "meta") sc.meta = true;
    else if (t === "ctrl" || t === "control") sc.ctrl = true;
    else if (t === "shift") sc.shift = true;
    else if (t === "alt" || t === "option") sc.alt = true;
    else if (t === "mod") sc.mod = true;
    else if (sc.key !== null) return null;
    else sc.key = t === "space" ? " " : t === "esc" ? "escape" : t;
  }
  return sc.key === null ? null : sc;
}
/** The keys an event can stand for: the layout's, the letter at its position, and the US key at it. */
function eventKeys(e) {
  const layout = e.key.toLowerCase() === "esc" ? "escape" : e.key.toLowerCase();
  const keys = new Set([layout]);
  const letter = e.code?.match(/^Key([A-Z])$/)?.[1];
  if (letter && !/^[a-z]$/.test(layout)) keys.add(letter.toLowerCase());
  keys.add(/^[a-z]$/.test(layout) ? layout : CODE_KEYS[e.code] ?? layout);
  return keys;
}
function matchesShortcut(e, sc) {
  if (!IS_MAC && e.getModifierState?.("AltGraph") && !/^[a-z0-9]$/i.test(e.key)) return false;
  const meta = sc.meta || (sc.mod && IS_MAC);
  const ctrl = sc.ctrl || (sc.mod && !IS_MAC);
  return e.metaKey === meta && e.ctrlKey === ctrl && e.shiftKey === sc.shift && e.altKey === sc.alt && eventKeys(e).has(sc.key);
}

/** T3 Code's `when` grammar: identifiers, `!`, `&&`, `||` and parentheses, as `{ type, ... }` nodes. */
function parseWhen(expression) {
  const tokens = [];
  for (let i = 0; i < expression.length; ) {
    const rest = expression.slice(i);
    const word = /^[A-Za-z_][A-Za-z0-9_.-]*/.exec(rest)?.[0];
    if (/^\s/.test(rest)) i++;
    else if (rest.startsWith("&&") || rest.startsWith("||")) (tokens.push(rest.slice(0, 2)), (i += 2));
    else if ("!()".includes(rest[0])) tokens.push(expression[i++]);
    else if (word) (tokens.push({ name: word }), (i += word.length));
    else return null;
  }
  let at = 0;
  const primary = (depth) => {
    const t = tokens[at];
    if (depth > 32 || !t) return null;
    if (t.name) return (at++, { type: "identifier", name: t.name });
    if (t !== "(") return null;
    at++;
    const node = or(depth + 1);
    if (!node || tokens[at] !== ")") return null;
    at++;
    return node;
  };
  const unary = (depth) => {
    let nots = 0;
    while (tokens[at] === "!") (at++, nots++);
    let node = primary(depth);
    while (node && nots--) node = { type: "not", node };
    return node;
  };
  const binary = (type, op, next) => (depth) => {
    let left = next(depth);
    while (left && tokens[at] === op) {
      at++;
      const right = next(depth);
      left = right && { type, left, right };
    }
    return left;
  };
  const and = binary("and", "&&", unary);
  const or = binary("or", "||", and);
  const ast = tokens.length ? or(0) : null;
  return ast && at === tokens.length ? ast : null;
}
function evalWhen(node, context) {
  if (!node) return true;
  if (node.type === "identifier") return node.name === "true" || (node.name !== "false" && !!context[node.name]);
  if (node.type === "not") return !evalWhen(node.node, context);
  if (node.type === "and") return evalWhen(node.left, context) && evalWhen(node.right, context);
  return evalWhen(node.left, context) || evalWhen(node.right, context);
}

/** What `when` clauses read, as T3 Code's ShortcutMatchContext. */
function guiContext() {
  const el = document.activeElement;
  return {
    terminalFocus: !!el?.closest?.(".xterm"),
    terminalOpen: ui.drawer,
    previewFocus: !!el?.closest?.("#panel-body .browser"),
    previewOpen: !!active && ui.panelOpen && ui.panel === "browser",
    rightPanelOpen: !!active && ui.panelOpen,
    modelPickerOpen: !composerMenu.hidden && composerMenu.dataset.kind === "models",
    usagePageOpen: document.body.dataset.page === "usage",
    composerFocus: el === prompt,
    editableFocus: !!el?.closest?.("input, textarea, select, [contenteditable]"),
    isDesktop: !!TAURI,
    isWeb: !TAURI,
  };
}

/** The user's keybindings, every rule the way T3 Code's keybindings.json keeps them: the defaults
 * once, then the user's edits. Defaults added since are put in unless their chord is taken. */
let keybindingRules = [];
function loadKeybindings() {
  let saved = null;
  try {
    saved = JSON.parse(load("gui-keybindings"));
  } catch {}
  const rules = Array.isArray(saved) ? saved.filter((r) => typeof r?.command === "string" && parseShortcut(r.key) && (r.when === undefined || parseWhen(r.when))) : [];
  const commands = new Set(rules.map((r) => r.command));
  for (const d of DEFAULT_KEYBINDINGS) if (!commands.has(d.command) && !rules.some((r) => r.key === d.key && r.when === d.when)) rules.push({ ...d });
  keybindingRules = rules.map((r) => ({ ...r, shortcut: parseShortcut(r.key), whenAst: r.when ? parseWhen(r.when) : null }));
}
function saveKeybindings(rules) {
  save("gui-keybindings", JSON.stringify(rules.map(({ key, command, when }) => (when ? { key, command, when } : { key, command }))));
  loadKeybindings();
}
loadKeybindings();

/** The command a key press runs now: the last rule whose chord and `when` match, as T3 Code resolves it. */
function resolveGuiCommand(e, context = guiContext()) {
  for (let i = keybindingRules.length - 1; i >= 0; i--) {
    const rule = keybindingRules[i];
    if (evalWhen(rule.whenAst, context) && matchesShortcut(e, rule.shortcut)) return rule.command;
  }
  return null;
}

const KEY_LABELS = { " ": "Space", escape: "Esc", arrowup: "Up", arrowdown: "Down", arrowleft: "Left", arrowright: "Right" };
/** T3 Code's formatShortcutLabel: ⌃⌥⇧⌘K on a Mac, Ctrl+Alt+Shift+K elsewhere. */
function shortcutText(sc) {
  const key = KEY_LABELS[sc.key] ?? (sc.key.length === 1 ? sc.key.toUpperCase() : sc.key[0].toUpperCase() + sc.key.slice(1));
  const meta = sc.meta || (sc.mod && IS_MAC);
  const ctrl = sc.ctrl || (sc.mod && !IS_MAC);
  if (IS_MAC) return `${ctrl ? "⌃" : ""}${sc.alt ? "⌥" : ""}${sc.shift ? "⇧" : ""}${meta ? "⌘" : ""}${key}`;
  return [ctrl && "Ctrl", sc.alt && "Alt", sc.shift && "Shift", meta && "Meta", key].filter(Boolean).join("+");
}
/** The label of the chord that runs `command` with nothing focused, or with `context`, as T3 Code's
 * shortcutLabelForCommand: a later rule that takes the same chord hides it. */
function bindingLabel(command, context = {}) {
  const ctx = { isDesktop: !!TAURI, isWeb: !TAURI, ...context };
  const claimed = new Set();
  for (let i = keybindingRules.length - 1; i >= 0; i--) {
    const { shortcut: sc, whenAst } = keybindingRules[i];
    if (!evalWhen(whenAst, ctx)) continue;
    const chord = shortcutText(sc);
    if (claimed.has(chord)) continue;
    claimed.add(chord);
    if (keybindingRules[i].command === command) return chord;
  }
  return null;
}

/** The app view's commands, which each part of it adds with `onGuiKey` by its default chord or with
 * `onGuiCommand` by name. A handler given `when` overrides the others while `when()` holds. */
const guiCommands = new Map();
const onGuiCommand = (command, run, { when = null } = {}) => (guiCommands.get(command) ?? guiCommands.set(command, []).get(command)).push({ run, when });
const onGuiKey = (key, run, { shift = false, alt = false, when = null } = {}) => {
  const commands = new Set([key].flat().map((k) => {
    const chord = `mod+${alt ? "alt+" : ""}${shift ? "shift+" : ""}${SHIFTED_KEYS[k] ?? k.toLowerCase()}`;
    return DEFAULT_KEYBINDINGS.find((r) => r.key === chord && r.when !== "terminalFocus")?.command ?? chord;
  }));
  for (const command of commands) onGuiCommand(command, run, { when });
};
/** Runs `command` as its chord would, true when a handler took it. */
function runGuiCommand(command, e) {
  const live = (guiCommands.get(command) ?? []).filter((h) => h.when?.(e) !== false);
  const hit = live.find((h) => h.when) ?? live[0];
  hit?.run(e);
  return !!hit;
}

window.addEventListener("keydown", (e) => {
  const mod = IS_MAC ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
  // ⌘E, which T3 Code doesn't have: Ctrl+Shift+E off the Mac, where a shell needs Ctrl+E to end the line.
  if (mod && !e.altKey && e.key && eventKeys(e).has("e") && e.shiftKey === !IS_MAC) {
    setMode(guiOn() ? "terminal" : "gui");
    e.preventDefault();
    e.stopPropagation();
    return;
  }
  if (!guiOn() || !e.key || e.target.closest?.("[data-keybinding-capture]")) return;
  const command = resolveGuiCommand(e);
  if (!command) return;
  if (paletteOpen() && paletteChord(command)) {
    e.preventDefault();
    e.stopPropagation();
    return;
  }
  if (!runGuiCommand(command, e)) return;
  e.preventDefault();
  e.stopPropagation();
}, true);
onGuiCommand("rightPanel.new", () => document.getElementById("panel-add").click());
onGuiCommand("rightPanel.close", () => ui.panelOpen && closeSurface());
onGuiKey(["[", "{"], () => stepThread(-1), { shift: true });
onGuiKey(["]", "}"], () => stepThread(1), { shift: true });

document.getElementById("mode-gui").onclick = () => setMode("gui");
document.getElementById("mode-terminal").onclick = () => setMode("terminal");
document.getElementById("gui-settings").onclick = () => toggleSettings();
document.getElementById("gui-minimize").onclick = () => setView("pill");

document.body.dataset.mode = load("mode") === "terminal" ? "terminal" : "gui";
// The window always opens at the terminal's size.
if (TAURI && guiOn()) fitWindowTo("gui").catch(console.warn);
document.body.dataset.panel = "closed";
document.body.dataset.drawer = "closed";
document.body.dataset.sidebar = ui.sidebarOpen ? "open" : "closed";

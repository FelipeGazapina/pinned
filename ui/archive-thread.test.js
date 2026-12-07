import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const sidebar = readFileSync(new URL("./gui-sidebar.js", import.meta.url), "utf8");
const slice = (start, end) => sidebar.slice(sidebar.indexOf(start), sidebar.indexOf(end, sidebar.indexOf(start)));

function harness({ live = false, confirmArchive = false, confirmResult = true, threads = new Map(), titles = {}, pins = [] } = {}) {
  const archived = [];
  const closed = [];
  const confirms = [];
  const notices = [];
  let savedArchive = 0;
  const context = {
    archived,
    sideSettings: { confirmArchive },
    sideMarks: { titles, pins },
    selected: new Set(),
    threadKey: (tab) => (tab.view.session ? `session:${tab.view.session}` : tab.key),
    isPinned: (tab) => pins.includes(tab.view.session ? `session:${tab.view.session}` : tab.key),
    threadOf: (tab) => threads.get(tab.key) ?? { session: null, items: [] },
    turnLive: () => live,
    confirmAction: async (title, detail, button) => {
      confirms.push({ title, detail, button });
      return confirmResult;
    },
    esc: (text) => String(text),
    threadTitle: (tab) => titles[tab.view.session ? `session:${tab.view.session}` : tab.key] || tab.view.title || "New thread",
    projectName: () => "pinned",
    nowS: () => 1700000100,
    unixOf: (iso) => (iso ? Date.parse(iso) / 1000 : 0),
    saveArchived: () => savedArchive++,
    tell: (html) => notices.push(html),
    closeTab: (tab) => closed.push(tab.view.id),
  };
  vm.createContext(context);
  vm.runInContext(
    `${slice("const closedEntry", "/** Called as a tab closes")}\n${slice("function forget", "async function deleteThreads")}\nthis.closedEntry = closedEntry; this.archiveThread = archiveThread;`,
    context,
  );
  return {
    archiveThread: context.archiveThread,
    closedEntry: context.closedEntry,
    archived,
    closed,
    confirms,
    notices,
    savedArchive: () => savedArchive,
  };
}

test("closedEntry normalizes a missing session to null", () => {
  const tab = { key: "m1:tab-empty", machine: "m1", view: { id: "tab-empty", cwd: "/work/pinned" } };
  const h = harness({ threads: new Map([["m1:tab-empty", { items: [] }]]) });
  assert.strictEqual(h.closedEntry(tab).session, null);
});

test("archiving a failed worker tab with no conversation closes it without adding an archive entry", async () => {
  const worker = { key: "m1:tab-w1", machine: "m1", view: { id: "tab-w1", cwd: "/work/pinned", session: null, conversation: null, title: "Cursor worker", status: "failed" } };
  const h = harness();
  await h.archiveThread(worker);
  assert.deepEqual(h.closed, ["tab-w1"]);
  assert.equal(worker.forget, true);
  assert.deepEqual(h.archived, []);
  assert.equal(h.savedArchive(), 0);
  assert.deepEqual(h.notices, ["Closed: it never held a conversation"]);
});

test("archiving a tab with a conversation records it in Archive and closes it", async () => {
  const tab = { key: "m1:tab-2", machine: "m1", view: { id: "tab-2", cwd: "/work/pinned", session: "conv-2", title: "Fix login" } };
  const threads = new Map([["m1:tab-2", { session: "conv-2", items: [{ at: "2023-11-14T22:13:20.000Z" }] }]]);
  const h = harness({ threads, titles: { "session:conv-2": "Login fix" }, pins: ["session:conv-2"] });
  await h.archiveThread(tab);
  assert.deepEqual(h.closed, ["tab-2"]);
  assert.equal(h.savedArchive(), 1);
  assert.deepEqual(h.notices, []);
  assert.deepEqual(JSON.parse(JSON.stringify(h.archived)), [
    {
      machine: "m1",
      cwd: "/work/pinned",
      session: "conv-2",
      title: "Login fix",
      pinned: true,
      name: "Login fix",
      project: "pinned",
      at: 1700000100,
      created: 1700000000,
    },
  ]);
});

test("archiving an unopened tab whose session is only on tab.view still archives it", async () => {
  const tab = { key: "m1:tab-3", machine: "m1", view: { id: "tab-3", cwd: "/work/pinned", session: "conv-3", title: "Background worker" } };
  const h = harness();
  await h.archiveThread(tab);
  assert.deepEqual(h.closed, ["tab-3"]);
  assert.equal(h.savedArchive(), 1);
  assert.deepEqual(h.notices, []);
  assert.equal(h.archived.length, 1);
  assert.equal(h.archived[0].session, "conv-3");
});

test("archiving a tab while its turn runs does nothing even without a conversation", async () => {
  const liveWorker = { key: "m1:tab-live", machine: "m1", view: { id: "tab-live", cwd: "/work/pinned", session: null, status: "working" } };
  const h = harness({ live: true });
  await h.archiveThread(liveWorker);
  assert.deepEqual(h.closed, []);
  assert.deepEqual(h.archived, []);
  assert.deepEqual(h.notices, []);
  assert.equal(h.savedArchive(), 0);
});

test("confirmArchive asks to close when there is no conversation and respects cancel", async () => {
  const worker = { key: "m1:tab-w2", machine: "m1", view: { id: "tab-w2", cwd: "/work/pinned", session: null, conversation: null, title: "Failed run" } };
  const cancelled = harness({ confirmArchive: true, confirmResult: false });
  await cancelled.archiveThread(worker);
  assert.deepEqual(cancelled.closed, []);
  assert.deepEqual(cancelled.notices, []);
  assert.deepEqual(cancelled.confirms, [
    { title: 'Close thread "Failed run"?', detail: "This thread never held a conversation, so Archive has nothing to keep.", button: "Close" },
  ]);

  const confirmed = harness({ confirmArchive: true, confirmResult: true });
  await confirmed.archiveThread(worker);
  assert.deepEqual(confirmed.closed, ["tab-w2"]);
  assert.deepEqual(confirmed.archived, []);
  assert.equal(confirmed.savedArchive(), 0);
  assert.deepEqual(confirmed.notices, ["Closed: it never held a conversation"]);
});

test("archiving a tab whose session ended archives the conversation the machine still reports", async () => {
  const tab = { key: "m1:tab-4", machine: "m1", view: { id: "tab-4", cwd: "/work/pinned", session: null, conversation: "conv-ended", title: "Done worker", status: "done", alive: false } };
  const h = harness({ confirmArchive: true });
  await h.archiveThread(tab);
  assert.deepEqual(h.confirms, [{ title: 'Archive thread "Done worker"?', detail: "Settings › Archive keeps it to bring back.", button: "Archive" }]);
  assert.deepEqual(h.closed, ["tab-4"]);
  assert.deepEqual(h.notices, []);
  assert.equal(h.savedArchive(), 1);
  assert.deepEqual(h.archived.map((a) => a.session), ["conv-ended"]);
});

test("archiving a tab with no conversation yet that is alive, starting or interrupted leaves it open", async () => {
  for (const state of [{ alive: true }, { starting: true }, { interrupted: true }]) {
    const tab = { key: "m1:tab-5", machine: "m1", view: { id: "tab-5", cwd: "/work/pinned", session: null, conversation: null, ...state } };
    const h = harness({ confirmArchive: true });
    await h.archiveThread(tab);
    assert.deepEqual(h.closed, [], JSON.stringify(state));
    assert.deepEqual(h.confirms, [], JSON.stringify(state));
    assert.deepEqual(h.archived, [], JSON.stringify(state));
    assert.deepEqual(h.notices, ["The thread is still active: stop its turn first"], JSON.stringify(state));
  }
});

test("archiving a tab of an older machine that reports no conversation still keeps an archive entry", async () => {
  const tab = { key: "m1:tab-6", machine: "m1", view: { id: "tab-6", cwd: "/work/pinned", session: null, title: "Old node thread" } };
  const h = harness();
  await h.archiveThread(tab);
  assert.deepEqual(h.closed, ["tab-6"]);
  assert.deepEqual(h.notices, []);
  assert.equal(h.savedArchive(), 1);
  assert.deepEqual(h.archived.map((a) => [a.session, a.name]), [[null, "Old node thread"]]);
});

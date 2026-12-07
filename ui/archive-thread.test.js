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
  const worker = { key: "m1:tab-w1", machine: "m1", view: { id: "tab-w1", cwd: "/work/pinned", session: null, title: "Cursor worker", status: "failed" } };
  const h = harness();
  await h.archiveThread(worker);
  assert.deepEqual(h.closed, ["tab-w1"]);
  assert.equal(worker.forget, true);
  assert.deepEqual(h.archived, []);
  assert.equal(h.savedArchive(), 0);
  assert.deepEqual(h.notices, ["Closed: nothing to archive"]);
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
  const worker = { key: "m1:tab-w2", machine: "m1", view: { id: "tab-w2", cwd: "/work/pinned", session: null, title: "Failed run" } };
  const cancelled = harness({ confirmArchive: true, confirmResult: false });
  await cancelled.archiveThread(worker);
  assert.deepEqual(cancelled.closed, []);
  assert.deepEqual(cancelled.notices, []);
  assert.deepEqual(cancelled.confirms, [
    { title: 'Close thread "Failed run"?', detail: "This thread has no conversation to keep in Archive.", button: "Close" },
  ]);

  const confirmed = harness({ confirmArchive: true, confirmResult: true });
  await confirmed.archiveThread(worker);
  assert.deepEqual(confirmed.closed, ["tab-w2"]);
  assert.deepEqual(confirmed.archived, []);
  assert.equal(confirmed.savedArchive(), 0);
  assert.deepEqual(confirmed.notices, ["Closed: nothing to archive"]);
});

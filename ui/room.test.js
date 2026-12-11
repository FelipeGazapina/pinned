import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");

test("index.html loads gui-room.js and its styles", () => {
  const html = read("index.html");
  assert.ok(html.includes('<script src="gui-room.js"></script>'));
  assert.ok(html.includes('<link rel="stylesheet" href="gui-room.css">'));
});

const vm = await import("node:vm");

/** gui-room.js with the helpers it borrows from the thread view. */
function roomScript() {
  const context = {
    esc: (text) => String(text ?? "").replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`),
    markdown: (text) => `<p>${String(text).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`)}</p>`,
    icon: (name) => `<svg data-icon="${name}"></svg>`,
    olderHtml: () => "",
    document: { addEventListener: () => {} },
  };
  vm.createContext(context);
  vm.runInContext(`${read("gui-room.js")}\nObject.assign(this, { takeRoom, roomHtml, roomLine, roomTargets });`, context);
  return context;
}

const ROOM = {
  status: "open",
  brief: "Fix the parser.",
  seats: [
    { name: "Ana", done: false },
    { name: "Beto", done: true, summary: "tests pass" },
  ],
  posts: [
    { seq: 1, at: 0, author: { who: "user" }, to: ["Ana"], text: "validate on a preview" },
    { seq: 2, at: 0, author: { who: "card" }, to: ["Ana"], to_you: true, text: "Ana, a preview first" },
    { seq: 3, at: 0, author: { who: "seat", name: "Ana" }, to: [], text: "reading the parser" },
    { seq: 4, at: 0, author: { who: "system" }, to: [], resolution: true, text: "Beto finished: tests pass" },
  ],
};

test("a room's posts join by seq, older pages in front", () => {
  const { takeRoom } = roomScript();
  const t = {};
  takeRoom(t, { ...ROOM, posts: ROOM.posts.slice(2) });
  takeRoom(t, { ...ROOM, posts: ROOM.posts.slice(3) });
  assert.deepEqual([...t.room.posts.map((post) => post.seq)], [3, 4]);
  takeRoom(t, { ...ROOM, posts: ROOM.posts.slice(0, 3) }, true);
  assert.deepEqual([...t.room.posts.map((post) => post.seq)], [1, 2, 3, 4]);
});

test("the room shows who each post goes to, names the person, and pins what it delivered", () => {
  const { roomHtml } = roomScript();
  const html = roomHtml({ roomTo: "" }, { room: ROOM });
  assert.match(html, /class="room-post from-you"[^>]*>\s*<div class="head"><span class="author">You<\/span><span class="arrow">→<\/span><span class="tos"><span class="to">Ana<\/span><\/span>/);
  assert.match(html, /class="room-post from-captain to-you"[\s\S]*?<span class="to">Ana<\/span>, <span class="to you">@you<\/span>/);
  assert.match(html, /<span class="author">Ana<\/span><span class="arrow">→<\/span><span class="to all">everyone<\/span>/);
  assert.match(html, /<section class="room-resolutions">[\s\S]*data-room-seq="4"[\s\S]*Beto finished: tests pass/);
  assert.match(html, /class="room-post from-room resolution"[\s\S]*Resolution/);
  assert.match(html, /class="room-seat done" aria-pressed="false"[^>]*title="Beto: tests pass"/, "a seat that is done is no target");
});

test("a line goes to the whole room, the Captain or a seat still working", () => {
  const { roomLine, roomTargets } = roomScript();
  assert.deepEqual([...roomTargets(ROOM)], ["", "captain", "Ana"]);
  assert.equal(roomLine("", "ship it"), "ship it");
  assert.equal(roomLine("Ana", "ship it"), "@Ana ship it");
  assert.equal(roomLine("Ana", "@Beto ship it"), "@Beto ship it", "a line that names its own seat keeps it");
});

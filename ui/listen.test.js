import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
function between(src, startAt, endAt) {
  const start = src.indexOf(startAt);
  const end = src.indexOf(endAt, start + startAt.length);
  if (start < 0 || end < 0) throw new Error(`missing slice ${startAt}`);
  return src.slice(start, end);
}

test("index.html loads gui-listen.js and its styles", () => {
  const html = read("index.html");
  assert.ok(html.includes('<script src="gui-listen.js"></script>'));
  assert.ok(html.includes('<link rel="stylesheet" href="gui-listen.css">'));
});

function load(settings) {
  const context = {
    ICON_PATHS: {},
    settings,
    esc: (text) => String(text ?? "").replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`),
    icon: (name) => `<svg data-icon="${name}"></svg>`,
    markdown: (text) => `<p>${text}</p>`,
    whenHtml: () => "",
    reportDigest: (text) => ({ title: text, summary: "" }),
  };
  vm.createContext(context);
  vm.runInContext(between(read("global-chat.js"), "function speechTextOf", "/** Why a thread waits"), context);
  vm.runInContext(read("gui-listen.js"), context);
  vm.runInContext(between(read("gui-timeline.js"), "function reportRowHtml", "/** The prompt bubble"), context);
  return context;
}

const connected = { elevenlabs: { voice: "v1", voice_name: "Rachel", key_hint: "…k3y9" } };

test("Listen shows only while ElevenLabs is connected", () => {
  assert.equal(load({ elevenlabs: null }).listenButtonHtml("s1", "Feito."), "");
  const html = load(connected).listenButtonHtml("s1", "Feito.");
  assert.match(html, /data-listen="s1" data-state="idle" title="Listen"/);
  assert.match(html, /data-icon="volume-2"/);
});

test("a message with no words to say offers no Listen", () => {
  assert.equal(load(connected).listenButtonHtml("s1", "```\nnpm test\n```"), "");
});

test("a Captain's opened report offers Listen, and a report with no reply does not", () => {
  const context = load(connected);
  const row = (text, open = true) => context.reportRowHtml({ project: "site", machineName: "node", machineId: "m1", tabId: "t1", text }, "t0", { open: new Set(open ? ["full:u1:0"] : []) }, "full:u1:0");
  assert.match(row("Published v2."), /<div class="report-actions"><button type="button" class="xs listen" data-listen="listen:full:u1:0"/);
  assert.doesNotMatch(row("Published v2.", false), /data-listen/);
  assert.doesNotMatch(row("(no reply)"), /data-listen/);
  assert.doesNotMatch(load({}).reportRowHtml({ project: "p", machineName: "n", machineId: "m", tabId: "t", text: "ok" }, "t0", { open: new Set(["k"]) }, "k"), /data-listen/);
});

test("an Orchestrator's or a Captain's finished answer is the one that offers Listen", () => {
  const timeline = read("gui-timeline.js");
  assert.match(timeline, /const listens = !live && \(globalLane\(tab\) \|\| \(typeof isOrchestrator === "function" && isOrchestrator\(tab\)\)\)/);
  assert.match(between(timeline, "function shownHtml", "function artifactHtml"), /listens \? listenButtonHtml\(step\.id, step\.text\) : ""/);
});

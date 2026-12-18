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

const context = {
  esc: (text) => String(text ?? "").replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`),
  markdown: (text) => `<p>${text}</p>`,
  whenHtml: () => "",
  icon: (name) => `<svg data-icon="${name}"></svg>`,
};
vm.createContext(context);
vm.runInContext(read("global-chat.js"), context);
vm.runInContext(between(read("gui-timeline.js"), "function reportRowHtml", "/** Whether a message is long enough"), context);
const digest = (text) => JSON.parse(JSON.stringify(context.reportDigest(text)));
const row = (text, open = false) => context.reportRowHtml({ project: "site", machineName: "node", machineId: "m1", tabId: "t1", text }, "t0", { open: new Set(open ? ["full:u1:0"] : []) }, "full:u1:0");

const table = Array.from({ length: 60 }, (_, i) => `| ${i} | PR #${i} | merged |`).join("\n");
const long = `## Release 0.19.0 published\n\nTagged **v0.19.0** on \`main\` and the [release run](https://x/y) passed.\n\n${table}\n\n- mac dmg\n- Windows NSIS`;

test("a report's title is its first heading, and its summary the prose under it, without tables or marks", () => {
  assert.deepEqual(digest(long), { title: "Release 0.19.0 published", summary: "Tagged v0.19.0 on main and the release run passed. mac dmg; Windows NSIS" });
  assert.deepEqual(digest("**Feito:**\n- PR #12 aberto\n- CI verde"), { title: "Feito", summary: "PR #12 aberto; CI verde" });
});

test("underscores inside a name stay, and only an underscore around words is emphasis", () => {
  assert.deepEqual(digest("Changed approve_every_pr in crates/core/src/global_orchestrator.rs. Set `auto_merge` and _snake_case_ on."), {
    title: "Changed approve_every_pr in crates/core/src/global_orchestrator.rs.",
    summary: "Set auto_merge and snake_case on.",
  });
  assert.equal(digest("Ran __init__ and _it worked_.").title, "Ran init and it worked.");
});

test("without a heading the first sentence is the title and the rest is the summary", () => {
  assert.deepEqual(digest("Published v2. Wrote the changelog.\nCI is green."), { title: "Published v2.", summary: "Wrote the changelog. CI is green." });
  assert.deepEqual(digest("Fechei o PR #12"), { title: "Fechei o PR #12", summary: "" });
  assert.deepEqual(digest("```\nnpm test\n```"), { title: "", summary: "" });
});

test("a long title or summary is cut at a word with an ellipsis", () => {
  const { title, summary } = digest(`${"palavra ".repeat(30)}.\n${"outra ".repeat(80)}`);
  assert.ok(title.length <= 100 && title.endsWith("…"), title);
  assert.ok(summary.length <= 240 && summary.endsWith("…"), summary);
  assert.doesNotMatch(summary, /\s…$/);
});

test("a closed card shows the title and summary only, and opens on a press to the whole report", () => {
  const html = row(long);
  assert.match(html, /<button type="button" class="report-toggle" data-toggle="full:u1:0" aria-expanded="false" aria-label="Expand Release 0.19.0 published"><\/button>/);
  assert.match(html, /<span class="report-title">Release 0.19.0 published<\/span><span class="report-summary">Tagged v0.19.0 on main and the release run passed\. mac dmg; Windows NSIS<\/span>/);
  assert.doesNotMatch(html, /report-body|PR #59|open-thread|show-full|clamped/);
  const open = row(long, true);
  assert.match(open, /^<div class="report-row" data-open>/);
  assert.match(open, /aria-expanded="true" aria-label="Collapse Release 0.19.0 published"/);
  assert.doesNotMatch(open, /report-summary/);
  assert.ok(open.includes(table), "the whole report is in the open card");
  assert.match(open, /<div class="report-actions"><button type="button" class="open-thread" data-report-machine="m1" data-report-tab="t1" data-report-project="site">Open thread<\/button><\/div><\/div><\/div>$/);
});

test("a report with no words to title it is titled by its Captain", () => {
  assert.match(row("```\nnpm test\n```"), /<span class="report-title">Captain site<\/span><span class="report-meta">/);
});

test("an old report with no reply says so in words, with the Captain's thread one click away", () => {
  const html = row("(no reply)");
  assert.match(html, /<span class="report-title">Captain didn&#39;t write a reply<\/span><span class="report-summary">Open its thread\.<\/span>/);
  assert.match(html, /data-report-tab="t1"/);
  assert.doesNotMatch(html, /\(no reply\)/);
});

test("a report card shows its Captain's tile, state and Review on the closed card, and the name opens its thread", () => {
  const captain = { mono: `<span class="captain-mono">SI</span>`, where: "", chips: `<span class="captain-count working">1 working</span>`, review: `<button type="button" class="review" data-review-thread="m1:t9">Review</button>` };
  const html = context.reportRowHtml({ project: "site", machineName: "macbook", machineId: "m1", tabId: "t1", text: "Published v2." }, "t0", { open: new Set() }, "full:u1:0", captain);
  assert.match(html, /<\/button><span class="captain-mono">SI<\/span><span class="report-text"><span class="report-title">Published v2\.<\/span><span class="report-meta"><button type="button" class="who" data-report-machine="m1" data-report-tab="t1" data-report-project="site" title="Open this thread">Captain site<\/button><span class="where">macbook<\/span><span class="captain-count working">1 working<\/span><\/span><\/span><button type="button" class="review" data-review-thread="m1:t9">Review<\/button>/);
  const idle = context.reportRowHtml({ project: "site", machineName: "macbook", machineId: "m1", tabId: "t1", text: "ok" }, "t0", { open: new Set() }, "k", { mono: "", where: " · idle now", chips: "", review: "" });
  assert.match(idle, /<span class="where">macbook · idle now<\/span>/);
  assert.doesNotMatch(idle, /class="review"/);
});

test("a row drawn without a view state still draws, closed", () => {
  assert.match(context.reportRowHtml({ project: "p", machineName: "n", machineId: "m", tabId: "t", text: "ok" }, "t0"), /^<div class="report-row"><div class="report-head">/);
});

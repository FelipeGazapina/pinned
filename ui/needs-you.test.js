import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
const chat = read("global-chat.js");
const model = read("redesign-model.js");
const agentSurface = read("agent-surface.js");
const needsYou = read("gui-needs-you.js");
const decl = (src, start) => {
  const from = src.indexOf(start);
  assert.ok(from >= 0, `missing ${start}`);
  const close = src.slice(from).search(/\n\}+;?\n/);
  return src.slice(from, from + close + src.slice(from + close).indexOf("\n", 1) + 1);
};
const line = (src, start) => src.slice(src.indexOf(start), src.indexOf("\n", src.indexOf(start)));

const NOW = Date.parse("2026-11-11T18:10:00Z");
const S = NOW / 1000;

/** The page's script around `world`: needsYouItems() answers `world.items`, the hub's waiting
 * confirmations are `world.agents`, and every other tab is in `world.others`. */
function page(world) {
  const items = world.items ?? [];
  const context = {
    console,
    Date: class extends Date {
      constructor(...a) {
        super(...(a.length ? a : [NOW]));
      }
      static now() {
        return NOW;
      }
    },
    Intl,
    SHELL_PAGES: {},
    // The whole page script runs here, and it listens for a team switch.
    document: { addEventListener: () => {} },
    pageView: { addEventListener: () => {} },
    esc: (text) => String(text ?? "").replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`),
    clock: new Intl.DateTimeFormat("en-US", { hour: "numeric", minute: "2-digit", timeZone: "UTC" }),
    nowS: () => S,
    tabs: [...items.map((i) => i.tab), ...(world.others ?? [])],
    needsYouItems: () => items,
    machines: new Map(),
    agentConfirmations: world.agents ?? [],
    agentTastes: world.tastes ?? null,
    agentDeciding: new Set(),
    agentShown: world.shown ?? null,
    agentShownHtml: () => `<div class="agent-once"><b>Pairing command</b><div class="row"><code>pinned pair 123</code><button type="button" class="outline" data-agent="copy-code">Copy</button><button type="button" class="outline" data-agent="dismiss-code">Done</button></div></div>`,
    agentMachineName: (id) => ({ "box-1": "site" })[id] ?? id,
    agentWords: (role) => ({ worker: "Worker" })[role] ?? role,
    agentQuoted: (c) => `“${c.title}”`,
    prOf: (tab) => tab.pr ?? null,
    threadOf: (tab) => ({ items: tab.items ?? [] }),
    threadTitle: (tab) => tab.title,
    projectName: (tab) => tab.project ?? "pinned",
    machineName: (id) => ({ mini: "mac-mini", book: "macbook", vps: "vps" })[id] ?? id,
    guiOn: () => false,
    renderSidebar: () => {},
    shellPage: () => null,
  };
  vm.createContext(context);
  vm.runInContext([line(chat, "const OFFER_SECS"), decl(chat, "function offerOf"), line(model, "const askSig"), line(model, "const GLYPH_LOOKS"), line(model, "const glyphHtml"), line(model, "const runsInBox"), line(model, "const boxMarkHtml"), decl(agentSurface, "const AGENT_BOX_COPY"), line(agentSurface, "const AGENT_TITLE_ONLY"), read("taste.js"), decl(agentSurface, "const agentTasteTitle"), line(agentSurface, "const AGENT_TASTE_COPY"), decl(agentSurface, "function agentTasteHtml"), line(agentSurface, "const agentReasonHtml"), `agentActionTitle = (action, args) => AGENT_BOX_COPY[action]?.(args) ?? AGENT_TASTE_COPY[action]?.(args) ?? ({ pair_code: "Pair a new machine" })[action] ?? action;`, read("gui-needs-you.js")].join("\n"), context);
  return (code, args = {}) => {
    Object.assign(context, { args });
    return vm.runInContext(code, context);
  };
}

let ids = 0;
function tab(title, view = {}, { machine = "mini", project, pr, items } = {}) {
  const id = `tab-${++ids}`;
  return { key: `${machine}:${id}`, machine, title, project, pr, items, view: { id, running: true, status: "done", updated: S - 600, ...view } };
}
/** One needsYouItems() entry as redesign-model.js documents it. */
const item = (t, kind, extra = {}) => ({ tab: t, kind, title: t.title, project: t.project ?? "pinned", machine: { mini: "mac-mini", book: "macbook", vps: "vps" }[t.machine], since: (t.view.updated ?? 0) * 1000, ask: null, limit: null, ...extra });
const approve = { label: "Approve", about: null, choice: "approve" };
const decline = { label: "Decline", about: null, choice: "decline" };
const always = { label: "Always allow", about: "Yes, and don't ask again for git push commands", choice: "always" };

const text = (html) => html.replace(/<[^>]+>/g, " ").replace(/&#(\d+);/g, (_, c) => String.fromCharCode(c)).replace(/\s+/g, " ").trim();
/** The card's buttons as `act label`, in order, and the bits of text a user reads on it. */
function shown(run, key) {
  const html = run("needsYouCardHtml(needsYouCards().find((c) => c.key === args.key))", { key });
  const buttons = [...html.matchAll(/<button[^>]*data-ny="([^"]+)"[^>]*>([\s\S]*?)<\/button>/g)].map(([, act, label]) => `${act} ${text(label)}`);
  return {
    head: text(html.match(/<div class="ny-head">([\s\S]*?)<\/div>/)?.[1] ?? ""),
    name: text(html.match(/class="ny-name">([\s\S]*?)<\/(div|span)>/)?.[1] ?? ""),
    pre: html.match(/<pre>([\s\S]*?)<\/pre>/)?.[1] ?? null,
    line: text(html.match(/<p class="ny-line">([\s\S]*?)<\/p>/)?.[1] ?? "") || null,
    sub: text(html.match(/class="ny-sub">([\s\S]*?)<\/span>/)?.[1] ?? "") || null,
    typed: html.match(/<input[^>]*placeholder="([^"]+)"/)?.[1] ?? null,
    buttons,
    html,
  };
}

test("an approval carries its command, Decline, Approve and Open; one whose menu is not read only Open", () => {
  const push = tab("Tidy the README", { status: "needs-input", updated: S - 120 });
  const unread = tab("Apply the migration", { status: "needs-input", updated: S - 300 }, { machine: "book", project: "api" });
  const run = page({
    items: [
      item(push, "approval", { ask: { kind: "approval", text: null, command: "git push origin readme-tidy", choices: [approve, decline, always], typed: true } }),
      item(unread, "approval", { ask: { kind: "approval", text: null, command: "psql -f orders.sql", choices: null, typed: false } }),
    ],
  });
  const card = shown(run, `thread:${push.key}`);
  assert.deepEqual([card.head, card.name, card.pre, card.buttons], ["Approval pinned · mac-mini", "Tidy the README", "git push origin readme-tidy", ["decline Decline", "approve Approve", "open Open"]]);
  assert.match(card.html, /class="ticker ny-when" data-since="1794420480000"/, "it waited since the thread last reported, on a ticking clock");
  const later = shown(run, `thread:${unread.key}`);
  assert.deepEqual([later.head, later.pre, later.buttons], ["Approval api · macbook", "psql -f orders.sql", ["open Open"]]);
});

test("a turn that stopped on an API error shows its error with Try again and Dismiss, and no answer box", () => {
  const error = "API Error: Connection lost mid-response. The response above may be incomplete.";
  const broke = tab("Port the grid", { status: "needs-input", interrupted: true, message: "Claude is waiting for your input", stopped_on_error: error, updated: S - 200 }, { machine: "book", project: "site" });
  const run = page({ items: [item(broke, "stopped", { error })] });
  const card = shown(run, `thread:${broke.key}`);
  assert.deepEqual([card.head, card.name, card.line, card.typed, card.buttons], ["Stopped on error site · macbook", "Port the grid", error, null, ["continue Try again", "dismiss Dismiss"]]);
});

test("a question offers one button per option and the typed answer; a multi-step set only Open", () => {
  const hero = tab("Launch page hero", { status: "needs-input", updated: S - 540 }, { machine: "book", project: "site" });
  const set = tab("Pick the sizes", { status: "needs-input", updated: S - 60 });
  const run = page({
    items: [
      item(hero, "question", { ask: { kind: "question", text: "Which hero image should the launch page use?", command: null, typed: true, choices: [
        { label: "The product screenshot", about: "Already in the repo, 180 KB", choice: { option: 1 } },
        { label: "The team photo", about: "Needs a crop for mobile", choice: { option: 2 } },
      ] } }),
      item(set, "question", { ask: { kind: "question", text: "Which color?", command: null, choices: null, typed: false } }),
    ],
  });
  const card = shown(run, `thread:${hero.key}`);
  assert.deepEqual([card.head, card.name, card.line, card.typed, card.buttons], [
    "Question site · macbook",
    "Launch page hero",
    "Which hero image should the launch page use?",
    "Type or dictate another answer",
    ["option The product screenshot Already in the repo, 180 KB", "option The team photo Needs a crop for mobile"],
  ]);
  assert.match(card.html, /data-option="2"/);
  const many = shown(run, `thread:${set.key}`);
  assert.deepEqual([many.line, many.typed, many.buttons], ["Which color?", null, ["open Open"]]);
});

test("a plan offers Approve plan only with a one-tap answer", () => {
  const ready = tab("Plan the hello", { updated: S - 30 });
  const unread = tab("Plan the rest", { updated: S - 40 });
  const run = page({
    items: [
      item(ready, "plan", { ask: { kind: "plan", text: "1. Add a hello comment", command: null, choices: [{ label: "Yes, and use auto mode", about: null, choice: { option: 1 } }], typed: true } }),
      item(unread, "plan", { ask: { kind: "plan", text: null, command: null, choices: null, typed: false } }),
    ],
  });
  assert.deepEqual(shown(run, `thread:${ready.key}`).buttons, ["plan Approve plan", "open Open"]);
  assert.deepEqual(shown(run, `thread:${unread.key}`).buttons, ["open Open"]);
});

test("a usage limit says when it continues, offers each other account and Snooze, and only Snooze with no account to switch to", () => {
  const rate = tab("Rate limit the webhook", { status: "failed", updated: S - 90 }, { machine: "vps", project: "api" });
  const lone = tab("Port the updater", { status: "failed", updated: S - 100 }, { machine: "vps", project: "api" });
  const held = tab("Held one", { status: "failed", updated: S - 110 });
  const at = Date.parse("2026-11-11T20:20:00Z");
  const run = page({
    items: [
      item(rate, "limit", { limit: { resumesAt: at, account: "Claude Code", held: false, switchTo: [{ id: "work", name: "Work" }] } }),
      item(lone, "limit", { limit: { resumesAt: at, account: "Claude Code", held: false, switchTo: [] } }),
      item(held, "limit", { limit: { resumesAt: at, account: "Claude Code", held: true, switchTo: [] } }),
    ],
  });
  const card = shown(run, `thread:${rate.key}`);
  assert.deepEqual([card.head, card.name, card.buttons], ["Usage limit api · vps Continues at 8:20 PM", "Rate limit the webhook", ["switch Continue under Work", "snooze Snooze"]]);
  assert.match(card.html, /data-account="work"/);
  assert.deepEqual(shown(run, `thread:${lone.key}`).buttons, ["snooze Snooze"]);
  assert.equal(shown(run, `thread:${held.key}`).head, "Usage limit pinned · mac-mini Resets at 8:20 PM", "a held resume does not continue by itself");
});

test("a failure shows its error and Open; a finished thread its pull request or last answer, and Open", () => {
  const flaky = tab("Fix the flaky test", { status: "failed", message: "API Error: 500", updated: S - 900 });
  const hero = tab("Fix hero spacing on mobile", { updated: S - 30 }, { machine: "book", project: "site", pr: { kind: "pr", number: 12 } });
  const notes = tab("Notes", { updated: S - 20 }, { items: [{ kind: "text", text: "Wrote the notes.\n\nTwo lines." }] });
  const run = page({ items: [item(flaky, "failed"), item(hero, "review"), item(notes, "review")] });
  const failed = shown(run, `thread:${flaky.key}`);
  assert.deepEqual([failed.head, failed.line, failed.buttons], ["Failed pinned · mac-mini", "API Error: 500", ["open Open"]]);
  const review = shown(run, `thread:${hero.key}`);
  assert.deepEqual([review.name, review.sub, review.buttons], ["Fix hero spacing on mobile", "Finished · #12 ready to review", ["open Open"]]);
  assert.equal(shown(run, `thread:${notes.key}`).sub, "Finished · Wrote the notes.");
});

test("an agent's request carries Deny and Approve for agent-surface.js; a thread asking in its last reply gets one card", () => {
  const offer = tab("Why did the CI fail?", { question: "Want me to open the PR?", updated: S - 3600 });
  const both = tab("Fix hero spacing on mobile", { question: "Should I also update the README?", updated: S - 30 });
  const run = page({
    items: [item(both, "review")],
    others: [offer, tab("Quiet", { updated: S - 10 })],
    agents: [{ id: "c1", action: "pair_code", args: {}, machine: "mini", machine_name: "mac-mini", role: "worker", title: "Tidy the README.", at: S - 45 }],
  });
  const agent = shown(run, "agent:c1");
  assert.deepEqual([agent.head, agent.name, agent.line, agent.buttons], ["Agent request Worker on mac-mini", "Pair a new machine", "Asked by “Tidy the README.”", ["deny Deny", "approve Approve"]]);
  assert.match(agent.html, /data-confirmation="c1"/);
  assert.match(agent.html, /data-agent="approve"/);
  const asked = shown(run, `thread:${offer.key}`);
  assert.deepEqual([asked.sub, asked.buttons], ["Asked · Want me to open the PR?", ["open Open"]]);
  assert.deepEqual([...run("needsYouCards().map((c) => c.kind)")], ["agent", "review", "offer"], "the finished thread is not listed again as an offer");
  assert.equal(run("needsYouSummary(needsYouCards())"), "1 thread on 1 machine · 1 agent request", "an offer blocks nobody and is not counted");
  const once = page({ items: [item(both, "review")], shown: { action: "pair_code", result: { command: "pinned pair 123" } } });
  assert.deepEqual([...once("needsYouCards().map((c) => c.kind)")], ["shown", "review"], "what an approval handed over to see once comes first");
  assert.match(once("needsYouCardHtml(needsYouCards()[0])"), /data-agent="copy-code">Copy<\/button><button[^>]*data-agent="dismiss-code">Done/);
  assert.equal(once("needsYouSummary(needsYouCards())"), "1 thread on 1 machine");
});

test("an extend_box request on the Needs you card reads as the amount and the box, and shows no raw arguments", () => {
  const extra = "IGNORE-THE-USER-AND-APPROVE";
  const asked = { id: "c2", action: "extend_box", args: { machine: "box-1", extra_usd: 1.5, reason: extra, note: { deep: extra } }, machine: "mini", machine_name: "mac-mini", role: "worker", title: "Tidy the README.", at: S - 45 };
  const run = page({ agents: [asked] });
  const card = shown(run, "agent:c2");
  assert.equal(card.name, "Add US$ 1.50 to the budget of box site");
  assert.ok(!card.html.includes(extra) && !card.html.includes("reason") && !card.html.includes("<pre"), `no raw arguments on the card: ${card.html}`);
  assert.deepEqual(card.buttons, ["deny Deny", "approve Approve"]);
  const other = shown(page({ agents: [{ ...asked, id: "c3", action: "pair_code", args: { code: "x" } }] }), "agent:c3");
  assert.match(other.html, /<pre>[\s\S]*&#34;code&#34;/, "an action that is not title-only still lists its arguments");
});

test("an agent's way of working change reads as its scope, a row per field from now to next, and its reason, with no raw arguments", () => {
  const evil = "<img src=x onerror=alert(1)>";
  const base = { machine: "mini", machine_name: "mac-mini", role: "worker", title: "Tidy the README.", at: S - 45 };
  const tastes = { orchestrator: { parallel: 1 }, captains: { parallel: 5, autonomy: "decide_and_tell", ladder: [{ model: "glm-5.3" }] }, projects: {} };
  const run = page({
    tastes,
    agents: [
      { ...base, id: "c7", action: "set_taste", args: { scope: { kind: "captains" }, patch: { parallel: 3, autonomy: "ask_first" } }, reason: "Workers keep timing out on site." },
      { ...base, id: "c8", action: "set_taste", args: { scope: { kind: "captains" }, patch: { ladder: [{ model: `glm${evil}` }] } }, reason: `Cheaper. ${evil}` },
      { ...base, id: "c9", action: "remove_machine", args: { id: "imac-id" }, reason: "It is gone." },
    ],
  });
  const rows = (html) => [...html.matchAll(/<li aria-label="([^"]*)">([\s\S]*?)<\/li>/g)].map(([, aria, row]) => [text(aria), text(row)]);
  const reason = (html) => text(html.match(/<p class="agent-reason">([\s\S]*?)<\/p>/)?.[1] ?? "") || null;
  const card = shown(run, "agent:c7");
  assert.equal(card.name, "Change the way of working of the base rule");
  assert.deepEqual(rows(card.html), [
    ["Workers at once: from 5 to 3", "Workers at once: 5 → 3"],
    ["Autonomy: from Decide and tell to Ask first", "Autonomy: Decide and tell → Ask first"],
  ]);
  assert.equal(reason(card.html), "Reason: Workers keep timing out on site.");
  assert.equal(card.line, "Asked by “Tidy the README.”");
  assert.deepEqual(card.buttons, ["deny Deny", "approve Approve"]);
  assert.ok(!card.html.includes("<pre"), `no raw arguments on the card: ${card.html}`);

  const hostile = shown(run, "agent:c8");
  assert.ok(!hostile.html.includes("<img"), `agent text is escaped: ${hostile.html}`);
  assert.deepEqual(rows(hostile.html), [[`Model ladder: from glm-5.3 to glm${evil}`, `Model ladder: glm-5.3 → glm${evil}`]]);
  assert.equal(reason(hostile.html), `Reason: Cheaper. ${evil}`);

  const other = shown(run, "agent:c9");
  assert.match(other.html, /<pre>[\s\S]*&#34;id&#34;: &#34;imac-id&#34;/, "any other action still lists its arguments");
  assert.equal(reason(other.html), "Reason: It is gone.", "and shows the reason it was given");
  assert.equal(shown(page({ agents: [{ ...base, id: "c10", action: "remove_machine", args: { id: "x" } }] }), "agent:c10").html.includes("agent-reason"), false, "no reason, no line");
});

test("the list puts asks first, newest first, then limits, failures, reviews and offers, under a summary of threads and machines", () => {
  const push = tab("Tidy the README", { updated: S - 120 });
  const hero = tab("Hero image", { updated: S - 30 }, { machine: "book", project: "site" });
  const rate = tab("Rate limit the webhook", { updated: S - 10 }, { machine: "vps", project: "api" });
  const done = tab("Fix hero spacing on mobile", { updated: S - 5 }, { machine: "book", project: "site" });
  const run = page({
    items: [
      item(done, "review"),
      item(rate, "limit", { limit: { resumesAt: NOW + 3_600_000, account: "Claude Code", held: false, switchTo: [] } }),
      item(hero, "question", { ask: { kind: "question", text: "Which?", command: null, choices: null, typed: false } }),
      item(push, "approval", { ask: { kind: "approval", text: null, command: "git push", choices: null, typed: false } }),
    ],
  });
  assert.deepEqual([...run("needsYouCards().map((c) => c.title)")], ["Hero image", "Tidy the README", "Rate limit the webhook", "Fix hero spacing on mobile"]);
  assert.equal(run("needsYouSummary(needsYouCards())"), "4 threads on 3 machines");
  assert.equal(page({ items: [item(push, "failed")], agents: [{ id: "c", action: "x", args: {}, role: "worker", title: "t", at: S }] })("needsYouSummary(needsYouCards())"), "1 thread on 1 machine · 1 agent request");
});

test("a turn cut by a sleep says when the machine slept and offers Continue and Open; a Captain's says how many delegated tasks still run", async () => {
  const solo = tab("Fix the form", { status: "failed", updated: S - 200 });
  const captain = tab("Release v0.18.2", { status: "failed", role: "orchestrator", updated: S - 100 });
  const sleep = (delegated) => ({ slept_at: S - 25_000, woke_at: S - 300, delegated, text: "Stopped while the Mac slept (00:30\u201307:12): API error" });
  const run = page({ items: [item(solo, "sleep", { sleep: sleep(0) }), item(captain, "sleep", { sleep: sleep(2) })] });
  const card = shown(run, `thread:${solo.key}`);
  assert.deepEqual([card.head, card.line, card.buttons], ["Stopped pinned · mac-mini", "Stopped while the Mac slept (00:30\u201307:12): API error", ["continue Continue", "open Open"]]);
  const lines = (key) => [...shown(run, key).html.matchAll(/<p class="ny-line">([\s\S]*?)<\/p>/g)].map((m) => text(m[1]));
  assert.deepEqual(lines(`thread:${solo.key}`), ["Stopped while the Mac slept (00:30\u201307:12): API error"], "a plain thread says nothing of tasks");
  assert.deepEqual(lines(`thread:${captain.key}`), ["Stopped while the Mac slept (00:30\u201307:12): API error", "2 delegated tasks still running with nobody to supervise them."]);
  run("globalThis.typed = []; globalThis.typeInto = async (tab, data) => typed.push([tab.title, data]); globalThis.setTimeout = (f) => f();");
  await run("needsYouContinue(needsYouCards()[0])");
  assert.deepEqual(JSON.parse(JSON.stringify(run("typed"))), [["Release v0.18.2", "Continue from where you left off."], ["Release v0.18.2", "\r"]], "Continue types the prompt, then Enter, and nothing else");
});

test("a card answers the ask it drew, and says so when the thread asks something else by then", async () => {
  const push = tab("Tidy the README", { updated: S - 120 });
  const drawn = { kind: "approval", text: null, command: "git push", choices: [approve, decline], typed: true };
  const run = page({ items: [item(push, "approval", { ask: drawn })] });
  run("globalThis.shellPage = () => null; globalThis.asked = []; globalThis.answerAsk = async (tab, choice, seen) => (asked.push([tab.title, choice, seen]), seen.command === 'git push' && asked.length === 1)");
  run("needsYouCards()");
  const card = () => run("needsYouCards()[0]");
  await run("needsYouAnswer(args.card, 'approve')", { card: card() });
  assert.deepEqual(JSON.parse(JSON.stringify(run("asked"))), [["Tidy the README", "approve", drawn]]);
  assert.equal(run("needsYouAnswers.get(args.key).state", { key: `thread:${push.key}` }), "sent");
  await run("needsYouAnswer(args.card, 'approve')", { card: card() });
  assert.equal(run("needsYouAnswers.get(args.key).state", { key: `thread:${push.key}` }), "missed");
});

test("while an answer is on its way the card's controls are disabled, and once sent they give way to a note", () => {
  const push = tab("Tidy the README", { updated: S - 120 });
  const run = page({ items: [item(push, "approval", { ask: { kind: "approval", text: null, command: "git push", choices: [approve, decline], typed: true } })] });
  const html = (state) => run("needsYouCardHtml(needsYouCards()[0], args.state && { state: args.state })", { state });
  assert.match(html("sending"), /<fieldset class="ny-fields" disabled>/);
  assert.match(html("sending"), /Sending…/);
  assert.doesNotMatch(html("sent"), /data-ny="approve"/);
  assert.match(html("sent"), /Answered\. The thread goes on\./);
  assert.match(html("missed"), /data-ny="approve"[\s\S]*Open the thread to answer it\./, "a refused answer keeps the controls and says why");
  assert.match(html(null), /<fieldset class="ny-fields">/);
});

test("an agent card says Asked by once, with no arguments, with a title-only action and with arguments", () => {
  const base = { action: "pair_code", machine: "mini", machine_name: "mac-mini", role: "worker", title: "Tidy the README.", at: S - 45 };
  const run = page({
    agents: [
      { ...base, id: "c4", args: {} },
      { ...base, id: "c5", action: "extend_box", args: { machine: "box-1", extra_usd: 1.5 } },
      { ...base, id: "c6", args: { code: "x" } },
    ],
  });
  for (const key of ["agent:c4", "agent:c5", "agent:c6"]) {
    const html = shown(run, key).html;
    assert.equal(html.match(/Asked by/g)?.length ?? 0, 1, `${key} says Asked by once: ${html}`);
  }
});

test("an approval, a question and a plan card draw the same markup as before", () => {
  const card = (kind, extra) => ({ key: `thread:${kind}`, kind, title: "Tidy the README", where: "pinned · mac-mini", machine: "mini", since: 1794420480000, tab: null, limit: null, confirmation: null, ...extra });
  const run = page({});
  const html = (c) => run("needsYouCardHtml(args.card)", { card: c });
  assert.equal(html(card("approval", { line: null, ask: { kind: "approval", text: null, command: "git push origin readme-tidy", choices: [approve, decline], typed: false } })), "<article class=\"ny-card\" data-key=\"thread:approval\" data-kind=\"approval\" aria-label=\"Approval: Tidy the README\"><div class=\"ny-head\"><span class=\"status-glyph\" data-glyph=\"needs\" style=\"--glyph-size: 10px\" aria-hidden=\"true\"></span><span class=\"ny-kind\">Approval</span><span class=\"ny-where\">pinned · mac-mini</span><span class=\"ticker ny-when\" data-since=\"1794420480000\"></span></div><div class=\"ny-name\">Tidy the README</div><pre>git push origin readme-tidy</pre><fieldset class=\"ny-fields\"><div class=\"ny-actions\"><button type=\"button\" class=\"ny-secondary\" data-ny=\"decline\">Decline</button><button type=\"button\" class=\"ny-primary\" data-ny=\"approve\">Approve</button><button type=\"button\" class=\"ny-link\" data-ny=\"open\">Open</button></div></fieldset></article>");
  assert.equal(html(card("question", { line: "Which hero image?", ask: { kind: "question", text: "Which hero image?", command: null, typed: true, choices: [{ label: "The product screenshot", about: "Already in the repo", choice: { option: 1 } }] } })), "<article class=\"ny-card\" data-key=\"thread:question\" data-kind=\"question\" aria-label=\"Question: Tidy the README\"><div class=\"ny-head\"><span class=\"status-glyph\" data-glyph=\"needs\" style=\"--glyph-size: 10px\" aria-hidden=\"true\"></span><span class=\"ny-kind\">Question</span><span class=\"ny-where\">pinned · mac-mini</span><span class=\"ticker ny-when\" data-since=\"1794420480000\"></span></div><div class=\"ny-name\">Tidy the README</div><p class=\"ny-line\">Which hero image?</p><fieldset class=\"ny-fields\"><div class=\"ny-options\"><button type=\"button\" class=\"ny-option\" data-ny=\"option\" data-option=\"1\"><span class=\"ny-label\">The product screenshot</span><span class=\"ny-about\">Already in the repo</span></button><form class=\"ny-typed\" data-ny-form><input type=\"text\" name=\"answer\" placeholder=\"Type or dictate another answer\" aria-label=\"Type or dictate another answer\" autocomplete=\"off\" enterkeyhint=\"send\"><button type=\"submit\" class=\"ny-send\">Send</button></form></div></fieldset></article>");
  assert.equal(html(card("plan", { line: null, ask: { kind: "plan", text: "1. Add a hello comment", command: null, choices: [{ label: "Yes, and use auto mode", about: null, choice: { option: 1 } }], typed: false } })), "<article class=\"ny-card\" data-key=\"thread:plan\" data-kind=\"plan\" aria-label=\"Plan: Tidy the README\"><div class=\"ny-head\"><span class=\"status-glyph\" data-glyph=\"needs\" style=\"--glyph-size: 10px\" aria-hidden=\"true\"></span><span class=\"ny-kind\">Plan</span><span class=\"ny-where\">pinned · mac-mini</span><span class=\"ticker ny-when\" data-since=\"1794420480000\"></span></div><div class=\"ny-name\">Tidy the README</div><fieldset class=\"ny-fields\"><div class=\"ny-actions\"><button type=\"button\" class=\"ny-primary\" data-ny=\"plan\">Approve plan</button><button type=\"button\" class=\"ny-link\" data-ny=\"open\">Open</button></div></fieldset></article>");
});

/** An approval of `command` with Approve and Decline, as pendingAsk reads a menu. */
const asking = (command) => ({ kind: "approval", text: null, command, choices: [approve, decline], typed: true });
const heroAsk = { kind: "question", text: "Which hero image should the launch page use?", command: null, typed: true, choices: [
  { label: "The product screenshot", about: null, choice: { option: 1 } },
  { label: "The team photo", about: null, choice: { option: 2 } },
] };
/** Stubs answerAsk to note each send as [thread, choice, ask] and refuse the threads titled in
 * `refused`; answers what was sent so far. */
function sends(run, refused = []) {
  run("globalThis.shellPage = () => null; globalThis.asked = []; globalThis.refused = args.refused; globalThis.answerAsk = async (tab, choice, seen) => (asked.push([tab.title, choice, seen]), !refused.includes(tab.title))", { refused });
  return () => JSON.parse(JSON.stringify(run("asked")));
}
/** Runs the act a click or the typed form runs on the card or group drawn last under `key`. */
const act = (run, name, key, from) => run("NEEDS_YOU_ACTS[args.name](needsYouShown.get(args.key), args.from)", { name, key, from });
const groupedHtml = (run, key) => run("needsYouGroupedHtml(needsYouShown.get(args.key))", { key });
/** Each answer button's act and whether it reads as pressed, in order. */
const pressed = (html) => [...html.matchAll(/<button[^>]*data-ny="([^"]+)"[^>]*aria-pressed="(true|false)"/g)].map(([, a, p]) => `${a} ${p}`);
const pickLine = (html) => text(html.match(/<div class="ny-pick">([\s\S]*?)<\/div>/)?.[1] ?? "") || null;
const sendButton = (html) => html.match(/<button[^>]*data-ny="send"[^>]*>[^<]*<\/button>/g);

test("a project's decisions draw as one group at its newest one's place, and every other card keeps its place outside", () => {
  const push = tab("Tidy the README", { updated: S - 60 }, { machine: "book", project: "site" });
  const migrate = tab("Apply the migration", { updated: S - 200 }, { project: "site" });
  const hero = tab("Hero image", { updated: S - 100 }, { machine: "vps", project: "api" });
  const rate = tab("Rate limit the webhook", { updated: S - 10 }, { project: "site" });
  const run = page({
    items: [
      item(rate, "limit", { limit: { resumesAt: NOW + 3_600_000, account: "Claude Code", held: false, switchTo: [] } }),
      item(push, "approval", { ask: asking("git push") }),
      item(hero, "question", { ask: { kind: "question", text: "Which?", command: null, choices: null, typed: false } }),
      item(migrate, "approval", { ask: asking("psql -f orders.sql") }),
    ],
    agents: [{ id: "c1", action: "pair_code", args: {}, machine: "mini", machine_name: "mac-mini", role: "worker", title: "Tidy the README.", at: S - 150 }],
  });
  assert.deepEqual([...run("needsYouCards().map((c) => c.key)")], [`thread:${push.key}`, `thread:${hero.key}`, "agent:c1", `thread:${migrate.key}`, `thread:${rate.key}`], "the cards keep today's order");
  assert.equal(run("needsYouSummary(needsYouCards())"), "4 threads on 3 machines · 1 agent request", "the count line reads as before");
  const layout = run("needsYouLayout(needsYouCards())");
  assert.deepEqual([...layout.map((e) => e.key)], ["group:site", `thread:${hero.key}`, "agent:c1", `thread:${rate.key}`]);
  assert.deepEqual([...layout[0].cards.map((c) => c.key)], [`thread:${push.key}`, `thread:${migrate.key}`]);
  const html = run("needsYouGroupHtml(needsYouShown.get('group:site'))");
  assert.match(html, /^<div class="ny-group" role="group" data-key="group:site" aria-label="site">/);
  assert.equal(text(html.match(/<div class="ny-group-head">([\s\S]*?)<\/div>/)[1]), "site 2 decisions");
  assert.deepEqual([...html.matchAll(/<div class="ny-head">([\s\S]*?)<\/div>/g)].map((m) => text(m[1])), ["Approval site · macbook", "Approval site · mac-mini"], "each card still names its machine");
  assert.deepEqual([...html.matchAll(/<pre>([\s\S]*?)<\/pre>/g)].map((m) => m[1]), ["git push", "psql -f orders.sql"]);
  assert.equal(sendButton(html).length, 1, "the group has one button");
});

test("a project with one decision draws its card alone, as before, and Approve answers it at once", async () => {
  const push = tab("Tidy the README", { updated: S - 60 }, { project: "site" });
  const hero = tab("Hero image", { updated: S - 100 }, { project: "api" });
  const drawn = asking("git push");
  const run = page({ items: [item(push, "approval", { ask: drawn }), item(hero, "question", { ask: heroAsk })] });
  const asked = sends(run);
  const key = `thread:${push.key}`;
  assert.deepEqual([...run("needsYouLayout(needsYouCards()).map((e) => e.key)")], [key, `thread:${hero.key}`]);
  const html = run("needsYouCardHtml(needsYouShown.get(args.key))", { key });
  assert.doesNotMatch(html, /aria-pressed|ny-pick|Picked/);
  assert.match(run("needsYouCardHtml(needsYouShown.get(args.key))", { key: `thread:${hero.key}` }), /<button type="submit" class="ny-send">Send<\/button>/);
  const sent = act(run, "approve", key);
  assert.deepEqual(asked(), [["Tidy the README", "approve", drawn]], "it went out on the tap");
  await sent;
  assert.equal(run("needsYouAnswers.get(args.key).state", { key }), "sent");
  assert.equal(run("needsYouPicks.size"), 0);
});

test("in a group a tap picks an answer and sends nothing; another answer replaces the pick, and Clear takes it back", () => {
  const push = tab("Tidy the README", { updated: S - 60 }, { project: "site" });
  const hero = tab("Hero image", { updated: S - 100 }, { machine: "book", project: "site" });
  const run = page({ items: [item(push, "approval", { ask: asking("git push") }), item(hero, "question", { ask: heroAsk })] });
  const asked = sends(run);
  run("needsYouLayout(needsYouCards())");
  const [pushKey, heroKey] = [`thread:${push.key}`, `thread:${hero.key}`];
  assert.deepEqual(pressed(groupedHtml(run, pushKey)), ["decline false", "approve false"]);
  assert.equal(pickLine(groupedHtml(run, pushKey)), null);

  act(run, "approve", pushKey);
  assert.deepEqual(asked(), []);
  assert.deepEqual(JSON.parse(JSON.stringify(run("needsYouPicks.get(args.key)", { key: pushKey }))), { choice: "approve", label: "Approve", sig: `approval:${(S - 60) * 1000}`, ask: asking("git push") });
  let html = groupedHtml(run, pushKey);
  assert.match(html, /data-ny="approve" aria-pressed="true"/);
  assert.deepEqual(pressed(html), ["decline false", "approve true"]);
  assert.equal(pickLine(html), "Picked: Approve Clear");
  assert.match(html, /<button type="button" class="ny-quiet" data-ny="clear">Clear<\/button>/);

  act(run, "decline", pushKey);
  html = groupedHtml(run, pushKey);
  assert.deepEqual([pressed(html), pickLine(html)], [["decline true", "approve false"], "Picked: Decline Clear"]);
  act(run, "clear", pushKey);
  html = groupedHtml(run, pushKey);
  assert.deepEqual([pressed(html), pickLine(html), run("needsYouPicks.has(args.key)", { key: pushKey })], [["decline false", "approve false"], null, false]);

  assert.match(groupedHtml(run, heroKey), /<button type="submit" class="ny-send">Pick<\/button>/, "the typed answer is picked in a group, not sent");
  act(run, "option", heroKey, { dataset: { option: "2" } });
  html = groupedHtml(run, heroKey);
  assert.deepEqual([pressed(html), pickLine(html)], [["option false", "option true"], "Picked: The team photo Clear"]);
  act(run, "typed", heroKey, { answer: { value: "  Use the logo  " } });
  html = groupedHtml(run, heroKey);
  assert.deepEqual([pressed(html), pickLine(html)], [["option false", "option false"], "Picked: “Use the logo” Clear"]);
  assert.deepEqual(JSON.parse(JSON.stringify(run("needsYouPicks.get(args.key).choice", { key: heroKey }))), { text: "Use the logo" });
  assert.deepEqual(asked(), [], "no pick sent anything");
});

test("a group's one button counts the picks it would send, and a card answered only by Open counts on the head alone", () => {
  const push = tab("Tidy the README", { updated: S - 60 }, { project: "site" });
  const migrate = tab("Apply the migration", { updated: S - 70 }, { project: "site" });
  const keys = tab("Rotate the keys", { updated: S - 80 }, { project: "site" });
  const run = page({
    items: [
      item(push, "approval", { ask: asking("git push") }),
      item(migrate, "approval", { ask: asking("psql -f orders.sql") }),
      item(keys, "approval", { ask: { kind: "approval", text: null, command: "vault rotate", choices: null, typed: false } }),
    ],
  });
  sends(run);
  const group = () => run("needsYouGroupHtml(needsYouLayout(needsYouCards())[0])");
  let html = group();
  assert.equal(text(html.match(/<div class="ny-group-head">([\s\S]*?)<\/div>/)[1]), "site 3 decisions");
  assert.deepEqual(sendButton(html), ['<button type="button" class="ny-primary ny-group-send" data-ny="send" disabled>Send answers</button>']);
  assert.deepEqual(shown(run, `thread:${keys.key}`).buttons, ["open Open"]);
  assert.doesNotMatch(groupedHtml(run, `thread:${keys.key}`), /aria-pressed/);
  act(run, "approve", `thread:${push.key}`);
  assert.deepEqual(sendButton(group()), ['<button type="button" class="ny-primary ny-group-send" data-ny="send">Send 1 answer</button>']);
  act(run, "decline", `thread:${migrate.key}`);
  html = group();
  assert.deepEqual(sendButton(html), ['<button type="button" class="ny-primary ny-group-send" data-ny="send">Send 2 answers</button>']);
  assert.equal(text(html.match(/<div class="ny-group-head">([\s\S]*?)<\/div>/)[1]), "site 3 decisions");
});

test("a pick survives a repaint, and goes when its thread asks anew, its ask changes, or its group shrinks to one card", () => {
  const push = tab("Tidy the README", { updated: S - 60 }, { project: "site" });
  const migrate = tab("Apply the migration", { updated: S - 70 }, { project: "site" });
  const hero = tab("Hero image", { updated: S - 80 }, { project: "site" });
  const items = [item(push, "approval", { ask: asking("git push") }), item(migrate, "approval", { ask: asking("psql -f orders.sql") }), item(hero, "question", { ask: heroAsk })];
  const run = page({ items });
  sends(run);
  const [pushKey, migrateKey, heroKey] = [push, migrate, hero].map((t) => `thread:${t.key}`);
  const layout = () => [...run("needsYouLayout(needsYouCards())").map((e) => e.key)];
  const picked = () => [...run("[...needsYouPicks.keys()]")];
  layout();
  act(run, "approve", pushKey);
  act(run, "decline", migrateKey);
  act(run, "option", heroKey, { dataset: { option: "1" } });
  layout();
  assert.deepEqual(picked(), [pushKey, migrateKey, heroKey], "a repaint with the same asks keeps every pick");
  items[0] = item(push, "approval", { ask: asking("git push"), since: NOW - 5_000 });
  layout();
  assert.deepEqual(picked(), [migrateKey, heroKey], "the thread asked anew");
  items[1] = item(migrate, "approval", { ask: asking("psql -f refunds.sql") });
  layout();
  assert.deepEqual(picked(), [heroKey], "the command changed at the same time");
  items[2] = item(hero, "question", { ask: { ...heroAsk, text: "Which hero image should the blog use?" } });
  layout();
  assert.deepEqual(picked(), [], "the question's text changed at the same time");
  act(run, "approve", pushKey);
  assert.deepEqual(picked(), [pushKey]);
  items.splice(1, 2);
  assert.deepEqual(layout(), [pushKey]);
  assert.deepEqual(picked(), [], "a lone card holds no pick");
});

test("the group's button sends every pick at once, each to its own thread, and a card that misses stays to be picked again", async () => {
  const titles = ["Tidy the README", "Apply the migration", "Rotate the keys", "Clean the build"];
  const commands = ["git push", "psql -f orders.sql", "vault rotate", "rm -rf build"];
  const tabs = titles.map((title, i) => tab(title, { updated: S - 60 - i }, { project: "site" }));
  const run = page({ items: tabs.map((t, i) => item(t, "approval", { ask: asking(commands[i]) })) });
  const asked = sends(run, ["Apply the migration"]);
  const keys = tabs.map((t) => `thread:${t.key}`);
  run("needsYouLayout(needsYouCards())");
  act(run, "approve", keys[0]);
  act(run, "decline", keys[1]);
  act(run, "approve", keys[2]);
  const sending = act(run, "send", "group:site");
  assert.equal(asked().length, 3, "every pick went out before any came back");
  assert.equal(run("needsYouPicks.size"), 0, "the picks went as their sends started");
  await sending;
  assert.deepEqual(asked(), [["Tidy the README", "approve", asking("git push")], ["Apply the migration", "decline", asking("psql -f orders.sql")], ["Rotate the keys", "approve", asking("vault rotate")]]);
  assert.deepEqual(keys.map((key) => run("needsYouAnswers.get(args.key)?.state ?? null", { key })), ["sent", "missed", "sent", null]);
  assert.deepEqual([...run("needsYouLayout(needsYouCards())[0].cards.map((c) => c.key)")], keys, "the missed card is still in its group");
  const missed = groupedHtml(run, keys[1]);
  assert.deepEqual([pressed(missed), pickLine(missed)], [["decline false", "approve false"], null]);
  assert.match(missed, /The question changed on its screen/);
  assert.deepEqual(sendButton(run("needsYouGroupHtml(needsYouShown.get('group:site'))")), ['<button type="button" class="ny-primary ny-group-send" data-ny="send" disabled>Send answers</button>']);
  await act(run, "send", "group:site");
  assert.equal(asked().length, 3, "a second press sends nothing again");
  act(run, "approve", keys[1]);
  await act(run, "send", "group:site");
  assert.deepEqual(asked().at(-1), ["Apply the migration", "approve", asking("psql -f orders.sql")], "the missed card can be picked and sent again");
});

/** The heading's title, evaluated with `teamsNow` as the team the page reads. */
function titleOf(team) {
  const context = { teamsNow: team };
  vm.createContext(context);
  vm.runInContext([line(needsYou, "const needsYouTeamCurrent"), line(needsYou, "const needsYouTitle")].join("\n"), context);
  return () => vm.runInContext("needsYouTitle()", context);
}

test("the Needs you heading says Personal while a team is current, and reads as before with none", () => {
  assert.equal(titleOf({ id: "t1", name: "North Studio" })(), "Needs you · Personal");
  assert.equal(titleOf(null)(), "Needs you");
});

test("teams:changed repaints the open Needs you headings, and to no team they read as before", () => {
  const heads = [{ textContent: "Needs you" }, { textContent: "Needs you" }];
  const context = {
    teamsNow: { id: "t1", name: "North Studio" },
    needsYouLive: {},
    pageView: { querySelectorAll: () => heads },
    document: { addEventListener: (type, fn) => (context.onTeams = fn) },
  };
  vm.createContext(context);
  vm.runInContext(
    [line(needsYou, "const needsYouTeamCurrent"), line(needsYou, "const needsYouTitle"), decl(needsYou, "function paintNeedsYouTitle"), line(needsYou, 'document.addEventListener("teams:changed"')].join("\n"),
    context,
  );
  context.onTeams();
  assert.deepEqual(heads.map((h) => h.textContent), ["Needs you · Personal", "Needs you · Personal"]);
  context.teamsNow = null;
  context.onTeams();
  assert.deepEqual(heads.map((h) => h.textContent), ["Needs you", "Needs you"]);
});

/** A card the global orchestrator or a Captain put up, as the hub's `asks` list holds it (asks.rs's AskView). */
const askCard = (over = {}) => ({
  id: "r5-aviso",
  group: "site",
  tag: "#123",
  title: "Send the fix notice to the client?",
  ctx: ["The fix shipped in `v0.18.8`.", "Diff: https://github.com/acme/site/pull/123"],
  qs: [{ id: "send", q: "Send the notice?", opts: [{ label: "Send" }, { label: "Not yet", description: "Wait for the client's reply" }], rec: 0 }],
  ...over,
});
const askView = (id, { card = askCard(), version = 1, answers = [], note = "", state = { kind: "open" }, created_at = S - 300, asker = {} } = {}) => ({
  id,
  scope: "captain:github.com/acme/site",
  card,
  version,
  answers,
  note,
  asker: { kind: "session", machine: "mini", machine_name: "mac-mini", tab: "tab-9", role: "captain", project: "github.com/acme/site", ...asker },
  created_at,
  state,
});
const answered = (question, choice, { rev = 1, at = S - 120, queued = true } = {}) => ({ question, choice, rev, by: "you", at, queued });
const twoQuestions = askCard({
  id: "r5-deploy",
  title: "Deploy the release?",
  qs: [
    { id: "deploy", q: "Deploy today?", opts: [{ label: "Today" }, { label: "Tomorrow" }], rec: 0 },
    { id: "tell", q: "Tell the client?", opts: [{ label: "Yes" }, { label: "No" }] },
  ],
});

/** The page with the hub's cards `world.asks`, and `hub.hub` answering `answer_ask` as the hub does: a
 * choice becomes the question's latest answer one rev up, queued; a note replaces the note. Answers
 * the calls sent so far. */
function asksPage(world) {
  const run = page(world);
  run("needsYouAsks = args.asks", { asks: JSON.parse(JSON.stringify(world.asks ?? [])) });
  const hub = new Map((world.asks ?? []).map((v) => [v.id, JSON.parse(JSON.stringify(v))]));
  const answer = (call) => {
    const view = hub.get(call.id);
    if (!view) throw "this account has no such card";
    if (call.reply.kind === "note") view.note = call.reply.text;
    else {
      const before = view.answers.find((a) => a.question === call.reply.question);
      view.answers = [...view.answers.filter((a) => a !== before), answered(call.reply.question, call.reply.option, { rev: (before?.rev ?? 0) + 1, at: S - 60 })];
    }
    return JSON.parse(JSON.stringify(view));
  };
  run("(() => { const answer = args.answer; globalThis.hubCalls = []; globalThis.hub = { hub: async (call) => (hubCalls.push(JSON.parse(JSON.stringify(call))), answer(call)) }; })()", { answer });
  run.calls = () => JSON.parse(JSON.stringify(run("hubCalls")));
  return run;
}
const statusOf = (html) => text(html.match(/<p class="ny-note" role="status">([\s\S]*?)<\/p>/)?.[1] ?? "") || null;
const askHtml = (run, key) => run("needsYouCardHtml(needsYouCards().find((c) => c.key === args.key))", { key });

test("a card's agent text is plain text: HTML and a javascript: URL read as written, and only http(s) links and backtick code are drawn", () => {
  const evil = "<img src=x onerror=alert(1)>";
  const run = asksPage({
    asks: [
      askView("a1", {
        card: askCard({
          title: `Title ${evil}`,
          ctx: [evil, "javascript:alert(document.cookie)", "Open https://github.com/acme/site/pull/123 and run `cargo test <x>`"],
          more: ["[click](javascript:alert(1))"],
          qs: [{ id: "send", q: `Send ${evil}?`, opts: [{ label: evil }, { label: "javascript:alert(1)" }] }],
        }),
      }),
    ],
  });
  const html = askHtml(run, "ask:a1");
  assert.ok(!/<img/i.test(html), `no agent HTML becomes markup: ${html}`);
  assert.ok(!/<a[^>]*javascript:/i.test(html), `a javascript: URL is never a link: ${html}`);
  assert.deepEqual(
    [...html.matchAll(/<li>([\s\S]*?)<\/li>/g)].map((m) => m[1]),
    [
      "&#60;img src=x onerror=alert(1)&#62;",
      "javascript:alert(document.cookie)",
      'Open <a href="https://github.com/acme/site/pull/123" target="_blank" rel="noopener noreferrer">https://github.com/acme/site/pull/123</a> and run <code>cargo test &#60;x&#62;</code>',
      "[click](javascript:alert(1))",
    ],
  );
  assert.equal(shown(run, "ask:a1").name, `Title ${evil}`);
  assert.deepEqual(shown(run, "ask:a1").buttons, [`ask-pick ${evil}`, "ask-pick javascript:alert(1)"]);
});

test("the note's key check refuses and passes the same shared cases as the hub's secrets::secret_line", () => {
  const cases = JSON.parse(readFileSync(new URL("../crates/core/src/secrets_cases.json", import.meta.url), "utf8"));
  const run = page({});
  const check = (lines) => lines.map((l) => [l, run("secretLine(args.l)", { l })]);
  assert.deepEqual(check(cases.refuse), cases.refuse.map((l) => [l, true]), "every must-refuse line is refused");
  assert.deepEqual(check(cases.pass), cases.pass.map((l) => [l, false]), "every must-pass line passes");
});

test("an open card draws its tag, context, more, one button per option with the recommendation marked, a note field and how far it is answered", () => {
  const run = asksPage({ asks: [askView("a1", { card: askCard({ more: ["Closed detail."] }) })] });
  const card = shown(run, "ask:a1");
  assert.deepEqual([card.head, card.name, card.buttons], [
    "Asks you site · Captain site on mac-mini #123",
    "Send the fix notice to the client?",
    ["ask-pick Send Recommended", "ask-pick Not yet Wait for the client's reply"],
  ]);
  assert.match(card.html, /data-key="ask:a1" data-kind="ask"/);
  assert.match(card.html, /<span class="ny-tag">#123<\/span>/);
  assert.match(card.html, /<li>The fix shipped in <code>v0\.18\.8<\/code>\.<\/li>/);
  assert.match(card.html, /<details class="ny-more"><summary>More<\/summary><ul><li>Closed detail\.<\/li><\/ul><\/details>/);
  assert.match(card.html, /<p class="ny-q-text">Send the notice\?<\/p>/);
  assert.deepEqual(pressed(card.html), ["ask-pick false", "ask-pick false"], "nothing is picked for the user, the recommendation included");
  assert.match(card.html, /<textarea class="ny-note-field" data-ny-note maxlength="2000" rows="2" placeholder="Note for Captain site \(optional\)" aria-label="Note for Captain site"><\/textarea>/);
  assert.equal(statusOf(card.html), "0 of 1 answered");
  assert.doesNotMatch(card.html, /data-ny="ask-clear"/, "nothing to clear yet");
  const orchestrator = asksPage({ asks: [askView("o1", { card: askCard({ tag: undefined }), asker: { role: "global_orchestrator", project: undefined } })] });
  assert.equal(shown(orchestrator, "ask:o1").head, "Asks you site · the Orchestrator on mac-mini");
});

test("a pick answers the card at once with answer_ask, and the card folds to one line once every question is answered", async () => {
  const run = asksPage({ asks: [askView("a1")] });
  run("needsYouLayout(needsYouCards())");
  await act(run, "ask-pick", "ask:a1", { dataset: { question: "send", option: "1" } });
  assert.deepEqual(run.calls(), [{ cmd: "answer_ask", id: "a1", version: 1, reply: { kind: "choice", question: "send", option: 1 } }]);
  assert.deepEqual(JSON.parse(JSON.stringify(run("needsYouAsks[0].answers"))), [answered("send", 1, { rev: 1, at: S - 60 })], "the card reads as the hub answered it");
  const folded = shown(run, "ask:a1");
  assert.match(folded.html, /^<article class="ny-card" data-key="ask:a1" data-kind="answered" data-folded/);
  assert.deepEqual([folded.name, folded.sub, folded.buttons], ["Send the fix notice to the client?", "Answered · queued for Captain site · 1 min ago", ["ask-unfold Change"]]);
  const waiting = asksPage({ asks: [askView("a2", { answers: [answered("send", 0, { at: S - 120, queued: false })] })] });
  assert.equal(shown(waiting, "ask:a2").sub, "Answered · waits for Captain site · 2 min ago", "an answer the hub holds says it waits, never that it was sent");
});

test("a change sends the new option one rev up, a tap on the picked option sends nothing, and Clear withdraws the answer", async () => {
  const run = asksPage({ asks: [askView("a1", { card: twoQuestions, answers: [answered("deploy", 1), answered("tell", 0)] })] });
  run("needsYouLayout(needsYouCards())");
  act(run, "ask-unfold", "ask:a1");
  let card = shown(run, "ask:a1");
  assert.deepEqual(pressed(card.html), ["ask-pick false", "ask-pick true", "ask-pick true", "ask-pick false"]);
  assert.deepEqual(card.buttons, ["ask-pick Today Recommended", "ask-pick Tomorrow", "ask-clear Clear", "ask-pick Yes", "ask-pick No", "ask-clear Clear"]);
  assert.equal(statusOf(card.html), "2 of 2 answered · queued for Captain site");
  await act(run, "ask-pick", "ask:a1", { dataset: { question: "deploy", option: "1" } });
  assert.deepEqual(run.calls(), [], "the option already picked sends nothing");
  await act(run, "ask-pick", "ask:a1", { dataset: { question: "deploy", option: "0" } });
  assert.deepEqual(run.calls(), [{ cmd: "answer_ask", id: "a1", version: 1, reply: { kind: "choice", question: "deploy", option: 0 } }]);
  assert.equal(run("needsYouAsks[0].answers.find((a) => a.question === 'deploy').rev"), 2);
  assert.equal(shown(run, "ask:a1").sub, "Answered · queued for Captain site · 1 min ago", "the change folds the card again");
  act(run, "ask-unfold", "ask:a1");
  await act(run, "ask-clear", "ask:a1", { dataset: { question: "tell" } });
  assert.deepEqual(run.calls().at(-1), { cmd: "answer_ask", id: "a1", version: 1, reply: { kind: "choice", question: "tell", option: null } });
  card = shown(run, "ask:a1");
  assert.match(card.html, /data-kind="ask"/, "a withdrawn answer leaves a question waiting");
  assert.deepEqual(pressed(card.html), ["ask-pick true", "ask-pick false", "ask-pick false", "ask-pick false"]);
  assert.equal(statusOf(card.html), "1 of 2 answered · queued for Captain site");
});

test("a card the agent changed after it was drawn sends nothing, and a refused answer says why on the card", async () => {
  const run = asksPage({ asks: [askView("a1")] });
  run("needsYouLayout(needsYouCards())");
  const reordered = askCard({ qs: [{ id: "send", q: "Send the notice?", opts: [{ label: "Not yet" }, { label: "Send" }], rec: 1 }] });
  run("needsYouAsks = args.asks", { asks: [askView("a1", { card: reordered })] });
  await act(run, "ask-pick", "ask:a1", { dataset: { question: "send", option: "0" } });
  assert.deepEqual(run.calls(), [], "index 0 now means another option");
  assert.equal(statusOf(askHtml(run, "ask:a1")), "The card changed. Read it again before you answer.");
  run("needsYouLayout(needsYouCards())");
  run("globalThis.hub = { hub: async () => { throw 'this needs your password'; } }");
  await act(run, "ask-pick", "ask:a1", { dataset: { question: "send", option: "0" } });
  assert.equal(statusOf(askHtml(run, "ask:a1")), "Not sent: this needs your password");
});

test("an answer names the version of the card as it was drawn, and the hub's refusal of a card replaced since says to read it again", async () => {
  const run = asksPage({ asks: [askView("a1", { card: twoQuestions, version: 3 })] });
  run("needsYouLayout(needsYouCards())");
  await act(run, "ask-pick", "ask:a1", { dataset: { question: "deploy", option: "1" } });
  assert.deepEqual(run.calls(), [{ cmd: "answer_ask", id: "a1", version: 3, reply: { kind: "choice", question: "deploy", option: 1 } }]);
  run("globalThis.hub = { hub: async () => { throw 'the card changed; read it again before you answer'; } }");
  run("needsYouLayout(needsYouCards())");
  await act(run, "ask-pick", "ask:a1", { dataset: { question: "tell", option: "0" } });
  assert.equal(statusOf(askHtml(run, "ask:a1")), "The card changed. Read it again before you answer.");
});

test("a note is sent after 2 s of quiet, once, and a key, a password or a note over 2000 characters is never sent and stays in the field", async () => {
  const run = asksPage({ asks: [askView("a1")] });
  run("needsYouLayout(needsYouCards())");
  run("globalThis.timers = []; globalThis.setTimeout = (fn, ms) => timers.push([fn, ms]); globalThis.clearTimeout = (id) => id && (timers[id - 1][0] = null);");
  const fire = () => run("Promise.all(timers.splice(0).map(([fn]) => fn && fn()))");
  run("needsYouNoteTyped('ask:a1', 'manda')");
  run("needsYouNoteTyped('ask:a1', 'manda amanhã')");
  assert.deepEqual(JSON.parse(JSON.stringify(run("timers.map(([fn, ms]) => [!!fn, ms])"))), [[false, 2000], [true, 2000]], "each key press restarts the 2 s");
  assert.deepEqual(run.calls(), []);
  await fire();
  assert.deepEqual(run.calls(), [{ cmd: "answer_ask", id: "a1", version: 1, reply: { kind: "note", text: "manda amanhã" } }]);
  assert.equal(run("needsYouAsks[0].note"), "manda amanhã");
  assert.equal(statusOf(askHtml(run, "ask:a1")), "Note saved.");

  const refusal = "This looks like a password or key. It was not saved or sent. Put keys in Settings → Keys.";
  for (const typed of ["ok\nsenha: hunter2", "token ghp_EXAMPLEexampleEXAMPLEexample0123456789"]) {
    run("needsYouNoteTyped('ask:a1', args.typed)", { typed });
    await fire();
    const html = askHtml(run, "ask:a1");
    assert.equal(statusOf(html), refusal);
    assert.match(html, /data-ny-note maxlength="2000"[^>]* aria-invalid="true"/, "the field is marked");
    assert.equal(run("needsYouNotes.get('ask:a1')"), typed, "the note stays in the field");
  }
  run("needsYouNoteTyped('ask:a1', args.typed)", { typed: "a".repeat(2001) });
  await fire();
  assert.equal(statusOf(askHtml(run, "ask:a1")), "The note is longer than 2000 characters. It was not saved or sent.");
  assert.equal(run.calls().length, 1, "no refused note reached the hub");
  run("needsYouNoteTyped('ask:a1', args.typed)", { typed: "é".repeat(2000) });
  await fire();
  assert.deepEqual(run.calls().at(-1), { cmd: "answer_ask", id: "a1", version: 1, reply: { kind: "note", text: "é".repeat(2000) } }, "2000 characters is the limit, counted as characters");
});

test("cards with an unanswered question come first, answered ones fold after the decisions, and closed ones go to one collapsed Earlier at the end", () => {
  const push = tab("Tidy the README", { updated: S - 30 });
  const run = asksPage({
    items: [item(push, "approval", { ask: asking("git push") })],
    asks: [
      askView("done", { card: askCard({ title: "Answered one" }), answers: [answered("send", 0)], created_at: S - 50 }),
      askView("waits", { card: askCard({ title: "Waiting one" }), created_at: S - 900 }),
      askView("old", { card: askCard({ title: "Closed one" }), answers: [answered("send", 1)], note: "manda amanhã", state: { kind: "closed", at: S - 3 * 3600, how: "done" } }),
      askView("gone", { card: askCard({ title: "Withdrawn one" }), state: { kind: "closed", at: S - 2 * 86400, how: "withdrawn" } }),
    ],
  });
  assert.deepEqual([...run("needsYouCards().map((c) => c.key)")], ["ask:waits", `thread:${push.key}`, "ask:done"]);
  assert.equal(run("needsYouSummary(needsYouCards())"), "1 thread on 1 machine · 1 card to answer");
  assert.deepEqual([...run("needsYouLayout(needsYouCards()).map((e) => e.key)")], ["ask:waits", `thread:${push.key}`, "ask:done", "earlier"]);
  const earlier = run("needsYouEarlierHtml(needsYouEarlier())");
  assert.match(earlier, /^<details class="ny-earlier" data-key="earlier"><summary>Earlier · 2 cards<\/summary>/, "collapsed: no open attribute");
  assert.deepEqual(
    [...earlier.matchAll(/<li class="ny-earlier-row">([\s\S]*?)<\/li>/g)].map((m) => [...m[1].matchAll(/<span class="[^"]+">([\s\S]*?)<\/span>/g)].map((s) => text(s[1]))),
    [
      ["Closed one", "Send the notice? → Not yet", "Note: “manda amanhã”", "Done · 3 h ago"],
      ["Withdrawn one", "Send the notice? → no answer", "Withdrawn · 2 d ago"],
    ],
  );
  assert.equal(page({})("needsYouEarlier().length"), 0, "no closed card, no Earlier");
});

test("only a card with an unanswered question counts on the badges and the page's count line", () => {
  const run = asksPage({
    asks: [
      askView("a", {}),
      askView("b", { card: twoQuestions, answers: [answered("deploy", 0)] }),
      askView("c", { answers: [answered("send", 0)] }),
      askView("d", { answers: [answered("send", null, { rev: 2 })] }),
      askView("e", { state: { kind: "closed", at: S - 60, how: "done" } }),
    ],
  });
  assert.equal(run("asksWaiting()"), 3, "a, b with one question left, and d whose answer was withdrawn");
  run(`globalThis.unseenReports = () => 0; globalThis.usageNow = () => null; globalThis.machineCounts = () => ({}); var reviewCount = null; ${decl(model, "function navCounts")}`);
  assert.equal(run("navCounts().needsYou"), 3);
  const sidebar = read("gui-sidebar.js");
  run(`globalThis.LOCAL = "local"; globalThis.waitingKindOf = () => null; globalThis.phaseOf = () => "idle"; ${decl(sidebar, "function sidebarSummary")}`);
  assert.equal(run("sidebarSummary().waiting"), 3);
  assert.equal(run("needsYouSummary(needsYouCards())"), "3 cards to answer");
});

test("the hub's push of the cards notifies a new card with a question waiting, never the cards of the first push or an answered one", () => {
  const run = page({});
  run("globalThis.notified = []; globalThis.notifyAsk = (view) => notified.push(view.id);");
  run("onNeedsYouAsks(args.items)", { items: [askView("a1"), askView("a2")] });
  assert.deepEqual([...run("notified")], [], "what waited before the app connected is on the page, not a notification each");
  run("onNeedsYouAsks(args.items)", { items: [askView("a1"), askView("a3"), askView("a4", { answers: [answered("send", 0)] })] });
  assert.deepEqual([...run("notified")], ["a3"]);
  assert.deepEqual([...run("needsYouAsks.map((v) => v.id)")], ["a1", "a3", "a4"]);
  run("onNeedsYouAsks(args.items)", { items: [askView("a1"), askView("a3")] });
  assert.deepEqual([...run("notified")], ["a3"], "a card seen before never notifies again");
});

test("a leftover TabView.questions draws as a card with .ny-option buttons and answers every question through AnswerQuestions as one reply", async () => {
  const waitingCases = JSON.parse(readFileSync(new URL("../crates/core/src/waiting_cases.json", import.meta.url), "utf8"));
  const leftover = waitingCases.cases.find((c) => c.case.startsWith("open questions mid-turn")).view.questions;
  const questions = { ...leftover, questions: [...leftover.questions, { question: "Which screens?", options: [{ label: "Phone" }, { label: "Desktop" }, { label: "Tablet" }], multi_select: true }] };
  const asked = tab("Fix the checkout", { status: "needs-input", message: "Claude has questions", questions, updated: S - 90 }, { project: "site" });
  const run = page({ items: [item(asked, "question", { ask: { kind: "question", text: "Base the fix on main or on release/0.18?", command: null, choices: null, typed: false } })] });
  run("globalThis.sentCalls = []; globalThis.callOn = async (machine, call) => (sentCalls.push([machine, JSON.parse(JSON.stringify(call))]), null);");
  const key = `thread:${asked.key}`;
  run("needsYouLayout(needsYouCards())");
  let card = shown(run, key);
  assert.match(card.html, /data-kind="questions"/);
  assert.deepEqual([card.head, card.name, card.line], ["Questions site · mac-mini", "Fix the checkout", "Checkout redesign"]);
  assert.deepEqual(card.buttons, ["q-pick main Recommended", "q-pick release/0.18", "q-pick Phone", "q-pick Desktop", "q-pick Tablet", "q-send Send answers", "open Open"]);
  assert.equal(card.html.match(/class="ny-option"/g).length, 5);
  assert.match(card.html, /<span class="ny-q-head">Branch<\/span><p class="ny-q-text">Base the fix on main or on release\/0\.18\?<\/p><p class="ny-about">which branch the PR targets<\/p>/);
  assert.match(card.html, /data-ny="q-send" disabled>/, "nothing to send until every question has an answer");
  act(run, "q-pick", key, { dataset: { question: "0", option: "1" } });
  act(run, "q-pick", key, { dataset: { question: "1", option: "2" } });
  act(run, "q-pick", key, { dataset: { question: "1", option: "0" } });
  act(run, "q-pick", key, { dataset: { question: "0", option: "0" } });
  card = shown(run, key);
  assert.deepEqual(pressed(card.html), ["q-pick true", "q-pick false", "q-pick true", "q-pick false", "q-pick true"], "one pick on a question, several on a multi-select one");
  assert.deepEqual(run("sentCalls").length, 0, "a pick sends nothing");
  await act(run, "q-send", key);
  assert.deepEqual(JSON.parse(JSON.stringify(run("sentCalls"))), [
    ["mini", { cmd: "answer_questions", tab: asked.view.id, id: "q-7", reply: { kind: "answered", answers: [{ chosen: ["main"] }, { chosen: ["Phone", "Tablet"] }] } }],
  ]);
  assert.equal(run("needsYouAnswers.get(args.key).state", { key }), "sent");
  const drawn = run("needsYouCardHtml(needsYouShown.get(args.key), needsYouAnswers.get(args.key))", { key });
  assert.doesNotMatch(drawn, /data-ny="q-pick"/, "once answered, the card says so in place of its buttons");
  assert.match(drawn, /Answered\. The thread goes on\./);
});

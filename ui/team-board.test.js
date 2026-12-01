import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
const flush = async () => {
  for (let i = 0; i < 6; i++) await new Promise((resolve) => setImmediate(resolve));
};

const TEAM = { id: "t1", name: "Acme", role: "owner", credential: {} };
const profile = (name, model, effort, access) => ({ name, model: { model }, effort, access, skills: [], tools: [], delivers: "", by: "user", prompt: "" });
const SETUP = {
  profiles: [profile("Implementer", "claude-opus-5-5", "high", "edit"), profile("Tester", "claude-sonnet-5-5", "high", "read_only"), profile("Judge", "claude-opus-5-5", "xhigh", "read_only")],
  builder: { profile: "Implementer", bot: "w-build", soul: "" },
  reviewer: { profile: "Tester", bot: "w-review", soul: "" },
  approver: { profile: "Judge", soul: "" },
  merge_bar: 90,
  max_rounds: 3,
};
const card = (over) => ({ id: "k1", title: "Fix Safari export", brief: "", project: "github.com/acme/site", column: "backlog", turn: null, run: null, person: null, round: 0, round_limit: 3, pr: null, requests: [], report: "", verdict: null, log: [], created_by: "a1", created_at: 1, ...over });

/** The board page over a fake hub: `cards` is what `board` answers, and every op is kept in `sent`. */
function board(cards, setup = SETUP, role = "owner") {
  const sent = [];
  const listeners = {};
  const docListeners = {};
  const view = { dataset: {}, innerHTML: "", contains: () => false };
  const context = {
    console,
    structuredClone,
    document: { body: { dataset: { page: "team-board" } }, activeElement: null, addEventListener: (type, fn) => (docListeners[type] = fn) },
    SHELL_PAGES: {},
    pageView: { addEventListener: (type, fn) => (listeners[type] = fn), querySelector: () => view },
    shellPage: () => "team-board",
    setPage() {},
    headHtml: (title) => `<h1>${title}</h1>`,
    esc: (v) => String(v ?? "").replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`),
    account: { email: "ana@acme.dev" },
    teamsCurrent: () => ({ ...TEAM, role }),
    teamCall: async (op) => {
      sent.push(op);
      if (op.op === "board") return { setup, cards };
      if (op.op === "bots") return [{ workflow: "w-build", name: "Builder bot" }, { workflow: "w-review", name: "Reviewer bot" }];
      if (op.op === "members") return [{ account: "a1", email: "ana@acme.dev", role, groups: [] }];
      if (op.op === "set_board_setup") return op.setup;
      if (op.op === "card_act") return { ...cards.find((c) => c.id === op.card), column: "ready_to_dev", turn: "builder" };
      return [];
    },
  };
  vm.createContext(context);
  for (const name of ["gui-team-store.js", "gui-team-board.js"]) vm.runInContext(read(name), context);
  const show = async () => {
    context.SHELL_PAGES["team-board"].show();
    await flush();
  };
  const click = async (act, id) => {
    const button = { dataset: { wbAct: act }, disabled: false, closest: () => ({ dataset: { card: id } }) };
    listeners.click({ target: { closest: (sel) => (sel === "[data-wb-act]" ? button : null) } });
    await flush();
  };
  const push = async (event) => {
    docListeners["teams:event"]({ detail: { team: "t1", event } });
    await flush();
  };
  const submit = async (name, data) => {
    const form = { dataset: { wbForm: name }, closest: () => null };
    const FormData = function () {
      return Object.entries(data);
    };
    context.FormData = FormData;
    listeners.submit({ target: form, preventDefault() {} });
    await flush();
  };
  return { html: () => view.innerHTML, show, click, push, submit, sent };
}

const column = (html, name) => html.split(`data-column="${name}"`)[1].split("</section>")[0];
const stage = (html, name) => html.split(`data-stage="${name}"`)[1].split("data-stage=")[0];

test("each agent's stage names its agent, worker profile, model and bot once, and a person merges when no Approver sits", async () => {
  const b = board([card({})]);
  await b.show();
  const html = b.html();
  assert.match(stage(html, "build"), /<b>Builder<\/b><span class="wb-profile" title="Worker profile: Implementer · claude-opus-5-5, high">Implementer · claude-opus-5-5, high<\/span><span class="wb-bot">bot Builder bot<\/span>/);
  assert.equal(html.split(`class="wb-board"`)[1].match(/<b>Builder<\/b>/g).length, 1, "the Builder's seat is named once for Ready to dev and In dev");
  assert.match(stage(html, "build"), /data-column="ready_to_dev".*data-column="in_dev"/s, "the queue sits over the active cards");
  assert.match(stage(html, "review"), /<b>Reviewer<\/b>.*Tester · claude-sonnet-5-5, high.*data-column="ready_to_review".*data-column="in_review"/s);
  assert.match(stage(html, "approve"), /<b>A person<\/b> merges the PR/, "no Approver sits");
  assert.doesNotMatch(stage(html, "approve"), /data-column="approving"/, "no Approver and no card approving: no Approving list");
  assert.match(column(html, "backlog"), /Fix Safari export/);
  assert.equal([...html.matchAll(/data-stage="(\w+)"/g)].map((m) => m[1]).join(","), "backlog,build,review,approve,done");
});

test("with an Approver seated, the Approve stage is the Approver's and states the merge bar and the sensitive-data rule", async () => {
  const b = board([], { ...SETUP, approver: { ...SETUP.approver, bot: "w-review" } });
  await b.show();
  const html = stage(b.html(), "approve");
  assert.match(html, /<b>Approver<\/b>.*Judge · claude-opus-5-5, xhigh.*bot Reviewer bot/s);
  assert.match(html, /<div class="wb-rule" title="A change touching keys, tokens, sign-in or personal data: sensitive data goes to a person">Merges at 90\+, else a person decides<\/div>/);
  assert.match(html, /data-column="ready_to_deploy".*data-column="approving"/s);
});

test("an empty list says so, and a seat with no bot says its cards wait", async () => {
  const b = board([], { ...SETUP, reviewer: { ...SETUP.reviewer, bot: undefined } });
  await b.show();
  assert.match(column(b.html(), "ready_to_dev"), /Nothing waiting/);
  assert.match(column(b.html(), "in_dev"), /Nobody working/);
  assert.match(stage(b.html(), "review"), /no bot seated: cards wait here/);
});

test("queueing a backlog card sends the act and moves it to Ready to dev", async () => {
  const b = board([card({})]);
  await b.show();
  await b.click("queue", "k1");
  assert.deepEqual(JSON.parse(JSON.stringify(b.sent.find((op) => op.op === "card_act"))), { op: "card_act", card: "k1", act: { act: "queue" } });
  assert.match(column(b.html(), "ready_to_dev"), /Fix Safari export/);
  assert.doesNotMatch(column(b.html(), "backlog"), /Fix Safari export/);
});

test("a card the Approver did not approve shows its PR, round, score and why it waits on a person in Ready to deploy", async () => {
  const b = board([]);
  await b.show();
  const pr = { number: 12, url: "https://github.com/acme/site/pull/12", branch: "card/k1" };
  await b.push({ kind: "card_changed", card: card({ column: "ready_to_deploy", turn: "approver", round: 2, pr, verdict: { score: 80, bar: 90, reason: "touches sign-in", hints: [], at: 2 }, person: "The Approver scored 80/90 and did not approve the merge: touches sign-in" }) });
  const html = column(b.html(), "ready_to_deploy");
  assert.match(html, /PR #12/);
  assert.match(html, /round 2 of 3/);
  assert.match(html, /80\/90/);
  assert.match(html, /did not approve the merge/);
  assert.match(html, /data-wb-act="merged"[^>]*>Merge!</);
  assert.match(html, /data-wb-act="send_back"/);
});

test("the Approver seat's sensitive-data switch is off by default, saved by the owner with the seats, and named in the Approver's rule once seated", async () => {
  const b = board([]);
  await b.show();
  assert.match(b.html(), /<input name="sensitive_bypass" type="checkbox"><span><b>Approver: merge sensitive changes on the score<\/b>/, "off by default");
  const seats = { "builder-profile": "Implementer", "builder-bot": "w-build", "reviewer-profile": "Tester", "reviewer-bot": "w-review", "approver-profile": "Judge", "approver-bot": "w-review", bar: "90" };
  await b.submit("seats", { ...seats, sensitive_bypass: "on" });
  assert.equal(b.sent.find((op) => op.op === "set_board_setup").setup.approver.sensitive_bypass, true);
  assert.match(b.html(), /name="sensitive_bypass" type="checkbox" checked/);
  assert.match(stage(b.html(), "approve"), /title="A change touching keys, tokens, sign-in or personal data: sensitive data merges on the score too"/);
  await b.submit("seats", seats);
  assert.equal(b.sent.filter((op) => op.op === "set_board_setup").at(-1).setup.approver.sensitive_bypass, false, "unchecked turns it off");
});

test("a member sees no switch, and a card shows when the sensitive-data rule held it or was bypassed", async () => {
  const b = board([], SETUP, "member");
  await b.show();
  assert.doesNotMatch(b.html(), /sensitive_bypass/);
  const pr = { number: 12, url: "https://github.com/acme/site/pull/12", branch: "card/k1" };
  const sensitive = ["src/keys.rs", "store_key"];
  await b.push({ kind: "card_changed", card: card({ id: "held", column: "ready_to_deploy", turn: "approver", pr, verdict: { score: 93, bar: 90, reason: "tested", hints: [], at: 2 }, sensitive, sensitive_bypass: false, person: "touches sensitive data" }) });
  await b.push({ kind: "card_changed", card: card({ id: "bypassed", column: "done", pr, verdict: { score: 93, bar: 90, reason: "tested", hints: [], at: 2 }, sensitive, sensitive_bypass: true }) });
  assert.match(column(b.html(), "ready_to_deploy"), /data-pass="false"[^>]*>93\/90/);
  assert.doesNotMatch(column(b.html(), "ready_to_deploy"), /bypassed/);
  assert.match(column(b.html(), "done"), /data-pass="true"[^>]*>93\/90/);
  assert.match(column(b.html(), "done"), /Sensitive-data rule bypassed by the Approver's setting: src\/keys.rs, store_key/);
});

test("index.html loads gui-team-board.js and its styles", () => {
  const html = read("index.html");
  assert.ok(html.includes('<script src="gui-team-board.js"></script>'));
  assert.ok(html.includes('<link rel="stylesheet" href="gui-team-board.css">'));
});

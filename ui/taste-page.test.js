import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
const fixture = JSON.parse(read("taste.fixture.json"));
const { economical, balanced } = fixture.presets;
const SITE = "github.com/acme/site";
const tastesWith = (over = {}) => ({ orchestrator: balanced, captains: balanced, projects: {}, ...over });
const esc = (text) => String(text ?? "").replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
const unesc = (text) => text.replace(/&#(\d+);/g, (_, code) => String.fromCharCode(Number(code)));

const group = (key, label, over = {}) => ({ key, label, runs: 0, done: 0, failed: 0, limited: 0, cancelled: 0, accepted: 0, redone: 0, wall_ms: 0, median_wall_ms: 0, cost_usd: 0, priced: 0, tokens_in: 0, tokens_out: 0, box_usd: 0, box_ms: 0, ...over });
const noStats = (days) => ({ days, since: 0, totals: group("all", "All tasks"), by_model: [], by_provider: [], by_project: [], by_delegator: [], by_outcome: [], slowest: [], priciest: [] });
const openTabs = ["m-mini/tab-7"];

/** The page in a vm: `answer(cmd, args)` plays the backend, and each control is found in the HTML
 * the page last drew, so a click only reaches what a user could see. */
function page({ answer = () => tastesWith(), projects = {}, machineViews = null, skills = {}, chat = async () => "tab-1", stats = () => noStats(7), tabs = [] } = {}) {
  const listeners = {};
  const threads = [];
  const drawn = [];
  const calls = [];
  const opened = [];
  const timers = [];
  const context = {
    document: { body: { dataset: { page: "taste" } }, activeElement: null },
    pageView: { addEventListener: (type, fn) => (listeners[type] = [...(listeners[type] ?? []), fn]), contains: () => false, querySelector: () => null, querySelectorAll: () => [] },
    SHELL_PAGES: {},
    setPage: (html) => drawn.push(html),
    headHtml: (title, rest = "") => `<header><h1>${title}</h1>${rest}</header>`,
    icon: (name) => `<svg data-icon="${name}"></svg>`,
    esc,
    connectorCall: async (cmd, args = {}) => {
      if (cmd === "delegation_stats") return stats(args.days);
      calls.push([cmd, JSON.parse(JSON.stringify(args))]);
      return answer(cmd, args);
    },
    tabByKey: (key) => (openTabs.includes(key) ? { key } : null),
    tabs,
    keyOf: (machine, tab) => `${machine}/${tab}`,
    tell: () => {},
    onlineMachines: () => Object.keys(projects),
    LOCAL: "local",
    machines: new Map(Object.entries(machineViews ?? Object.fromEntries(Object.keys(projects).map((id) => [id, { online: true, name: id }]))).map(([id, view]) => [id, { view }])),
    machineName: (id) => id,
    globalHostMachine: () => Object.keys(projects)[0] ?? "mm",
    globalSettings: { name: "Atlas" },
    callOn: async (machine, call) => {
      if (call.cmd === "skills") return skills[machine] ?? null;
      if (call.cmd === "open_taste_chat") return (opened.push([machine, JSON.parse(JSON.stringify(call))]), chat(machine, call));
      return projects[machine];
    },
    revealTab: async (machine, id) => (threads.push([machine, id]), { machine, id }),
    startTab: (tab) => opened.push(["start", tab]),
    claudeModels: () => [
      { slug: "claude-opus-5-5", name: "Claude Opus 5.5" },
      { slug: "claude-sonnet-5-5", name: "Claude Sonnet 5.5" },
      { slug: "claude-opus-5", name: "Claude Opus 5", legacy: true },
    ],
    antigravityModels: () => [],
    goModels: () => [
      { slug: "glm-5.3", name: "GLM-5.3", legacy: true },
      { slug: "deepseek-v4.1-flash", name: "DeepSeek V4.1 Flash", legacy: true },
    ],
    OPENCODE_GO_MODELS: [
      { slug: "glm-5.3", name: "GLM-5.3", legacy: true },
      { slug: "deepseek-v4.1-flash", name: "DeepSeek V4.1 Flash", legacy: true },
    ],
    setTimeout: (fn) => timers.push(fn),
    clearTimeout: () => {},
  };
  vm.createContext(context);
  const skillsSrc = read("gui-skills.js").split("\n");
  const line = (start) => skillsSrc.find((l) => l.startsWith(start));
  vm.runInContext(`${line("const baseName = ")}\n${line("const scopeLabel = ")}\n${read("global-orchestrator.js")}\n${read("taste.js")}\n${read("delegation.js")}\n${read("gui-reviewer.js")}\n${read("gui-profiles.js")}\n${read("gui-taste.js")}\n${read("gui-delegation.js")}`, context);
  const html = () => drawn.at(-1);
  const control = (pattern) => {
    const tag = [...html().matchAll(/<(?:button|select|input|form)\b[^>]*>/g)].map((m) => m[0]).find((t) => pattern.test(t));
    assert.ok(tag, `the page draws a control matching ${pattern}`);
    const dataset = Object.fromEntries([...tag.matchAll(/\bdata-([\w-]+)(?:="([^"]*)")?/g)].map(([, k, v]) => [k.replace(/-(\w)/g, (_, c) => c.toUpperCase()), unesc(v ?? "")]));
    return { dataset, disabled: /\sdisabled[\s>]/.test(tag) };
  };
  const settle = () => new Promise((resolve) => setImmediate(resolve));
  const fire = (type, event) => listeners[type].forEach((fn) => fn(event));
  return {
    context,
    calls,
    opened,
    threads,
    timers,
    html,
    control,
    settle,
    show: async () => (context.SHELL_PAGES.taste.show(), settle()),
    click: async (pattern) => (fire("click", { target: { closest: () => control(pattern) } }), settle()),
    place: async (list, value) => (fire("change", { target: { value, dataset: { placeAdd: list }, matches: (sel) => sel === "[data-place-add]" } }), settle()),
    pick: (attr, value, dataset = {}) => fire("change", { target: { value, dataset, matches: (sel) => sel === `[${attr}]` } }),
    pickEffort: async (target) => (fire("change", { target }), settle()),
    type: (value) => fire("input", { target: { value, matches: (sel) => sel === "[data-note-input]" } }),
    submit: () => fire("submit", { target: { matches: (sel) => sel === "[data-note-form]" }, preventDefault() {} }),
    typeArea: (value) => fire("input", { target: { value, matches: (sel) => sel === "[data-area-input]" } }),
    submitArea: () => fire("submit", { target: { matches: (sel) => sel === "[data-area-form]" }, preventDefault() {} }),
    submitSkill: (name) => fire("submit", { target: { matches: (sel) => sel === "[data-skill-form]", querySelector: () => ({ value: name }) }, preventDefault() {} }),
    fill: (field, value) => fire("input", { target: { value, dataset: { wpField: field }, matches: (sel) => sel === "[data-wp-field]" } }),
    submitProfile: async () => (fire("submit", { target: { matches: (sel) => sel === "[data-wp-form]" }, preventDefault() {} }), settle()),
  };
}

const balancedBrief = () => fixture.briefs[1].brief.split("\n");
const lines = (html) => [...html.matchAll(/<div class="taste-line( flash)?">([^<]*)<\/div>/g)].map(([, flash, text]) => `${flash ? "* " : ""}${unesc(text)}`);

test("the page opens on the base rule with its brief, cost and speed, and a tab per project", async () => {
  const p = page({
    projects: {
      mm: [{ path: "/p/site", name: "site", repo: SITE }, { path: "/p/scratch", name: "scratch" }],
      mb: [{ path: "/q/api", name: "api", repo: "github.com/acme/api" }, { path: "/q/site", name: "site", repo: SITE }],
    },
  });
  await p.show();
  const html = p.html();
  assert.deepEqual([...html.matchAll(/data-act="scope"[^>]*aria-pressed="(\w+)">([^<]+)</g)].map(([, on, label]) => `${label}${on === "true" ? " (on)" : ""}`), [
    "Base rule (on)",
    "Captain api",
    "Captain site",
  ]);
  assert.match(html, /<button type="button" class="taste-card active" data-act="profile" data-profile="balanced" aria-pressed="true"><b>Balanced<\/b>/);
  assert.match(html, /<span class="taste-quiet">The Atlas, every Captain and every project use it\.<\/span>/);
  assert.match(html, /<h2>What the Atlas and every Captain receive<\/h2>/);
  assert.doesNotMatch(html, /data-kind="orchestrator"/, "the orchestrator has no tab of its own");
  assert.deepEqual(lines(html), balancedBrief());
  assert.match(html, /title="A rough estimate from each model's cost tier">\$0\.70–1\.46</);
  assert.match(html, /aria-label="Speed 2 of 3"/);
  assert.doesNotMatch(html, /taste-foot/);
  assert.doesNotMatch(html, /inherited|changed here/);
});

test("Loading shows while the first read runs, and an older hub asks for an update", async () => {
  let fail;
  const p = page({ answer: () => new Promise((_, reject) => (fail = reject)) });
  p.context.SHELL_PAGES.taste.show();
  assert.match(p.html(), /<p class="taste-state">Loading…<\/p>/);
  fail(new Error("this hub runs pinned 0.17.20, which can't answer that: unknown variant `get_tastes`"));
  await p.settle();
  assert.match(p.html(), /<p class="taste-state error">Update pinned on the hub to change the way of working.<\/p>/);
});

test("an edit flashes the lines it changed, makes the profile Custom and shows the footer", async () => {
  const p = page();
  await p.show();
  await p.click(/aria-label="More workers at once"/);
  const html = p.html();
  assert.deepEqual(lines(html), ["* Run up to 6 workers at once.", ...balancedBrief().slice(1)]);
  assert.match(html, /<div class="taste-card custom active"><b>Custom<\/b>/);
  assert.match(html, /<span class="taste-unsaved">Unsaved changes<\/span>/);
  await p.click(/data-act="profile" data-profile="balanced"/);
  assert.deepEqual(lines(p.html()), ["* Run up to 5 workers at once.", ...balancedBrief().slice(1)]);
  assert.doesNotMatch(p.html(), /taste-foot/, "back to the saved tastes, nothing to save");
});

test("a project tab marks only the fields changed there, and Reset inherits again", async () => {
  const p = page({ answer: () => tastesWith({ projects: { [SITE]: { parallel: 6 } } }) });
  await p.show();
  await p.click(/data-act="scope" data-kind="project"/);
  let html = p.html();
  assert.match(html, /<span class="taste-quiet">Inherits from the base rule\.<\/span>/);
  assert.match(html, /<h2>What the Captain receives<\/h2>/);
  assert.match(html, /<span>Workers at once<\/span><span class="taste-tag changed">changed here<\/span><button type="button" class="taste-reset" data-act="reset" data-field="parallel"/);
  assert.equal(html.match(/changed here/g).length, 1, "only the project's own field is tagged");
  assert.doesNotMatch(html, /inherited/);
  assert.match(html, /<div class="taste-label"><span>Strategy<\/span><\/div>/);
  assert.equal(lines(html)[0], "Run up to 6 workers at once.");
  await p.click(/data-act="reset" data-field="parallel"/);
  html = p.html();
  assert.match(html, /<div class="taste-label"><span>Workers at once<\/span><\/div>/);
  assert.doesNotMatch(html, /changed here/);
  assert.equal(lines(html)[0], "* Run up to 5 workers at once.");
  assert.match(html, /aria-pressed="true"[^>]*>Captain site</, "an offline project's tab stays open once its patch is gone");
  assert.match(html, /Unsaved changes/);
});

test("the orchestrator's own name heads the page and the base rule's preview", async () => {
  const p = page();
  await p.show();
  assert.match(p.html(), /<p class="taste-sub">One base rule for how the Atlas, every Captain and every project split work, pick models and ask for your input. A project changes only what it sets.<\/p>/);
  assert.match(p.html(), /<h2>What the Atlas and every Captain receive<\/h2>/);
});

test("Chat to adjust opens a thread on the tab's scope, in the project's folder when it has one", async () => {
  const p = page({ projects: { mm: [{ path: "/p/scratch", name: "scratch" }], mb: [{ path: "/q/site", name: "site", repo: SITE }] } });
  await p.show();
  assert.match(p.html(), /<button type="button" class="outline taste-chat" data-act="chat"><svg data-icon="message-square"><\/svg>Chat to adjust<\/button>/);
  await p.click(/class="outline taste-chat"/);
  await p.click(/data-act="scope" data-kind="project"/);
  await p.click(/class="outline taste-chat"/);
  assert.deepEqual(p.opened, [
    ["mm", { cmd: "open_taste_chat", scope: { kind: "captains" } }],
    ["start", { machine: "mm", id: "tab-1" }],
    ["mb", { cmd: "open_taste_chat", scope: { kind: "project", repo: SITE }, path: "/q/site" }],
    ["start", { machine: "mb", id: "tab-1" }],
  ]);
});

test("Chat to adjust on a machine that predates it asks to update that machine", async () => {
  const p = page({ projects: { mm: [] }, chat: async () => Promise.reject(new Error("unknown variant `open_taste_chat`")) });
  await p.show();
  await p.click(/class="outline taste-chat"/);
  assert.match(p.html(), /<span class="taste-error" role="alert">Update pinned on mm to chat about the way of working.<\/span>/);
  assert.doesNotMatch(p.html(), /Opening…/);
});

test("Skills lists each skill with where it lives, toggles it, and adds one the machines have", async () => {
  const p = page({
    answer: () => tastesWith({ captains: { ...balanced, skills: [{ name: "tdd", enabled: true }] } }),
    projects: { mm: [] },
    skills: { mm: { copies: [
      { key: "tdd", scope: { kind: "personal" }, description: "Write the failing test first." },
      { key: "deploy", scope: { kind: "plugin", plugin: "ops" }, description: "Ship it." },
    ] } },
  });
  await p.show();
  let html = p.html();
  assert.match(html, /<code>tdd<\/code><span class="taste-chip">Personal<\/span><\/span><span class="taste-skill-about">Write the failing test first.<\/span>/);
  assert.match(html, /aria-checked="true" aria-label="Use the tdd skill" data-act="skill" data-skill="0"/);
  assert.match(html, /data-act="adding">Add skill<\/button><button type="button" class="taste-link" data-act="chat">Create by chatting<\/button>/);
  await p.click(/aria-label="Use the tdd skill"/);
  assert.match(p.html(), /aria-checked="false" aria-label="Use the tdd skill"/);
  await p.click(/data-act="adding"/);
  assert.match(p.html(), /<select data-skill-pick><option value="deploy">deploy<\/option><\/select>/, "only skills not on the list yet");
  p.submitSkill("deploy");
  html = p.html();
  assert.doesNotMatch(html, /data-skill-form/);
  assert.match(html, /<code>deploy<\/code><span class="taste-chip">Plugin ops<\/span>/);
  assert.match(html, /aria-checked="true" aria-label="Use the deploy skill"/);
});

test("a session's change reaches the open page without a reload", async () => {
  let stored = tastesWith();
  const p = page({ answer: () => stored });
  await p.show();
  assert.equal(lines(p.html())[0], "Run up to 5 workers at once.");
  stored = tastesWith({ captains: { ...balanced, parallel: 2 } });
  p.context.tastesChanged();
  await p.settle();
  assert.equal(lines(p.html())[0], "Run up to 2 workers at once.");
  assert.doesNotMatch(p.html(), /Unsaved changes/);
});

test("Save sends the changes in order, takes the last answer and shows the toast", async () => {
  const answers = {
    get_tastes: tastesWith({ projects: { [SITE]: { parallel: 6 } } }),
    set_taste: tastesWith({ captains: { ...balanced, second_opinion: true }, projects: { [SITE]: { parallel: 6 } } }),
    reset_taste_field: tastesWith({ captains: { ...balanced, second_opinion: true, parallel: 1 } }),
  };
  const p = page({ answer: (cmd) => answers[cmd], projects: { mm: [{ path: "/p/site", name: "site", repo: SITE }] } });
  await p.show();
  await p.click(/aria-label="Second opinion on risky changes"/);
  await p.click(/data-act="scope" data-kind="project"/);
  await p.click(/data-act="reset" data-field="parallel"/);
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls.slice(1), [
    ["set_taste", { scope: { kind: "captains" }, patch: { second_opinion: true } }],
    ["reset_taste_field", { scope: { kind: "project", repo: SITE }, field: "parallel" }],
  ]);
  const html = p.html();
  assert.doesNotMatch(html, /taste-foot/);
  assert.match(html, /<span class="taste-toast" role="status"><svg data-icon="check"><\/svg>Saved. New sessions start with it.<\/span>/);
  assert.match(html, /aria-checked="true" aria-label="Second opinion on risky changes"/);
  assert.equal(lines(html).at(-1), "Have another model review a risky change before it goes ahead.");
  assert.equal(p.timers.length, 1, "the toast goes away by itself");
  await p.click(/data-act="scope" data-kind="captains"/);
  assert.equal(lines(p.html())[0], "Run one worker at a time.", "the backend's answer is the new draft");
});

test("a failed save keeps the draft, says why, and the next save sends only what is left", async () => {
  let refuse = true;
  const p = page({
    answer: (cmd, args) => {
      if (cmd === "get_tastes") return tastesWith();
      if (args.scope.kind === "project" && refuse) throw new Error("the model ladder needs at least one model");
      return tastesWith({ captains: economical });
    },
    projects: { mm: [{ path: "/p/site", name: "site", repo: SITE }] },
  });
  await p.show();
  await p.click(/data-profile="economical"/);
  await p.click(/data-act="scope" data-kind="project"/);
  await p.click(/aria-label="Less workers at once"/);
  await p.click(/data-act="save"/);
  let html = p.html();
  assert.match(html, /<span class="taste-unsaved">Unsaved changes<\/span><span class="taste-error" role="alert">the model ladder needs at least one model<\/span>/);
  assert.equal(lines(html)[0], "Run one worker at a time.", "the draft stands");
  refuse = false;
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls.slice(1).map(([cmd, args]) => `${cmd} ${args.scope.kind}`), ["set_taste captains", "set_taste project", "set_taste project"]);
});

test("a reload keeps unsaved edits over what another device saved meanwhile, and a save sends only the edits", async () => {
  let stored = tastesWith({ projects: { [SITE]: { parallel: 6 } } });
  const p = page({ answer: (cmd, args) => (cmd === "get_tastes" ? stored : stored), projects: { mm: [{ path: "/p/site", name: "site", repo: SITE }] } });
  await p.show();
  await p.click(/data-act="set" data-field="autonomy" data-value="ask_first"/);
  stored = tastesWith({ captains: { ...balanced, parallel: 7 }, projects: { [SITE]: { parallel: 6, context: ["Releases go out on Fridays."] } } });
  await p.show();
  assert.equal(lines(p.html())[0], "Run up to 7 workers at once.", "the other device's change of the base rule shows");
  assert.match(p.html(), /Unsaved changes/, "the autonomy edit is still unsaved");
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls.filter(([cmd]) => cmd !== "get_tastes"), [["set_taste", { scope: { kind: "captains" }, patch: { autonomy: "ask_first" } }]]);
});

test("the ladder adds from the catalog, moves and removes rungs, and keeps the last one", async () => {
  const p = page({ answer: () => tastesWith({ captains: { ...balanced, ladder: [{ model: "glm-5.3" }] } }) });
  await p.show();
  assert.ok(p.control(/aria-label="Remove GLM-5.3 from the ladder"/).disabled);
  assert.match(p.html(), /<option value="glm-5.3" title="glm-5.3" disabled>GLM-5.3<\/option>/);
  p.pick("data-add-model", "claude-opus-5-5");
  await p.click(/aria-label="Move Claude Opus 5.5 up"/);
  const names = () => [...p.html().matchAll(/<span class="name" title="([^"]+)">([^<]+)</g)].map(([, slug, name]) => `${name} (${slug})`);
  assert.deepEqual(names(), ["Claude Opus 5.5 (claude-opus-5-5)", "GLM-5.3 (glm-5.3)"]);
  assert.equal(lines(p.html())[1], "* Start each worker on claude-opus-5-5, and when it fails twice move it one rung up the ladder: glm-5.3.");
  await p.click(/aria-label="Remove Claude Opus 5.5 from the ladder"/);
  assert.deepEqual(names(), ["GLM-5.3 (glm-5.3)"]);
  p.pick("data-hard-model", "grok-4.7\ncursor");
  assert.match(p.html(), /<option value="grok-4.7\ncursor" selected>grok-4.7 through cursor<\/option>/);
});

test("a context note joins the brief and keeps what was typed across other edits", async () => {
  const p = page();
  await p.show();
  p.type("  Releases go out on Fridays. ");
  await p.click(/aria-label="Review each diff before accepting"/);
  assert.match(p.html(), /data-note-input value="  Releases go out on Fridays. "/);
  p.submit();
  const html = p.html();
  assert.match(html, /<li><span>Releases go out on Fridays.<\/span><button type="button" class="taste-icon" data-act="unnote" data-note="0" aria-label="Remove note">/);
  assert.equal(lines(html).at(-1), "* Releases go out on Fridays.");
  assert.match(html, /data-note-input value=""/);
});

test("showing the page again keeps a dirty draft over a fresh read, and a failed read says so in the footer", async () => {
  let read = () => tastesWith();
  const p = page({ answer: () => read() });
  await p.show();
  await p.click(/aria-label="More workers at once"/);
  read = () => tastesWith({ captains: { ...balanced, autonomy: "ask_first" } });
  await p.show();
  assert.equal(lines(p.html())[0], "Run up to 6 workers at once.");
  assert.match(p.html(), /Unsaved changes/);
  await p.click(/data-act="discard"/);
  assert.equal(lines(p.html())[3], "Ask the user before you open a pull request or delete data.", "Discard goes back to the fresh read");
  read = () => Promise.reject(new Error("hub offline"));
  await p.show();
  assert.match(p.html(), /<footer class="taste-foot"><span class="taste-error" role="alert">hub offline<\/span>/);
  assert.equal(lines(p.html())[0], "Run up to 5 workers at once.", "the last read stays on screen");
});

const limits = { tier: "high", default_effort: null, max_effort: "max", budget_cents: 0, time_limit_min: 480, box_budget_cents: 0 };
const limited = (over = {}) => tastesWith({ orchestrator: { ...balanced, ...limits }, captains: { ...balanced, ...limits }, ...over });

test("the base rule's delegation limits show their values, and editing them saves only what changed", async () => {
  const p = page({ answer: (cmd, args) => (cmd === "get_tastes" ? limited() : limited({ captains: { ...balanced, ...limits, ...args.patch } })) });
  await p.show();
  let html = p.html();
  assert.match(html, /<h2>Delegation limits<\/h2><p>pinned holds every worker to these. A call past them is refused, and a worker past its time or budget is stopped.<\/p>/);
  assert.match(html, /data-field="tier" data-value="high" aria-pressed="true"/);
  assert.match(html, /<span>Time limit per worker<\/span>(?:(?!<output).)*<output aria-live="polite">8 h<\/output>/s);
  assert.match(html, /<span>Budget per worker<\/span>(?:(?!<output).)*<output aria-live="polite">No cap<\/output>/s);
  assert.ok(p.control(/aria-label="Less budget per worker"/).disabled, "no cap is the lowest a budget goes");
  assert.match(html, /<select data-effort="default_effort"><option value="" selected>The model's own<\/option>/);

  await p.click(/data-field="tier" data-value="mid"/);
  await p.click(/aria-label="Less time per worker"/);
  await p.click(/aria-label="More budget per worker"/);
  await p.click(/aria-label="More budget per worker"/);
  await p.pickEffort({ value: "medium", dataset: { effort: "default_effort" }, matches: (sel) => sel === "[data-effort]" });
  html = p.html();
  assert.match(html, /<output aria-live="polite">6 h<\/output>/);
  assert.match(html, /<output aria-live="polite">US\$ 1.00<\/output>/);
  assert.match(html, /class="taste-card active" data-act="profile" data-profile="balanced"/, "a limit other than workers at once leaves the profile as it was");
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls.at(-1), ["set_taste", { scope: { kind: "captains" }, patch: { tier: "mid", default_effort: "medium", budget_cents: 100, time_limit_min: 360 } }]);
});

test("lowering the most effort below the default brings the default down", async () => {
  const p = page({ answer: () => limited({ captains: { ...balanced, ...limits, default_effort: "xhigh" } }) });
  await p.show();
  const target = { value: "high", dataset: { effort: "max_effort" }, matches: (sel) => sel === "[data-effort]" };
  await p.pickEffort(target);
  const html = p.html();
  assert.match(html, /<select data-effort="default_effort">(?:(?!<\/select>).)*<option value="high" selected>/s);
  assert.match(html, /<select data-effort="max_effort">(?:(?!<\/select>).)*<option value="high" selected>/s);
});

test("a project tab marks a limit changed here, and the base rule tab draws every limit and workers at once once", async () => {
  const p = page({ answer: () => limited({ projects: { [SITE]: { box_budget_cents: 300 } } }) });
  await p.show();
  await p.click(/data-act="scope" data-kind="project"/);
  let html = p.html();
  assert.match(html, /<span>Box budget<\/span><span class="taste-tag changed">changed here<\/span><button type="button" class="taste-reset" data-act="reset" data-field="box_budget_cents"/);
  assert.match(html, /<output aria-live="polite">US\$ 3.00<\/output>/);
  assert.match(html, /<div class="taste-label"><span>Model tier<\/span><\/div>/, "an inherited limit carries no tag");
  await p.click(/data-act="scope" data-kind="captains"/);
  html = p.html();
  assert.doesNotMatch(html, /starts no workers itself/);
  assert.match(html, /data-field="tier"/);
  assert.equal(html.match(/aria-label="More workers at once"/g).length, 1, "workers at once shows once, under the limits");
});

test("a hub too old for delegation limits says so instead of drawing empty fields", async () => {
  const p = page();
  await p.show();
  assert.match(p.html(), /Update pinned on the hub to set the other delegation limits\./);
  assert.match(p.html(), /aria-label="More workers at once"/, "workers at once, which every hub has, stays");
});

const statsFor = (days) => ({
  ...noStats(days),
  totals: group("all", "All tasks", { runs: 5, done: 2, failed: 1, limited: 2, accepted: 1, redone: 1, median_wall_ms: 30 * 60000, cost_usd: 9.5, priced: 4, box_usd: 0.5, box_ms: 40 * 60000, tokens_in: 2_400_000, tokens_out: 52_000, limits: { time: 2 } }),
  by_model: [
    group("claude-opus-5-5", "claude-opus-5-5", { runs: 3, done: 1, limited: 2, median_wall_ms: 120 * 60000, cost_usd: 9, priced: 3, limits: { time: 2 } }),
    group("glm-5.3", "glm-5.3", { runs: 2, done: 1, failed: 1, median_wall_ms: 5 * 60000, cost_usd: 0.5, priced: 1, box_usd: 0.5, box_ms: 40 * 60000 }),
  ],
  by_outcome: [group("done", "Done", { runs: 2, done: 2 }), group("limit", "Stopped by a limit", { runs: 2, limited: 2, limits: { time: 2 } })],
  slowest: [
    { id: "task-1", title: "Profile the sync", machine: "m-mini", machine_name: "Mac mini", thread: "tab-7", model: "claude-opus-5-5", delegator: "Captain site", outcome: "limit", limit: "time", wall_ms: 120 * 60000, ended: 1 },
    { id: "task-2", title: "Old thread", machine: "m-book", machine_name: "MacBook", thread: "tab-1", model: "glm-5.3", delegator: "Global orchestrator", outcome: "done", wall_ms: 5 * 60000, ended: 1 },
  ],
});

test("delegation metrics show totals, a hint per breakdown naming the limit it tunes, and links to open threads", async () => {
  const asked = [];
  const p = page({ stats: (days) => (asked.push(days), statsFor(days)) });
  await p.show();
  const html = p.html();
  assert.deepEqual(asked, [7], "the page opens on 7 days");
  assert.match(html, /<h2>Delegation metrics<\/h2>/);
  assert.deepEqual([...html.matchAll(/<dt>([^<]+)<\/dt><dd>([^<]+)<\/dd>/g)].map(([, k, v]) => `${k}: ${unesc(v)}`), [
    "Tasks: 5",
    "Done: 2 · 40%",
    "Median time: 30 min",
    "Spend: $10.00",
    "Tokens in / out: 2.4M / 52k",
    "Accepted / redone: 1 / 1",
  ]);
  const hints = [...html.matchAll(/<li>([^<]+) <span class="delegation-tune">→ ([^<]+)<\/span><\/li>/g)].map(([, text, field]) => `${unesc(text)} → ${unesc(field)}`);
  assert.deepEqual(hints, [
    "2 of 3 claude-opus-5-5 tasks hit the time limit → Time limit",
    "1 of 2 glm-5.3 tasks failed → Tier",
    "$0.50 on boxes over 40 min → Upstash Box budget",
    "2 of 2 tasks hit the time limit → Time limit",
  ]);
  assert.match(html, /data-act="delegation-open" data-machine="m-mini" data-tab="tab-7">Profile the sync<\/button>/);
  assert.match(html, /<span class="delegation-title">Old thread<\/span>/, "a thread no longer open is not a link");
  await p.click(/data-act="delegation-open"/);
  assert.deepEqual(p.threads, [["m-mini", "tab-7"]]);
  await p.click(/data-act="delegation-days" data-days="30"/);
  assert.deepEqual(asked, [7, 30]);
  assert.match(p.html(), /data-days="30" aria-pressed="true">30 d</);
  assert.equal(p.calls.filter(([cmd]) => cmd !== "get_tastes").length, 0, "reading metrics saves nothing");
});

test("delegation metrics say when nothing ended and when the hub is too old", async () => {
  const empty = page();
  await empty.show();
  assert.match(empty.html(), /No delegated task ended in this period\./);
  const old = page({ stats: () => Promise.reject(new Error("unknown variant `delegation_stats`")) });
  await old.show();
  assert.match(old.html(), /Update pinned on the hub to see delegation metrics\./);
});

const MACHINES = { "m-mini": { online: true, name: "mac-mini", state: { workers: 2, workers_at_once: 5 } }, "m-vps": { online: false, name: "lypes-vps" }, "m-book": { online: true, name: "MacBook" } };
const withPlacement = (placement) => ({ answer: () => tastesWith({ placement }), machineViews: MACHINES });
const none = { prefer: [], avoid: [], heavy: "worktree" };
const listOf = (html, label) => {
  const [, body = ""] = new RegExp(`aria-label="${label}">(.*?)</(?:ol|ul)>`, "s").exec(html) ?? [];
  return [...body.matchAll(/<li[^>]*>.*?<span class="name"[^>]*>(?:<s>)?([^<]+)/gs)].map(([, name]) => name);
};

test("Placement lists Prefer in order and Avoid, by machine name, with each machine's state", async () => {
  const p = page(withPlacement({ prefer: ["m-vps", "m-mini"], avoid: ["m-book"], heavy: "worktree" }));
  await p.show();
  const html = p.html();
  assert.deepEqual(listOf(html, "Prefer"), ["lypes-vps", "mac-mini"]);
  assert.deepEqual(listOf(html, "Avoid"), ["MacBook"]);
  assert.match(html, /<span class="pos">1<\/span><span class="name" title="m-vps">lypes-vps<\/span><span class="taste-chip" data-state="offline">offline<\/span>/);
  assert.match(html, /data-state="online">online<\/span><span class="taste-quiet mach-meta">2 of 5 workers<\/span>/);
  assert.match(html, /data-act="pmove" data-id="m-vps" data-step="-1" aria-label="Move lypes-vps up" disabled/);
  assert.match(html, /aria-label="Move lypes-vps down">/);
  assert.match(html, /data-act="pheavy" data-value="worktree" aria-pressed="true">A worker in its own worktree/);
  assert.match(html, /If no machine fits, the worker runs on the machine that asked, and the reason is shown\./);
  assert.match(html, /CPU is over 90% for 1 minute or it has under 2 GB of memory free\./);
  assert.match(html, /A machine with under 10 GB of disk free takes no heavy worker\./);
  assert.doesNotMatch(html, /data-act="[^"]*"[^>]*data-field="when_none"|Fail and say why/, "falling back to the asking machine has no switch");
  assert.doesNotMatch(html, /Nothing is preferred or avoided/);
  await p.click(/data-act="pmove" data-id="m-mini" data-step="-1"/);
  assert.deepEqual(listOf(p.html(), "Prefer"), ["mac-mini", "lypes-vps"]);
});

test("an empty policy says every worker runs where it was asked", async () => {
  const p = page(withPlacement(none));
  await p.show();
  assert.match(p.html(), /Nothing is preferred or avoided, so every worker runs on the machine it was asked on\./);
  assert.deepEqual([listOf(p.html(), "Prefer"), listOf(p.html(), "Avoid")], [[], []]);
  assert.doesNotMatch(p.html(), /taste-foot/);
});

test("a machine the account lost shows struck out with a way to remove it", async () => {
  const p = page(withPlacement({ prefer: ["m-gone", "m-mini"], avoid: [], heavy: "worktree" }));
  await p.show();
  assert.match(p.html(), /<li class="gone"><span class="pos">1<\/span><span class="name" title="m-gone"><s>m-gone<\/s><\/span><span class="taste-chip">removed<\/span>/);
  assert.doesNotMatch(p.html(), /<s>mac-mini/);
  await p.click(/data-act="pdrop" data-list="prefer" data-id="m-gone"/);
  assert.deepEqual(listOf(p.html(), "Prefer"), ["mac-mini"]);
  p.calls.length = 0;
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls[0], ["set_taste", { scope: { kind: "captains" }, patch: { placement: { prefer: ["m-mini"], avoid: [], heavy: "worktree" } } }]);
});

test("a machine can't be added to Prefer and Avoid at once", async () => {
  const p = page(withPlacement({ prefer: ["m-mini"], avoid: ["m-book"], heavy: "worktree" }));
  await p.show();
  const avoidPicker = /<select data-place-add="avoid">(.*?)<\/select>/s.exec(p.html())[1];
  assert.match(avoidPicker, /<option value="m-mini" disabled>mac-mini \(in Prefer\)<\/option>/);
  assert.doesNotMatch(avoidPicker, /<option value="m-book"/, "a machine already in the list is not offered again");
  assert.match(avoidPicker, /<option value="m-vps">lypes-vps<\/option>/);
  await p.place("avoid", "m-mini");
  assert.deepEqual([listOf(p.html(), "Prefer"), listOf(p.html(), "Avoid")], [["mac-mini"], ["MacBook"]]);
  assert.doesNotMatch(p.html(), /taste-foot/, "the refused pick changed nothing");
  await p.place("prefer", "m-book");
  assert.deepEqual([listOf(p.html(), "Prefer"), listOf(p.html(), "Avoid")], [["mac-mini"], ["MacBook"]]);
  await p.place("prefer", "m-vps");
  assert.deepEqual(listOf(p.html(), "Prefer"), ["mac-mini", "lypes-vps"]);
});

test("saving the policy sends it with the base rule, and the hub's answer becomes the saved policy", async () => {
  const saved = { prefer: ["m-mini"], avoid: ["m-book"], heavy: "all_workers" };
  const p = page({ answer: (cmd) => (cmd === "set_taste" ? tastesWith({ placement: saved }) : tastesWith({ placement: none })), machineViews: MACHINES });
  await p.show();
  await p.place("prefer", "m-mini");
  await p.place("avoid", "m-book");
  await p.click(/data-act="pheavy" data-value="all_workers"/);
  assert.match(p.html(), /Unsaved changes/);
  p.calls.length = 0;
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls, [["set_taste", { scope: { kind: "captains" }, patch: { placement: saved } }]]);
  assert.doesNotMatch(p.html(), /Unsaved changes/);
  assert.match(p.html(), /data-act="pheavy" data-value="all_workers" aria-pressed="true"/);
});

test("the base rule tab shows the policy, and a project tab points to the account's", async () => {
  const p = page({ ...withPlacement({ prefer: ["m-mini"], avoid: [], heavy: "worktree" }), projects: { "m-mini": [{ path: "/p/site", name: "site", repo: SITE }] } });
  await p.show();
  assert.deepEqual(listOf(p.html(), "Prefer"), ["mac-mini"]);
  await p.click(/data-kind="project" data-repo="github.com\/acme\/site"/);
  assert.doesNotMatch(p.html(), /data-act="pmove"|data-place-add/);
  assert.match(p.html(), /This is set for the whole account, in the <button type="button" class="taste-link" data-act="scope" data-kind="captains">base rule<\/button>/);
});

test("a hub that predates placement says so instead of drawing empty lists", async () => {
  const p = page({ machineViews: MACHINES });
  await p.show();
  assert.match(p.html(), /Update pinned on the hub to choose where heavy work runs\./);
  assert.doesNotMatch(p.html(), /data-place-add/);
});

const sized = (captains = null, projects = {}) => limited({ captains: { ...balanced, ...limits, box_size: captains }, projects });
const boxSize = (html) => html.match(/<output aria-live="polite">((?:Small|Medium|Large) \([^)]*\))<\/output>/)?.[1];

test("the default box size shows the size and where it comes from", async () => {
  let tastes = sized();
  const p = page({ answer: () => tastes });
  await p.show();
  let html = p.html();
  assert.match(html, /<span>Default box size<\/span><\/div>/, "the account's own row has no Reset while unset");
  assert.equal(boxSize(html), "Small (built-in)");
  assert.match(html, /data-field="box_size" data-value="small" aria-pressed="true"/);

  tastes = sized("medium");
  await p.show();
  html = p.html();
  assert.equal(boxSize(html), "Medium (account default)");
  assert.match(html, /data-field="box_size" data-value="medium" aria-pressed="true"/);
  assert.match(html, /<span>Default box size<\/span><button type="button" class="taste-reset" data-act="reset" data-field="box_size"/);
});

test("a project shows its own box size, or what it inherits", async () => {
  const other = "github.com/acme/other";
  const p = page({ answer: () => sized("medium", { [SITE]: { box_size: "large" }, [other]: { parallel: 2 } }) });
  await p.show();
  const tabs = p.html().match(/data-act="scope" data-kind="project"[^>]*>/g);
  assert.equal(tabs.length, 2);
  await p.click(new RegExp(`data-act="scope" data-kind="project" data-repo="${SITE}"`));
  let html = p.html();
  assert.equal(boxSize(html), "Large (this project)");
  assert.match(html, /<span>Default box size<\/span><span class="taste-tag changed">changed here<\/span><button type="button" class="taste-reset" data-act="reset" data-field="box_size"/);
  assert.doesNotMatch(html, /Inherits (?:Small|Medium|Large) from/);

  await p.click(/data-act="reset" data-field="box_size"/);
  html = p.html();
  assert.equal(boxSize(html), "Medium (account default)");
  assert.match(html, /Inherits Medium from the base rule\./);
  assert.match(html, /<span>Default box size<\/span><\/div>/, "an inherited size carries no tag");
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls.at(-1), ["reset_taste_field", { scope: { kind: "project", repo: SITE }, field: "box_size" }]);
});

test("a project with no account default inherits the built-in small", async () => {
  const p = page({ answer: () => sized(null, { [SITE]: { parallel: 2 } }) });
  await p.show();
  await p.click(/data-act="scope" data-kind="project"/);
  const html = p.html();
  assert.equal(boxSize(html), "Small (built-in)");
  assert.match(html, /Inherits Small from the built-in default\./);
});

test("changing the box size saves it on the scope it was changed on", async () => {
  let tastes = sized();
  const p = page({ answer: (cmd, args) => (cmd === "get_tastes" ? tastes : (tastes = sized(args.patch?.box_size ?? null, tastes.projects))) });
  await p.show();
  await p.click(/data-field="box_size" data-value="medium"/);
  assert.equal(boxSize(p.html()), "Medium (account default)");
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls.at(-1), ["set_taste", { scope: { kind: "captains" }, patch: { box_size: "medium" } }]);

  tastes = sized("medium", { [SITE]: { parallel: 2 } });
  await p.show();
  await p.click(/data-act="scope" data-kind="project"/);
  await p.click(/data-field="box_size" data-value="large"/);
  assert.equal(boxSize(p.html()), "Large (this project)");
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls.at(-1), ["set_taste", { scope: { kind: "project", repo: SITE }, patch: { box_size: "large" } }]);

  tastes = sized("medium");
  await p.show();
  await p.click(/data-act="scope" data-kind="captains"/);
  await p.click(/data-act="reset" data-field="box_size"/);
  assert.equal(boxSize(p.html()), "Small (built-in)");
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls.at(-1), ["reset_taste_field", { scope: { kind: "captains" }, field: "box_size" }]);
});

test("a hub without box sizes shows no box size control", async () => {
  const old = page({ answer: () => limited() });
  await old.show();
  assert.doesNotMatch(old.html(), /Default box size/);
});

const boxes = (boxes_at_once, box_cap = 8) => limited({ boxes_at_once, box_cap });
const boxesRow = (html) => html.match(/<div class="taste-field taste-inline taste-boxes">.*?<\/div>/s)?.[0];

test("Boxes at once sits next to Workers at once, from 0 to the hub's cap", async () => {
  const p = page({ answer: () => boxes(8) });
  await p.show();
  const html = p.html();
  assert.equal(
    boxesRow(html),
    `<div class="taste-field taste-inline taste-boxes"><label class="taste-label"><span>Boxes at once</span><input type="number" data-boxes-at-once min="0" max="8" step="1" value="8"></label><span class="taste-quiet">0 to 8. How many boxes agents may have open at once: the Orchestrator, the Captains, their workers and workflows. A box you open yourself never counts and is never refused.</span></div>`,
  );
  const at = (text) => html.indexOf(text);
  assert.ok(at("<span>Workers at once</span>") < at("<span>Boxes at once</span>") && at("<span>Boxes at once</span>") < at("<span>Model tier</span>"), "right after Workers at once");
});

test("a Boxes at once stored past the cap shows the cap", async () => {
  const p = page({ answer: () => boxes(20) });
  await p.show();
  assert.match(boxesRow(p.html()), /max="8" step="1" value="8"><\/label><span class="taste-quiet">0 to 8\./);
  assert.doesNotMatch(p.html(), /taste-foot/, "showing the cap is no change to save");
});

test("the user's Boxes at once saves with the base rule, 0 included", async () => {
  const p = page({ answer: (cmd, args) => (cmd === "set_taste" ? boxes(args.patch.boxes_at_once) : boxes(8)) });
  await p.show();
  p.pick("data-boxes-at-once", "0");
  await p.settle();
  assert.match(boxesRow(p.html()), /value="0"/);
  assert.match(p.html(), /Unsaved changes/);
  p.calls.length = 0;
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls, [["set_taste", { scope: { kind: "captains" }, patch: { boxes_at_once: 0 } }]]);
  assert.doesNotMatch(p.html(), /Unsaved changes/);
  p.pick("data-boxes-at-once", "30");
  await p.settle();
  assert.match(boxesRow(p.html()), /value="8"/, "a number past the cap is the cap");
});

const memory = (keep_free_memory) => limited({ boxes_at_once: 8, box_cap: 8, keep_free_memory });
const memoryRow = (html) => html.match(/<div class="taste-field taste-inline taste-memory">.*?<\/div>/s)?.[0];

test("Keep memory free sits after Boxes at once, from 0 to 50 percent", async () => {
  const p = page({ answer: () => memory(15) });
  await p.show();
  const html = p.html();
  assert.equal(
    memoryRow(html),
    `<div class="taste-field taste-inline taste-memory"><label class="taste-label"><span>Keep memory free</span><input type="number" data-keep-free-memory min="0" max="50" step="1" value="15"> %</label><span class="taste-quiet">0 to 50, never less than 2 GB. A computer with less memory free than this starts no new worker or Captain, however many Workers at once allows, until some is freed. 0 turns it off.</span></div>`,
  );
  const at = (text) => html.indexOf(text);
  assert.ok(at("<span>Boxes at once</span>") < at("<span>Keep memory free</span>") && at("<span>Keep memory free</span>") < at("<span>Model tier</span>"), "right after Boxes at once");
});

test("the user's Keep memory free saves with the base rule, 0 included, and holds to 50", async () => {
  const p = page({ answer: (cmd, args) => (cmd === "set_taste" ? memory(args.patch.keep_free_memory) : memory(15)) });
  await p.show();
  p.pick("data-keep-free-memory", "0");
  await p.settle();
  assert.match(memoryRow(p.html()), /value="0"/);
  p.calls.length = 0;
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls, [["set_taste", { scope: { kind: "captains" }, patch: { keep_free_memory: 0 } }]]);
  p.pick("data-keep-free-memory", "80");
  await p.settle();
  assert.match(memoryRow(p.html()), /value="50"/, "a number past 50 is 50");
});

test("a hub that predates Keep memory free shows no row for it", async () => {
  const p = page({ answer: () => boxes(8) });
  await p.show();
  assert.doesNotMatch(p.html(), /Keep memory free/);
});

test("a hub that predates Boxes at once shows no row for it", async () => {
  const p = page({ answer: () => limited() });
  await p.show();
  assert.doesNotMatch(p.html(), /Boxes at once/);
});

const escalation = { escalate_breaking_change: true, escalate_process_failure: true, escalate_over_lines: 500, escalate_areas: ["Release and version bumps", "CI and deploy config", "Sign-in, tokens and secrets"] };
const escalating = (over = {}) => tastesWith({ orchestrator: { ...balanced, ...escalation }, captains: { ...balanced, ...escalation }, ...over });
const escalateSection = (html) => html.match(/<section class="taste-section taste-escalate">.*?<\/section>/s)?.[0];

test("Escalate to me shows the defaults on the base rule, right after Pace", async () => {
  const p = page({ answer: () => escalating() });
  await p.show();
  const html = p.html();
  const section = escalateSection(html);
  assert.ok(section, "the section is drawn");
  assert.ok(html.indexOf("<h2>Pace</h2>") < html.indexOf("<h2>Escalate to me</h2>") && html.indexOf("<h2>Escalate to me</h2>") < html.indexOf("<h2>Delegation limits</h2>"), "right after Pace");
  assert.match(section, /role="switch" aria-checked="true" aria-label="Breaks an older version" data-act="toggle" data-field="escalate_breaking_change"/);
  assert.match(section, /role="switch" aria-checked="true" aria-label="The process did not work as designed" data-act="toggle" data-field="escalate_process_failure"/);
  assert.match(section, /<span>Too big to merge unseen<\/span><input type="number" data-escalate-lines min="1" max="100000" step="1" value="500"><\/label><span class="taste-quiet">Changed lines, not counting tests, docs and generated files\.<\/span>/);
  assert.deepEqual([...section.matchAll(/<li><span>([^<]*)<\/span>/g)].map(([, area]) => unesc(area)), escalation.escalate_areas);
  assert.match(section, /<span>Always send to me<\/span>/);
  assert.doesNotMatch(section, /changed here/);
  assert.deepEqual(lines(html), balancedBrief(), "the brief is unchanged");
  await p.click(/data-act="scope" data-kind="captains"/);
  assert.ok(escalateSection(p.html()), "the base rule tab draws it");
});

test("each escalation switch flips and saves only what changed", async () => {
  const p = page({ answer: (cmd, args) => (cmd === "get_tastes" ? escalating() : escalating({ captains: { ...balanced, ...escalation, ...args.patch } })) });
  await p.show();
  await p.click(/data-field="escalate_breaking_change"/);
  assert.match(p.html(), /aria-checked="false" aria-label="Breaks an older version"/);
  await p.click(/data-field="escalate_process_failure"/);
  assert.match(p.html(), /aria-checked="false" aria-label="The process did not work as designed"/);
  assert.match(p.html(), /class="taste-card active" data-act="profile" data-profile="balanced"/, "the profile stays as it was");
  assert.deepEqual(lines(p.html()), balancedBrief(), "the brief stays as it was");
  p.calls.length = 0;
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls, [["set_taste", { scope: { kind: "captains" }, patch: { escalate_breaking_change: false, escalate_process_failure: false } }]]);
});

test("the line limit takes a whole number from 1 to 100000 and ignores anything else", async () => {
  const p = page({ answer: (cmd, args) => (cmd === "get_tastes" ? escalating() : escalating({ captains: { ...balanced, ...escalation, ...args.patch } })) });
  await p.show();
  p.pick("data-escalate-lines", "750");
  await p.settle();
  assert.match(escalateSection(p.html()), /data-escalate-lines[^>]*value="750"/);
  for (const typed of ["0", "abc", "100001", "2.5", ""]) {
    p.pick("data-escalate-lines", typed);
    await p.settle();
    assert.match(escalateSection(p.html()), /data-escalate-lines[^>]*value="750"/, `${JSON.stringify(typed)} changes nothing`);
  }
  p.calls.length = 0;
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls, [["set_taste", { scope: { kind: "captains" }, patch: { escalate_over_lines: 750 } }]]);
});

test("an area adds trimmed, a blank one adds nothing, and an area removes down to an empty list", async () => {
  const p = page({ answer: (cmd, args) => (cmd === "get_tastes" ? escalating() : escalating({ captains: { ...balanced, ...escalation, ...args.patch } })) });
  await p.show();
  const areas = () => [...escalateSection(p.html()).matchAll(/<li><span>([^<]*)<\/span>/g)].map(([, area]) => unesc(area));
  p.typeArea("   ");
  p.submitArea();
  await p.settle();
  assert.deepEqual(areas(), escalation.escalate_areas, "a blank area adds nothing");
  assert.doesNotMatch(p.html(), /Unsaved changes/);
  p.typeArea("  Database migrations ");
  p.submitArea();
  await p.settle();
  assert.deepEqual(areas(), [...escalation.escalate_areas, "Database migrations"]);
  assert.match(escalateSection(p.html()), /data-area-input value=""/, "the input empties");
  for (let i = 0; i < 4; i++) await p.click(/data-act="unarea" data-area="0"/);
  assert.deepEqual(areas(), []);
  p.calls.length = 0;
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls, [["set_taste", { scope: { kind: "captains" }, patch: { escalate_areas: [] } }]]);
});

test("a project tab marks an escalation setting changed here, and Reset inherits again", async () => {
  const p = page({ answer: () => escalating({ projects: { [SITE]: { escalate_over_lines: 90, escalate_areas: ["Billing"] } } }) });
  await p.show();
  await p.click(/data-act="scope" data-kind="project"/);
  let section = escalateSection(p.html());
  assert.match(section, /value="90"><\/label><span class="taste-tag changed">changed here<\/span><button type="button" class="taste-reset" data-act="reset" data-field="escalate_over_lines" aria-label="Inherit too big to merge unseen from the base rule"/);
  assert.match(section, /<span>Always send to me<\/span><span class="taste-tag changed">changed here<\/span><button type="button" class="taste-reset" data-act="reset" data-field="escalate_areas"/);
  assert.equal(section.match(/changed here/g).length, 2, "only the project's own fields are tagged");
  await p.click(/data-field="escalate_breaking_change"/);
  assert.match(escalateSection(p.html()), /data-field="escalate_breaking_change"><span><\/span><\/button>\s*<span class="taste-switch-text"><b>Breaks an older version<\/b><span>[^<]*<\/span><\/span><span class="taste-tags"><span class="taste-tag changed">changed here/);
  await p.click(/data-act="reset" data-field="escalate_over_lines"/);
  section = escalateSection(p.html());
  assert.match(section, /data-escalate-lines[^>]*value="500"><\/label><span class="taste-quiet">/, "the project inherits the base rule's limit");
  p.calls.length = 0;
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls, [
    ["reset_taste_field", { scope: { kind: "project", repo: SITE }, field: "escalate_over_lines" }],
    ["set_taste", { scope: { kind: "project", repo: SITE }, patch: { escalate_breaking_change: false } }],
  ]);
});

test("a hub that predates the escalation settings asks for an update and draws no control", async () => {
  const p = page();
  await p.show();
  const section = escalateSection(p.html());
  assert.match(section, /<h2>Escalate to me<\/h2>.*<p class="taste-quiet">Update pinned on the hub to choose what is escalated to you\.<\/p><\/section>$/s);
  assert.doesNotMatch(section, /<button|<input|<form/);
});

const scout = { name: "scout", skills: [], tools: ["Read"], access: "read_only", delivers: "A map of the code.", by: "user", prompt: "You map code." };
const fixer = { name: "fixer", skills: [{ name: "tdd", enabled: true }], tools: [], access: "edit", model: { model: "glm-5.3" }, effort: "high", delivers: "", by: "user", prompt: "" };
const profilesSection = (html) => html.match(/<section class="taste-section taste-profiles">.*?<\/section>/s)[0];
/** A backend whose `set_worker_profiles` stores the list, or answers `refuse`'s error when it gives one. */
const profileHub = (worker_profiles, refuse = () => null) => {
  let stored = tastesWith({ worker_profiles: { proposed: [], ...worker_profiles } });
  return (cmd, args) => {
    if (cmd !== "set_worker_profiles") return stored;
    const error = refuse(args);
    if (error) throw new Error(error);
    const lists = stored.worker_profiles;
    stored = { ...stored, worker_profiles: args.project ? { ...lists, projects: { ...lists.projects, [args.project]: args.profiles } } : { ...lists, account: args.profiles } };
    return stored;
  };
};

test("the base rule tab lists the account's profiles, and a project tab only that project's", async () => {
  const p = page({ answer: profileHub({ account: [scout], projects: { [SITE]: [fixer] }, proposed: [{ ...fixer, name: "tester", by: "orchestrator" }] }), projects: { mm: [{ path: "/p/site", name: "site", repo: SITE }] } });
  await p.show();
  let section = profilesSection(p.html());
  assert.match(section, /<b>scout<\/b><span class="taste-chip">Read-only<\/span><\/span>\s*<span class="taste-skill-about">Model: none · Effort: none<\/span><span class="taste-skill-about">Delivers: A map of the code.<\/span>/);
  assert.match(section, /data-act="wpedit" data-wp="0" aria-label="Edit scout"/);
  assert.match(section, /data-act="wpremove" data-wp="0" aria-label="Remove scout"/);
  assert.doesNotMatch(section, /fixer|tester|apply here too/, "neither a project's profile nor a proposal");
  await p.click(/data-act="scope" data-kind="project"/);
  section = profilesSection(p.html());
  assert.match(section, /<b>fixer<\/b><span class="taste-chip">Can edit<\/span><\/span>\s*<span class="taste-skill-about">Model: GLM-5.3 · Effort: high<\/span><\/span>/);
  assert.match(section, /<p class="taste-quiet">The account's profiles, in the base rule, apply here too. A profile here wins over the account's profile of the same name.<\/p>/);
  assert.doesNotMatch(section, /scout/);
});

test("Add profile, the form and Done add a profile, and Save sends it", async () => {
  const p = page({ answer: profileHub({ account: [], projects: {} }) });
  await p.show();
  assert.match(profilesSection(p.html()), /<p class="taste-quiet">No profiles yet.<\/p>/);
  await p.click(/data-act="wpadd"/);
  assert.match(profilesSection(p.html()), /<form class="taste-profile-form" data-wp-form aria-label="New profile">/);
  assert.match(profilesSection(p.html()), /data-act="wpadd" disabled/);
  p.fill("name", " scout ");
  p.fill("model", "claude-sonnet-5-5");
  p.fill("effort", "high");
  p.fill("access", "read_only");
  p.fill("prompt", "You map code.\nYou never edit it.");
  p.fill("delivers", "A map of the code.");
  p.fill("tools", " Read, Grep ,, Bash ");
  await p.click(/aria-label="More workers at once"/);
  const form = profilesSection(p.html());
  assert.match(form, /data-wp-field="name" value=" scout "/, "what was typed survives a render");
  assert.match(form, /<option value="claude-sonnet-5-5" title="claude-sonnet-5-5" selected>Claude Sonnet 5.5<\/option>/);
  assert.match(form, /<option value="read_only" selected>Read-only<\/option>/);
  assert.match(form, /<textarea data-wp-field="prompt"[^>]*>You map code.\nYou never edit it.<\/textarea>/);
  await p.submitProfile();
  const section = profilesSection(p.html());
  assert.match(section, /<b>scout<\/b><span class="taste-chip">Read-only<\/span><\/span>\s*<span class="taste-skill-about">Model: Claude Sonnet 5.5 · Effort: high<\/span>/);
  assert.doesNotMatch(section, /data-wp-form/);
  assert.match(p.html(), /Unsaved changes/);
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls.filter(([cmd]) => cmd === "set_worker_profiles"), [
    ["set_worker_profiles", { profiles: [{ skills: [], by: "user", name: "scout", model: { model: "claude-sonnet-5-5" }, effort: "high", access: "read_only", prompt: "You map code.\nYou never edit it.", delivers: "A map of the code.", tools: ["Read", "Grep", "Bash"] }] }],
  ]);
  assert.doesNotMatch(p.html(), /taste-foot/);
});

test("an account without an Approver profile can edit pinned's own, and Save makes it the account's", async () => {
  const p = page({ answer: profileHub({ account: [scout], projects: {} }) });
  await p.show();
  assert.match(profilesSection(p.html()), /<p class="taste-quiet">pinned's own Approver judges every finished pull request while Auto-merge is on\. <button type="button" class="outline" data-act="wpapprover">Edit the Approver<\/button><\/p>/);
  await p.click(/data-act="wpapprover"/);
  const form = profilesSection(p.html());
  assert.match(form, /data-wp-field="name" value="Approver"/);
  assert.doesNotMatch(form, /data-wp-field="(access|tools)"/, "the Approver runs read-only with its own tools, so the form does not offer them");
  assert.match(form, /<p class="taste-quiet">The Approver always runs read-only, with Read, Grep and Glob\.<\/p>/);
  assert.match(form, /<textarea data-wp-field="prompt"[^>]*>You are pinned&#39;s Approver\. You judge one act: merging one pull request now, as it is\./);
  p.fill("model", "claude-sonnet-5-5");
  await p.submitProfile();
  assert.doesNotMatch(profilesSection(p.html()), /data-act="wpapprover"/, "the account's own Approver replaces pinned's");
  await p.click(/data-act="save"/);
  const [[, sent]] = p.calls.filter(([cmd]) => cmd === "set_worker_profiles");
  const approver = sent.profiles[1];
  assert.deepEqual([sent.profiles.map((x) => x.name), approver.model, approver.access, approver.tools, approver.delivers, approver.prompt.startsWith("You are pinned's Approver.")], [["scout", "Approver"], { model: "claude-sonnet-5-5" }, "read_only", ["Read", "Grep", "Glob"], "A scored verdict on merging one pull request.", true]);
});

test("a project tab and an account with its own Approver offer no default Approver", async () => {
  const own = { ...scout, name: " approver " };
  const p = page({ answer: profileHub({ account: [own], projects: {} }), projects: { mm: [{ path: "/p/site", name: "site", repo: SITE }] } });
  await p.show();
  assert.doesNotMatch(profilesSection(p.html()), /wpapprover/);
  const bare = page({ answer: profileHub({ account: [], projects: {} }), projects: { mm: [{ path: "/p/site", name: "site", repo: SITE }] } });
  await bare.show();
  await bare.click(/data-act="scope" data-kind="project"/);
  assert.doesNotMatch(profilesSection(bare.html()), /wpapprover/);
});

test("editing a profile keeps its skills and a model outside the catalog, and Cancel changes nothing", async () => {
  const grok = { ...scout, name: "critic", model: { provider: "cursor", model: "grok-4.7" } };
  const p = page({ answer: profileHub({ account: [fixer, grok], projects: {} }) });
  await p.show();
  await p.click(/aria-label="Edit critic"/);
  assert.match(profilesSection(p.html()), /<option value="grok-4.7\ncursor" selected>grok-4.7 through cursor<\/option>/);
  await p.click(/data-act="wpcancel"/);
  assert.doesNotMatch(profilesSection(p.html()), /data-wp-form/);
  await p.click(/aria-label="Edit fixer"/);
  const form = profilesSection(p.html());
  assert.match(form, /aria-label="Edit fixer"/);
  assert.match(form, /<option value="glm-5.3" title="glm-5.3" selected>GLM-5.3<\/option>/);
  assert.match(form, /<option value="high" selected>high<\/option>/);
  p.fill("prompt", "You fix what the scout found.");
  await p.submitProfile();
  await p.click(/aria-label="Edit critic"/);
  await p.submitProfile();
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls.filter(([cmd]) => cmd === "set_worker_profiles"), [["set_worker_profiles", { profiles: [{ ...fixer, prompt: "You fix what the scout found." }, grok] }]]);
});

test("Remove, then Save, sends the list without the profile, and a project's list names its project", async () => {
  const p = page({ answer: profileHub({ account: [scout, fixer], projects: { [SITE]: [scout] } }), projects: { mm: [{ path: "/p/site", name: "site", repo: SITE }] } });
  await p.show();
  await p.click(/aria-label="Remove scout"/);
  assert.doesNotMatch(profilesSection(p.html()), /scout/);
  await p.click(/data-act="scope" data-kind="project"/);
  await p.click(/aria-label="Remove scout"/);
  assert.match(profilesSection(p.html()), /<p class="taste-quiet">This project has no profiles of its own.<\/p>/);
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls.filter(([cmd]) => cmd === "set_worker_profiles"), [
    ["set_worker_profiles", { profiles: [fixer] }],
    ["set_worker_profiles", { project: SITE, profiles: [] }],
  ]);
});

test("a refused profile save shows the hub's error in the footer and keeps the draft", async () => {
  const p = page({ answer: profileHub({ account: [scout], projects: {} }, (args) => (args.profiles.length > 1 ? "two profiles are named Scout" : null)) });
  await p.show();
  await p.click(/data-act="wpadd"/);
  p.fill("name", "Scout");
  await p.submitProfile();
  await p.click(/data-act="save"/);
  const html = p.html();
  assert.match(html, /<span class="taste-unsaved">Unsaved changes<\/span><span class="taste-error" role="alert">two profiles are named Scout<\/span>/);
  assert.match(profilesSection(html), /aria-label="Edit scout".*aria-label="Edit Scout"/s, "the draft stands");
});

test("a hub that predates worker profiles asks for an update and draws no control", async () => {
  const p = page();
  await p.show();
  const section = profilesSection(p.html());
  assert.match(section, /<h2>Worker profiles<\/h2>.*<p class="taste-quiet">Update pinned on the hub to set worker profiles\.<\/p><\/section>$/s);
  assert.doesNotMatch(section, /<button|<input|<form/);
});

test("Done with a blank name keeps the form open, marks the name and adds no row", async () => {
  const p = page({ answer: profileHub({ account: [scout], projects: {} }) });
  await p.show();
  await p.click(/data-act="wpadd"/);
  assert.match(profilesSection(p.html()), /data-wp-field="name" value="" placeholder="E.g. scout" required>/);
  p.fill("name", "   ");
  p.fill("prompt", "You test.");
  await p.submitProfile();
  let section = profilesSection(p.html());
  assert.match(section, /data-wp-field="name" value="   " placeholder="E.g. scout" required aria-invalid="true" aria-describedby="wp-name-error">/);
  assert.match(section, /<p class="taste-error" id="wp-name-error" role="alert">Name the profile.<\/p>/);
  assert.match(section, /<textarea data-wp-field="prompt"[^>]*>You test.<\/textarea>/, "what was typed stays");
  assert.equal((section.match(/data-act="wpremove"/g) ?? []).length, 1, "no row was added");
  assert.doesNotMatch(p.html(), /Unsaved changes/);
  p.fill("name", "tester");
  await p.submitProfile();
  section = profilesSection(p.html());
  assert.doesNotMatch(section, /data-wp-form|wp-name-error/);
  assert.match(section, /aria-label="Edit tester"/);
});

test("the form takes focus when it opens, the rows' Edit and Remove wait while it is open, and focus comes back when it closes", async () => {
  const p = page({ answer: profileHub({ account: [scout, fixer], projects: {} }) });
  await p.show();
  const focused = [];
  p.context.pageView.querySelector = (selector) => ({ focus: () => focused.push(selector), scrollIntoView: () => focused.push(`view ${selector}`) });
  await p.click(/data-act="wpadd"/);
  assert.match(profilesSection(p.html()), /aria-label="Edit scout" disabled>/, "Edit on another row would drop what was typed");
  assert.match(profilesSection(p.html()), /aria-label="Remove scout" disabled>/, "Remove waits too");
  await p.click(/data-act="wpcancel"/);
  await p.click(/aria-label="Edit fixer"/);
  await p.submitProfile();
  await p.click(/aria-label="Edit fixer"/);
  await p.click(/data-act="wpcancel"/);
  const name = '[data-wp-field="name"]';
  const opened = ["view [data-wp-form]", name];
  assert.deepEqual(focused, [...opened, '[data-act="wpadd"]', ...opened, '[data-act="wpedit"][data-wp="1"]', ...opened, '[data-act="wpedit"][data-wp="1"]']);
});

const managing = (over = {}) => tastesWith({ orchestrator: { ...balanced, manage_only: false }, captains: { ...balanced, manage_only: false }, ...over });
const paceSection = (html) => html.match(/<section class="taste-section"><h2>Pace<\/h2>.*?<\/section>/s)?.[0];
const MANAGE_ONLY_HINT = "The Captain starts without Claude Code's Edit, Write and NotebookEdit tools and hands every change to a worker. On by default. Applies from its next start. Bash stays, for reading and checking.";

test("Manage only is a switch in the base rule's Pace that flips and saves only itself", async () => {
  const p = page({ answer: (cmd, args) => (cmd === "get_tastes" ? managing() : managing({ captains: { ...balanced, manage_only: false, ...args.patch } })) });
  await p.show();
  const section = paceSection(p.html());
  assert.match(section, /role="switch" aria-checked="false" aria-label="Manage only" data-act="toggle" data-field="manage_only"/);
  assert.ok(section.includes(`<b>Manage only</b><span>${MANAGE_ONLY_HINT}</span>`), "the hint says when it applies and that Bash stays");
  assert.ok(section.indexOf('data-field="second_opinion"') < section.indexOf('data-field="manage_only"'), "after the review switches");
  await p.click(/data-field="manage_only"/);
  assert.match(paceSection(p.html()), /aria-checked="true" aria-label="Manage only"/);
  assert.match(p.html(), /class="taste-card active" data-act="profile" data-profile="balanced"/, "the profile stays as it was");
  assert.deepEqual(lines(p.html()), balancedBrief(), "the brief stays as it was");
  p.calls.length = 0;
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls, [["set_taste", { scope: { kind: "captains" }, patch: { manage_only: true } }]]);
});

test("a project tab marks Manage only changed here, and Reset inherits it again", async () => {
  const p = page({ answer: () => managing({ projects: { [SITE]: { manage_only: true } } }) });
  await p.show();
  await p.click(/data-act="scope" data-kind="project"/);
  const section = paceSection(p.html());
  assert.match(section, /aria-checked="true" aria-label="Manage only"/);
  assert.match(section, /<b>Manage only<\/b><span>[^<]*<\/span><\/span><span class="taste-tags"><span class="taste-tag changed">changed here<\/span><button type="button" class="taste-reset" data-act="reset" data-field="manage_only" aria-label="Inherit manage only from the base rule"/);
  await p.click(/data-act="reset" data-field="manage_only"/);
  assert.match(paceSection(p.html()), /aria-checked="false" aria-label="Manage only"/, "the project inherits the base rule's off");
  p.calls.length = 0;
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls, [["reset_taste_field", { scope: { kind: "project", repo: SITE }, field: "manage_only" }]]);
});

test("moving Manage only while a Captain it reaches runs says the change waits for that Captain's next start", async () => {
  const MANAGE_ONLY_WAITS = '<p class="taste-quiet" role="status">Manage only changed; it applies the next time this Captain starts.</p>';
  const captain = (machine, cwd, alive = true) => ({ key: `${machine}/tab-1`, machine, view: { id: "tab-1", role: "orchestrator", cwd, alive } });
  const projects = { mm: [{ path: "/p/site", name: "site", repo: SITE }, { path: "/p/api", name: "api", repo: "github.com/acme/api" }] };
  const p = page({ answer: () => managing(), projects, tabs: [captain("mm", "/p/site")] });
  await p.show();
  assert.ok(!paceSection(p.html()).includes(MANAGE_ONLY_WAITS), "nothing moved yet");
  await p.click(/data-field="manage_only"/);
  const section = paceSection(p.html());
  assert.ok(section.indexOf('data-field="manage_only"') < section.indexOf(MANAGE_ONLY_WAITS), `under the switch: ${section}`);
  await p.click(/data-act="discard"/);
  assert.ok(!paceSection(p.html()).includes(MANAGE_ONLY_WAITS), "a discard takes it back");
  await p.click(/data-field="manage_only"/);
  await p.click(/data-field="manage_only"/);
  assert.ok(!paceSection(p.html()).includes(MANAGE_ONLY_WAITS), "switching it back to the saved one takes it back");

  const own = page({ answer: () => managing({ projects: { [SITE]: { manage_only: true } } }), projects, tabs: [captain("mm", "/p/site")] });
  await own.show();
  await own.click(/data-field="manage_only"/);
  assert.match(paceSection(own.html()), /aria-checked="true" aria-label="Manage only"/, "the base rule moved");
  assert.ok(!paceSection(own.html()).includes(MANAGE_ONLY_WAITS), "the only running Captain keeps its project's own Manage only");

  for (const [tabs, why] of [
    [[], "no Captain runs"],
    [[captain("mm", "/p/site", false)], "the Captain's session is not running"],
    [[captain("mm", "/p/api")], "the running Captain is another project's"],
  ]) {
    const other = page({ answer: () => managing(), projects, tabs });
    await other.show();
    await other.click(/data-act="scope" data-kind="project" data-repo="github.com\/acme\/site"/);
    await other.click(/data-field="manage_only"/);
    assert.ok(!paceSection(other.html()).includes(MANAGE_ONLY_WAITS), why);
  }
});

test("saving clears the Manage only notice, and a failed save keeps it", async () => {
  const MANAGE_ONLY_WAITS = '<p class="taste-quiet" role="status">Manage only changed; it applies the next time this Captain starts.</p>';
  const captain = { key: "mm/tab-1", machine: "mm", view: { id: "tab-1", role: "orchestrator", cwd: "/p/site", alive: true } };
  const projects = { mm: [{ path: "/p/site", name: "site", repo: SITE }] };
  let failSave = true;
  let stored = managing();
  const p = page({
    answer: (cmd, args) => {
      if (cmd === "get_tastes") return stored;
      if (failSave) throw new Error("hub unreachable");
      stored = managing({ captains: { ...balanced, manage_only: false, ...args.patch } });
      return stored;
    },
    projects,
    tabs: [captain],
  });
  await p.show();
  await p.click(/data-field="manage_only"/);
  assert.ok(paceSection(p.html()).includes(MANAGE_ONLY_WAITS), "toggling shows the notice");
  await p.click(/data-act="save"/);
  assert.ok(paceSection(p.html()).includes(MANAGE_ONLY_WAITS), "a failed save keeps the notice");
  failSave = false;
  await p.click(/data-act="save"/);
  assert.ok(!paceSection(p.html()).includes(MANAGE_ONLY_WAITS), "a successful save clears the notice");
});

test("the orchestrator header's Way of working button opens the Base rule tab pressed", async () => {
  const p = page({ projects: { mm: [{ path: "/p/site", name: "site", repo: SITE }] } });
  let crumbClick = null;
  const openedPages = [];
  Object.assign(p.context, {
    crumbEl: { addEventListener: (type, fn) => { if (type === "click") crumbClick = fn; }, querySelectorAll: () => [] },
    active: null,
    visibleInterval: () => 0,
    openPage: (name) => {
      openedPages.push(name);
      if (name === "taste") p.context.SHELL_PAGES.taste.show();
    },
    MutationObserver: class { observe() {} },
    ResizeObserver: class { observe() {} },
    matchMedia: () => ({ addEventListener() {} }),
  });
  p.context.document.getElementById = () => ({});
  vm.runInContext(read("gui-header.js"), p.context);
  await p.show();
  await p.click(/data-act="scope" data-kind="project"/);
  assert.match(p.html(), /data-act="scope" data-kind="captains" aria-pressed="false">Base rule</);
  crumbClick({ target: { closest: (sel) => (sel === "[data-orchestrator-taste]" ? {} : null) } });
  await p.settle();
  assert.deepEqual(openedPages, ["taste"]);
  assert.match(p.html(), /data-act="scope" data-kind="captains" aria-pressed="true">Base rule</);
  assert.match(p.html(), /data-act="scope" data-kind="project"[^>]*aria-pressed="false">Captain site</);
});

test("a hub that predates Manage only draws no switch for it", async () => {
  const old = page({ answer: () => tastesWith({ projects: { [SITE]: { parallel: 4 } } }) });
  await old.show();
  for (const kind of ["captains", "project"]) {
    await old.click(new RegExp(`data-act="scope" data-kind="${kind}"`));
    assert.doesNotMatch(old.html(), /data-field="manage_only"/, `the ${kind} tab`);
  }
});

const modelled = (captains = null, projects = {}) => limited({ captains: { ...balanced, ...limits, default_model: captains }, projects });

test("the base rule's default model starts on the CLI's own, and picking or clearing one saves it", async () => {
  let tastes = modelled();
  const p = page({ answer: (cmd, args) => (cmd === "get_tastes" ? tastes : (tastes = modelled(cmd === "set_taste" ? args.patch.default_model : null))) });
  await p.show();
  let html = p.html();
  assert.match(html, /<div class="taste-limit-pair">\s*<div class="taste-field taste-inline"><label class="taste-label">Default model <select data-default-model><option value="" selected>The CLI's own<\/option><optgroup label="Claude">/);
  assert.match(html, /<span class="taste-quiet">New sessions start on this model and on the default effort when they name none\. A model picked in the session wins\. The model applies only on Claude Code, Antigravity and OpenCode Go accounts that list it\.<\/span>/);
  assert.ok(html.indexOf("data-default-model") < html.indexOf('data-effort="default_effort"'), "beside Default effort, before it");

  p.pick("data-default-model", "claude-sonnet-5-5");
  await p.settle();
  html = p.html();
  assert.match(html, /<option value="">The CLI's own<\/option>/);
  assert.match(html, /<option value="claude-sonnet-5-5" title="claude-sonnet-5-5" selected>Claude Sonnet 5.5<\/option>/);
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls.at(-1), ["set_taste", { scope: { kind: "captains" }, patch: { default_model: { model: "claude-sonnet-5-5" } } }]);

  p.pick("data-default-model", "");
  await p.settle();
  assert.match(p.html(), /<option value="" selected>The CLI's own<\/option>/);
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls.at(-1), ["reset_taste_field", { scope: { kind: "captains" }, field: "default_model" }]);
});

test("a stored default model the catalog does not list, or one with a provider, shows as itself", async () => {
  const p = page({ answer: () => modelled({ provider: "opencode", model: "glm-5.3" }) });
  await p.show();
  assert.match(p.html(), /<select data-default-model><option value="">The CLI's own<\/option><option value="glm-5.3\nopencode" selected>GLM-5.3 through opencode<\/option>/);
});

test("a project's own default model is tagged, and Reset makes it inherit the base rule's again", async () => {
  const opus = { model: "claude-opus-5-5" };
  let tastes = modelled(opus, { [SITE]: { parallel: 2 } });
  const p = page({
    answer: (cmd, args) => {
      if (cmd === "set_taste") tastes = modelled(opus, { [SITE]: { parallel: 2, ...args.patch } });
      if (cmd === "reset_taste_field") tastes = modelled(opus, { [SITE]: { parallel: 2 } });
      return tastes;
    },
  });
  await p.show();
  await p.click(/data-act="scope" data-kind="project"/);
  assert.match(p.html(), /<option value="claude-opus-5-5" title="claude-opus-5-5" selected>/, "the project shows the base rule's model it inherits");
  assert.doesNotMatch(p.html(), /data-field="default_model"/);

  p.pick("data-default-model", "claude-sonnet-5-5");
  await p.settle();
  assert.match(p.html(), /<\/select><\/label><span class="taste-tag changed">changed here<\/span><button type="button" class="taste-reset" data-act="reset" data-field="default_model"/);
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls.at(-1), ["set_taste", { scope: { kind: "project", repo: SITE }, patch: { default_model: { model: "claude-sonnet-5-5" } } }]);

  await p.click(/data-act="reset" data-field="default_model"/);
  assert.doesNotMatch(p.html(), /data-field="default_model"/);
  assert.match(p.html(), /<option value="claude-opus-5-5" title="claude-opus-5-5" selected>/);
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls.at(-1), ["reset_taste_field", { scope: { kind: "project", repo: SITE }, field: "default_model" }]);
});

test("a hub that predates the default model draws no select for it", async () => {
  const old = page({ answer: () => limited({ projects: { [SITE]: { parallel: 2 } } }) });
  await old.show();
  for (const kind of ["captains", "project"]) {
    await old.click(new RegExp(`data-act="scope" data-kind="${kind}"`));
    assert.doesNotMatch(old.html(), /data-default-model|Default model/, `the ${kind} tab`);
  }
});

const remembering = (over = {}) => tastesWith({ orchestrator: { ...balanced, claude_memory: true, worker_claude_memory: true }, captains: { ...balanced, claude_memory: true, worker_claude_memory: true }, ...over });
const CAPTAIN_MEMORY_HINT = "The Captain loads Claude Code's own memory (MEMORY.md) and may write to it. Off saves tokens; pinned's project memory stays. Applies from its next start.";
const BASE_MEMORY_HINT = "The Orchestrator and every Captain load Claude Code's own memory (MEMORY.md) and may write to it. Off saves tokens; pinned's project memory stays. Applies from each one's next start.";
const WORKER_MEMORY_HINT = "Workers load Claude Code's own memory (MEMORY.md). Off saves tokens; pinned's project memory stays. Applies to workers started after the change.";

test("the base rule's Pace has a switch for Claude Code's memory and one for the workers', each saving only itself", async () => {
  const p = page({ answer: (cmd, args) => (cmd === "get_tastes" ? remembering() : remembering({ captains: { ...balanced, claude_memory: true, worker_claude_memory: true, ...args.patch } })) });
  await p.show();
  const section = paceSection(p.html());
  assert.match(section, /role="switch" aria-checked="true" aria-label="Claude Code memory" data-act="toggle" data-field="claude_memory"/);
  assert.match(section, /role="switch" aria-checked="true" aria-label="Claude Code memory for workers" data-act="toggle" data-field="worker_claude_memory"/);
  assert.ok(section.includes(`<b>Claude Code memory</b><span>${BASE_MEMORY_HINT}</span>`));
  assert.ok(section.includes(`<b>Claude Code memory for workers</b><span>${WORKER_MEMORY_HINT}</span>`));
  await p.click(/data-field="worker_claude_memory"/);
  assert.match(paceSection(p.html()), /aria-checked="false" aria-label="Claude Code memory for workers"/);
  assert.match(paceSection(p.html()), /aria-checked="true" aria-label="Claude Code memory" /, "the base rule's own stays on");
  assert.match(p.html(), /class="taste-card active" data-act="profile" data-profile="balanced"/, "the profile stays as it was");
  assert.deepEqual(lines(p.html()), balancedBrief(), "the brief stays as it was");
  p.calls.length = 0;
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls, [["set_taste", { scope: { kind: "captains" }, patch: { worker_claude_memory: false } }]]);
});

test("a project tab says the memory switch is its Captain's, and resets its own", async () => {
  const p = page({ answer: () => remembering({ projects: { [SITE]: { claude_memory: false } } }) });
  await p.show();
  await p.click(/data-act="scope" data-kind="project"/);
  const project = paceSection(p.html());
  assert.ok(project.includes(`<b>Claude Code memory</b><span>${CAPTAIN_MEMORY_HINT}</span>`));
  assert.match(project, /aria-checked="false" aria-label="Claude Code memory" data-act="toggle" data-field="claude_memory"/);
  assert.match(project, /<b>Claude Code memory<\/b><span>[^<]*<\/span><\/span><span class="taste-tags"><span class="taste-tag changed">changed here<\/span><button type="button" class="taste-reset" data-act="reset" data-field="claude_memory"/);
  await p.click(/data-act="reset" data-field="claude_memory"/);
  assert.match(paceSection(p.html()), /aria-checked="true" aria-label="Claude Code memory" /, "the project inherits the base rule's on");
  p.calls.length = 0;
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls, [["reset_taste_field", { scope: { kind: "project", repo: SITE }, field: "claude_memory" }]]);
});

test("Pace has a Clean up worktrees and builds switch that saves without changing the profile", async () => {
  const cleaning = (over = {}) => tastesWith({ orchestrator: { ...balanced, cleanup_worktrees: true }, captains: { ...balanced, cleanup_worktrees: true }, ...over });
  const p = page({ answer: (cmd, args) => (cmd === "get_tastes" ? cleaning() : cleaning({ captains: { ...balanced, cleanup_worktrees: true, ...args.patch } })) });
  await p.show();
  const section = paceSection(p.html());
  assert.match(section, /role="switch" aria-checked="true" aria-label="Clean up worktrees and builds" data-act="toggle" data-field="cleanup_worktrees"/);
  await p.click(/data-field="cleanup_worktrees"/);
  assert.match(paceSection(p.html()), /aria-checked="false" aria-label="Clean up worktrees and builds"/);
  assert.match(p.html(), /class="taste-card active" data-act="profile" data-profile="balanced"/);
  p.calls.length = 0;
  await p.click(/data-act="save"/);
  assert.deepEqual(p.calls, [["set_taste", { scope: { kind: "captains" }, patch: { cleanup_worktrees: false } }]]);
});

test("a hub that predates the Claude Code memory switches draws none", async () => {
  const old = page({ answer: () => tastesWith({ projects: { [SITE]: { parallel: 4 } } }) });
  await old.show();
  for (const kind of ["captains", "project"]) {
    await old.click(new RegExp(`data-act="scope" data-kind="${kind}"`));
    assert.doesNotMatch(old.html(), /data-field="(worker_)?claude_memory"/, `the ${kind} tab`);
  }
});

const merging = { auto_merge: false, auto_merge_limits: { bug: { size: "small", severity: "low" }, chore: { size: "small", severity: "low" }, docs: { size: "medium", severity: "low" }, test: { size: "medium", severity: "low" }, feature: null, refactor: null } };
const autoMerging = (over = {}) => tastesWith({ orchestrator: { ...balanced, ...merging }, captains: { ...balanced, ...merging }, ...over });
const autoMergeSection = (html) => html.match(/<section class="taste-section taste-auto-merge">.*?<\/section>/s)?.[0];
const mergeLimits = (html) => [...autoMergeSection(html).matchAll(/data-merge-limit="(\w+)">.*?<option value="([^"]*)" selected>/gs)].map(([, kind, value]) => [kind, value]);

test("Merge by itself starts off, right after Escalate to me, with each type's limit", async () => {
  const p = page({ answer: () => autoMerging() });
  await p.show();
  const html = p.html();
  const section = autoMergeSection(html);
  assert.ok(section, "the section is drawn");
  assert.ok(html.indexOf("<h2>Escalate to me</h2>") < html.indexOf("<h2>Merge by itself</h2>") && html.indexOf("<h2>Merge by itself</h2>") < html.indexOf("<h2>Delegation limits</h2>"));
  assert.match(section, /role="switch" aria-checked="false" aria-label="Merge by itself" data-act="toggle" data-field="auto_merge"/);
  assert.deepEqual(mergeLimits(html), [["bug", "small-low"], ["chore", "small-low"], ["docs", "medium-low"], ["test", "medium-low"], ["feature", ""], ["refactor", ""]]);
});

test("a hub that predates Merge by itself shows no section for it", async () => {
  const p = page({ answer: () => tastesWith() });
  await p.show();
  assert.doesNotMatch(p.html(), /Merge by itself/);
});

test("a project turns Merge by itself on and sets a type's limit, saving both for that project only", async () => {
  const p = page({ answer: () => autoMerging({ projects: { [SITE]: {} } }) });
  await p.show();
  await p.click(/data-act="scope" data-kind="project"/);
  await p.click(/data-field="auto_merge"/);
  assert.match(autoMergeSection(p.html()), /aria-checked="true" aria-label="Merge by itself"/);
  p.pick("data-merge-limit", "small-medium", { mergeLimit: "feature" });
  await p.settle();
  p.pick("data-merge-limit", "", { mergeLimit: "bug" });
  await p.settle();
  const section = autoMergeSection(p.html());
  assert.deepEqual(mergeLimits(p.html()), [["bug", ""], ["chore", "small-low"], ["docs", "medium-low"], ["test", "medium-low"], ["feature", "small-medium"], ["refactor", ""]]);
  assert.equal(section.match(/changed here/g).length, 2, "both fields are the project's own");
  p.calls.length = 0;
  await p.click(/data-act="save"/);
  const limits = { ...merging.auto_merge_limits, bug: null, feature: { size: "small", severity: "medium" } };
  assert.deepEqual(p.calls, [["set_taste", { scope: { kind: "project", repo: SITE }, patch: { auto_merge: true, auto_merge_limits: limits } }]]);
});

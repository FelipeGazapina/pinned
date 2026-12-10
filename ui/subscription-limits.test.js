import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
const usageSrc = read("gui-usage.js");
const between = (src, from, to) => {
  const start = src.indexOf(from);
  assert.ok(start >= 0, `${from} is in the source`);
  return src.slice(start, src.indexOf(to, start));
};
const providerSrc = between(usageSrc, "const CLAUDE_COLOR", "const usageModelIcon");
const limitsSrc = between(usageSrc, "const LIMIT_KIND_ORDER", '/** The "Upstash Box" section');
const NOW = 1_800_000_000;
const DAY = 86400;

/** The Limits view over `envs`: each one's name, its default account's statusline report or claude's own check, and its other accounts. */
function limitsPage(envs) {
  const machines = new Map(envs.map((e) => [e.id, { view: { name: e.name, online: true }, usage: e.usage ?? {}, accounts: e.accounts ?? [] }]));
  const context = {
    esc: (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;"),
    icon: (name) => `[${name}]`,
    popAttr: () => "",
    APP_LOCALE: "en-US",
    DEFAULT_ACCOUNT: "claude",
    machines,
    machineName: (id) => machines.get(id)?.view.name ?? "machine",
    accountOf: (m, id) => machines.get(m)?.accounts.find((a) => a.id === id),
    accountName: (m, id) => machines.get(m)?.accounts.find((a) => a.id === id)?.name ?? id,
    usageSelected: () => envs.map((e) => e.id),
    usageState: { limits: new Map(envs.filter((e) => e.probe).map((e) => [e.id, { ...e.probe, at: NOW }])), limitsNow: NOW },
  };
  vm.createContext(context);
  vm.runInContext(`${providerSrc}\n${limitsSrc}\nthis.limitsHtml = limitsHtml;`, context);
  return context.limitsHtml();
}
const text = (html) => html.replace(/<[^>]*>/g, " ").replace(/&amp;/g, "&").replace(/\s+/g, " ").trim();
const cards = (html) => html.split("<article ").slice(1).map((card) => text(`<${card}`).split(" Subscriptions")[0]);
const report = (session, weekly, weeklyReset = NOW + 3 * DAY + 16 * 3600) => ({
  five_hour: { used_percentage: session, resets_at: NOW + 2 * 3600 },
  seven_day: { used_percentage: weekly, resets_at: weeklyReset },
});

test("the same subscription signed in on six environments is one card, named by where it is signed in", () => {
  const envs = ["mac", "linux", "box-a", "box-b", "box-c", "box-d"].map((name) => ({ id: name, name, usage: { claude: report(20, 58) } }));
  const html = limitsPage(envs);
  const shown = cards(html);
  assert.equal(shown.length, 1, "one subscription, not six identical rows");
  assert.equal(shown[0], "[claude] mac, linux, box-a, box-b, box-c, box-d Session 80% ↻ 2h 0m Weekly 42% ↻ 3d 16h", "named by every environment it is signed in on");
  assert.match(text(html), /^\[claude\]Subscriptions 1 \[claude\] mac/, "one subscription counted, and no pooled summary for one");
  assert.doesNotMatch(html, /pool-summary/);
});

test("different subscriptions get a card each, named by nickname, with every window on one line", () => {
  const envs = [
    { id: "mac", name: "mac", usage: { claude: report(10, 30), bloom: report(50, 90, NOW + DAY) }, accounts: [{ id: "bloom", name: "Bloom" }] },
    { id: "linux", name: "linux", usage: { fg: report(0, 5, NOW + 6 * DAY) }, accounts: [{ id: "fg", name: "FG" }] },
  ];
  const html = limitsPage(envs);
  const shown = cards(html);
  assert.deepEqual(shown.map((c) => c.split(" Session")[0]), ["[claude] Bloom mac", "[claude] FG linux", "[claude] mac"], "sorted by name, each named");
  assert.match(shown[0], /Weekly 10% ↻ 1d 0h$/);
  assert.match(html, /class="window-row low" data-window="seven_day"/, "a window nearly spent is marked");
  assert.match(text(html), /^\[claude\]Subscriptions 3 Session \d+% left/, "with several subscriptions the pooled windows lead, one line each");
});

test("an account claude's own check names by email is one with its statusline twin, and keeps its plan", () => {
  const envs = [
    { id: "mac", name: "mac", probe: { email: "ana@example.com", plan: "Max", windows: [
      { id: "five_hour", kind: "session", label: "Session", used: 20, resets_at: NOW + 2 * 3600 + 30, minutes: 300 },
      { id: "seven_day", kind: "weekly", label: "Weekly", used: 58, resets_at: NOW + 3 * DAY + 16 * 3600, minutes: 10080 },
      { id: "seven_day_fable_5", kind: "weekly", label: "Weekly · Fable", used: 12, resets_at: NOW + 3 * DAY, minutes: 10080 },
    ] } },
    { id: "linux", name: "linux", usage: { claude: report(20, 58) } },
  ];
  const shown = cards(limitsPage(envs));
  assert.equal(shown.length, 1);
  assert.equal(shown[0], "[claude] AE mac, linux Max Session 80% ↻ 2h 0m Weekly 42% ↻ 3d 16h Weekly · Fable 88% ↻ 3d 0h");
});

test("two subscriptions that differ in any window stay apart", () => {
  const envs = [
    { id: "a", name: "a", usage: { claude: report(20, 58) } },
    { id: "b", name: "b", usage: { claude: report(21, 58) } },
    { id: "c", name: "c", usage: { claude: report(20, 58, NOW + 2 * DAY) } },
  ];
  assert.equal(cards(limitsPage(envs)).length, 3);
});

test("two statusline accounts that match on a single timed window stay apart", () => {
  const weeklyOnly = (used) => ({ seven_day: { used_percentage: used, resets_at: NOW + 3 * DAY } });
  const envs = [{ id: "a", name: "a", usage: { claude: weeklyOnly(40) } }, { id: "b", name: "b", usage: { claude: weeklyOnly(40) } }];
  assert.equal(cards(limitsPage(envs)).length, 2);
});

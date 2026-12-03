import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
const plain = (value) => JSON.parse(JSON.stringify(value));
const TZ = "America/Sao_Paulo";
const watch = (expr, tz = TZ) => ({ kind: "schedule", schedule: { kind: "cron", expr }, tz });

const cron = { esc: (v) => String(v ?? "").replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`) };
vm.createContext(cron);
vm.runInContext(`${read("gui-cron.js")}\nglobalThis.cronDefault = cronDefault;`, cron);
const parts = (expr) => plain(cron.cronParts(expr));
const edited = (expr, field, value) => plain(cron.cronEdit(watch(expr), field, value)).schedule.expr;
const controls = (html) => [...html.matchAll(/data-cron="([a-z]+)"/g)].map((m) => m[1]);

test("index.html loads gui-cron.js before the pages that use it, and its styles", () => {
  const html = read("index.html");
  const at = (name) => html.indexOf(`<script src="${name}"></script>`);
  assert.ok(at("gui-cron.js") > 0 && at("gui-cron.js") < at("settings.js") && at("gui-cron.js") < at("gui-teams-bots.js"));
  assert.ok(html.includes('<link rel="stylesheet" href="gui-cron.css">'));
});

test("an expression reads as the preset it matches, with defaults for what it does not say", () => {
  assert.deepEqual(parts("15 * * * *"), { every: "hour", minute: 15, time: "09:00", weekday: 1, day: 1 });
  assert.deepEqual(parts("5 7 * * *"), { every: "day", minute: 5, time: "07:05", weekday: 1, day: 1 });
  assert.deepEqual(parts(" 0  9 * * 1-5 "), { every: "weekday", minute: 0, time: "09:00", weekday: 1, day: 1 });
  assert.deepEqual(parts("30 16 * * 5"), { every: "week", minute: 30, time: "16:30", weekday: 5, day: 1 });
  assert.deepEqual(parts("0 16 * * 7"), { every: "week", minute: 0, time: "16:00", weekday: 0, day: 1 }, "Sunday is 0 and 7");
  assert.deepEqual(parts("0 9 31 * *"), { every: "month", minute: 0, time: "09:00", weekday: 1, day: 31 });
});

test("anything else is custom", () => {
  for (const expr of ["*/5 * * * *", "0 9 * * 1,3", "0 9 * * MON", "0 9 * * 8", "60 * * * *", "0 24 * * *", "0 9 32 * *", "0 9 0 * *", "0 9 1 1 *", "0 9 1 * 1", "0 9 1 * 1-5", "* * * * *", "0 9 * *", "0 0 9 * * *", "", undefined]) {
    assert.equal(parts(expr).every, "custom", String(expr));
  }
});

test("each preset and each of its parts writes the expression that reads back as it", () => {
  const from = "0 9 * * 1-5";
  for (const [every, expr] of Object.entries({ hour: "0 * * * *", day: "0 9 * * *", weekday: "0 9 * * 1-5", week: "0 9 * * 1", month: "0 9 1 * *" })) {
    assert.equal(edited(from, "every", every), expr);
    assert.equal(parts(expr).every, every);
    assert.equal(edited("*/5 * * * *", "every", every), expr, "a custom expression becomes the preset's default");
  }
  assert.equal(edited("0 * * * *", "minute", "15"), "15 * * * *");
  assert.equal(edited("0 9 * * *", "time", "07:05"), "5 7 * * *");
  assert.equal(edited("0 9 * * 1-5", "time", "18:30"), "30 18 * * 1-5");
  assert.equal(edited("0 9 * * 1", "weekday", "5"), "0 9 * * 5");
  assert.equal(edited("0 9 1 * *", "day", "31"), "0 9 31 * *");
  assert.equal(edited("30 16 * * 5", "every", "month"), "30 16 1 * *", "the time stays when the preset changes");
});

test("the expression and the zone are kept as typed, and a value a preset cannot take changes nothing", () => {
  assert.deepEqual(plain(cron.cronEdit(watch("0 9 * * *"), "expr", "*/5 * * * *")), watch("*/5 * * * *"));
  assert.deepEqual(plain(cron.cronEdit(watch("0 9 * * *"), "tz", "UTC")), watch("0 9 * * *", "UTC"));
  assert.equal(edited("0 9 * * 1-5", "every", "custom"), "0 9 * * 1-5");
  assert.equal(edited("0 9 * * *", "time", ""), "0 9 * * *");
  assert.equal(edited("5 * * * *", "minute", ""), "5 * * * *");
  assert.equal(edited("5 * * * *", "minute", "75"), "5 * * * *");
  assert.equal(edited("0 9 3 * *", "day", "0"), "0 9 3 * *");
});

test("a problem is one sentence, and a good watch has none", () => {
  const five = "Write five cron fields: minute, hour, day of month, month, day of week.";
  for (const expr of ["", "0 9 * *", "0 0 9 * * *", "@daily"]) assert.equal(cron.cronProblem(watch(expr)), five);
  assert.equal(cron.cronProblem(watch("0 9 * * $")), "A cron field takes only numbers, names such as MON, and the signs * , - and /.");
  assert.equal(cron.cronProblem(watch("0 9 * * *", " ")), "Pick a time zone.");
  assert.equal(cron.cronProblem(watch("*/5 9-17 1,15 JAN-MAR MON")), "");
});

test("a watch reads in plain words with its zone", () => {
  const text = (expr, tz) => cron.cronText(watch(expr, tz));
  assert.equal(text("15 * * * *"), "every hour at :15 (America/Sao_Paulo)");
  assert.equal(text("0 * * * *"), "every hour at :00 (America/Sao_Paulo)");
  assert.equal(text("0 9 * * *"), "every day at 09:00 (America/Sao_Paulo)");
  assert.equal(text("0 9 * * 1-5"), "every weekday at 09:00 (America/Sao_Paulo)");
  assert.equal(text("0 9 * * 1"), "every Monday at 09:00 (America/Sao_Paulo)");
  assert.equal(text("0 9 * * 7"), "every Sunday at 09:00 (America/Sao_Paulo)");
  assert.equal(text("0 9 1 * *"), "on day 1 of every month at 09:00 (America/Sao_Paulo)");
  assert.equal(text("*/5 * * * *", "UTC"), "on cron “*/5 * * * *” (UTC)");
  assert.equal(text("0 9 * * *", ""), "every day at 09:00");
});

test("a new schedule is weekdays at 09:00 in the browser's zone, or UTC when it names none", () => {
  const here = Intl.DateTimeFormat().resolvedOptions().timeZone;
  assert.deepEqual(plain(cron.cronDefault()), watch("0 9 * * 1-5", here));
  const zoneless = { Intl: { DateTimeFormat: () => ({ resolvedOptions: () => ({}) }) } };
  vm.runInNewContext(`${read("gui-cron.js")}\nglobalThis.made = cronDefault();`, zoneless);
  assert.deepEqual(plain(zoneless.made), watch("0 9 * * 1-5", "UTC"));
});

test("the fields show only what the preset needs, always with the expression and the zone", () => {
  const shown = (expr) => controls(cron.cronFieldsHtml(watch(expr), 'data-watch="trigger"'));
  assert.deepEqual(shown("15 * * * *"), ["every", "minute", "expr", "tz"]);
  assert.deepEqual(shown("0 9 * * *"), ["every", "time", "expr", "tz"]);
  assert.deepEqual(shown("0 9 * * 1-5"), ["every", "time", "expr", "tz"]);
  assert.deepEqual(shown("0 9 * * 5"), ["every", "weekday", "time", "expr", "tz"]);
  assert.deepEqual(shown("0 9 5 * *"), ["every", "day", "time", "expr", "tz"]);
  assert.deepEqual(shown("*/5 * * * *"), ["every", "expr", "tz"]);
  const html = cron.cronFieldsHtml(watch("0 9 * * 5"), 'data-watch="trigger"');
  assert.equal(html.match(/data-watch="trigger"/g).length, 5, "every control carries the caller's attributes");
  assert.match(html, /<option value="week" selected>Every week<\/option>/);
  assert.match(html, /<option value="5" selected>Friday<\/option>/);
  assert.match(html, /<option value="UTC"><\/option>/);
  assert.match(cron.cronFieldsHtml(watch("*/5 * * * *")), /<option value="custom" selected>Custom<\/option>/);
});

test("days 29 to 31 say that shorter months are skipped", () => {
  assert.match(cron.cronFieldsHtml(watch("0 9 29 * *")), /data-cron-short>Months without this day are skipped\./);
  assert.match(cron.cronFieldsHtml(watch("0 9 28 * *")), /data-cron-short hidden>/);
});

test("what was typed stays text in the fields", () => {
  const html = cron.cronFieldsHtml(watch('"><img src=x>', '"><b>'));
  assert.ok(!html.includes("<img") && !html.includes("<b>"), html);
});

/** The fields on a page, as `cronTyped` reaches them. */
function page(expr) {
  const control = (name) => ({ dataset: { cron: name }, value: "", selected: false, select() { this.selected = true; }, closest: () => box });
  const named = Object.fromEntries(["every", "minute", "time", "weekday", "day", "expr", "tz"].map((name) => [name, control(name)]));
  const when = { dataset: { every: parts(expr).every }, innerHTML: "" };
  const short = { hidden: true };
  const box = {
    querySelector: (sel) => ({ ".cron-when": when, "[data-cron-short]": short, '[data-cron="expr"]': named.expr })[sel],
    querySelectorAll: () => Object.values(named),
  };
  let at = watch(expr);
  const fire = (type, name, value) => {
    named[name].value = value;
    at = plain(cron.cronTyped({ type, target: named[name] }, at, "data-watch"));
    return at.schedule.expr;
  };
  return { named, when, short, fire };
}

test("typing an expression moves the other fields to it and leaves the typed one alone", () => {
  const p = page("0 9 * * 1-5");
  assert.equal(p.fire("input", "expr", "0 16 * * 5 "), "0 16 * * 5 ");
  assert.equal(p.named.expr.value, "0 16 * * 5 ");
  assert.equal(p.named.every.value, "week");
  assert.equal(p.when.dataset.every, "week");
  assert.deepEqual(controls(p.when.innerHTML), ["weekday", "time"]);
  p.fire("input", "expr", "0 16 * *");
  assert.equal(p.named.every.value, "custom");
  assert.equal(p.when.innerHTML, "");
});

test("a preset's field writes the expression, and one left out of range goes back to what is saved", () => {
  const p = page("0 9 5 * *");
  p.fire("input", "day", "31");
  assert.equal(p.named.expr.value, "0 9 31 * *");
  assert.equal(p.short.hidden, false);
  p.fire("input", "day", "310");
  assert.equal(p.named.day.value, "310", "still being typed");
  p.fire("change", "day", "310");
  assert.equal(p.named.day.value, 31);
});

test("choosing Custom keeps the expression and puts the person in it", () => {
  const p = page("0 9 * * *");
  assert.equal(p.fire("change", "every", "custom"), "0 9 * * *");
  assert.equal(p.named.expr.selected, true);
});

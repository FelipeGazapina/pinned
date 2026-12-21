import assert from "node:assert/strict";
import test from "node:test";
import { cronOf, cronProblem, describeCron, nextRun, parseCron, whenText, zoneProblem } from "./schedule-rule.js";

const at = (time) => Date.parse(time.replace("Z", ":00Z"));
const shown = (ms) => (ms === null ? null : new Date(ms).toISOString().replace(":00.000Z", "Z"));

// Every answer here is what the croner crate gives for the same text, zone and time.
const CRONER = [
  ["day of month and day of week both set run on either", "0 9 1 * 1", "UTC", "2026-11-13T12:00Z", "2026-11-16T09:00Z"],
  ["a leading + asks for both days at once", "0 9 1 * +1", "UTC", "2026-11-13T12:00Z", "2027-02-01T09:00Z"],
  ["day names in a range", "0 9 * * MON-FRI", "UTC", "2026-11-13T12:00Z", "2026-11-16T09:00Z"],
  ["month names in a list, in any case", "0 9 * JAN,jul *", "UTC", "2026-11-13T12:00Z", "2027-01-01T09:00Z"],
  ["7 is Sunday", "0 9 * * 7", "UTC", "2026-11-13T12:00Z", "2026-11-15T09:00Z"],
  ["a range ends on Sunday by name", "0 9 * * FRI-SUN", "UTC", "2026-11-14T12:00Z", "2026-11-15T09:00Z"],
  ["steps over a wildcard and a range", "*/20 8-10/2 * * *", "UTC", "2026-11-13T08:40Z", "2026-11-13T10:00Z"],
  ["a step counts from the start of its range", "10-40/15 * * * *", "UTC", "2026-11-13T08:26Z", "2026-11-13T08:40Z"],
  ["day steps count from the 1st", "0 9 */10 * *", "UTC", "2026-11-13T12:00Z", "2026-11-21T09:00Z"],
  ["the last day of the month", "0 9 L * *", "UTC", "2027-02-01T00:00Z", "2027-02-28T09:00Z"],
  ["the weekday nearest the 15th", "0 9 15W * *", "UTC", "2026-11-01T00:00Z", "2026-11-16T09:00Z"],
  ["the second Friday", "0 9 * * FRI#2", "UTC", "2026-11-14T00:00Z", "2026-12-11T09:00Z"],
  ["the last Friday", "0 9 * * 5L", "UTC", "2026-11-01T00:00Z", "2026-11-27T09:00Z"],
  ["a leap day waits for its year", "0 9 29 2 *", "UTC", "2026-11-13T12:00Z", "2028-02-29T09:00Z"],
  ["a month without the day is skipped", "0 9 31 * *", "UTC", "2026-11-01T00:00Z", "2026-12-31T09:00Z"],
  ["a time the clock skips runs as it starts again", "30 2 * * *", "America/New_York", "2026-03-08T05:00Z", "2026-03-08T07:00Z"],
  ["a gap at midnight runs at one", "30 0 * * *", "America/Sao_Paulo", "2018-11-03T15:00Z", "2018-11-04T03:00Z"],
  ["a repeating schedule just goes on after the skipped hour", "*/30 * * * *", "America/New_York", "2026-03-08T06:30Z", "2026-03-08T07:00Z"],
  ["a time that happens twice runs at the first", "30 1 * * *", "America/New_York", "2026-11-01T04:00Z", "2026-11-01T05:30Z"],
  ["and not at the second", "30 1 * * *", "America/New_York", "2026-11-01T05:30Z", "2026-11-02T06:30Z"],
  ["a repeating schedule runs in both of the repeated hours", "30 * * * *", "America/New_York", "2026-11-01T05:30Z", "2026-11-01T06:30Z"],
  ["the local time stays across the change", "0 9 * * *", "America/New_York", "2026-11-01T04:00Z", "2026-11-01T14:00Z"],
  ["a half-hour change", "15 2 * * *", "Australia/Lord_Howe", "2026-10-03T14:00Z", "2026-10-03T15:30Z"],
  ["a half-hour zone, strictly after the time given", "30 9 * * *", "Asia/Kolkata", "2026-11-13T04:00Z", "2026-11-14T04:00Z"],
  ["a date that never comes", "0 9 31 2 *", "UTC", "2026-01-01T00:00Z", null],
];

for (const [what, expr, tz, after, want] of CRONER) {
  test(`nextRun: ${what}`, () => assert.equal(shown(nextRun(expr, tz, at(after))), want));
}

test("nextRun answers nothing for text or a zone the hub refuses", () => {
  assert.equal(nextRun("61 * * * *", "UTC", 0), null);
  assert.equal(nextRun("0 0 9 * * *", "UTC", 0), null);
  assert.equal(nextRun("0 9 * * *", "Mars/Olympus", 0), null);
  assert.equal(nextRun("0 9 * * *", "+03:00", 0), null, "Intl knows offsets, the hub does not");
});

const RULES = [
  ["15 * * * *", { every: "hour", minute: 15 }, "Every hour at :15"],
  ["0 8 * * *", { every: "day", time: "08:00" }, "Every day at 08:00"],
  ["0 9 * * 1-5", { every: "week", days: [1, 2, 3, 4, 5], time: "09:00" }, "Weekdays at 09:00"],
  ["0 10 * * 0,6", { every: "week", days: [0, 6], time: "10:00" }, "Weekends at 10:00"],
  ["0 9 * * 3", { every: "week", days: [3], time: "09:00" }, "Every Wednesday at 09:00"],
  ["0 9 * * 1,4", { every: "week", days: [1, 4], time: "09:00" }, "Every Monday and Thursday at 09:00"],
  ["30 16 * * 0,1,3", { every: "week", days: [0, 1, 3], time: "16:30" }, "Every Monday, Wednesday and Sunday at 16:30"],
  ["0 9 1 * *", { every: "month", day: 1, time: "09:00" }, "Every month on day 1 at 09:00"],
  ["0 9 1 1 *", { every: "custom", expr: "0 9 1 1 *" }, "Custom schedule (0 9 1 1 *)"],
];

for (const [expr, rule, words] of RULES) {
  test(`"${expr}" is the rule the editor shows, says "${words}" and is written back the same`, () => {
    assert.deepEqual(parseCron(expr), rule);
    assert.equal(cronOf(rule), expr);
    assert.equal(describeCron(expr), words);
  });
}

test("the same days written another way read the same", () => {
  for (const expr of ["0 9 * * MON-FRI", "00 09 * * 1,2,3,4,5", " 0  9 ? * mon,tue,wed,thu,fri "]) assert.equal(describeCron(expr), "Weekdays at 09:00", expr);
  assert.equal(describeCron("0 9 * * 7"), "Every Sunday at 09:00");
});

test("what the editor's choices cannot say stays custom", () => {
  for (const expr of ["*/15 * * * *", "0 9,17 * * *", "0 9 1 * 1", "0 9 * * FRI#2", "0 9 L * *", "0 9 1,15 * *", "0 9 * 6 1", "nonsense", ""]) {
    assert.deepEqual(parseCron(expr), { every: "custom", expr }, expr);
  }
});

test("cronProblem names the field to change, in one sentence, and passes what runs", () => {
  assert.equal(cronProblem("0 9 * * 1-5"), null);
  assert.equal(cronProblem("0 9 * *"), "Write five fields (minute, hour, day of month, month, day of week); this has 4.");
  assert.equal(cronProblem(""), "Write five fields (minute, hour, day of month, month, day of week); this has 0.");
  assert.equal(cronProblem("61 * * * *"), 'The minute "61" is not valid; use numbers from 0 to 59.');
  assert.equal(cronProblem("0 9 * * 5-1"), 'The day of week "5-1" is not valid; use numbers from 0 to 6, or SUN to SAT.');
  assert.equal(cronProblem("5/10 * * * *"), 'The minute "5/10" is not valid; use numbers from 0 to 59.', "croner wants a range or * before a step");
  assert.equal(cronProblem("0 9 31 2 *"), "This schedule never runs, because no date matches it.");
});

test("zoneProblem passes IANA names only", () => {
  assert.equal(zoneProblem("America/Sao_Paulo"), null);
  assert.equal(zoneProblem("UTC"), null);
  assert.equal(zoneProblem("Mars/Olympus"), "Pick a time zone from the list.");
  assert.equal(zoneProblem(""), "Pick a time zone from the list.");
});

test("whenText says the day as someone in the schedule's zone would", () => {
  const now = at("2026-11-13T12:00Z"); // a Friday, 09:00 in Sao Paulo
  const says = (time, tz = "UTC") => whenText(at(time), now, tz);
  assert.equal(says("2026-11-13T14:00Z"), "today 14:00");
  assert.equal(says("2026-11-14T09:00Z"), "tomorrow 09:00");
  assert.equal(says("2026-11-16T09:00Z"), "Mon 09:00");
  assert.equal(says("2026-11-20T09:00Z"), "20 Nov 09:00", "a week away is a date, not the same weekday name");
  assert.equal(says("2027-01-22T09:00Z"), "22 Jan 09:00");
  assert.equal(says("2028-02-29T09:00Z"), "29 Feb 2028 09:00");
  assert.equal(says("2026-11-14T02:00Z", "America/Sao_Paulo"), "today 23:00");
});

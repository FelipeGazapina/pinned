/**
 * The schedule rule: five-field cron as the editor's choices, as words and as the next run times.
 * The hub evaluates the same text with the croner crate (`schedule.rs`), so what this file reads,
 * refuses and answers mirrors that crate, daylight saving changes included.
 */

const MINUTE = 60_000;
const DAY = 86_400_000;
const LAST = "last";

/** What each field takes, in cron's order. */
const FIELDS = [
  { key: "minutes", name: "minute", min: 0, max: 59, letters: "", hint: "use numbers from 0 to 59" },
  { key: "hours", name: "hour", min: 0, max: 23, letters: "", hint: "use numbers from 0 to 23" },
  { key: "days", name: "day of month", min: 1, max: 31, letters: "LW", hint: "use numbers from 1 to 31" },
  { key: "months", name: "month", min: 1, max: 12, letters: "", hint: "use numbers from 1 to 12, or JAN to DEC" },
  { key: "weekdays", name: "day of week", min: 0, max: 7, letters: "L#", hint: "use numbers from 0 to 6, or SUN to SAT" },
];

const DAY_NAMES = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTH_NAMES = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** Croner swaps names for numbers over the whole text, in this order, before it splits the fields. */
const NAMES = [
  ["-SUN", "-7"],
  ...DAY_NAMES.map((name, day) => [name.slice(0, 3).toUpperCase(), String(day)]),
  ...MONTH_NAMES.map((name, month) => [name.toUpperCase(), String(month + 1)]),
];

const twoDigits = (n) => String(n).padStart(2, "0");
const wholeNumber = (text) => (/^\d+$/.test(text) ? Number(text) : NaN);

/** Which occurrence in the month a weekday item names: 1 to 5, LAST, or null for every one. */
function occurrenceOf(item) {
  if (item.endsWith("L")) return LAST;
  if (!item.includes("#")) return null;
  const nth = wholeNumber(item.slice(item.indexOf("#") + 1));
  if (!(nth >= 1 && nth <= 5)) throw new Error("occurrence out of bounds");
  return nth;
}

/** One field's text as the values it names. Throws where croner refuses it. */
function readField(text, { min, max, letters }) {
  const field = { values: new Set(), step: 1, wildcard: false, lastDay: false, lastWeekday: false, nearWeekday: new Set(), occurrences: new Set() };
  if ([...text].some((ch) => !`*/0123456789,-${letters}`.includes(ch))) throw new Error("illegal character");
  const add = (from, to, step, occurrence) => {
    if (!(from >= min && to <= max && from <= to)) throw new Error("out of bounds");
    for (let value = from; value <= to; value += step) {
      if (occurrence === null) field.values.add(value);
      else field.occurrences.add(`${value % 7}#${occurrence}`);
    }
  };
  if (text === "*") {
    field.wildcard = true;
    add(min, max, 1, null);
    return field;
  }
  for (let item of text.split(",").filter(Boolean)) {
    if (/^\d+L$/.test(item) && letters.includes("#")) item = item.replace("L", "#L");
    const [plain] = item.split("#");
    if (item.includes("/")) {
      const [range, stepText, ...rest] = plain.split("/");
      const step = wholeNumber(stepText ?? "");
      if (rest.length || !(step >= 1 && step <= 65_535)) throw new Error("bad step");
      field.step = step;
      const ends = range === "*" ? [min, max] : range.split("-").map(wholeNumber);
      if (ends.length !== 2) throw new Error("a step needs a range");
      if (range === "*") field.wildcard = true;
      add(ends[0], ends[1], step, occurrenceOf(item));
    } else if (item.includes("-")) {
      const ends = plain.split("-").map(wholeNumber);
      if (ends.length !== 2) throw new Error("bad range");
      add(ends[0], ends[1], 1, occurrenceOf(item));
    } else if (item.includes("W")) {
      const day = item.slice(0, item.indexOf("W"));
      if (day === "L") {
        field.lastWeekday = true;
      } else {
        const near = wholeNumber(day);
        if (!(near >= min && near <= max)) throw new Error("out of bounds");
        field.nearWeekday.add(near);
      }
    } else if (item === "L") {
      field.lastDay = true;
    } else {
      const value = wholeNumber(plain);
      add(value, value, 1, occurrenceOf(item));
    }
  }
  return field;
}

/** The expression's fields, or `{ problem }` with the sentence that says what to change. */
function readCron(expr) {
  const texts = String(expr ?? "").trim().split(/\s+/).filter(Boolean);
  if (texts.length !== 5) {
    return { problem: `Write five fields (minute, hour, day of month, month, day of week); this has ${texts.length}.` };
  }
  const cron = {};
  for (const [i, spec] of FIELDS.entries()) {
    let text = NAMES.reduce((all, [name, number]) => all.replaceAll(name, number), texts[i].toUpperCase());
    if (spec.key === "days" || spec.key === "weekdays") text = text.replaceAll("?", "*");
    if (spec.key === "weekdays" && text.startsWith("+")) {
      cron.bothDays = true;
      text = text.slice(1);
    }
    try {
      cron[spec.key] = readField(text, spec);
    } catch {
      return { problem: `The ${spec.name} "${texts[i]}" is not valid; ${spec.hint}.` };
    }
    cron[spec.key].star = text === "*";
  }
  const { values } = cron.weekdays;
  if (values.delete(7)) values.add(0);
  return cron;
}

/** Croner runs one plain minute and hour as a wall-clock appointment, and anything else as an interval. */
const isFixedTime = ({ minutes, hours }) => [minutes, hours].every((field) => field.step === 1 && !field.wildcard && field.values.size === 1);

/** A month's length and the weekday it starts on. */
const monthShape = (year, month) => ({ length: new Date(Date.UTC(year, month + 1, 0)).getUTCDate(), firstWeekday: new Date(Date.UTC(year, month, 1)).getUTCDay() });

/** The weekday closest to `day` without leaving its month. */
function nearestWeekday(day, { length, firstWeekday }) {
  if (day > length) return null;
  const weekday = (firstWeekday + day - 1) % 7;
  if (weekday === 6) return day === 1 ? 3 : day - 1;
  if (weekday === 0) return day === length ? day - 2 : day + 1;
  return day;
}

function dayMatches({ days, weekdays, bothDays }, month, day) {
  const { length } = month;
  const weekday = (month.firstWeekday + day - 1) % 7;
  const byDay =
    days.values.has(day) ||
    (days.lastWeekday ? day === nearestWeekday(length, month) : days.lastDay && day === length) ||
    [...days.nearWeekday].some((near) => nearestWeekday(near, month) === day);
  const byWeekday =
    weekdays.values.has(weekday) ||
    weekdays.occurrences.has(`${weekday}#${Math.ceil(day / 7)}`) ||
    (day + 7 > length && weekdays.occurrences.has(`${weekday}#${LAST}`));
  if (days.star || weekdays.star) return (byDay && weekdays.star) || (byWeekday && days.star);
  return bothDays ? byDay && byWeekday : byDay || byWeekday;
}

const zones = new Map();

/** A function from an instant to its zone's offset from UTC, both in ms, or null for an unknown zone. */
function zoneOffset(tz) {
  if (zones.has(tz)) return zones.get(tz);
  let offset = null;
  // An IANA name starts with a letter. Intl also takes "+03:00", which the hub refuses.
  if (/^[A-Za-z]/.test(tz ?? "")) {
    try {
      const format = new Intl.DateTimeFormat("en-US", {
        timeZone: tz, calendar: "gregory", numberingSystem: "latn", hourCycle: "h23",
        year: "numeric", month: "numeric", day: "numeric", hour: "numeric", minute: "numeric", second: "numeric",
      });
      offset = (ms) => {
        const part = Object.fromEntries(format.formatToParts(ms).map(({ type, value }) => [type, Number(value)]));
        return Date.UTC(part.year, part.month - 1, part.day, part.hour, part.minute, part.second) - Math.floor(ms / 1000) * 1000;
      };
    } catch {
      offset = null;
    }
  }
  zones.set(tz, offset);
  return offset;
}

/** The first instant with the later offset, between two instants whose offsets differ. */
function offsetChange(offsetAt, from, to) {
  const before = offsetAt(from);
  let [low, high] = [from / 1000, to / 1000];
  while (high - low > 1) {
    const middle = Math.floor((low + high) / 2);
    if (offsetAt(middle * 1000) === before) low = middle;
    else high = middle;
  }
  return high * 1000;
}

/** The instants after `after` at which `cron` runs on the civil day starting at `midnight`. */
function runsOnDay(cron, offsetAt, midnight, after) {
  const times = [...cron.hours.values].flatMap((hour) => [...cron.minutes.values].map((minute) => midnight + (hour * 60 + minute) * MINUTE));
  const [from, to] = [midnight - DAY, midnight + 2 * DAY];
  const [before, later] = [offsetAt(from), offsetAt(to)];
  if (before === later) return times.map((time) => time - before).filter((at) => at > after);
  const change = offsetChange(offsetAt, from, to);
  const runs = times.flatMap((time) => {
    const real = [time - before].filter((at) => at < change).concat([time - later].filter((at) => at >= change));
    if (!isFixedTime(cron)) return real;
    if (real.length) return [Math.min(...real)];
    // The clock skipped this time: the run comes as the clock starts again, if that is the same day.
    return change + later < midnight + DAY ? [change] : [];
  });
  return runs.filter((at) => at > after);
}

/** The next run strictly after `afterMs`, or null when the text, the zone or the calendar gives none. */
export function nextRun(expr, tz, afterMs) {
  const cron = readCron(expr);
  const offsetAt = zoneOffset(tz);
  if (cron.problem || !offsetAt || !cron.minutes.values.size || !cron.hours.values.size) return null;
  const today = new Date(afterMs + offsetAt(afterMs));
  // Forty years is the longest wait there is: a 29 February on a given weekday, across a century without one.
  for (let year = today.getUTCFullYear(), last = year + 41, month = today.getUTCMonth(), day = today.getUTCDate(); year <= last; day = 1) {
    if (cron.months.values.has(month + 1)) {
      for (const shape = monthShape(year, month); day <= shape.length; day++) {
        if (!dayMatches(cron, shape, day)) continue;
        const runs = runsOnDay(cron, offsetAt, Date.UTC(year, month, day), afterMs);
        if (runs.length) return runs.reduce((first, at) => Math.min(first, at));
      }
    }
    month = (month + 1) % 12;
    if (month === 0) year += 1;
  }
  return null;
}

/** Why the hub would refuse this schedule or never run it, as one sentence, or null. */
export function cronProblem(expr) {
  const { problem } = readCron(expr);
  if (problem) return problem;
  return nextRun(expr, "UTC", Date.now()) === null ? "This schedule never runs, because no date matches it." : null;
}

/** Why the hub would refuse this time zone, as one sentence, or null. */
export function zoneProblem(tz) {
  return zoneOffset(tz) ? null : "Pick a time zone from the list.";
}

/** The expression as the editor's choices, with what they cannot say kept as `custom`. */
export function parseCron(expr) {
  const cron = readCron(expr);
  const custom = { every: "custom", expr };
  if (cron.problem || cron.months.values.size !== 12) return custom;
  const { minutes, hours, days, weekdays } = cron;
  const everyDay = days.star && weekdays.star;
  const [minute] = minutes.values;
  if (everyDay && minutes.values.size === 1 && hours.values.size === 24) return { every: "hour", minute };
  if (!isFixedTime(cron)) return custom;
  const time = `${twoDigits([...hours.values][0])}:${twoDigits(minute)}`;
  if (everyDay) return { every: "day", time };
  if (days.star && weekdays.values.size && !weekdays.occurrences.size) {
    return { every: "week", days: [...weekdays.values].sort((a, b) => a - b), time };
  }
  const plainDays = !days.lastDay && !days.lastWeekday && !days.nearWeekday.size;
  if (weekdays.star && plainDays && days.values.size === 1) return { every: "month", day: [...days.values][0], time };
  return custom;
}

/** Sorted numbers as cron writes them, three or more in a row as a range. */
function cronList(numbers) {
  const runs = [];
  for (const n of [...numbers].sort((a, b) => a - b)) {
    const run = runs.at(-1);
    if (run && run.at(-1) === n - 1) run.push(n);
    else runs.push([n]);
  }
  return runs.map((run) => (run.length > 2 ? `${run[0]}-${run.at(-1)}` : run.join(","))).join(",");
}

/** The five-field cron of the editor's choices. */
export function cronOf(rule) {
  if (rule.every === "custom") return rule.expr;
  if (rule.every === "hour") return `${rule.minute} * * * *`;
  const [hour, minute] = rule.time.split(":").map(Number);
  const days = rule.every === "month" ? rule.day : "*";
  const weekdays = rule.every === "week" ? cronList(rule.days) : "*";
  return `${minute} ${hour} ${days} * ${weekdays}`;
}

/** Which days a weekly rule runs, Monday first as people list them. */
function daysPhrase(days) {
  const listed = [...days].sort((a, b) => ((a + 6) % 7) - ((b + 6) % 7));
  const key = listed.join("");
  if (key === "1234560") return "Every day";
  if (key === "12345") return "Weekdays";
  if (key === "60") return "Weekends";
  const names = listed.map((day) => DAY_NAMES[day]);
  return `Every ${names.length > 1 ? `${names.slice(0, -1).join(", ")} and ${names.at(-1)}` : names[0]}`;
}

/** The expression in plain words: "Weekdays at 09:00". */
export function describeCron(expr) {
  const rule = parseCron(expr);
  if (rule.every === "hour") return `Every hour at :${twoDigits(rule.minute)}`;
  if (rule.every === "day") return `Every day at ${rule.time}`;
  if (rule.every === "week") return `${daysPhrase(rule.days)} at ${rule.time}`;
  if (rule.every === "month") return `Every month on day ${rule.day} at ${rule.time}`;
  return expr?.trim() ? `Custom schedule (${expr.trim()})` : "Custom schedule";
}

/** A run time as someone in `tz` says it at `nowMs`: "tomorrow 09:00". */
export function whenText(ms, nowMs, tz) {
  const offsetAt = zoneOffset(tz) ?? zoneOffset("UTC");
  const local = ms + offsetAt(ms);
  const at = new Date(local);
  const time = `${twoDigits(at.getUTCHours())}:${twoDigits(at.getUTCMinutes())}`;
  const away = Math.floor(local / DAY) - Math.floor((nowMs + offsetAt(nowMs)) / DAY);
  if (away === 0) return `today ${time}`;
  if (away === 1) return `tomorrow ${time}`;
  if (away > 1 && away < 7) return `${DAY_NAMES[at.getUTCDay()].slice(0, 3)} ${time}`;
  // A date most of a year away is ambiguous without its year.
  const year = Math.abs(away) > 330 ? ` ${at.getUTCFullYear()}` : "";
  return `${at.getUTCDate()} ${MONTH_NAMES[at.getUTCMonth()]}${year} ${time}`;
}

/** The cron schedule that starts a workflow or a team bot. A watch is the hub's schedule trigger,
 * `{ kind: "schedule", schedule: { kind: "cron", expr }, tz }`. */

const CRON_EVERY = { hour: "Every hour", day: "Every day", weekday: "Every weekday", week: "Every week", month: "Every month", custom: "Custom" };
const CRON_DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

const cronDefault = (expr = "0 9 * * 1-5") => ({
  kind: "schedule",
  schedule: { kind: "cron", expr },
  tz: Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC",
});

/** A cron expression as the preset it matches and that preset's parts, with a default for each part it does not say. */
function cronParts(expr) {
  const fields = String(expr ?? "").trim().split(/\s+/);
  const [m, h, dom, month, dow] = fields;
  const within = (text, min, max) => (/^\d{1,2}$/.test(text) && Number(text) >= min && Number(text) <= max ? Number(text) : null);
  const minute = within(m, 0, 59);
  const hour = within(h, 0, 23);
  const day = within(dom, 1, 31);
  const weekday = /^[0-7]$/.test(dow) ? Number(dow) % 7 : null;
  const timed = minute !== null && hour !== null;
  let every = "custom";
  if (fields.length === 5 && month === "*") {
    if (minute !== null && h === "*" && dom === "*" && dow === "*") every = "hour";
    else if (timed && dom === "*" && dow === "*") every = "day";
    else if (timed && dom === "*" && dow === "1-5") every = "weekday";
    else if (timed && dom === "*" && weekday !== null) every = "week";
    else if (timed && day !== null && dow === "*") every = "month";
  }
  const pad = (n) => String(n).padStart(2, "0");
  return { every, minute: minute ?? 0, time: timed ? `${pad(hour)}:${pad(minute)}` : "09:00", weekday: weekday ?? 1, day: day ?? 1 };
}

/** The watch after one field changed. A value the preset cannot take, as an emptied time, changes nothing. */
function cronEdit(watch, field, value) {
  const was = watch?.schedule?.expr ?? "";
  const edited = (expr, tz = watch?.tz ?? "") => ({ ...watch, schedule: { kind: "cron", expr }, tz });
  if (field === "tz") return edited(was, value);
  if (field === "expr") return edited(value);
  const { every, minute, time, weekday, day } = { ...cronParts(was), [field]: value };
  const [hour, past] = String(time).split(":").map(Number);
  const expr = {
    hour: `${minute} * * * *`,
    day: `${past} ${hour} * * *`,
    weekday: `${past} ${hour} * * 1-5`,
    week: `${past} ${hour} * * ${weekday}`,
    month: `${past} ${hour} ${day} * *`,
  }[every];
  return edited(expr && cronParts(expr).every === every ? expr : was);
}

/** What keeps a watch from being saved, or "". The hub checks the expression and the zone for real. */
function cronProblem(watch) {
  const expr = (watch?.schedule?.expr ?? "").trim();
  if (expr.split(/\s+/).length !== 5) return "Write five cron fields: minute, hour, day of month, month, day of week.";
  if (/[^\da-z\s*,/\-?#+]/i.test(expr)) return "A cron field takes only numbers, names such as MON, and the signs * , - and /.";
  return (watch?.tz ?? "").trim() ? "" : "Pick a time zone.";
}

function cronText(watch) {
  const expr = (watch?.schedule?.expr ?? "").trim();
  const { every, minute, time, weekday, day } = cronParts(expr);
  const when = {
    hour: `every hour at :${String(minute).padStart(2, "0")}`,
    day: `every day at ${time}`,
    weekday: `every weekday at ${time}`,
    week: `every ${CRON_DAYS[weekday]} at ${time}`,
    month: `on day ${day} of every month at ${time}`,
    custom: `on cron “${expr}”`,
  }[every];
  const tz = (watch?.tz ?? "").trim();
  return tz ? `${when} (${tz})` : when;
}

const cronOptions = (entries, selected) => entries.map(([value, label]) => `<option value="${esc(value)}"${String(value) === String(selected) ? " selected" : ""}>${esc(label)}</option>`).join("");

/** The controls only some presets have. */
function cronWhenHtml({ every, minute, time, weekday, day }, attrs) {
  const at = `<label>At <input type="time" required data-cron="time" ${attrs} value="${esc(time)}"></label>`;
  if (every === "hour") return `<label>Minute <input type="number" min="0" max="59" step="1" required data-cron="minute" ${attrs} value="${esc(minute)}"></label>`;
  if (every === "day" || every === "weekday") return at;
  if (every === "week") return `<label>Weekday <select data-cron="weekday" ${attrs}>${cronOptions([...CRON_DAYS.entries()], weekday)}</select></label>${at}`;
  if (every === "month") return `<label>Day of month <input type="number" min="1" max="31" step="1" required data-cron="day" ${attrs} value="${esc(day)}"></label>${at}
    <p class="hint" data-cron-short${day > 28 ? "" : " hidden"}>Months without this day are skipped.</p>`;
  return "";
}

/** The fields of a watch. Each control carries `attrs`, which the page reads to find the watch it edits. */
function cronFieldsHtml(watch, attrs = "") {
  const expr = watch?.schedule?.expr ?? "";
  const parts = cronParts(expr);
  // Some engines leave UTC out of the zones they list.
  const zones = typeof Intl.supportedValuesOf === "function" ? [...new Set(["UTC", ...Intl.supportedValuesOf("timeZone")])] : [];
  return `<div class="cron-fields">
    <label>Repeats <select data-cron="every" ${attrs}>${cronOptions(Object.entries(CRON_EVERY), parts.every)}</select></label>
    <div class="cron-when" data-every="${parts.every}">${cronWhenHtml(parts, attrs)}</div>
    <label>Cron <input type="text" data-cron="expr" ${attrs} value="${esc(expr)}" placeholder="0 9 * * 1-5" autocomplete="off" autocapitalize="off" spellcheck="false"></label>
    <label>Time zone <input type="text" data-cron="tz" ${attrs} value="${esc(watch?.tz ?? "")}" list="cron-zones" placeholder="America/Sao_Paulo" autocomplete="off" autocapitalize="off" spellcheck="false"></label>
    ${zones.length ? `<datalist id="cron-zones">${zones.map((zone) => `<option value="${esc(zone)}"></option>`).join("")}</datalist>` : ""}
  </div>`;
}

/** Answers the watch after an `input` or `change` event of one of its fields, and brings the other fields in
 * line with it. Only another preset's controls are drawn again: a full redraw would drop the caret, and on
 * `change` would take away the button whose click ended the typing. */
function cronTyped({ type, target }, watch, attrs = "") {
  const { value } = target;
  const next = cronEdit(watch, target.dataset.cron, value);
  const { expr } = next.schedule;
  const shown = { ...cronParts(expr), expr, tz: next.tz };
  const box = target.closest(".cron-fields");
  const when = box.querySelector(".cron-when");
  if (when.dataset.every !== shown.every) {
    when.dataset.every = shown.every;
    when.innerHTML = cronWhenHtml(shown, attrs);
  }
  for (const control of box.querySelectorAll("[data-cron]")) {
    if (control !== target || type === "change") control.value = shown[control.dataset.cron];
  }
  const short = box.querySelector("[data-cron-short]");
  if (short) short.hidden = shown.day <= 28;
  if (type === "change" && value === "custom") box.querySelector('[data-cron="expr"]').select();
  return next;
}

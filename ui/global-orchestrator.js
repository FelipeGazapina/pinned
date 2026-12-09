// The global orchestrator's account-wide settings, as pure logic: the merge of every machine's
// answer into the one view Felipe edits, the host choice, and the writes a save sends. Kept here
// so node --test can drive it without the page; gui-global-orchestrator.js renders and wires it.

/** The names the settings offer. Anything else is custom text, which the node cleans. */
const GO_NAME_PRESETS = ["Orchestrator", "Admiral", "Commander"];

/** CONTRACTS §2's defaults, for machines that never answered. */
const GO_DEFAULT_SETTINGS = { name: "Orchestrator", host: false, busy: "queue", reports: "auto", group_reports: true, read_aloud: false, auto_merge: false, approve_every_pr: true, approval_profile: "", approval_threshold: 90 };

/** global_orchestrator.rs's APPROVAL_PROFILE_MAX: the node keeps no more of the notes than this. */
const GO_APPROVAL_PROFILE_MAX = 4000;

/** The Approver's score a merge needs, a whole number from 0 to 100; what is not a number is the
 * default 90, as approver.rs's DEFAULT_THRESHOLD. */
function goThreshold(value) {
  const n = typeof value === "number" ? value : String(value ?? "").trim() === "" ? NaN : Number(value);
  return Number.isFinite(n) ? Math.min(100, Math.max(0, Math.round(n))) : GO_DEFAULT_SETTINGS.approval_threshold;
}

/** The busy policy and the report policy, each value with the words the section shows. */
const GO_BUSY_CHOICES = [
  ["queue", "Queue the message"],
  ["refuse", "Refuse and retry later"],
];
const GO_REPORT_CHOICES = [
  ["auto", "Automatic, at end of turn"],
  ["tool_only", "Only when the Captain calls"],
];

/** An older node answers an unknown command and an older hub refuses the call; both wordings
 * appear in the error text, so either one means "this machine needs an update". */
const isOlderPinned = (error) => /unknown variant|can't answer/.test(String(error ?? ""));

/** One account-wide view out of every machine's answer. `machines` holds one entry per machine:
 * `{ id, name, online, settings, update, error }`, with `settings` present only when the machine
 * answered, `update` when it is online but too old, and `error` for any other read failure. The
 * shared fields come from the host when it answered, else from the first machine that did; `host`
 * becomes that machine's id, or null when no machine claims it. */
function mergeGlobalSettings(machines) {
  const answered = machines.filter((m) => m.settings);
  const host = machines.find((m) => m.settings?.host === true) ?? null;
  const base = host?.settings ? host : answered[0] ?? null;
  return { ...GO_DEFAULT_SETTINGS, ...(base?.settings ?? {}), host: host?.id ?? null };
}

/** How the drift note words a machine's own value of each shared field. */
const GO_DRIFT_WORDS = {
  name: (v) => `the name ${v}`,
  busy: (v) => `"${GO_BUSY_CHOICES.find(([c]) => c === v)?.[1] ?? v}" when a Captain is busy`,
  reports: (v) => `reports "${GO_REPORT_CHOICES.find(([c]) => c === v)?.[1] ?? v}"`,
  group_reports: (v) => `Group consecutive reports ${v ? "on" : "off"}`,
  read_aloud: (v) => `Read summaries aloud ${v ? "on" : "off"}`,
  auto_merge: (v) => `Auto-merge ${v ? "on" : "off"}`,
  approve_every_pr: (v) => `Approve every pull request ${v ? "on" : "off"}`,
  approval_profile: () => "different Approver notes",
  approval_threshold: (v) => `an approval threshold of ${v}`,
};

/** The machines whose own settings differ from the account's view, which mergeGlobalSettings takes
 * from the host (else the first machine that answered). A save that missed a machine, or an agent's
 * change approved on one machine, leaves it so, and an agent that starts there follows its own
 * values. Each entry names the machine and the values it holds instead. A field missing from a
 * machine's answer, as from an older pinned, is not compared. A machine `pending` on the hub's last
 * save is neither the base nor compared: the hub sends it that save, and its note says so. */
function globalSettingsDrift(machines) {
  const answered = machines.filter((m) => m.settings && !m.pending);
  const host = machines.find((m) => !m.pending && m.settings?.host === true) ?? null;
  const base = host?.settings ? host : answered[0] ?? null;
  if (!base) return [];
  const want = { ...GO_DEFAULT_SETTINGS, ...base.settings };
  return answered
    .filter((m) => m !== base)
    .map((m) => ({ id: m.id, name: m.name, base: base.name, values: Object.keys(GO_DRIFT_WORDS).filter((k) => k in m.settings && m.settings[k] !== want[k]).map((k) => GO_DRIFT_WORDS[k](m.settings[k])) }))
    .filter((d) => d.values.length);
}

/** The writes a save sends: the shared fields to every online machine that can take them, with
 * `host` true only on the chosen machine. Offline and too-old machines are skipped; the section
 * tells Felipe about them instead of failing the save. */
function globalSettingsWrites(view, machines) {
  return machines
    .filter((m) => m.online && !m.update)
    .map((m) => ({
      machine: m.id,
      settings: {
        name: view.name,
        host: m.id === view.host,
        busy: view.busy,
        reports: view.reports,
        group_reports: view.group_reports !== false,
        read_aloud: !!view.read_aloud,
        auto_merge: !!view.auto_merge,
        approve_every_pr: view.approve_every_pr !== false,
        approval_profile: view.approval_profile ?? "",
        approval_threshold: goThreshold(view.approval_threshold),
      },
    }));
}

/** Whether a save from `before` to `after` tells the running Captains and the orchestrator, as
 * global_orchestrator.rs's approval_notice decides: auto-merge changed. The Approver's notes and
 * threshold reach no running session: pinned applies them at the next pull request. */
function approvalChangeTold(before, after) {
  return !!before.auto_merge !== !!after.auto_merge;
}

/** What the PR list shows of pinned's Approver on a pull request: the score and the decision. */
function approverBadge(approval) {
  if (!approval) return null;
  const score = approval.score == null ? "no score" : `${approval.score}/100`;
  const decision = approval.outcome === "merge" ? "merge automático" : "espera sua revisão";
  return { text: `Approver ${score} · ${decision}`, merge: approval.outcome === "merge", why: (approval.holds ?? []).join("; ") };
}

const workersLabel = (n) => `${n} worker${n === 1 ? "" : "s"}`;

/** How the projects page and the Captains rail name a `captainState`, and the rail a machine that is away. */
const CAPTAIN_STATE_LABELS = { working: "Working", idle: "Idle", none: "No Captain", offline: "Offline" };

/** The rail's second line for one project, out of what `captainFacts` gathers: the machine, then
 * what its state counts (running workers, the last report, threads at work, when the machine was
 * last seen), then how many of its threads wait on the user. `reported` and `seen` come worded. */
function captainRailSub({ state, machine, workers = 0, working = 0, needs = [], reported = null, seen = null }) {
  const parts = [machine.name];
  if (state === "working" && workers) parts.push(workersLabel(workers));
  if (state === "idle" && reported) parts.push(`reported ${reported}`);
  if (state === "none" && working) parts.push(`${working} thread${working === 1 ? "" : "s"} working`);
  if (state === "offline" && seen) parts.push(seen);
  if (needs.length) parts.push(`${needs.length} needs you`);
  return parts.join(" · ");
}

/** What a report card says about its Captain right now: counts of the project's threads at work
 * and waiting on the user, or, with neither, the Captain's own state after its machine. */
function reportCaptainState({ state, working = 0, needs = [] }) {
  const chips = [working && { tone: "working", text: `${working} working` }, needs.length && { tone: "needs", text: `${needs.length} needs you` }].filter(Boolean);
  const now = { idle: "idle now", working: "working now", offline: "offline" }[state];
  return { chips, where: chips.length || !now ? "" : ` · ${now}` };
}

/** One line per machine the save could not reach, in the machine's own words: too old, offline, or
 * failed, and one `pending` on the hub's last save, which the hub sends it when it connects.
 * Machines that took the settings stay quiet. */
function globalSettingsNotes(machines) {
  return machines
    .filter((m) => m.update || !m.online || m.error || m.pending)
    .map((m) =>
      m.update ? `${m.name} needs to update pinned`
      : !m.online && m.pending ? `${m.name} is offline; it gets the saved settings when it reconnects`
      : !m.online ? `${m.name} is offline; once it is back, this page shows whether it matches`
      : m.error ? `${m.name}: ${m.error}`
      : `${m.name} has not taken the last save yet; the hub sends it again each time ${m.name} connects`,
    );
}

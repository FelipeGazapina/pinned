// #349 units 5-6: the Plan surface, a Captain thread's plans in the right panel (plan.rs), and the Captains surface
// on the Orchestrator thread, one card per Captain. gui-panel.js owns the panel frame, the add menu entry and the
// render dispatch; this file draws the surfaces, keeps their data current and owns their clicks. Loaded after
// gui-surfaces.js.

/** A dots track's cell width and row height for one main step, in px: the Captains surface's tree in place. */
const PLAN_DOTS = { cell: 24, row: 30 };

/** The words a step and a Captain's plan show. Every surface that names a state reads them from here. */
const PLAN_STEP_WORD = { done: "Done", running: "Running now", failed: "Failed", waiting: "Waiting for your go", pending: "Not started" };
/** The short tag a step row carries beside its name; a done or upcoming step carries none. */
const PLAN_STEP_TAG = { running: "Now", failed: "Failed", waiting: "Needs you" };
/** What the top card says about the step that matters now, by its state. */
const PLAN_NOW_WORD = { waiting: "Needs you", failed: "Fixing a problem", running: "Working on now" };
const PLAN_CARD_WORD = { needs_you: "Needs you", fixing: "Fixing", working: "Working", idle: "Idle", finished: "Finished", closed: "Closed" };
const PLAN_ORDER = { needs_you: 0, fixing: 1, working: 2, idle: 3, finished: 4, closed: 5 };
/** The states the Captains header counts, in its order. */
const CAPTAIN_COUNTED = ["needs_you", "fixing", "working", "idle"];
/** What each letter of a glance's strips means: `x` is a done step that took a fix. */
const PLAN_DOT_STATE = { d: "done", x: "done", r: "running", f: "failed", w: "waiting", p: "pending" };

const planAfterFix = (step) => step.state === "done" && /^after /.test(step.why ?? "");
const planStepWord = (step) => (planAfterFix(step) ? "Done, after one fix" : PLAN_STEP_WORD[step.state]);
const planMains = (plan) => plan.lists.flatMap((list) => list.steps);
const planFixOpen = (s, step) => s.fixOpen?.[step.id] ?? step.state === "failed";
/** Who runs a step: the worker's name when the hub gives one, else Worker for a delegated step, else the Captain. */
const planRunBy = (step) => step.by ?? (step.task ? "Worker" : "Captain");
const planCost = (cost) => (cost == null ? "" : `$${cost.toFixed(2)}`);
const planClock = (ms) => new Date(ms).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });

/** A list's tone and word, from its steps. */
function planListWord(list) {
  if (!list.steps.length) return ["pending", "Not started"];
  const states = list.steps.map((s) => s.state);
  if (states.every((x) => x === "done")) return list.steps.some(planAfterFix) ? ["done", "Done, after one fix"] : ["done", "Done"];
  if (states.includes("failed")) return ["failed", list.steps.some((s) => s.state === "failed" && s.fixes.length) ? "Failed, fix in progress" : "Failed"];
  if (states.includes("waiting")) return ["waiting", "Waiting for your go"];
  if (states.includes("running")) return ["running", "Running now"];
  if (states.includes("done")) return ["running", "Between steps"];
  return ["pending", "Not started"];
}

/** The step the footer shows when none is picked: the first waiting one, else a running fix, else the first running. */
function planLiveStep(plan) {
  for (const want of ["waiting", "failed", "running"]) {
    for (const step of planMains(plan)) {
      if (step.state !== want) continue;
      if (want !== "failed") return step;
      return step.fixes.flatMap((f) => f.steps).find((x) => x.state === "running") ?? step;
    }
  }
  return null;
}

function planFindStep(plan, id) {
  for (const list of plan.lists) {
    for (const step of list.steps) {
      if (step.id === id) return { step, list, under: null, fix: null };
      for (const fix of step.fixes) {
        const hit = fix.steps.find((x) => x.id === id);
        if (hit) return { step: hit, list, under: step, fix };
      }
    }
  }
  return null;
}

/** Cells for one list: the x of every main step, and where each open fix branch sits. */
function planLayout(list, s) {
  const Z = PLAN_DOTS;
  const pad = 16;
  let x = pad + Z.cell / 2;
  const xs = [];
  const fixes = [];
  for (const step of list.steps) {
    xs.push(x);
    const fsteps = step.fixes.flatMap((f) => f.steps);
    let gap = Z.cell;
    if (fsteps.length && planFixOpen(s, step)) {
      fixes.push({ at: x, step, steps: fsteps, xs: fsteps.map((_, k) => x + (k + 0.6) * Z.cell) });
      gap = Math.max(Z.cell, (fsteps.length + 0.5) * Z.cell);
    }
    x += gap;
  }
  const last = xs.at(-1) ?? pad + Z.cell / 2;
  return { xs, fixes, last, width: last + Z.cell / 2 + pad };
}

// ---- data: the glance from every tabs push, the full plans fetched when the glance moves ----

const planCache = new Map(); // tab key -> { sig, plans, loading, dirty, failed }

/** The part of the glance the surface draws: a push that leaves it alone sends no call. */
const planSig = (t) => JSON.stringify([t.view.session ?? null, (t.view.plans ?? []).map((g) => [g.id, g.state, g.done, g.total, g.strips, g.finished_at ?? null])]);
const isPlanCaptain = (tab) => !!tab && tab.view.role === "orchestrator" && !tab.view.orchestrator_global;
/** The Orchestrator's own thread, where the Captains surface shows. */
const isGlobalThread = (tab) => tab?.view?.orchestrator_global === true;
const planGlances = (t) => [...(t.view.plans ?? [])].sort((a, b) => PLAN_ORDER[a.state] - PLAN_ORDER[b.state]);

/** The Captain's full plans for the glance it has now. The call for a new glance starts its fetch; one in flight
 * per tab, and a glance that moves while it loads fetches once more after it. */
function planRefresh(t) {
  const c = planCache.get(t.key) ?? { sig: null, plans: null, loading: false, dirty: false, failed: false };
  planCache.set(t.key, c);
  const sig = planSig(t);
  if (c.sig === sig) return c;
  if (c.loading) {
    c.dirty = true;
    return c;
  }
  c.sig = sig;
  c.loading = true;
  c.dirty = false;
  c.failed = false;
  callOn(t.machine, { cmd: "plan", tab: t.view.id }).then(
    (plans) => {
      c.loading = false;
      c.plans = plans ?? [];
      planSettled(c);
    },
    () => {
      c.loading = false;
      c.failed = true;
      planSettled(c);
    },
  );
  return c;
}
function planSettled(c) {
  if (c.dirty) {
    c.dirty = false;
    c.sig = null;
  }
  planRerender();
}
/** The plan the surface shows: the picked one, else the most urgent plan the hub has sent. */
function planPicked(t, s) {
  const plans = planCache.get(t.key)?.plans ?? [];
  return plans.find((x) => x.id === s.plan) ?? planGlances(t).map((g) => plans.find((x) => x.id === g.id)).find(Boolean) ?? null;
}
function planRerender() {
  if (shownSurface(active)?.kind === "plan") renderPanel();
}

/** The fold, the picked plan and the picked step belong to one Captain session: a session change (a /resume) or a
 * different Captain starts them over, so an old pick never lands on the new session's plan with the same id. */
function planKeep(s, t) {
  const session = t.view.session ?? null;
  if (s.keep?.key === t.key && s.keep?.session === session) return;
  s.keep = { key: t.key, session };
  delete s.folded;
  delete s.fixOpen;
  delete s.plan;
  delete s.step;
}

/** The Captain whose plan the surface draws now: the thread's own, or on the Orchestrator's Captains surface the one
 * in full view. */
function planSubject(s, t) {
  if (!isGlobalThread(t)) return t;
  return (s.focus && tabByKey(s.focus.key)) ?? null;
}

/** A resume (`carry_plans`) drops a tab's old plans without a word on the wire. The surface keeps the last glance it
 * drew per thread, so a session change that takes an unfinished plan away shows one line until it is dismissed.
 * A resumed session numbers its plans from p1 again, so a plan counts as the same only with its id and title. */
function planDetectDropped(t) {
  const p = panelOf(t);
  const session = t.view.session ?? null;
  const unfinished = (t.view.plans ?? []).filter((g) => !g.finished_at);
  const seen = p.seen;
  let changed = false;
  if (seen && seen.session !== session) {
    const gone = seen.plans.filter((g) => !unfinished.some((u) => u.id === g.id && u.title === g.title));
    if (gone.length) {
      p.dropped = gone.map((g) => g.title);
      changed = true;
    }
  }
  const next = { session, plans: unfinished.map((g) => ({ id: g.id, title: g.title })) };
  if (JSON.stringify(next) !== JSON.stringify(seen)) {
    p.seen = next;
    changed = true;
  }
  if (changed) savePanel(t);
}

/** A new plan id opens the surface once, on the viewed Captain, with its panel closed. The opened ids belong to one
 * session: a resume restarts plan ids at p1, so a session change starts the list over and only that session's ids stay.
 * A plan the resume carried over keeps its id and title, and counts as opened already: it does not reopen the surface. */
function planAutoOpen(t) {
  const p = panelOf(t);
  const session = t.view.session ?? null;
  const plans = t.view.plans ?? [];
  const carried = p.seen && p.seen.session !== session ? plans.filter((g) => p.seen.plans.some((u) => u.id === g.id && u.title === g.title)).map((g) => g.id) : [];
  const opened = p.autoOpened?.session === session ? p.autoOpened.ids : carried;
  const fresh = plans.filter((g) => !g.finished_at && !opened.includes(g.id));
  const next = { session, ids: [...opened, ...fresh.map((g) => g.id)] };
  if (JSON.stringify(next) !== JSON.stringify(p.autoOpened)) {
    p.autoOpened = next;
    savePanel(t);
  }
  if (!fresh.length || p.open) return;
  addSurface(t, p.surfaces.find((x) => x.kind === "plan") ?? { id: "plan", kind: "plan", title: "Plan" });
}

/** Every tabs push. On a Captain: auto-open for a new plan, the dropped line, and a fetch when the shown glance moved.
 * On the Orchestrator: the Captains surface redraws from the glances, and fetches only the cards that are unfolded. */
function onPlanPush() {
  const t = active;
  if (!t || !guiOn()) return;
  if (isGlobalThread(t)) return planRerender();
  if (!isPlanCaptain(t)) return;
  planAutoOpen(t);
  planDetectDropped(t);
  if (shownSurface(t)?.kind === "plan") planRefresh(t);
}

// ---- the Orchestrator's Captains: one card per Captain, the words and order from its plans and its own wait ----

/** A Captain's card: its state, the word for it, and the plan the card leads with. The most urgent of its own wait for
 * the user, its own work and its plans decides the state. The rail's word is this word too. */
function captainCard(t) {
  const plans = planGlances(t);
  const own = threadState(t) === "needs" ? "needs_you" : threadState(t) === "working" ? "working" : null;
  const state = [own, plans[0]?.state].filter(Boolean).sort((a, b) => PLAN_ORDER[a] - PLAN_ORDER[b])[0] ?? "idle";
  const lead = plans.find((g) => g.state === state) ?? plans[0] ?? null;
  const ends = plans.map((g) => g.finished_at).filter((at) => at != null);
  const word = state === "finished" && ends.length ? `Finished at ${planClock(Math.max(...ends))}` : PLAN_CARD_WORD[state];
  return { state, word, plans, now: lead?.now ?? "", done: lead?.done ?? 0, total: lead?.total ?? 0 };
}

/** Every Captain tab with its card, and the project and machine its card names. */
function captainRows() {
  const facts = captainFacts();
  return tabs.filter(isPlanCaptain).map((t) => ({
    tab: t,
    card: captainCard(t),
    name: facts.find((f) => f.captain === t.key)?.name ?? projectName(t),
    machine: machineName(t.machine),
  }));
}

/** One plan's dots: a group per list, a dot per step, as the glance's strips spell them. */
const planStripHtml = (g) => `<span class="pl-dots">${g.strips.map((x) => `<span class="pl-grp">${[...x].map((ch) => `<i class="pl-sd" data-state="${PLAN_DOT_STATE[ch] ?? "pending"}"></i>`).join("")}</span>`).join("")}</span>`;

/** The rail row's dots: one strip per unfinished plan of its Captain. */
function planRailStripHtml(t) {
  const live = planGlances(t).filter((g) => !g.finished_at);
  return live.length ? `<span class="pl-railstrip">${live.map(planStripHtml).join("")}</span>` : "";
}

/** The Captains surface as a whole: the header counts, the cards by urgency, the plain Captains, or the full plan. */
function captainsView(s) {
  const rows = captainRows();
  const focus = s.focus ? rows.find((r) => r.tab.key === s.focus.key) : null;
  if (focus) return `<div class="pl" data-view="full">${captainFullHtml(focus, s)}</div>`;
  if (!rows.length) return `<div class="pl" data-view="captains"><div class="pl-empty"><p class="t">No Captain yet</p><p>A project's Captain keeps its plan here.</p></div></div>`;
  const withPlan = rows.filter((r) => r.card.plans.length).sort((a, b) => PLAN_ORDER[a.card.state] - PLAN_ORDER[b.card.state]);
  const plain = rows.filter((r) => !r.card.plans.length);
  const count = CAPTAIN_COUNTED.map((k) => [k, rows.filter((r) => r.card.state === k).length])
    .filter(([, n]) => n)
    .map(([k, n]) => `${n} ${PLAN_CARD_WORD[k].toLowerCase()}`)
    .join(" · ");
  const cards = withPlan.map((r) => captainCardHtml(r, s)).join("");
  const rest = plain.length ? `<p class="pl-sec">No plan running</p>${plain.map(captainPlainHtml).join("")}` : "";
  return `<div class="pl" data-view="captains"><div class="pl-head"><span class="pl-count">${count}</span></div><div class="pl-scroll pl-cards">${cards}${rest}</div></div>`;
}

/** A card: the Captain's tile, name, machine, the now line, the word, done of total, a strip per unfinished plan, and
 * the tree in place when unfolded. Unfolded for this session only: a resume folds it again. */
function captainCardHtml(r, s) {
  const { tab, card } = r;
  const open = s.unfolded?.[tab.key] === (tab.view.session ?? "");
  const strips = card.plans
    .filter((g) => !g.finished_at)
    .map((g) => `<div class="pl-strip"><span class="t" title="${esc(g.title)}">${esc(g.title)}</span>${planStripHtml(g)}</div>`)
    .join("");
  const body = open ? planInPlaceHtml(r) : "";
  return `<section class="pl-card" data-cstate="${card.state}" data-open="${open}"><button type="button" class="pl-card-head" data-card="${esc(tab.key)}" aria-expanded="${open}">${captainMonoHtml(r.name)}<span class="text"><span class="top"><span class="name">${esc(r.name)}</span><span class="machine">${esc(r.machine)}</span></span><span class="sub">${esc(card.now)}</span></span><span class="end"><span class="pl-word" data-tone="${card.state}">${card.word}</span><span class="n">${card.done}/${card.total}</span></span>${icon(open ? "chevron-up" : "chevron-down", "chev")}</button>${strips}${body}</section>`;
}

/** A Captain with no plan: a short row under No plan running. Its thread opens from its own button. */
const captainPlainHtml = (r) => `<div class="pl-idle">${captainMonoHtml(r.name)}<span class="name">${esc(r.name)}</span><span class="machine">${esc(r.machine)}</span><span class="pl-word" data-tone="${r.card.state}">${r.card.word}</span><button type="button" class="ghost" data-open-thread="${esc(r.tab.key)}">${icon("arrow-up-right")}Open thread</button></div>`;

/** The tree in place of an unfolded card: its unfinished plans stacked as dots, without step names. Fetches
 * that Captain's plans once per glance change. Its controls are the full plan and the thread. */
function planInPlaceHtml(r) {
  const c = planRefresh(r.tab);
  const actions = `<div class="pl-card-actions"><button type="button" class="outline" data-full="${esc(r.tab.key)}">${icon("maximize-2")}Open the full plan</button><button type="button" class="ghost" data-open-thread="${esc(r.tab.key)}">${icon("arrow-up-right")}Open thread</button></div>`;
  if (!c.plans) return `<div class="pl-card-body"><p class="pl-loading">${c.failed ? "Could not load the plan." : "Loading the plan…"}</p>${actions}</div>`;
  const live = r.card.plans
    .filter((g) => !g.finished_at)
    .map((g) => c.plans.find((p) => p.id === g.id))
    .filter(Boolean);
  const trees = live.map((p) => `<div class="pl-mini"><p class="pl-mini-title">${esc(p.title)}</p><div class="pl-lists">${p.lists.map(planDotsListHtml).join("")}</div></div>`).join("");
  return `<div class="pl-card-body">${trees || `<p class="pl-loading">Every plan is finished.</p>`}${actions}</div>`;
}

/** A list in the tree in place: its name, its word and its dots track. It has no controls. */
function planDotsListHtml(list) {
  const [tone, word] = planListWord(list);
  return `<section class="pl-list"><div class="pl-list-head"><span class="pl-list-name">${esc(list.name)}</span><span class="pl-word" data-tone="${tone}">${word}</span></div>${planTrackHtml(list, {})}</section>`;
}

/** The whole plan of one Captain on the Orchestrator's surface, with All Captains back and Open thread. */
function captainFullHtml(r, s) {
  const lead = `<div class="pl-fullhead"><button type="button" class="ghost pl-back" data-back>${icon("chevron-left")}All Captains</button>${captainMonoHtml(r.name)}<span class="name">${esc(r.name)}</span><span class="machine">${esc(r.machine)}</span><button type="button" class="ghost" data-open-thread="${esc(r.tab.key)}">${icon("arrow-up-right")}Open thread</button></div>`;
  return planBodyHtml(r.tab, s, { captains: true, lead });
}

// ---- render ----

function planDroppedHtml(p) {
  if (!p.dropped?.length) return "";
  const text = p.dropped.length === 1 ? `1 plan from before /resume was not carried over: ${esc(p.dropped[0])}.` : `${p.dropped.length} plans from before /resume were not carried over: ${p.dropped.map((x) => esc(x)).join(", ")}.`;
  return `<div class="pl-dropped" role="status">${icon("history")}<span>${text}</span><button type="button" class="icon" data-dismiss-dropped title="Dismiss">${icon("x")}</button></div>`;
}

/** One dot on a dots track. The tree in place names no step: its title holds the name and the state. */
function planDotHtml(step, x, y, s) {
  const picked = s.step === step.id ? " picked" : "";
  return `<button type="button" class="pl-step${picked}" data-step="${esc(step.id)}" data-state="${step.state}"${planAfterFix(step) ? ' data-fixed=""' : ""} style="left:${x - PLAN_DOTS.cell / 2}px;top:${y - 8}px;width:${PLAN_DOTS.cell}px" title="${esc(step.name)} · ${esc(planStepWord(step))}"><span class="pl-dot"></span></button>`;
}

/** A list's dots track: the dots on the base line, the open fix branches and the steps. */
function planTrackHtml(list, s) {
  const Z = PLAN_DOTS;
  const { xs, fixes, last, width } = planLayout(list, s);
  const dotY = Z.row / 2;
  const height = Z.row + (fixes.length ? Z.row : 0);
  let doneTo = -1;
  while (doneTo + 1 < list.steps.length && list.steps[doneTo + 1].state === "done") doneTo++;
  let svg = `<line class="pl-base" x1="0" y1="${dotY}" x2="${last}" y2="${dotY}"/>`;
  if (doneTo >= 0) svg += `<line class="pl-fill" x1="0" y1="${dotY}" x2="${xs[doneTo]}" y2="${dotY}"/>`;
  let steps = "";
  for (const f of fixes) {
    const fy = Z.row + dotY;
    const r = 7;
    const rx = f.xs.at(-1) + Z.cell * 0.5;
    const healed = f.steps.every((x) => x.state === "done");
    svg += `<path class="pl-u${healed ? " healed" : ""}" d="M${f.at},${dotY} V${fy - r} Q${f.at},${fy} ${f.at + r},${fy} H${rx - r} Q${rx},${fy} ${rx},${fy - r} V${dotY}"/>`;
    f.steps.forEach((st, k) => (steps += planDotHtml(st, f.xs[k], fy, s)));
  }
  list.steps.forEach((st, i) => (steps += planDotHtml(st, xs[i], dotY, s)));
  return `<div class="pl-track" data-z="0" style="height:${height}px"><div class="pl-canvas" style="width:${width}px;height:${height}px"><svg width="${width}" height="${height}" aria-hidden="true">${svg}</svg>${steps}</div></div>`;
}

/** What a picked step says under its row: what it does, why it stopped, who runs it, its cost, and its thread. */
function planStepMoreHtml(step) {
  const what = step.what ? `<p class="pl-more-what">${esc(step.what)}</p>` : "";
  const why = step.why && !planAfterFix(step) ? `<p class="pl-why">${esc(step.why)}</p>` : "";
  const cost = step.cost == null ? "" : `<dt>Cost</dt><dd>${esc(planCost(step.cost))}</dd>`;
  const open = step.task ? `<button type="button" class="outline pl-open" data-open-task="${esc(step.task)}">${icon("arrow-up-right")}Open thread</button>` : "";
  return `<div class="pl-more" data-state="${step.state}">${what}${why}<dl class="pl-facts"><dt>Run by</dt><dd>${esc(planRunBy(step))}</dd>${cost}</dl>${open}</div>`;
}

/** One step as a row: its mark, its whole name, a tag when it is the one that matters now, and below it its fix
 * steps when the fix is shown, and its details when picked. */
function planRowHtml(step, s, fix = false) {
  const picked = s.step === step.id;
  const mark = step.state === "done" ? icon("check") : step.state === "failed" ? icon("x") : "";
  const tag = planAfterFix(step) ? `<span class="pl-tag" data-tone="done">after one fix</span>` : PLAN_STEP_TAG[step.state] ? `<span class="pl-tag">${PLAN_STEP_TAG[step.state]}</span>` : "";
  const fixes = !fix && planFixOpen(s, step) ? step.fixes.flatMap((f) => f.steps).map((x) => planRowHtml(x, s, true)).join("") : "";
  return `<li class="pl-row-item${fix ? " fix" : ""}"><button type="button" class="pl-row${picked ? " picked" : ""}" data-step="${esc(step.id)}" data-state="${step.state}" aria-expanded="${picked}" title="${esc(planStepWord(step))}"><span class="pl-mark">${mark}</span><span class="pl-row-name">${esc(step.name)}</span>${tag}</button>${picked ? planStepMoreHtml(step) : ""}${fixes ? `<ul class="pl-rows">${fixes}</ul>` : ""}</li>`;
}

/** The chip that shows or hides how a list's steps were fixed, when any was. */
function planFixChipHtml(list, s) {
  const fixSteps = list.steps.filter((x) => x.fixes.length);
  if (!fixSteps.length) return "";
  const on = fixSteps.some((x) => planFixOpen(s, x));
  const n = fixSteps.reduce((k, x) => k + x.fixes.length, 0);
  return `<button type="button" class="pl-fixchip" data-fixchip="${esc(list.id)}" aria-pressed="${on}" title="${on ? "Hide" : "Show"} how it was fixed">${icon("git-branch")}${n} ${n === 1 ? "fix" : "fixes"}</button>`;
}

/** A list: its name, done of total, its word and its fix chip, then every step as a row. A plan of one list draws
 * no head: its fix chip sits beside Steps. */
function planListHtml(list, s, alone) {
  const rows = `<ul class="pl-rows">${list.steps.map((x) => planRowHtml(x, s)).join("")}</ul>`;
  if (alone) return `<section class="pl-list">${rows}</section>`;
  const folded = (s.folded ?? []).includes(list.id);
  const [tone, word] = planListWord(list);
  const done = list.steps.filter((x) => x.state === "done").length;
  const head = `<div class="pl-list-head"><button type="button" class="pl-fold" data-fold="${esc(list.id)}" aria-expanded="${!folded}">${icon(folded ? "chevron-right" : "chevron-down")}<span class="pl-list-name">${esc(list.name)}</span></button><span class="pl-list-n">${done}/${list.steps.length}</span><span class="pl-word" data-tone="${tone}">${word}</span>${planFixChipHtml(list, s)}</div>`;
  return folded ? `<section class="pl-list folded">${head}</section>` : `<section class="pl-list">${head}${rows}</section>`;
}

/** The first step after `step` on the main line that has not started. */
function planNextStep(plan, step) {
  const ms = planMains(plan);
  const from = step ? ms.findIndex((x) => x.id === step.id) + 1 : 0;
  return ms.slice(from).find((x) => x.state === "pending") ?? null;
}

/** The card at the top: the step that matters now in plain words, what it needs, and what comes after it. */
function planNowHtml(plan) {
  const live = planLiveStep(plan);
  const main = live && (planFindStep(plan, live.id).under ?? live);
  const next = planNextStep(plan, main);
  const then = next ? `<p class="pl-now-next"><span>Next</span>${esc(next.name)}</p>` : "";
  if (!main) {
    if (plan.closed) return `<div class="pl-now" data-state="pending"><p class="pl-now-word">Closed</p><p class="pl-now-name">${esc(plan.closed)}</p></div>`;
    if (plan.finished_at || !next) return `<div class="pl-now" data-state="done"><p class="pl-now-word">${icon("check")}All done</p>${plan.finished_at ? `<p class="pl-now-what">Finished at ${planClock(plan.finished_at)}.</p>` : ""}</div>`;
    return `<div class="pl-now" data-state="pending"><p class="pl-now-word">Up next</p><p class="pl-now-name">${esc(next.name)}</p>${next.what ? `<p class="pl-now-what">${esc(next.what)}</p>` : ""}</div>`;
  }
  const fixing = main.state === "failed" && live !== main ? `<p class="pl-now-what">Fixing it now: ${esc(live.name)}</p>` : "";
  const why = main.why && !planAfterFix(main) ? `<p class="pl-why">${esc(main.why)}</p>` : "";
  const what = main.what ? `<p class="pl-now-what">${esc(main.what)}</p>` : "";
  const task = live.task ?? main.task;
  const by = main.state === "running" ? `<p class="pl-now-by">${esc(planRunBy(main))} is on it</p>` : "";
  const open = task ? `<button type="button" class="outline pl-open" data-open-task="${esc(task)}">${icon("arrow-up-right")}Open thread</button>` : "";
  return `<div class="pl-now" data-state="${main.state}"><p class="pl-now-word"><span class="pl-dot"></span>${PLAN_NOW_WORD[main.state]}</p><p class="pl-now-name">${esc(main.name)}</p>${what}${why}${fixing}${by}${open}${then}</div>`;
}

/** Every plan of the Captain, the shown one marked, most urgent first: a whole title and its word per row. */
function planOthersHtml(glances, plan) {
  const rows = glances
    .map((g) => `<button type="button" class="pl-other" data-plan="${esc(g.id)}" data-cstate="${g.state}" aria-selected="${g.id === plan.id}"><i class="pl-cdot"></i><span class="t">${esc(g.title)}</span><span class="pl-word" data-tone="${g.state}">${PLAN_CARD_WORD[g.state]}</span><span class="n">${g.finished_at ? planClock(g.finished_at) : `${g.done}/${g.total}`}</span></button>`)
    .join("");
  return `<section class="pl-others" role="tablist"><p class="pl-sec">All plans · ${glances.length}</p>${rows}</section>`;
}

/** A line above the shown plan when another plan needs the user, with a button to show it. */
function planAlsoHtml(glances, plan) {
  const need = glances.filter((g) => g.id !== plan.id && g.state === "needs_you");
  if (!need.length) return "";
  const text = need.length === 1 ? `Another plan needs you: ${esc(need[0].title)}` : `${need.length} other plans need you`;
  return `<button type="button" class="pl-also" data-plan="${esc(need[0].id)}"><i class="pl-cdot"></i><span>${text}</span>${icon("chevron-right")}</button>`;
}

/** The body of the surface for one Captain: dropped line, the shown plan's title and one-line state, the card for
 * what matters now, every step as a row, and the other plans. On the Captains surface's full view `captains` drops
 * the dropped line, and `lead` goes first. */
function planBodyHtml(t, s, { captains = false, lead = "" } = {}) {
  planKeep(s, t);
  const dropped = captains ? "" : planDroppedHtml(panelOf(t));
  const empty = `<div class="pl-empty"><p class="t">The Captain is writing its plan</p><p>Each part of the work shows up here as a list of steps.</p></div>`;
  const glances = planGlances(t);
  if (!glances.length) return `${lead}${dropped}${empty}`;
  const c = planRefresh(t);
  if (!c.plans) return `${lead}${dropped}<p class="pl-loading">${c.failed ? "Could not load the plan." : "Loading the plan…"}</p>`;
  const plan = planPicked(t, s);
  if (!plan) return `${lead}${dropped}${empty}`;
  const g = glances.find((x) => x.id === plan.id);
  const ms = planMains(plan);
  const done = ms.filter((x) => x.state === "done").length;
  const at = plan.closed ? `Closed: ${esc(plan.closed)}` : plan.finished_at ? `Finished at ${planClock(plan.finished_at)}` : `Asked at ${planClock(plan.asked_at)}`;
  const word = g ? `<span class="pl-word" data-tone="${g.state}">${PLAN_CARD_WORD[g.state]}</span>` : "";
  const top = `<div class="pl-top"><p class="pl-title">${esc(plan.title)}</p><p class="pl-sum">${word}<span class="pl-count">${done} of ${ms.length} steps done · ${at}</span></p><div class="pl-progress"><span style="width:${ms.length ? (done / ms.length) * 100 : 0}%"></span></div></div>`;
  const alone = plan.lists.length === 1;
  const lists = plan.lists.map((l) => planListHtml(l, s, alone)).join("");
  const stepsHead = `<div class="pl-steps-head"><p class="pl-sec">Steps</p>${alone ? planFixChipHtml(plan.lists[0], s) : ""}</div>`;
  const others = glances.length > 1 ? planOthersHtml(glances, plan) : "";
  return `${lead}${dropped}<div class="pl-scroll">${planAlsoHtml(glances, plan)}${top}${planNowHtml(plan)}${stepsHead}<div class="pl-lists">${lists}</div>${others}</div>`;
}

function renderPlanPanel(s) {
  const t = active;
  if (isGlobalThread(t)) return showPanel(captainsView(s));
  if (!isPlanCaptain(t)) return showPanel(`<div class="pl"><div class="pl-empty"><p class="t">No plan here</p><p>Only a project's Captain keeps a plan.</p></div></div>`);
  planDetectDropped(t);
  showPanel(`<div class="pl" data-view="plan">${planBodyHtml(t, s)}</div>`);
}

// ---- clicks ----

function onPlanClick(e) {
  const thread = active;
  const s = thread && shownSurface(thread);
  if (!s || s.kind !== "plan" || !e.target.closest(".pl")) return;
  const q = (sel) => e.target.closest(sel);
  let el;
  if ((el = q("[data-card]"))) {
    const key = el.dataset.card;
    const session = tabByKey(key)?.view.session ?? "";
    s.unfolded = { ...(s.unfolded ?? {}) };
    if (s.unfolded[key] === session) delete s.unfolded[key];
    else s.unfolded[key] = session;
  } else if ((el = q("[data-full]"))) s.focus = { key: el.dataset.full };
  else if (q("[data-back]")) s.focus = null;
  else if ((el = q("[data-open-thread]"))) return activate(tabByKey(el.dataset.openThread));
  else if (q(".pl-card-body")) return;
  else {
    const t = planSubject(s, thread);
    if (!t) return;
    planKeep(s, t);
    if ((el = q("[data-fold]"))) {
      const id = el.dataset.fold;
      s.folded = (s.folded ?? []).includes(id) ? s.folded.filter((x) => x !== id) : [...(s.folded ?? []), id];
    } else if ((el = q("[data-fixchip]"))) {
      const list = planPicked(t, s)?.lists.find((l) => l.id === el.dataset.fixchip);
      const steps = (list?.steps ?? []).filter((x) => x.fixes.length);
      const on = !steps.some((x) => planFixOpen(s, x));
      s.fixOpen = { ...(s.fixOpen ?? {}) };
      for (const step of steps) s.fixOpen[step.id] = on;
    } else if ((el = q("[data-step]"))) s.step = s.step === el.dataset.step ? null : el.dataset.step;
    else if ((el = q("[data-plan]"))) {
      s.plan = el.dataset.plan;
      s.step = null;
    } else if (q("[data-dismiss-dropped]")) panelOf(t).dropped = null;
    else if ((el = q("[data-open-task]"))) return openDelegated(el.dataset.openTask, t);
    else return;
    if (t !== thread) savePanel(t);
  }
  savePanel(thread);
  planRerender();
}

panelBody.addEventListener("click", onPlanClick);
onModelChange(onPlanPush);

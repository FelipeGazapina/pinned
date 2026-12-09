/** The Needs you page: one card for everything that waits on the user, on every machine, answered in
 * place. Threads come from needsYouItems() (redesign-model.js), agents' requests to act as the user
 * from agentConfirmations (agent-surface.js), and threads whose last reply asked something from
 * offerOf (global-chat.js), and the cards the global orchestrator and Captains put up with ask_user from
 * the hub's `asks` push (needsYouAsks). A project with two or more decisions (approvals, questions,
 * plans) draws them as one group at its first decision's place. A tap in a group picks an answer and
 * sends nothing; the group's one button sends every pick at once, each through needsYouAnswer to its
 * own thread. A tap on an agent's card answers it at once with answer_ask. The page repaints on
 * onModelChange while it shows and drops its listener and clock once it does not. */

/** What each card kind reads as: the word on its head, its status dot, and its place in the list,
 * an agent's card with a question waiting first, then the other asks, then what stopped, then what
 * only wants a look, an answered card among them. */
const NEEDS_YOU_KINDS = {
  shown: { label: "Agent request", glyph: "needs", rank: -2 },
  ask: { label: "Asks you", glyph: "needs", rank: -1 },
  agent: { label: "Agent request", glyph: "needs", rank: 0 },
  approval: { label: "Approval", glyph: "needs", rank: 0 },
  question: { label: "Question", glyph: "needs", rank: 0 },
  questions: { label: "Questions", glyph: "needs", rank: 0 },
  plan: { label: "Plan", glyph: "needs", rank: 0 },
  limit: { label: "Usage limit", glyph: "failed", rank: 1 },
  failed: { label: "Failed", glyph: "failed", rank: 2 },
  stopped: { label: "Stopped on error", glyph: "failed", rank: 2 },
  sleep: { label: "Stopped", glyph: "failed", rank: 2 },
  review: { label: "Finished", glyph: "unread", rank: 3 },
  answered: { label: "Answered", glyph: "done", rank: 3 },
  offer: { label: "Asked", glyph: "idle", rank: 4 },
};

/** The account's Needs you cards (asks.rs's AskView), as the hub last pushed them. */
let needsYouAsks = [];
/** The ids of every card pushed so far, so only a new one notifies; null until the first push. */
let needsYouAsksSeen = null;

/** The option the user picked on `question` of the card, or null. */
const askAnswerOf = (view, question) => view.answers.find((a) => a.question === question)?.choice ?? null;
/** Whether an open card still has a question with no answer: it waits on the user and counts on the badges. */
const askWaits = (view) => view.state.kind === "open" && view.card.qs.some((q) => askAnswerOf(view, q.id) == null);
const asksWaiting = () => needsYouAsks.filter(askWaits).length;
/** Who asked, as the card names them: "the Orchestrator", "Captain site", or "the Captain" of a folder with no remote. */
function askAskerName(asker) {
  if (asker.role === "global_orchestrator") return "the Orchestrator";
  const project = asker.project?.split("/").filter(Boolean).at(-1);
  return project ? `Captain ${project}` : "the Captain";
}
/** What the card's questions and state read as, which an answer must still match when it goes out. */
const askShape = (view) => JSON.stringify([view.state.kind, view.card.qs.map((q) => [q.id, q.q, q.opts.map((o) => o.label)])]);

/** The hub's push of the cards, after hello and after each change. A card with a question waiting
 * that was not in any push before notifies; the first push only lists what waited already. */
function onNeedsYouAsks(items) {
  const fresh = needsYouAsksSeen ? items.filter((view) => !needsYouAsksSeen.has(view.id) && askWaits(view)) : [];
  needsYouAsksSeen = new Set([...(needsYouAsksSeen ?? []), ...items.map((view) => view.id)]);
  needsYouAsks = items;
  for (const view of fresh) notifyAsk(view);
  needsYouAsksChanged();
}
function resetNeedsYouAsks() {
  needsYouAsks = [];
  needsYouAsksSeen = null;
}
/** Repaints the badges, and the page through them. */
function needsYouAsksChanged() {
  if (guiOn()) renderSidebar();
  else drawNeedsYou();
}

/** "just now", "2 min ago", "3 h ago", "2 d ago". */
function askAgo(unix) {
  const s = Math.max(0, Date.now() / 1000 - unix);
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  return `${Math.floor(s / 86400)} d ago`;
}

/** The token prefixes, labels and lengths of secrets.rs, which the hub checks a note by: the same
 * shared cases (crates/core/src/secrets_cases.json) hold both. */
const SECRET_PREFIXES = ["ghp_", "github_pat_", "sk-", "oc_sk_", "AKIA", "xoxa-", "xoxb-", "xoxp-"];
const SECRET_KEY_CHARS = 16;
const SECRET_LABELS = ["password", "senha"];
const secretWordChar = (c) => c !== undefined && /[\p{Alphabetic}\p{N}]/u.test(c);
const secretRun = (text, key) => {
  let n = 0;
  for (const c of text) {
    if (!key(c)) break;
    n++;
  }
  return n;
};
/** Whether a line holds what looks like a token, a key or a password, as secrets::secret_line says. */
function secretLine(line) {
  if (line.includes("PRIVATE KEY-----")) return true;
  const chars = [...line];
  const starts = chars.flatMap((c, i) => (secretWordChar(c) && !(secretWordChar(chars[i - 1]) || chars[i - 1] === "_") ? [chars.slice(i).join("")] : []));
  const token = (rest) => SECRET_PREFIXES.some((p) => rest.startsWith(p) && secretRun(rest.slice(p.length), (c) => /[A-Za-z0-9_-]/.test(c)) >= SECRET_KEY_CHARS);
  const bearer = (rest) => rest.slice(0, 7).toLowerCase() === "bearer " && secretRun(rest.slice(7).trimStart(), (c) => /[A-Za-z0-9\-_.~+/=]/.test(c)) >= SECRET_KEY_CHARS;
  const password = (rest) =>
    SECRET_LABELS.some((label) => {
      if (rest.slice(0, label.length).toLowerCase() !== label) return false;
      const after = rest.slice(label.length).trimStart();
      return (after[0] === ":" || after[0] === "=") && after.slice(1).trimStart().length > 0;
    });
  const urlPassword = line.split("://").slice(1).some((rest) => {
    const auth = rest.split(/[/ "']/)[0];
    return auth.includes("@") && auth.split("@")[0].includes(":");
  });
  return starts.some((rest) => token(rest) || bearer(rest) || password(rest)) || urlPassword;
}

/** One line an agent wrote, as text: an http(s) URL becomes a link and backtick `code` code, and
 * nothing else it holds is markup. */
const askTextHtml = (line) => String(line).split(/(`[^`]+`)/).map((part, i) => (i % 2 ? `<code>${esc(part.slice(1, -1))}</code>` : askLinksHtml(part))).join("");
function askLinksHtml(text) {
  let html = "";
  let at = 0;
  for (const m of text.matchAll(/https?:\/\/[^\s<>"'`]+/g)) {
    const url = m[0].replace(/[.,;:!?)\]]+$/, "");
    html += `${esc(text.slice(at, m.index))}<a href="${esc(url)}" target="_blank" rel="noopener noreferrer">${esc(url)}</a>`;
    at = m.index + url.length;
  }
  return html + esc(text.slice(at));
}

/** The last answer's first line, or the pull request it opened, for a finished thread's card. */
function needsYouFinished(tab) {
  const pr = prOf(tab) ?? tab.view.pr;
  if (pr?.number) return `#${pr.number} ready to review`;
  return threadOf(tab).items.findLast((i) => i.kind === "text")?.text.trim().split("\n")[0] || null;
}

/** The open cards of the hub's list, newest first: "ask" while a question waits, "answered" once
 * every question has an answer. `view` is the AskView, `tag` its issue or pull request. */
function needsYouAskCards() {
  return needsYouAsks
    .filter((view) => view.state.kind === "open")
    .map((view) => ({ key: `ask:${view.id}`, kind: askWaits(view) ? "ask" : "answered", title: view.card.title, where: `${view.card.group} · ${askAskerName(view.asker)} on ${view.asker.machine_name}`, tag: view.card.tag ?? null, machine: view.asker.machine, since: view.created_at * 1000, tab: null, ask: null, limit: null, line: null, confirmation: null, view }));
}

/** Every card the page draws, in order: { key, kind, title, where, machine, since, tab, ask, limit,
 * line, confirmation }, a thread's `project`, an agent's card's `view` and `tag`, and a thread's open
 * questionnaire (TabView.questions) as `questionnaire`, of kind "questions". `line` is the card's one
 * line of text: an error, a summary, a question. */
function needsYouCards() {
  const threadCard = (item) => {
    const view = item.tab.view;
    const questionnaire = item.kind === "question" && view.questions ? view.questions : null;
    const line =
      item.kind === "failed" ? String(view.message ?? "").trim() || null
        : item.kind === "stopped" ? item.error
        : item.kind === "sleep" ? item.sleep.text
        : item.kind === "review" ? needsYouFinished(item.tab)
        : questionnaire ? questionnaire.title ?? null
        : item.kind === "question" ? item.ask.text
        : null;
    return { key: `thread:${item.tab.key}`, kind: questionnaire ? "questions" : item.kind, title: item.title, project: item.project, where: `${item.project} · ${item.machine}`, machine: item.tab.machine, since: item.since, tab: item.tab, ask: item.ask, limit: item.limit, line, confirmation: null, ...(item.sleep ? { sleep: item.sleep } : {}), ...(questionnaire ? { questionnaire } : {}) };
  };
  const threads = needsYouItems().map(threadCard);
  const listed = new Set(threads.map((c) => c.tab));
  const now = nowS();
  const offers = tabs
    .filter((tab) => !listed.has(tab))
    .map((tab) => ({ tab, offer: offerOf(tab.view, now) }))
    .filter((o) => o.offer)
    .map(({ tab, offer }) => ({ key: `thread:${tab.key}`, kind: "offer", title: threadTitle(tab), where: `${projectName(tab)} · ${machineName(tab.machine)}`, machine: tab.machine, since: (tab.view.updated ?? 0) * 1000 || null, tab, ask: null, limit: null, line: offer, confirmation: null }));
  const agents = agentConfirmations.map((c) => ({
    key: `agent:${c.id}`,
    kind: "agent",
    title: `${agentActionTitle(c.action, c.args, c.machine)}${c.target ? ` on ${agentMachineName(c.target) || c.target}` : ""}`,
    where: `${agentWords(c.role)} on ${c.machine_name || "removed machine"}`,
    machine: c.machine,
    since: c.at ? c.at * 1000 : null,
    tab: null,
    ask: null,
    limit: null,
    line: `Asked by ${agentQuoted(c)}`,
    confirmation: c,
  }));
  // What an approved request handed the user to see once, such as a pairing command.
  const shown = agentShown ? [{ key: "agent-shown", kind: "shown", title: agentShown.action, where: "", machine: null, since: null, tab: null, ask: null, limit: null, line: null, confirmation: null }] : [];
  return [...shown, ...needsYouAskCards(), ...agents, ...threads.filter((card) => needsYouDismissed.get(card.key) !== card.since), ...offers].sort((a, b) => NEEDS_YOU_KINDS[a.kind].rank - NEEDS_YOU_KINDS[b.kind].rank || (b.since ?? 0) - (a.since ?? 0));
}

const nyPlural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;
/** "4 threads on 3 machines", with the agents' requests and the cards with a question waiting after
 * it. An offer blocks nobody, nor does an answered card, so neither is counted. */
function needsYouSummary(cards) {
  const threads = cards.filter((c) => c.tab && c.kind !== "offer");
  const machinesOf = new Set(threads.map((c) => c.machine));
  const agents = cards.filter((c) => c.kind === "agent").length;
  const asks = cards.filter((c) => c.kind === "ask").length;
  return [threads.length && `${nyPlural(threads.length, "thread")} on ${nyPlural(machinesOf.size, "machine")}`, agents && nyPlural(agents, "agent request"), asks && `${nyPlural(asks, "card")} to answer`].filter(Boolean).join(" · ");
}

/** What an answer from a card came to, by card key: `sig` is the ask it answered, `state` is
 * "sending", "sent" or "missed". A new ask on the same thread has a new `sig` and draws afresh. */
const needsYouAnswers = new Map();
/** The typed answer in a card's field, by card key, so a repaint never loses it. */
const needsYouTyped = new Map();
/** The stopped-on-error cards dismissed here, by card key, with the `since` each was dismissed at, so a
 * newer error on the same thread draws again. Kept for this page's life only. */
const needsYouDismissed = new Map();
const needsYouSig = (card) => `${card.kind}:${card.since}`;
/** The answer picked on a grouped card for its group's send, by card key: { choice, label, sig, ask },
 * with the card's needsYouSig and ask at pick time. */
const needsYouPicks = new Map();
/** Whether a pick still answers the card as drawn: the same ask, asked at the same time. */
const needsYouPickHolds = (card, pick) => needsYouSig(card) === pick.sig && askSig(card.ask) === askSig(pick.ask);
/** What an agent's card says under its questions, by card key: { text, sending, invalid }, with
 * `invalid` marking the note field red. */
const needsYouAskState = new Map();
/** The note typed on an agent's card and not saved yet, by card key, kept while it is refused. */
const needsYouNotes = new Map();
/** The answered cards opened again to change an answer, by card key. */
const needsYouUnfolded = new Set();
/** A questionnaire card's picks, by card key: { id, chosen }, `chosen[i]` the Set of option indexes
 * picked on question i of questionnaire `id`. */
const needsYouQPicks = new Map();
/** The questionnaire card's picks, an array of Sets, while they are for the questionnaire it shows. */
const needsYouChosen = (card) => (needsYouQPicks.get(card.key)?.id === card.questionnaire.id ? needsYouQPicks.get(card.key).chosen : []);

/** The cards a project's group gathers: the decisions on its threads. */
const NEEDS_YOU_DECISIONS = new Set(["approval", "question", "plan"]);

/** The cards in draw order, with each project's two or more decisions as one group, { key, project,
 * cards }, at its first decision's place. Every other card stays on its own where it was. */
function needsYouGroups(cards) {
  const decisions = new Map();
  for (const card of cards) if (NEEDS_YOU_DECISIONS.has(card.kind)) decisions.set(card.project, [...(decisions.get(card.project) ?? []), card]);
  return cards.flatMap((card) => {
    const mates = NEEDS_YOU_DECISIONS.has(card.kind) ? decisions.get(card.project) : [card];
    if (mates.length < 2) return [card];
    return mates[0] === card ? [{ key: `group:${card.project}`, project: card.project, cards: mates }] : [];
  });
}

/** The cards drawn last, and their groups, by key, for the clicks. */
let needsYouShown = new Map();
/** The keys of the cards drawn last inside a group, where a tap picks instead of sending. */
let needsYouGrouped = new Set();

/** Lays the cards out for a draw and keeps them for the clicks, with the closed agents' cards as
 * one Earlier entry, { key: "earlier", earlier }, at the end. Drops each answer, typed text and
 * card state whose card is gone, and each pick whose card is gone, left its group or asks
 * something new. */
function needsYouLayout(cards) {
  const layout = needsYouGroups(cards);
  const groups = layout.filter((entry) => entry.cards);
  needsYouShown = new Map([...cards, ...groups].map((c) => [c.key, c]));
  needsYouGrouped = new Set(groups.flatMap((g) => g.cards.map((c) => c.key)));
  for (const [key, answer] of needsYouAnswers) if (needsYouShown.get(key) ? needsYouSig(needsYouShown.get(key)) !== answer.sig : true) needsYouAnswers.delete(key);
  for (const map of [needsYouTyped, needsYouAskState, needsYouNotes]) for (const key of map.keys()) if (!needsYouShown.has(key)) map.delete(key);
  for (const key of needsYouUnfolded) if (!needsYouShown.has(key)) needsYouUnfolded.delete(key);
  for (const [key, picks] of needsYouQPicks) if (needsYouShown.get(key)?.questionnaire?.id !== picks.id) needsYouQPicks.delete(key);
  for (const [key, pick] of needsYouPicks) if (!needsYouGrouped.has(key) || !needsYouPickHolds(needsYouShown.get(key), pick)) needsYouPicks.delete(key);
  const earlier = needsYouEarlier();
  return earlier.length ? [...layout, { key: "earlier", earlier }] : layout;
}

/** The closed agents' cards, newest closed first. */
const needsYouEarlier = () => needsYouAsks.filter((view) => view.state.kind === "closed").sort((a, b) => b.state.at - a.state.at);

/** One collapsed list of the closed cards, each with its title, each question's answer, its note,
 * and how and when it closed. */
function needsYouEarlierHtml(views) {
  const row = (view) => {
    const answers = view.card.qs.map((q) => {
      const choice = askAnswerOf(view, q.id);
      return `${q.q} → ${choice == null ? "no answer" : q.opts[choice]?.label ?? `option ${choice + 1}`}`;
    });
    const parts = [...answers, view.note.trim() && `Note: “${view.note.trim()}”`, `${view.state.how === "withdrawn" ? "Withdrawn" : "Done"} · ${askAgo(view.state.at)}`].filter(Boolean);
    return `<li class="ny-earlier-row"><span class="ny-name">${esc(view.card.title)}</span>${parts.map((p) => `<span class="ny-sub">${esc(p)}</span>`).join("")}</li>`;
  };
  return `<details class="ny-earlier" data-key="earlier"><summary>Earlier · ${nyPlural(views.length, "card")}</summary><ul class="ny-earlier-list">${views.map(row).join("")}</ul></details>`;
}

const nyButton = (act, label, cls, attrs = "") => `<button type="button" class="${cls}" data-ny="${act}"${attrs}>${esc(label)}</button>`;
const nyOpen = () => nyButton("open", "Open", "ny-link");

function needsYouHeadHtml(card) {
  const kind = NEEDS_YOU_KINDS[card.kind];
  const limit = card.limit;
  const when = limit ? `<span class="ny-when">${limit.held ? "Resets" : "Continues"} at ${esc(clock.format(limit.resumesAt))}</span>` : card.since ? `<span class="ticker ny-when" data-since="${card.since}"></span>` : "";
  const tag = card.tag ? `<span class="ny-tag">${esc(card.tag)}</span>` : "";
  return `<div class="ny-head">${glyphHtml(kind.glyph)}<span class="ny-kind">${kind.label}</span><span class="ny-where">${esc(card.where)}</span>${tag}${boxMarkHtml(card.tab)}${when}</div>`;
}

/** One question of an agent's card or of a questionnaire: its head, its words, what the answer
 * changes, and one .ny-option button per option { label, about, rec }, pressed when its index is in
 * `picked`, with `act` as the buttons' data-ny and `clear` after them. */
function nyQuestionHtml({ id, head = null, q, about = null, opts, picked, act, clear = "" }) {
  const options = opts.map(
    (o, i) =>
      `<button type="button" class="ny-option" data-ny="${act}" data-question="${esc(id)}" data-option="${i}" aria-pressed="${picked.has(i)}"><span class="ny-label">${esc(o.label)}</span>${o.about ? `<span class="ny-about">${esc(o.about)}</span>` : ""}${o.rec ? `<span class="ny-rec">Recommended</span>` : ""}</button>`,
  );
  return `<div class="ny-q" data-question="${esc(id)}">${head ? `<span class="ny-q-head">${esc(head)}</span>` : ""}<p class="ny-q-text">${esc(q)}</p>${about ? `<p class="ny-about">${esc(about)}</p>` : ""}<div class="ny-options">${options.join("")}${clear}</div></div>`;
}

/** "queued for Captain site" once every answer waits in its session's queue, else "waits for …":
 * the hub holds it, as for a session that is gone. Nothing proves an answer was typed yet. */
const askQueuedText = (view) => `${view.answers.filter((a) => a.choice != null).every((a) => a.queued) ? "queued for" : "waits for"} ${askAskerName(view.asker)}`;
function askProgress(view) {
  const done = view.card.qs.filter((q) => askAnswerOf(view, q.id) != null).length;
  return `${done} of ${view.card.qs.length} answered${done ? ` · ${askQueuedText(view)}` : ""}`;
}

/** An agent's card: open, with its context, its questions and a note field; or, once every question
 * has an answer and it was not opened again to change one, folded to one line. */
function needsYouAskHtml(card) {
  const { view } = card;
  const attrs = `class="ny-card" data-key="${esc(card.key)}" data-kind="${card.kind}"`;
  if (card.kind === "answered" && !needsYouUnfolded.has(card.key)) {
    const last = Math.max(...view.answers.map((a) => a.at));
    return `<article ${attrs} data-folded aria-label="${esc(`${card.title}, answered`)}">${glyphHtml("done")}<span class="ny-texts"><span class="ny-name">${esc(card.title)}</span><span class="ny-sub">${esc(`Answered · ${askQueuedText(view)} · ${askAgo(last)}`)}</span></span>${nyButton("ask-unfold", "Change", "ny-link")}</article>`;
  }
  const state = needsYouAskState.get(card.key);
  const asker = askAskerName(view.asker);
  const questions = view.card.qs.map((q) => {
    const choice = askAnswerOf(view, q.id);
    const clear = choice == null ? "" : nyButton("ask-clear", "Clear", "ny-quiet ny-clear", ` data-question="${esc(q.id)}"`);
    return nyQuestionHtml({ id: q.id, q: q.q, opts: q.opts.map((o, i) => ({ label: o.label, about: o.description, rec: q.rec === i })), picked: new Set(choice == null ? [] : [choice]), act: "ask-pick", clear });
  });
  const lines = (list) => list.map((line) => `<li>${askTextHtml(line)}</li>`).join("");
  const more = view.card.more?.length ? `<details class="ny-more"><summary>More</summary><ul>${lines(view.card.more)}</ul></details>` : "";
  const note = `<label class="ny-note-box"><span class="ny-note-label">Note</span><textarea class="ny-note-field" data-ny-note maxlength="${ASK_NOTE_CHARS}" rows="2" placeholder="${esc(`Note for ${asker} (optional)`)}" aria-label="${esc(`Note for ${asker}`)}"${state?.invalid ? ' aria-invalid="true"' : ""}></textarea></label>`;
  return `<article ${attrs} aria-label="${esc(`${NEEDS_YOU_KINDS[card.kind].label}: ${card.title}`)}">${needsYouHeadHtml(card)}<div class="ny-name">${esc(card.title)}</div><ul class="ny-ctx">${lines(view.card.ctx)}</ul>${more}<fieldset class="ny-fields"${state?.sending ? " disabled" : ""}>${questions.join("")}${note}</fieldset><p class="ny-note" role="status">${esc(state?.text ?? askProgress(view))}</p></article>`;
}

/** The card's controls. In a group, `grouped` is { pick }: each answer says whether it is the pick,
 * and the typed answer is picked, not sent. */
function needsYouActionsHtml(card, grouped = null) {
  const { ask } = card;
  const choice = (c) => ask?.choices?.some((x) => x.choice === c);
  const pressed = (c) => (grouped ? ` aria-pressed="${JSON.stringify(c) === JSON.stringify(grouped.pick?.choice)}"` : "");
  const row = (html) => (html ? `<div class="ny-actions">${html}</div>` : "");
  switch (card.kind) {
    case "agent": {
      const busy = agentDeciding.has(card.confirmation.id) ? " disabled" : "";
      return row(`${nyButton("deny", "Deny", "ny-secondary", ` data-agent="deny"${busy}`)}${nyButton("approve", "Approve", "ny-primary", ` data-agent="approve"${busy}`)}`);
    }
    case "approval":
      return row(`${choice("decline") ? nyButton("decline", "Decline", "ny-secondary", pressed("decline")) : ""}${choice("approve") ? nyButton("approve", "Approve", "ny-primary", pressed("approve")) : ""}${nyOpen()}`);
    case "question": {
      if (!ask?.choices) return row(nyOpen());
      const options = ask.choices.map((c) => `<button type="button" class="ny-option" data-ny="option" data-option="${c.choice.option}"${pressed(c.choice)}><span class="ny-label">${esc(c.label)}</span>${c.about ? `<span class="ny-about">${esc(c.about)}</span>` : ""}</button>`);
      const typed = ask.typed
        ? `<form class="ny-typed" data-ny-form><input type="text" name="answer" placeholder="Type or dictate another answer" aria-label="Type or dictate another answer" autocomplete="off" enterkeyhint="${grouped ? "done" : "send"}"><button type="submit" class="ny-send">${grouped ? "Pick" : "Send"}</button></form>`
        : "";
      return `<div class="ny-options">${options.join("")}${typed}</div>`;
    }
    case "questions": {
      const chosen = needsYouChosen(card);
      const { questions } = card.questionnaire;
      const blocks = questions.map((q, i) =>
        nyQuestionHtml({ id: String(i), head: q.header, q: q.question, about: q.changes, opts: q.options.map((o) => ({ label: o.label, about: o.description, rec: o.recommended })), picked: chosen[i] ?? new Set(), act: "q-pick" }),
      );
      const ready = questions.every((_, i) => chosen[i]?.size);
      return `${blocks.join("")}${row(`${nyButton("q-send", "Send answers", "ny-primary", ready ? "" : " disabled")}${nyOpen()}`)}`;
    }
    case "plan":
      return row(`${ask?.choices?.length ? nyButton("plan", "Approve plan", "ny-primary", pressed(ask.choices[0].choice)) : ""}${nyOpen()}`);
    case "limit":
      return row(`${card.limit.switchTo.map((a) => nyButton("switch", `Continue under ${a.name}`, "ny-secondary ny-plain", ` data-account="${esc(a.id)}"`)).join("")}${nyButton("snooze", "Snooze", "ny-quiet")}`);
    case "failed":
      return row(nyOpen());
    case "stopped":
      return row(`${nyButton("continue", "Try again", "ny-primary")}${nyButton("dismiss", "Dismiss", "ny-secondary")}`);
    case "sleep":
      return row(`${nyButton("continue", "Continue", "ny-primary")}${nyOpen()}`);
    default:
      return "";
  }
}

const NEEDS_YOU_NOTES = { sending: "Sending…", sent: "Answered. The thread goes on.", missed: "The question changed on its screen. Open the thread to answer it." };

/** A card's markup. `grouped` is { pick } for a card in a group: its pick shows with a Clear. */
function needsYouCardHtml(card, answer = null, grouped = null) {
  const attrs = `class="ny-card" data-key="${esc(card.key)}" data-kind="${card.kind}"${card.confirmation ? ` data-confirmation="${esc(card.confirmation.id)}"` : ""}`;
  if (card.view) return needsYouAskHtml(card);
  const label = `${NEEDS_YOU_KINDS[card.kind].label}: ${card.title}`;
  if (card.kind === "shown") return `<article ${attrs} aria-label="${esc(label)}">${agentShownHtml()}</article>`;
  if (card.kind === "review" || card.kind === "offer") {
    const sub = card.kind === "review" ? ["Finished", card.line].filter(Boolean).join(" · ") : `Asked · ${card.line}`;
    return `<article ${attrs} aria-label="${esc(`${label}, ${card.where}`)}">${glyphHtml(NEEDS_YOU_KINDS[card.kind].glyph)}<span class="ny-texts"><span class="ny-name">${esc(card.title)}</span><span class="ny-sub">${esc(sub)}</span></span>${boxMarkHtml(card.tab)}${nyOpen()}</article>`;
  }
  const body =
    card.kind === "approval" && card.ask?.command ? `<pre>${esc(card.ask.command)}</pre>`
      : card.kind === "agent" && AGENT_TASTE_COPY[card.confirmation.action] ? agentTasteHtml(card.confirmation)
      : card.kind === "agent" && Object.keys(card.confirmation.args ?? {}).length && !AGENT_TITLE_ONLY.has(card.confirmation.action) ? `<pre>${esc(JSON.stringify(card.confirmation.args, null, 2))}</pre>`
      : card.kind !== "agent" && card.line && card.line !== card.title ? `<p class="ny-line">${esc(card.line)}</p>`
      : "";
  const unsupervised = card.sleep?.delegated ? `<p class="ny-line">${esc(`${nyPlural(card.sleep.delegated, "delegated task")} still running with nobody to supervise ${card.sleep.delegated === 1 ? "it" : "them"}.`)}</p>` : "";
  const agentLine = unsupervised + (card.kind === "agent" ? `${agentReasonHtml(card.confirmation)}<p class="ny-line">${esc(card.line)}</p>` : "");
  const actions = answer?.state === "sent" ? "" : `<fieldset class="ny-fields"${answer?.state === "sending" ? " disabled" : ""}>${needsYouActionsHtml(card, grouped)}</fieldset>`;
  const pick = grouped?.pick ? `<div class="ny-pick"><span class="ny-picked">Picked: ${esc(grouped.pick.label)}</span>${nyButton("clear", "Clear", "ny-quiet")}</div>` : "";
  const note = answer ? `<p class="ny-note" role="status">${NEEDS_YOU_NOTES[answer.state]}</p>` : "";
  return `<article ${attrs} aria-label="${esc(label)}">${needsYouHeadHtml(card)}<div class="ny-name">${esc(card.title)}</div>${body}${agentLine}${actions}${pick}${note}</article>`;
}

/** The group's cards with a pick to send, never one already sending or sent. */
const needsYouPicked = (group) => group.cards.filter((c) => needsYouPicks.has(c.key) && !["sending", "sent"].includes(needsYouAnswers.get(c.key)?.state));
/** What the group's head and button read: how many decisions wait, and how many picks it sends. */
function needsYouGroupTexts(group) {
  const picked = needsYouPicked(group).length;
  return { count: nyPlural(group.cards.length, "decision"), send: picked ? `Send ${nyPlural(picked, "answer")}` : "Send answers", off: !picked };
}
/** A grouped card's markup, with its answer and its pick. */
const needsYouGroupedHtml = (card) => needsYouCardHtml(card, needsYouAnswers.get(card.key), { pick: needsYouPicks.get(card.key) });

/** A group's markup: the project and its count, its cards, and the one button that sends their picks. */
function needsYouGroupHtml(group) {
  const texts = needsYouGroupTexts(group);
  return `<div class="ny-group" role="group" data-key="${esc(group.key)}" aria-label="${esc(group.project)}"><div class="ny-group-head"><span class="ny-group-name">${esc(group.project)}</span><span class="ny-group-count">${texts.count}</span></div><div class="ny-group-cards">${group.cards.map(needsYouGroupedHtml).join("")}</div><button type="button" class="ny-primary ny-group-send" data-ny="send"${texts.off ? " disabled" : ""}>${texts.send}</button></div>`;
}

const needsYouDrawn = new WeakMap();
let needsYouLive = null;

function stopNeedsYou() {
  if (!needsYouLive) return;
  needsYouLive.off();
  clearInterval(needsYouLive.timer);
  needsYouLive = null;
}

function tickNeedsYou() {
  if (shellPage() !== "needs-you") return stopNeedsYou();
  for (const el of pageView.querySelectorAll(".ny-list .ticker[data-since]")) {
    const text = ago(Number(el.dataset.since) / 1000);
    if (el.textContent !== text) el.textContent = text;
  }
}

/** Draws the cards and groups, replacing only the cards whose markup changed and patching a group's
 * head and button in place, so a field being typed in and the button under a press survive a repaint. */
function drawNeedsYou() {
  if (shellPage() !== "needs-you") return stopNeedsYou();
  const cards = needsYouCards();
  const layout = needsYouLayout(cards);
  const summary = needsYouSummary(cards);
  for (const el of pageView.querySelectorAll(".ny-count")) if (el.textContent !== summary) el.textContent = summary;
  const list = pageView.querySelector(".ny-list");
  const drawn = new Map([...list.querySelectorAll("[data-key]")].map((el) => [el.dataset.key, el]));
  const focused = document.activeElement;
  const parse = (html) => {
    const holder = document.createElement("template");
    holder.innerHTML = html;
    return holder.content.firstElementChild;
  };
  const fill = (parent, next) => {
    if (next.length !== parent.children.length || next.some((el, i) => parent.children[i] !== el)) parent.replaceChildren(...next);
  };
  const cardEl = (card, html) => {
    const old = drawn.get(card.key);
    if (old && needsYouDrawn.get(old) === html) return old;
    const el = parse(html);
    needsYouDrawn.set(el, html);
    const field = el.querySelector("[data-ny-form] input");
    if (field) field.value = needsYouTyped.get(card.key) ?? "";
    const note = el.querySelector("[data-ny-note]");
    if (note) note.value = needsYouNotes.get(card.key) ?? card.view.note;
    if (old?.querySelector(".ny-more[open]")) el.querySelector(".ny-more")?.setAttribute("open", "");
    if (old?.matches("details[open]")) el.open = true;
    if (old?.contains(focused)) {
      const option = ["question", "option"].map((d) => (focused.dataset?.[d] ? `[data-${d}="${focused.dataset[d]}"]` : "")).join("");
      const same = focused.matches("textarea") ? note : focused.matches("input") ? field : el.querySelector(`[data-ny="${focused.dataset?.ny}"]${option}`);
      queueMicrotask(() => (same ?? el.querySelector("button:not(:disabled), input, textarea"))?.focus());
    }
    return el;
  };
  const groupEl = (group) => {
    const el = drawn.get(group.key) ?? parse(needsYouGroupHtml(group));
    const texts = needsYouGroupTexts(group);
    const [count, send] = [el.querySelector(".ny-group-count"), el.querySelector(".ny-group-send")];
    if (count.textContent !== texts.count) count.textContent = texts.count;
    if (send.textContent !== texts.send) send.textContent = texts.send;
    send.disabled = texts.off;
    fill(el.querySelector(".ny-group-cards"), group.cards.map((card) => cardEl(card, needsYouGroupedHtml(card))));
    return el;
  };
  const entryEl = (entry) => (entry.cards ? groupEl(entry) : cardEl(entry, entry.earlier ? needsYouEarlierHtml(entry.earlier) : needsYouCardHtml(entry, needsYouAnswers.get(entry.key))));
  fill(list, layout.map(entryEl));
  pageView.querySelector(".ny-empty").hidden = cards.length > 0;
  tickNeedsYou();
}

/** The page's heading: it says Personal while a team is current, so the person's own asks say whose they are. */
const needsYouTeamCurrent = () => typeof teamsNow !== "undefined" && teamsNow !== null;
const needsYouTitle = () => (needsYouTeamCurrent() ? "Needs you · Personal" : "Needs you");
/** Sets both headings of the open page to the title, after a team switch. */
function paintNeedsYouTitle() {
  for (const h of pageView.querySelectorAll(".page-head h1, .ny-title h1")) h.textContent = needsYouTitle();
}
document.addEventListener("teams:changed", () => needsYouLive && paintNeedsYouTitle());

function showNeedsYou() {
  setPage(`${headHtml(needsYouTitle(), `<span class="range ny-count"></span>`)}<div class="page-body"><div class="ny-wrap">
    <div class="ny-title"><h1>${needsYouTitle()}</h1><span class="ny-count"></span></div>
    <section class="ny-list" aria-label="Threads that need you"></section>
    <p class="ny-empty" role="status" hidden>Nothing needs you right now.</p>
  </div></div>`);
  if (!needsYouLive) needsYouLive = { off: onModelChange(drawNeedsYou), timer: setInterval(tickNeedsYou, 15000) };
  drawNeedsYou();
  agentReadTastes();
}

/** Answers the card's thread without leaving the page, and says on the card how it went. */
async function needsYouAnswer(card, choice) {
  const sig = needsYouSig(card);
  needsYouAnswers.set(card.key, { sig, state: "sending" });
  drawNeedsYou();
  const sent = await answerAsk(card.tab, choice, card.ask).catch(() => false);
  if (needsYouAnswers.get(card.key)?.sig === sig) needsYouAnswers.set(card.key, { sig, state: sent ? "sent" : "missed" });
  if (sent) needsYouTyped.delete(card.key);
  drawNeedsYou();
}

/** Answers a lone card at once. A card drawn in a group keeps the answer as its pick, read as
 * `label`, for the group's send. */
function needsYouChoose(card, choice, label) {
  if (!needsYouGrouped.has(card.key)) return needsYouAnswer(card, choice);
  needsYouPicks.set(card.key, { choice, label, sig: needsYouSig(card), ask: card.ask });
  drawNeedsYou();
}

/** Sends each of the group's picks to its own thread at once, through needsYouAnswer with the card as
 * drawn, and skips a pick that no longer holds. A pick goes as its send starts, so a second press
 * sends nothing twice, and a card that misses can be picked again. */
function needsYouSend(group) {
  const picked = needsYouPicked(group).map((card) => [card, needsYouPicks.get(card.key)]);
  for (const [card] of picked) needsYouPicks.delete(card.key);
  return Promise.allSettled(picked.filter(([card, pick]) => needsYouPickHolds(card, pick)).map(([card, pick]) => needsYouAnswer(card, pick.choice)));
}

/** What the card says once the agent changed it after it was drawn. */
const ASK_CHANGED = "The card changed. Read it again before you answer.";
/** The hub's refusal of an answer to a version of the card it moved past, asks.rs's CHANGED. */
const ASK_CHANGED_REFUSAL = "the card changed; read it again before you answer";

/** Sends `reply` to an agent's card with answer_ask, which only the owner's unlocked app may send:
 * the hub client asks for the password first when the hub wants it. The hub numbers the answer one
 * rev past the last. Nothing is sent when the card no longer reads as drawn, and the hub refuses the
 * answer when the version drawn is no longer the card's. The card then reads as the hub answers it,
 * and says `done`, or why it was not sent. True once sent. */
async function needsYouAskReply(card, reply, done = null) {
  const latest = needsYouAsks.find((view) => view.id === card.view.id);
  if (!latest || askShape(latest) !== askShape(card.view)) {
    needsYouAskState.set(card.key, { text: ASK_CHANGED });
    drawNeedsYou();
    return false;
  }
  needsYouAskState.set(card.key, { text: "Sending…", sending: true });
  drawNeedsYou();
  try {
    const view = await (hub ? hub.hub({ cmd: "answer_ask", id: latest.id, version: card.view.version, reply }) : Promise.reject("not connected to the hub"));
    needsYouAsks = needsYouAsks.map((v) => (v.id === view.id ? view : v));
    if (done) needsYouAskState.set(card.key, { text: done });
    else needsYouAskState.delete(card.key);
    if (reply.kind === "choice") needsYouUnfolded.delete(card.key);
    return true;
  } catch (e) {
    needsYouAskState.set(card.key, { text: e === ASK_CHANGED_REFUSAL ? ASK_CHANGED : `Not sent: ${e}` });
    return false;
  } finally {
    needsYouAsksChanged();
  }
}

/** The longest note, asks.rs's NOTE_CHARS, counted in characters. */
const ASK_NOTE_CHARS = 2000;
/** How long the note field stays quiet before its note is sent, so the agent never reads one notice per key. */
const ASK_NOTE_QUIET_MS = 2000;
const ASK_NOTE_SECRET = "This looks like a password or key. It was not saved or sent. Put keys in Settings → Keys.";
const needsYouNoteTimers = new Map();

/** Keeps the note typed on card `key` and sends it once the field is quiet for ASK_NOTE_QUIET_MS. */
function needsYouNoteTyped(key, text) {
  needsYouNotes.set(key, text);
  clearTimeout(needsYouNoteTimers.get(key));
  needsYouNoteTimers.set(
    key,
    setTimeout(() => {
      needsYouNoteTimers.delete(key);
      const card = needsYouShown.get(key);
      return card?.view && needsYouSaveNote(card);
    }, ASK_NOTE_QUIET_MS),
  );
}

/** Sends the note typed on the card, unless it is over ASK_NOTE_CHARS or a line of it looks like a
 * key or a password: then it stays in the field, marked, and nothing leaves the app. */
async function needsYouSaveNote(card) {
  const latest = needsYouAsks.find((view) => view.id === card.view.id);
  const text = needsYouNotes.get(card.key);
  if (!latest || text == null || text === latest.note) return;
  const refusal = [...text].length > ASK_NOTE_CHARS ? `The note is longer than ${ASK_NOTE_CHARS} characters. It was not saved or sent.` : text.split(/\r?\n/).some(secretLine) ? ASK_NOTE_SECRET : null;
  if (refusal) {
    needsYouAskState.set(card.key, { text: refusal, invalid: true });
    return drawNeedsYou();
  }
  if ((await needsYouAskReply(card, { kind: "note", text }, "Note saved.")) && needsYouNotes.get(card.key) === text) needsYouNotes.delete(card.key);
}

/** Picks option `option` of questionnaire question `index`: the one answer of a question, or one
 * more, or one fewer, of a multi-select one. Nothing is sent. */
function needsYouQuestionPick(card, index, option) {
  const chosen = needsYouChosen(card);
  const question = card.questionnaire.questions[index];
  const now = new Set(question.multi_select ? chosen[index] ?? [] : []);
  if (question.multi_select && now.has(option)) now.delete(option);
  else now.add(option);
  chosen[index] = now;
  needsYouQPicks.set(card.key, { id: card.questionnaire.id, chosen });
  drawNeedsYou();
}

/** Answers every question of the thread's questionnaire as one reply, with Call::AnswerQuestions to
 * its machine, once each question has a pick. */
async function needsYouSendQuestions(card) {
  const chosen = needsYouChosen(card);
  const { questions, id } = card.questionnaire;
  if (!questions.every((_, i) => chosen[i]?.size)) return;
  const answers = questions.map((q, i) => ({ chosen: [...chosen[i]].sort((a, b) => a - b).map((o) => q.options[o].label) }));
  const sig = needsYouSig(card);
  needsYouAnswers.set(card.key, { sig, state: "sending" });
  drawNeedsYou();
  const sent = await callOn(card.tab.machine, { cmd: "answer_questions", tab: card.tab.view.id, id, reply: { kind: "answered", answers } }).then(
    () => true,
    () => false,
  );
  if (needsYouAnswers.get(card.key)?.sig === sig) needsYouAnswers.set(card.key, { sig, state: sent ? "sent" : "missed" });
  if (sent) needsYouQPicks.delete(card.key);
  drawNeedsYou();
}

/** Opens Needs you at the agent's card `id`, for its notification's tap. */
function openAskCard(id) {
  openPage("needs-you");
  pageView.querySelector(`[data-key="ask:${CSS.escape(id)}"]`)?.scrollIntoView({ block: "center" });
}

/** What the harness types to a session that has work left, as sessions.rs's CONTINUE_PROMPT. */
const CONTINUE_PROMPT = "Continue from where you left off.";

/** Types the prompt as the user would; Enter follows apart, or the terminal takes it as part of a paste. */
async function needsYouContinue(card) {
  await typeInto(card.tab, CONTINUE_PROMPT);
  await new Promise((r) => setTimeout(r, 300));
  await typeInto(card.tab, "\r");
}

const NEEDS_YOU_ACTS = {
  continue: (card) => needsYouContinue(card),
  dismiss: (card) => {
    needsYouDismissed.set(card.key, card.since);
    drawNeedsYou();
  },
  open: (card) => activate(card.tab),
  approve: (card) => needsYouChoose(card, "approve", "Approve"),
  decline: (card) => needsYouChoose(card, "decline", "Decline"),
  option: (card, b) => {
    const option = Number(b.dataset.option);
    return needsYouChoose(card, { option }, card.ask.choices.find((c) => c.choice.option === option)?.label);
  },
  plan: (card) => needsYouChoose(card, card.ask.choices[0].choice, "Approve plan"),
  clear: (card) => {
    needsYouPicks.delete(card.key);
    drawNeedsYou();
  },
  send: (group) => needsYouSend(group),
  // The typed answer's form submits rather than clicks.
  typed: (card, form) => {
    const text = form.answer.value.trim();
    if (text) return needsYouChoose(card, { text }, `“${text}”`);
  },
  switch: (card, b) => switchAccount(card.tab, b.dataset.account),
  snooze: (card) => snooze(card.tab, card.limit.resumesAt / 1000),
  "ask-pick": (card, b) => {
    const option = Number(b.dataset.option);
    if (askAnswerOf(card.view, b.dataset.question) !== option) return needsYouAskReply(card, { kind: "choice", question: b.dataset.question, option });
  },
  "ask-clear": (card, b) => needsYouAskReply(card, { kind: "choice", question: b.dataset.question, option: null }),
  "ask-unfold": (card) => {
    needsYouUnfolded.add(card.key);
    drawNeedsYou();
  },
  "q-pick": (card, b) => needsYouQuestionPick(card, Number(b.dataset.question), Number(b.dataset.option)),
  "q-send": (card) => needsYouSendQuestions(card),
};

pageView.addEventListener("click", (e) => {
  if (shellPage() !== "needs-you") return;
  if (e.target.closest("[data-agent]")) return agentSurfaceClick(e);
  const button = e.target.closest("[data-ny]");
  const card = button && needsYouShown.get(button.closest("[data-key]")?.dataset.key);
  if (card && !button.matches(":disabled")) NEEDS_YOU_ACTS[button.dataset.ny](card, button);
});
pageView.addEventListener("input", (e) => {
  if (shellPage() !== "needs-you") return;
  const form = e.target.closest?.("[data-ny-form]");
  if (form) needsYouTyped.set(form.closest("[data-key]").dataset.key, e.target.value);
  if (e.target.matches?.("[data-ny-note]")) needsYouNoteTyped(e.target.closest("[data-key]").dataset.key, e.target.value);
});
pageView.addEventListener("submit", (e) => {
  const form = e.target.closest("[data-ny-form]");
  if (!form || shellPage() !== "needs-you") return;
  e.preventDefault();
  const card = needsYouShown.get(form.closest("[data-key]").dataset.key);
  if (card) NEEDS_YOU_ACTS.typed(card, form);
});

SHELL_PAGES["needs-you"] = { show: showNeedsYou };

/** The team's work board: every piece of team work is a card that moves from Backlog to Done.
 * Each agent's stage names who picks its cards up: the agent's seat, its worker profile and model,
 * or a person who merges when no Approver sits. A card shows its round, its one PR, the
 * Approver's score and, when it waits on a person, why, with the act that unblocks it. The owner
 * seats each agent's bot and profile under "Seats". The hub's rules are `work_board.rs`; this
 * page only draws them and sends a member's acts (`add_card`, `card_act`, `set_board_setup`). */

/** The board reads left to right as five stages. Each agent's stage holds its queue ("Ready …") over
 * the cards it is working on ("In …"), so the pipeline stays one row on a laptop and the seat that
 * picks the stage up is named once, in the stage's head. */
const WB_STAGES = [
  { key: "backlog", label: "Backlog", columns: [["backlog", "Backlog"]] },
  { key: "build", label: "Build", agent: "builder", columns: [["ready_to_dev", "Ready to dev"], ["in_dev", "In dev"]] },
  { key: "review", label: "Review", agent: "reviewer", columns: [["ready_to_review", "Ready to review"], ["in_review", "In review"]] },
  { key: "approve", label: "Approve", agent: "approver", columns: [["ready_to_deploy", "Ready to deploy"], ["approving", "Approving"]] },
  { key: "done", label: "Done", columns: [["done", "Done"]] },
];
const WB_AGENTS = { builder: "Builder", reviewer: "Reviewer", approver: "Approver" };

/** `draft` and `request` keep what is typed in the add and send-back forms across redraws. */
const wbStore = { team: null, view: null, error: "", busy: new Set(), line: new Map(), adding: false, seats: null, sendBack: null, addLine: "", draft: { title: "", brief: "", project: "" }, request: "" };

const wbName = (agent) => WB_AGENTS[agent] ?? agent;
const wbProfile = (setup, agent) => {
  const name = (setup[agent]?.profile ?? "").trim().toLowerCase();
  return setup.profiles.find((p) => p.name.trim().toLowerCase() === name) ?? null;
};
/** "Implementer · claude-opus-5-5, high". */
function wbProfileLine(setup, agent) {
  const p = wbProfile(setup, agent);
  if (!p) return "no profile";
  const how = [p.model?.model, p.effort].filter(Boolean).join(", ");
  return how ? `${p.name} · ${how}` : p.name;
}
const wbBotName = (workflow) => tcStore.bots.find((b) => b.workflow === workflow)?.name || "a bot";

/** The stage's head: its name, its count, and who picks its cards up: the agent, its worker profile
 * and model, and its bot, or a person who merges when no Approver sits. */
function wbStageHeadHtml(setup, stage, count) {
  let who = "";
  if (stage.key === "backlog") who = `<div class="wb-who">A person queues a card</div>`;
  else if (stage.key === "approve" && !setup.approver?.bot) who = `<div class="wb-who" data-who="person"><b>A person</b> merges the PR</div>`;
  else if (stage.agent) {
    const agent = stage.agent;
    const bot = setup[agent]?.bot;
    const line = wbProfileLine(setup, agent);
    const seat = bot ? `<span class="wb-bot">bot ${esc(wbBotName(bot))}</span>` : `<span class="wb-empty-seat">no bot seated: cards wait here</span>`;
    const sensitive = setup.approver?.sensitive_bypass ? "sensitive data merges on the score too" : "sensitive data goes to a person";
    const rule = agent === "approver" ? `<div class="wb-rule" title="A change touching keys, tokens, sign-in or personal data: ${sensitive}">Merges at ${setup.merge_bar}+, else a person decides</div>` : "";
    who = `<div class="wb-who" data-agent="${agent}"><b>${esc(wbName(agent))}</b><span class="wb-profile" title="Worker profile: ${esc(line)}">${esc(line)}</span>${seat}</div>${rule}`;
  }
  return `<header class="wb-stage-head"><div class="wb-stage-name"><span>${esc(stage.label)}</span><span class="wb-count">${count}</span></div>${who}</header>`;
}

function wbActsHtml(card) {
  const busy = wbStore.busy.has(card.id) ? " disabled" : "";
  const act = (name, label, cls = "tc-secondary") => `<button type="button" class="${cls}" data-wb-act="${name}"${busy}>${esc(label)}</button>`;
  const acts = [];
  if (card.column === "backlog") acts.push(act("queue", "Queue", "tc-primary"));
  if (card.person) acts.push(act("resume", card.round >= card.round_limit && card.column === "ready_to_dev" ? "Give more rounds" : "Resume", "tc-primary"));
  if (card.person && card.column === "in_review") acts.push(act("pass", "Pass to deploy"));
  if (card.column === "ready_to_deploy" || (card.column === "approving" && !card.run)) acts.push(act("merged", "Merge!", "tc-primary"));
  if (["ready_to_review", "in_review", "ready_to_deploy"].includes(card.column)) acts.push(act("send_back", "Send back…", "tc-quiet"));
  return acts.length ? `<div class="tc-actions wb-acts">${acts.join("")}</div>` : "";
}

function wbCardHtml(card, setup) {
  const pr = card.pr ? `<a class="wb-pr" href="${esc(card.pr.url)}" target="_blank" rel="noopener">PR #${card.pr.number}</a>` : "";
  const round = card.round ? `<span class="wb-round" data-last="${card.round >= card.round_limit}" title="Each pick by the Builder is a round">round ${card.round} of ${card.round_limit}</span>` : "";
  const project = card.project && tcStore.projects.length > 1 ? `<span class="wb-project" title="${esc(card.project)}">${esc(card.project.split("/").pop())}</span>` : "";
  const v = card.verdict;
  const touched = card.sensitive ?? [];
  const pass = v && v.score >= v.bar && (!touched.length || card.sensitive_bypass);
  const score = v ? `<span class="wb-score" data-pass="${pass}" title="${esc(v.reason)}">${v.score}/${v.bar}</span>` : "";
  const bypassed = pass && touched.length ? `<div class="wb-bypass" title="${esc(touched.join(", "))}">Sensitive-data rule bypassed by the Approver's setting: ${esc(touched.join(", "))}</div>` : "";
  const working = card.run && card.turn ? `<div class="wb-working"><span class="tc-dot" data-tone="on"></span>${esc(wbName(card.turn))} is working</div>` : "";
  const waitingFor = !card.run && !card.person && card.column === "approving" ? `<div class="wb-working wb-next">Approved: pinned is merging the PR</div>` : "";
  const person = card.person ? `<div class="wb-person" role="status">${esc(card.person)}</div>` : "";
  const last = card.requests.at(-1);
  const request = last && ["ready_to_dev", "in_dev"].includes(card.column) ? `<div class="wb-request"><span>${esc(last.by.kind === "agent" ? wbName(last.by.agent) : "A person")} asked:</span> ${esc(last.text)}</div>` : "";
  const line = wbStore.line.get(card.id);
  const form = wbStore.sendBack === card.id ? `<form class="tc-typed wb-sendback" data-wb-form="send_back"><input name="request" value="${esc(wbStore.request)}" placeholder="What should the Builder fix?" aria-label="What should the Builder fix?" autocomplete="off"><button type="submit" class="tc-secondary">Send back</button></form>` : "";
  return `<article class="wb-card" data-card="${esc(card.id)}" data-state="${card.person ? "person" : card.run ? "working" : "idle"}">
    <div class="wb-card-title">${esc(card.title)}</div>
    ${project || pr || round || score ? `<div class="wb-meta wb-chips">${pr}${round}${score}${project}</div>` : ""}
    ${working}${waitingFor}${bypassed}${person}${request}
    ${wbActsHtml(card)}${form}${line ? `<div class="tc-note" role="alert">${esc(line)}</div>` : ""}
  </article>`;
}

function wbAddHtml() {
  const d = wbStore.draft;
  const projects = tcStore.projects.map((p) => `<option value="${esc(p.key)}"${d.project === p.key ? " selected" : ""}>${esc(p.name || p.key)}</option>`).join("");
  return `<form class="wb-add" data-wb-form="add">
    <input name="title" value="${esc(d.title)}" placeholder="A new card: what should be built?" aria-label="Card title" autocomplete="off" required>
    <input name="brief" value="${esc(d.brief)}" placeholder="Details for the Builder (optional)" aria-label="Details" autocomplete="off">
    ${projects ? `<select name="project" aria-label="Project">${projects}</select>` : ""}
    <button type="submit" class="tc-primary"${wbStore.adding ? " disabled" : ""}>Add to Backlog</button>
    ${wbStore.addLine ? `<span class="tc-note" role="alert">${esc(wbStore.addLine)}</span>` : ""}
  </form>`;
}

function wbSeatsHtml(setup) {
  if (!tcMe().owner) return "";
  const bots = (agent) =>
    `<option value="">No bot</option>` + tcStore.bots.map((b) => `<option value="${esc(b.workflow)}"${setup[agent].bot === b.workflow ? " selected" : ""}>${esc(b.name || "Untitled bot")}</option>`).join("");
  const profiles = (agent) => setup.profiles.map((p) => `<option${p.name === setup[agent].profile ? " selected" : ""}>${esc(p.name)}</option>`).join("");
  const rows = Object.keys(WB_AGENTS)
    .map((agent) => `<label class="wb-seat"><b>${wbName(agent)}</b><select name="${agent}-profile" aria-label="${wbName(agent)} profile">${profiles(agent)}</select><select name="${agent}-bot" aria-label="${wbName(agent)} bot">${bots(agent)}</select></label>`)
    .join("");
  return `<details class="wb-seats"${wbStore.seats ? " open" : ""}><summary>Seats: who picks up each queue</summary>
    <form data-wb-form="seats">${rows}<label class="wb-seat"><b>Merge bar</b><input name="bar" type="number" min="0" max="100" value="${setup.merge_bar}"></label>
    <label class="wb-seat wb-bypass-switch"><input name="sensitive_bypass" type="checkbox"${setup.approver.sensitive_bypass ? " checked" : ""}><span><b>Approver: merge sensitive changes on the score</b> When touching keys, tokens, sign-in or personal data is the Approver's only hold, pinned merges at the bar and comments on the PR which sensitive files it merged. Off: a person reviews them. Money, deletes, deploys and pushes to main always go to a person.</span></label>
    <button type="submit" class="tc-secondary">Save seats</button>${wbStore.seats?.line ? `<span class="tc-note" role="alert">${esc(wbStore.seats.line)}</span>` : ""}</form></details>`;
}

function wbPageHtml() {
  if (!tcCurrent()) return `<p class="tc-empty">Create or join a team to see its board.</p>`;
  const view = wbStore.view;
  if (!view) return `<p class="tc-empty" role="status">${esc(wbStore.error || "Loading…")}</p>`;
  const inColumn = (column) => view.cards.filter((c) => c.column === column);
  const stages = WB_STAGES.map((stage) => {
    // Approving is the Approver's own column; with no Approver seated it shows only cards still in it.
    const columns = stage.columns.filter(([column]) => column !== "approving" || view.setup.approver?.bot || inColumn(column).length);
    const count = columns.reduce((n, [column]) => n + inColumn(column).length, 0);
    const single = columns.length === 1;
    const body = columns
      .map(([column, label]) => {
        const cards = inColumn(column);
        const head = single ? "" : `<header class="wb-col-head"><span>${esc(label)}</span><span class="wb-count">${cards.length}</span></header>`;
        const empty = cards.length ? "" : `<p class="wb-none">${column.startsWith("ready_") ? "Nothing waiting" : column === "done" ? "Nothing done yet" : column === "backlog" ? "No cards" : "Nobody working"}</p>`;
        return `<section class="wb-col" data-column="${column}" data-queue="${column.startsWith("ready_")}" aria-label="${esc(label)}">${head}<div class="wb-cards">${cards.map((c) => wbCardHtml(c, view.setup)).join("")}</div>${empty}</section>`;
      })
      .join("");
    return `<div class="wb-stage" data-stage="${stage.key}"${stage.agent ? ` data-agent="${stage.agent}"` : ""}>${wbStageHeadHtml(view.setup, stage, count)}<div class="wb-stage-body">${body}</div></div>`;
  }).join("");
  return `<div class="wb-top"><div class="tc-title"><h1>Board</h1><p>Cards move left to right. Each stage names the agent that picks it up; its queue sits on top. The Approver's score merges the PR at the bar; below it, a person decides.</p></div>${wbAddHtml()}${wbSeatsHtml(view.setup)}</div>
    <div class="wb-board">${stages}</div>`;
}

async function wbLoad() {
  const team = tcCurrent();
  if (!team) return;
  if (wbStore.team !== team.id) Object.assign(wbStore, { team: team.id, view: null, error: "" });
  try {
    wbStore.view = await tcCall({ op: "board" });
    wbStore.error = "";
  } catch (e) {
    wbStore.error = String(e);
  }
  wbDraw();
}

function wbMerge(card) {
  if (!wbStore.view) return;
  const at = wbStore.view.cards.findIndex((c) => c.id === card.id);
  if (at >= 0) wbStore.view.cards[at] = card;
  else wbStore.view.cards.push(card);
}

/** Redraws the page when it changed, keeping the focused field and its caret. */
function wbDraw() {
  if (shellPage() !== "team-board") return;
  const el = pageView.querySelector(".wb-wrap");
  const html = el && wbPageHtml();
  if (!el || el.dataset.wbHtml === html) return;
  const focused = document.activeElement && el.contains(document.activeElement) && document.activeElement.name ? document.activeElement : null;
  const keep = focused && { name: focused.name, form: focused.form?.dataset.wbForm, at: focused.selectionStart };
  el.dataset.wbHtml = html;
  el.innerHTML = html;
  const back = keep && el.querySelector(`[data-wb-form="${keep.form}"] [name="${keep.name}"]`);
  back?.focus();
  if (back && keep.at != null && back.setSelectionRange) back.setSelectionRange(keep.at, keep.at);
}

async function wbAct(id, act) {
  wbStore.busy.add(id);
  wbStore.line.delete(id);
  wbDraw();
  try {
    wbMerge(await tcCall({ op: "card_act", card: id, act }));
    if (wbStore.sendBack === id) Object.assign(wbStore, { sendBack: null, request: "" });
  } catch (e) {
    wbStore.line.set(id, String(e));
  }
  wbStore.busy.delete(id);
  wbDraw();
}

async function wbSubmit(form) {
  const data = Object.fromEntries(new FormData(form));
  if (form.dataset.wbForm === "add") {
    wbStore.adding = true;
    wbDraw();
    try {
      wbMerge(await tcCall({ op: "add_card", title: data.title, brief: data.brief ?? "", project: data.project ?? "" }));
      wbStore.draft = { title: "", brief: "", project: data.project ?? "" };
      wbStore.addLine = "";
    } catch (e) {
      wbStore.addLine = String(e);
    }
    wbStore.adding = false;
    wbDraw();
  } else if (form.dataset.wbForm === "send_back") {
    wbAct(form.closest("[data-card]").dataset.card, { act: "send_back", request: data.request ?? "" });
  } else if (form.dataset.wbForm === "seats") {
    const setup = structuredClone(wbStore.view.setup);
    for (const agent of Object.keys(WB_AGENTS)) {
      setup[agent].profile = data[`${agent}-profile`];
      setup[agent].bot = data[`${agent}-bot`] || undefined;
    }
    setup.merge_bar = Number(data.bar);
    setup.approver.sensitive_bypass = data.sensitive_bypass === "on";
    wbStore.seats = { line: "" };
    try {
      wbStore.view.setup = await tcCall({ op: "set_board_setup", setup });
      wbStore.seats = { line: "Saved." };
    } catch (e) {
      wbStore.seats = { line: String(e) };
    }
    wbDraw();
  }
}

tcOnChange(wbDraw);
function wbShow() {
  setPage(`${headHtml("Board")}<div class="page-body"><div class="wb-wrap" data-tc-page="board"></div></div>`);
  wbDraw();
  wbLoad();
  tcRefresh();
}

pageView.addEventListener("click", (e) => {
  if (shellPage() !== "team-board") return;
  const button = e.target.closest("[data-wb-act]");
  if (!button || button.disabled) return;
  const id = button.closest("[data-card]").dataset.card;
  if (button.dataset.wbAct === "send_back") {
    wbStore.sendBack = wbStore.sendBack === id ? null : id;
    return wbDraw();
  }
  wbAct(id, { act: button.dataset.wbAct });
});
pageView.addEventListener("submit", (e) => {
  if (shellPage() !== "team-board" || !e.target.dataset?.wbForm) return;
  e.preventDefault();
  wbSubmit(e.target);
});
pageView.addEventListener("input", (e) => {
  const form = e.target.form?.dataset.wbForm;
  if (form === "add") wbStore.draft[e.target.name] = e.target.value;
  else if (form === "send_back") wbStore.request = e.target.value;
});
pageView.addEventListener("change", (e) => e.target.form?.dataset.wbForm === "add" && (wbStore.draft[e.target.name] = e.target.value));
pageView.addEventListener("toggle", (e) => e.target.classList?.contains("wb-seats") && (wbStore.seats = e.target.open ? wbStore.seats ?? { line: "" } : null), true);

if (typeof document !== "undefined") {
  document.addEventListener("teams:event", (e) => {
    const frame = e.detail;
    if (frame?.team !== wbStore.team || frame.event?.kind !== "card_changed") return;
    wbMerge(frame.event.card);
    wbDraw();
  });
}

SHELL_PAGES["team-board"] = { show: wbShow };

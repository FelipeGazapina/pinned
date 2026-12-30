/** room: a room thread, the one the Captain opens with `room_open`. Its seats sit on top with how far
 * each got, what the room delivered is pinned under them, and every post says who wrote it and to
 * whom. The composer writes to the whole room or to one seat, as `@seat` in front of the line. */

const roomOf = (tab) => (tab ? threadOf(tab).room ?? null : null);

/** A page's room view joined to what the thread holds: seats and status replace, posts join by seq. */
function takeRoom(t, view, older = false) {
  if (!view) return;
  const kept = t.room?.posts ?? [];
  const seen = new Set(kept.map((post) => post.seq));
  const fresh = view.posts.filter((post) => !seen.has(post.seq));
  t.room = { ...view, posts: older ? [...fresh, ...kept] : [...kept, ...fresh] };
}

/** A seat keeps one hue wherever its name shows. */
function seatHue(name) {
  let hash = 0;
  for (const c of String(name)) hash = (hash * 31 + c.codePointAt(0)) % 360;
  return hash;
}

const roomName = (name) => (name === "captain" ? "Captain" : name);
const roomAuthor = (author) => (author.who === "seat" ? author.name : author.who === "card" ? "Captain" : author.who === "user" ? "You" : "Room");
const roomTime = (at) => new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

function roomSeatHtml(seat, to) {
  const state = seat.done ? "done" : "working";
  const title = seat.summary ? `${seat.name}: ${seat.summary}` : `${seat.name} is ${state}. Write to ${seat.name} only.`;
  const pick = seat.done ? "" : ` data-room-to="${esc(seat.name)}"`;
  return `<button type="button" class="room-seat ${state}"${pick} aria-pressed="${to === seat.name}" style="--seat-hue:${seatHue(seat.name)}" title="${esc(title)}"><span class="dot"></span><span class="name">${esc(seat.name)}</span><span class="state">${seat.done ? "done" : "working"}</span></button>`;
}

function roomStatusText(room) {
  if (room.status === "settled") return "Closed";
  if (room.rounds) return room.synthesis && room.round >= room.rounds ? `Round ${room.round} of ${room.rounds}, then ${room.synthesis}'s synthesis` : `Round ${room.round} of ${room.rounds}`;
  return "Open";
}

function roomHeadHtml(room, to) {
  return `<header class="room-head">
    <div class="room-status ${room.status}">${icon("users")}<span>${esc(roomStatusText(room))}</span></div>
    <details class="room-brief"><summary>Brief</summary><div class="md">${markdown(room.brief)}</div></details>
    <div class="room-seats" role="group" aria-label="Seats">${room.seats.map((seat) => roomSeatHtml(seat, to)).join("")}</div>
  </header>`;
}

function roomAuthorClass(author) {
  return author.who === "seat" ? "from-seat" : author.who === "card" ? "from-captain" : author.who === "user" ? "from-you" : "from-room";
}

/** Who a post went to, after its author. The person reads as "you". */
function roomToHtml(post) {
  const names = post.to.map((name) => `<span class="to">${esc(roomName(name))}</span>`);
  if (post.to_you) names.push(`<span class="to you">@you</span>`);
  return names.length ? `<span class="arrow">→</span><span class="tos">${names.join(", ")}</span>` : post.author.who === "system" ? "" : `<span class="arrow">→</span><span class="to all">everyone</span>`;
}

function roomPostHtml(post) {
  const author = post.author;
  if (author.who === "system" && !post.resolution) return `<div class="room-line" data-seq="${post.seq}">${esc(post.text)}</div>`;
  const hue = author.who === "seat" ? ` style="--seat-hue:${seatHue(author.name)}"` : "";
  const classes = ["room-post", roomAuthorClass(author), post.resolution ? "resolution" : "", post.to_you ? "to-you" : ""].filter(Boolean).join(" ");
  const tag = post.resolution ? `<span class="tag">${icon("circle-check")}Resolution</span>` : "";
  return `<article class="${classes}" data-seq="${post.seq}"${hue}>
    <div class="head"><span class="author">${esc(roomAuthor(author))}</span>${roomToHtml(post)}${tag}<span class="when">${esc(roomTime(post.at))}</span></div>
    <div class="md">${markdown(post.text)}</div>
  </article>`;
}

/** What the room delivered, newest first, each a link to its post. */
function roomResolutionsHtml(room) {
  const found = room.posts.filter((post) => post.resolution).reverse();
  if (!found.length) return "";
  const rows = found.map((post) => `<li><button type="button" data-room-seq="${post.seq}"><span class="author">${esc(roomAuthor(post.author))}</span><span class="text">${esc(post.text.split("\n").find((line) => line.trim()) ?? "")}</span></button></li>`);
  return `<section class="room-resolutions">${icon("circle-check")}<h3>Resolutions</h3><ul>${rows.join("")}</ul></section>`;
}

function roomHtml(tab, t) {
  const room = t.room;
  const to = tab.roomTo ?? "";
  return `<div class="lane room">${roomHeadHtml(room, to)}${roomResolutionsHtml(room)}${olderHtml(t)}<div class="room-posts">${room.posts.map(roomPostHtml).join("")}</div></div>`;
}

function renderRoom(tab, t) {
  const room = t.room;
  const key = JSON.stringify(["room", tab.key, room.status, room.round, room.seats, room.posts.length, room.posts.at(-1)?.seq, tab.roomTo ?? "", t.start, !!t.fetchingOlder, t.olderError]);
  if (threadView.dataset.key === key) return renderComposer(tab);
  const arriving = threadView.dataset.tab !== tab.key;
  const stick = arriving || threadView.scrollHeight - threadView.scrollTop - threadView.clientHeight < 40;
  const top = threadView.scrollHeight - threadView.scrollTop;
  threadView.innerHTML = roomHtml(tab, t);
  Object.assign(threadView.dataset, { key, content: "", tab: tab.key });
  if (stick) threadView.scrollTop = threadView.scrollHeight;
  else threadView.scrollTop = threadView.scrollHeight - top;
  threadAtEnd = stick;
  renderComposer(tab);
}

/** The seats a line can go to: the whole room, the Captain, and each seat still working. */
function roomTargets(room) {
  return ["", "captain", ...room.seats.filter((seat) => !seat.done).map((seat) => seat.name)];
}

function setRoomTo(tab, name) {
  const room = roomOf(tab);
  tab.roomTo = room && roomTargets(room).includes(name) && tab.roomTo !== name ? name : "";
  renderRoom(tab, threadOf(tab));
  prompt.focus();
}

/** The "To" row over a room's prompt. Elsewhere it is hidden. */
function renderRoomTo(tab) {
  const room = roomOf(tab);
  composer.dataset.room = !!room;
  let row = document.getElementById("room-to");
  if (!room) {
    if (row) row.hidden = true;
    return;
  }
  if (!row) {
    row = document.createElement("div");
    row.id = "room-to";
    row.setAttribute("role", "group");
    row.setAttribute("aria-label", "Send to");
    prompt.before(row);
  }
  row.hidden = false;
  if (!roomTargets(room).includes(tab.roomTo ?? "")) tab.roomTo = "";
  const chip = (name) => {
    const hue = name && name !== "captain" ? ` style="--seat-hue:${seatHue(name)}"` : "";
    return `<button type="button" class="room-target${name && name !== "captain" ? " seat" : ""}" data-room-to="${esc(name)}" aria-pressed="${(tab.roomTo ?? "") === name}"${hue}>${esc(name ? roomName(name) : "Everyone")}</button>`;
  };
  setHtml(row, `<span class="label">To</span>${roomTargets(room).map(chip).join("")}`);
}

const roomPlaceholder = (tab) => (tab.roomTo ? `Write to ${roomName(tab.roomTo)} only. The Captain reads it too.` : "Write to the whole room");

/** The line as the room reads it: the chosen seat in front, as `@seat`, unless the line names its own. */
const roomLine = (to, text) => (to && !text.startsWith("@") ? `@${to} ${text}` : text);

async function sendToRoom(tab) {
  const text = prompt.value.trim();
  if (!text || composer.dataset.sending === "true") return;
  composer.dataset.sending = "true";
  try {
    await callOn(tab.machine, { cmd: "prompt", tab: tab.view.id, text: roomLine(tab.roomTo, text) });
    clearComposer(tab);
    fetchThread(tab);
  } catch (e) {
    showComposerNote(`The room didn't take it: ${String(e)}`, true);
  } finally {
    delete composer.dataset.sending;
    renderComposer(tab);
  }
}

document.addEventListener("click", (e) => {
  const target = e.target.closest?.("[data-room-to]");
  if (target && active && roomOf(active)) return setRoomTo(active, target.dataset.roomTo);
  const jump = e.target.closest?.("[data-room-seq]");
  if (jump) threadView.querySelector(`.room-posts [data-seq="${CSS.escape(jump.dataset.roomSeq)}"]`)?.scrollIntoView({ block: "center", behavior: "smooth" });
});

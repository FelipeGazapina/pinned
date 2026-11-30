Object.assign(ICON_PATHS, {
  "volume-2": `<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><path d="M16 9a5 5 0 0 1 0 6"/><path d="M19.364 18.364a9 9 0 0 0 0-12.728"/>`,
  square: `<rect width="14" height="14" x="5" y="5" rx="2"/>`,
  "loader-circle": `<path d="M21 12a9 9 0 1 1-6.219-8.56"/>`,
});

/** Listen: an Orchestrator's answer or a Captain's report read aloud on the user's press, in the
 * ElevenLabs voice the Connectors card picked. The button shows only while ElevenLabs is
 * connected. The hub cleans the text and calls ElevenLabs with the account's key; the app gets
 * the audio and keeps it for the session, so a second press costs nothing. One plays at a time:
 * pressing the playing one stops it. */
const listenTexts = new Map();
const listenBuffers = new Map();
/** What plays now, or is on its way: `{ key, state: "loading" | "playing", source }`. */
let listening = null;
let listenContext = null;

const listenOn = () => typeof settings !== "undefined" && !!settings?.elevenlabs;

const LISTEN_LOOK = {
  idle: ["volume-2", "Listen"],
  loading: ["loader-circle", "Getting the voice…"],
  playing: ["square", "Stop"],
};

/** The Listen button for the message `text` under `key`, or nothing while ElevenLabs is off or the
 * message has no words to say. */
function listenButtonHtml(key, text) {
  if (!listenOn() || !speechTextOf(text)) return "";
  listenTexts.set(key, text);
  const state = listening?.key === key ? listening.state : "idle";
  const [name, title] = LISTEN_LOOK[state];
  return `<button type="button" class="xs listen" data-listen="${esc(key)}" data-state="${state}" title="${title}" aria-label="${title}">${icon(name)}</button>`;
}

/** Redraws the buttons of `key` in `state`, wherever the message shows. */
function paintListen(key, state) {
  const [name, title] = LISTEN_LOOK[state];
  for (const button of document.querySelectorAll(`[data-listen="${CSS.escape(key)}"]`)) {
    button.dataset.state = state;
    button.title = title;
    button.setAttribute("aria-label", title);
    button.innerHTML = icon(name);
  }
}

function stopListening() {
  const was = listening;
  listening = null;
  if (!was) return;
  try {
    was.source?.stop();
  } catch {}
  paintListen(was.key, "idle");
}

/** The audio of `text`, decoded: from this session's copy, else from the hub. */
async function listenBuffer(context, text) {
  const kept = listenBuffers.get(text);
  if (kept) return kept;
  const speech = await connectorCall("speak", { text });
  const bytes = Uint8Array.from(atob(speech.audio), (c) => c.charCodeAt(0));
  const buffer = await context.decodeAudioData(bytes.buffer);
  listenBuffers.set(text, buffer);
  return buffer;
}

async function listenTo(key) {
  if (listening?.key === key) return stopListening();
  stopListening();
  const text = listenTexts.get(key);
  if (!text) return;
  // Made and resumed inside the press, so a phone lets it play once the audio arrives.
  listenContext ??= new (window.AudioContext || window.webkitAudioContext)();
  listenContext.resume();
  const mine = (listening = { key, state: "loading", source: null });
  paintListen(key, "loading");
  try {
    const buffer = await listenBuffer(listenContext, text);
    if (listening !== mine) return;
    const source = listenContext.createBufferSource();
    source.buffer = buffer;
    source.connect(listenContext.destination);
    source.onended = () => listening === mine && stopListening();
    source.start();
    mine.source = source;
    mine.state = "playing";
    paintListen(key, "playing");
  } catch (e) {
    if (listening === mine) stopListening();
    flash(`Listen: ${e?.message ?? e}`);
  }
}

if (typeof threadView !== "undefined") {
  threadView.addEventListener("click", (e) => {
    const button = e.target.closest("[data-listen]");
    if (!button) return;
    e.stopPropagation();
    listenTo(button.dataset.listen);
  });
}

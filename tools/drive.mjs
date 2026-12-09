// Drives headless Chromium through the Needs you flow against the fake hub, over the DevTools
// protocol, with real mouse clicks and typed text. argv: the app's ui/ folder, output folder, width
// (1280 or 390). Starts serve.mjs with fake-hub.js from its own folder as a child, and stops it and
// Chromium at the end. Saves one PNG per step and calls-<width>.json with the frames the app sent.
import { spawn } from "node:child_process";
import { writeFile, mkdir } from "node:fs/promises";
import { fileURLToPath } from "node:url";

const [ui, out, width] = [process.argv[2], process.argv[3], Number(process.argv[4])];
const [port, web] = width < 768 ? [9334, 8098] : [9333, 8099];
const url = `http://127.0.0.1:${web}/index.html`;
const phone = width < 768;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
await mkdir(out, { recursive: true });
const here = (name) => fileURLToPath(new URL(`./${name}`, import.meta.url));
const server = spawn(process.execPath, [here("serve.mjs"), ui, here("fake-hub.js"), String(web)], { stdio: "ignore" });
process.on("exit", () => server.kill());
await sleep(500);

const chrome = spawn("/usr/bin/chromium", ["--headless=new", "--no-sandbox", "--disable-gpu", `--remote-debugging-port=${port}`, `--user-data-dir=${out}/profile-${width}`, "--hide-scrollbars", "about:blank"], { stdio: "ignore" });
let target;
for (let i = 0; i < 50 && !target; i++) {
  await sleep(200);
  target = await fetch(`http://127.0.0.1:${port}/json/list`).then((r) => r.json()).then((l) => l.find((t) => t.type === "page"), () => null);
}
const ws = new WebSocket(target.webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let next = 0;
const waiting = new Map();
const logs = [];
ws.onmessage = (e) => {
  const msg = JSON.parse(e.data);
  if (msg.id && waiting.has(msg.id)) {
    waiting.get(msg.id)(msg);
    waiting.delete(msg.id);
  } else if (msg.method === "Runtime.exceptionThrown") logs.push(`exception: ${msg.params.exceptionDetails.exception?.description ?? msg.params.exceptionDetails.text}`);
  else if (msg.method === "Runtime.consoleAPICalled" && ["error", "warn"].includes(msg.params.type)) logs.push(`${msg.params.type}: ${msg.params.args.map((a) => a.value ?? a.description).join(" ")}`);
};
const cdp = (method, params = {}) =>
  new Promise((resolve, reject) => {
    const id = ++next;
    waiting.set(id, (msg) => (msg.error ? reject(new Error(`${method}: ${msg.error.message}`)) : resolve(msg.result)));
    ws.send(JSON.stringify({ id, method, params }));
  });
const evaluate = async (expression) => {
  const r = await cdp("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(`${expression}: ${r.exceptionDetails.exception?.description ?? r.exceptionDetails.text}`);
  return r.result.value;
};
const until = async (expression, what) => {
  for (let i = 0; i < 100; i++) {
    if (await evaluate(expression)) return;
    await sleep(100);
  }
  throw new Error(`timed out waiting for ${what}`);
};
const click = async (selector) => {
  const box = await evaluate(`(() => { const el = document.querySelector(${JSON.stringify(selector)}); if (!el) return null; el.scrollIntoView({ block: "center" }); const r = el.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  if (!box) throw new Error(`no ${selector}`);
  await sleep(150);
  for (const type of ["mousePressed", "mouseReleased"]) await cdp("Input.dispatchMouseEvent", { type, x: box.x, y: box.y, button: "left", clickCount: 1 });
  await sleep(250);
};
const type = async (selector, text) => {
  await evaluate(`(() => { const el = document.querySelector(${JSON.stringify(selector)}); el.scrollIntoView({ block: "center" }); el.focus(); el.select?.(); })()`);
  await cdp("Input.insertText", { text });
};
const top = async (selector) => {
  await evaluate(`document.querySelector(${JSON.stringify(selector)}).scrollIntoView({ block: "start" })`);
  await sleep(200);
};
const shot = async (name) => {
  await sleep(300);
  const { data } = await cdp("Page.captureScreenshot", { format: "png" });
  await writeFile(`${out}/${width}-${name}.png`, Buffer.from(data, "base64"));
  console.log(`saved ${width}-${name}.png`);
};

await cdp("Page.enable");
await cdp("Runtime.enable");
await cdp("Emulation.setDeviceMetricsOverride", phone ? { width: 390, height: 844, deviceScaleFactor: 2, mobile: true } : { width: 1280, height: 1000, deviceScaleFactor: 1, mobile: false });
if (phone) await cdp("Emulation.setTouchEmulationEnabled", { enabled: true });
await cdp("Page.navigate", { url });
await until(`document.body?.dataset.hub === "online" && typeof needsYouAsks !== "undefined" && needsYouAsks.length === 5`, "the hub's hello and cards");
await sleep(800);

const ASK = (n) => `[data-key="ask:6f1c0000-0000-4000-8000-00000000000${n}"]`;
const Q = '[data-kind="questions"]';

// The badge, before the page opens: 2 cards with a question waiting and the thread's open questionnaire.
if (phone) {
  await evaluate(`toggleSidebar(true)`);
  await sleep(400);
}
await shot("01-badge");
if (phone) {
  await evaluate(`toggleSidebar(false)`);
  await sleep(300);
}

// Open Needs you through its nav row (the sidebar on a desktop, the phone's own tabs on a phone).
if (phone && (await evaluate(`!!document.querySelector('#phone-tabs [data-phone-tab="needs-you"]')?.offsetParent`))) await click('#phone-tabs [data-phone-tab="needs-you"]');
else if (!phone) await click('#sidebar [data-open-page="needs-you"]');
else await evaluate(`openPage("needs-you")`);
await until(`document.body.dataset.page === "needs-you" && !!document.querySelector('${ASK(1)}')`, "the Needs you page");
await top(".ny-wrap");
await shot("02-card-open");
await top(ASK(2));
await shot("03-card-open-orchestrator");

// A pick needs the unlock: the hub refuses it, the app asks for the password, then sends it again.
await click(`${ASK(2)} [data-ny="ask-pick"][data-question="deploy"][data-option="0"]`);
await until(`!!document.querySelector("dialog[open] input[type=password]")`, "the password prompt");
await shot("04-pick-needs-unlock");
await type("dialog[open] input[type=password]", "proof");
await click("dialog[open] button.primary");
await until(`!!document.querySelector('${ASK(2)} [data-question="deploy"][data-option="0"][aria-pressed="true"]')`, "the pick");
await top(ASK(2));
await shot("05-pick");

// A change: the other option, one rev up.
await click(`${ASK(2)} [data-ny="ask-pick"][data-question="deploy"][data-option="1"]`);
await until(`!!document.querySelector('${ASK(2)} [data-question="deploy"][data-option="1"][aria-pressed="true"]')`, "the change");
await top(ASK(2));
await shot("06-change");

// Clear withdraws the answer.
await click(`${ASK(2)} [data-ny="ask-clear"][data-question="deploy"]`);
await until(`!document.querySelector('${ASK(2)} [aria-pressed="true"]')`, "the clear");
await top(ASK(2));
await shot("07-clear");

// A note goes after 2 s of quiet; one that looks like a password stays in the field, marked.
await type(`${ASK(1)} [data-ny-note]`, "Send it after 3 pm, please.");
await until(`document.querySelector('${ASK(1)} .ny-note')?.textContent === "Note saved."`, "the note");
await top(ASK(1));
await shot("08-note");
await type(`${ASK(1)} [data-ny-note]`, "senha: hunter2");
await until(`document.querySelector('${ASK(1)} .ny-note')?.textContent.startsWith("This looks like a password")`, "the refused note");
await top(ASK(1));
await shot("09-note-refused");

// Every question answered: the card folds to one line in place.
await click(`${ASK(1)} [data-ny="ask-pick"][data-question="send"][data-option="0"]`);
await until(`!!document.querySelector('${ASK(1)}[data-folded]')`, "the folded card");
await evaluate(`document.querySelector('${ASK(1)}').scrollIntoView({ block: "center" })`);
await shot("10-folded");

// Earlier: the closed cards in one collapsed <details> at the end, opened here.
await top(".ny-earlier");
await shot("11-earlier-collapsed");
await click(".ny-earlier summary");
await until(`document.querySelector(".ny-earlier").open`, "Earlier open");
await top(".ny-earlier");
await shot("12-earlier-open");

// U9: the thread's leftover questionnaire, picked and sent as one AnswerQuestions reply.
await top(Q);
await shot("13-questions-card");
await click(`${Q} [data-ny="q-pick"][data-question="0"][data-option="0"]`);
await click(`${Q} [data-ny="q-pick"][data-question="1"][data-option="0"]`);
await click(`${Q} [data-ny="q-pick"][data-question="1"][data-option="2"]`);
await top(Q);
await shot("14-questions-picked");
await click(`${Q} [data-ny="q-send"]`);
await until(`document.querySelector('${Q} .ny-note')?.textContent.startsWith("Answered")`, "the questionnaire answer");
await top(Q);
await shot("15-questions-sent");

// The badge after: only the orchestrator's card still has a question waiting.
if (phone) {
  await evaluate(`toggleSidebar(true)`);
  await sleep(400);
} else await evaluate(`document.querySelector('#sidebar [data-open-page="needs-you"]').scrollIntoView({ block: "center" })`);
await shot("16-badge-after");

const sent = await evaluate(`window.__sent.filter((f) => f.type === "call" || (f.type === "hub" && ["answer_ask", "unlock"].includes(f.call.cmd))).map((f) => f.call.cmd === "unlock" ? { ...f, call: { cmd: "unlock", password: "(hidden)" } } : f)`);
const badge = await evaluate(`({ needsYou: navCounts().needsYou, sidebarWaiting: sidebarSummary().waiting, rows: [...document.querySelectorAll('[data-nav="needs-you"] .count')].map((c) => c.textContent) })`);
const revs = await evaluate(`needsYouAsks.map((v) => ({ card: v.card.id, answers: v.answers.map((a) => [a.question, a.choice, a.rev]), note: v.note }))`);
await writeFile(`${out}/calls-${width}.json`, JSON.stringify({ sent, badgeAfter: badge, cardsAfter: revs, pageErrors: logs }, null, 2));
console.log(JSON.stringify({ badgeAfter: badge, pageErrors: logs.length }, null, 0));
ws.close();
chrome.kill();
server.kill();

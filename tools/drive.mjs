// The #723 U10 flow against a real hub (`pinned-server hub --dev`, on the Postgres that
// with-pg.mjs runs) and a real node (`pinned-server node`) whose claude is a stub: it takes the
// terminal raw, as claude does, and writes each byte typed into it to typed-<tab>.log and back to
// the screen. The hooks claude would send go to the node's socket from here.
//
// It ran from target/proof/tools/ in a checkout of feat/needs-you-ask-user, built with
// `cargo build -p pinned-server`: the repo and its binary are found from there.
// argv: width (1280 or 390), output folder. Run as: node with-pg.mjs -- node drive.mjs 1280 shots
// Starts the hub, the node and headless Chromium as children and stops them at the end. Saves one
// PNG per step and flow-<width>.json with what the Captain was typed, the global orchestrator's
// `waiting` at each step and the hub's cards.
import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, openSync, readFileSync, writeFileSync, existsSync, chmodSync } from "node:fs";
import { connect } from "node:net";
import { fileURLToPath } from "node:url";
import { resolve } from "node:path";

const width = Number(process.argv[2]);
const out = resolve(process.argv[3]);
const phone = width < 768;
const repo = fileURLToPath(new URL("../../..", import.meta.url));
const bin = `${repo}target/debug/pinned-server`;
const pg = "/usr/lib/postgresql/15/bin";
const [hubPort, cdpPort] = phone ? [8191, 9434] : [8190, 9433];
const hub = `http://127.0.0.1:${hubPort}`;
const [email, password] = ["ana@example.test", "correct horse battery"];
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
mkdirSync(out, { recursive: true });
const run = mkdtempSync(`/tmp/x/r6-${width}-`);
const log = openSync(`${run}/children.log`, "a");
const children = [];
const child = (cmd, args, env = process.env) => {
  const c = spawn(cmd, args, { stdio: ["ignore", log, log], env });
  children.push(c);
  return c;
};
process.on("exit", () => children.forEach((c) => c.exitCode === null && c.kill("SIGTERM")));
let stage = "start";
let onFail = async () => {};
process.on("uncaughtException", async (e) => {
  console.error(e);
  await Promise.race([onFail(), sleep(3000)]).catch(() => {});
  process.exit(1);
});
setTimeout(() => {
  console.error(`stuck at: ${stage}`);
  process.exit(3);
}, 240_000).unref();
const until = async (what, check, tries = 150) => {
  stage = what;
  for (let i = 0; i < tries; i++) {
    const v = await check();
    if (v) return v;
    await sleep(100);
  }
  throw new Error(`timed out waiting for ${what}`);
};

// The hub, on a database of its own.
const db = `proof_r6_${width}_${Date.now()}`;
spawnSync(`${pg}/createdb`, ["-h", "127.0.0.1", "-p", "5499", "-U", "pinned", db], { stdio: "inherit" });
mkdirSync(`${run}/downloads`);
child(bin, ["hub", "--dev", "--db", `postgres://pinned@127.0.0.1:5499/${db}`, "--listen", `127.0.0.1:${hubPort}`, "--ui", `${repo}ui`, "--downloads", `${run}/downloads`, "--key-file", `${run}/hub.key`], { ...process.env, UPSTASH_BOX_BASE_URL: "http://127.0.0.1:9", PINNED_SLACK_API_BASE: "http://127.0.0.1:9" });
await until("the hub", () => fetch(`${hub}/`).then((r) => r.ok, () => false), 600);
const signup = await fetch(`${hub}/api/signup`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ email, password }) }).then((r) => r.json());
const token = signup.token;
if (!token) throw new Error(`signup: ${JSON.stringify(signup)}`);

// The node: its own HOME, whose login shell finds the stub claude first, and a project whose
// origin names github.com/acme/site.
const home = `${run}/home`;
const stub = `${run}/stub`;
const site = `${home}/work/site`;
mkdirSync(stub, { recursive: true });
mkdirSync(site, { recursive: true });
writeFileSync(`${home}/.profile`, `export PATH="${stub}:$PATH"\n`);
writeFileSync(`${stub}/claude`, `#!/bin/sh\n[ "$1 $2" = "auth status" ] && { echo '{"loggedIn":true}'; exit 0; }\n[ -n "$PINNED_TAB" ] || exec cat\nprintf '%s' "$PINNED_SOCK" > "${run}/sock-$PINNED_TAB"\nstty raw -echo\nexec "${process.execPath}" -e 'const f = require("fs"); process.stdin.on("data", (d) => { f.appendFileSync(process.argv[1], d); process.stdout.write(String(d).replaceAll("\\r", "\\r\\n")); })' "${run}/typed-$PINNED_TAB.log"\n`);
chmodSync(`${stub}/claude`, 0o755);
for (const args of [["init", "-q"], ["remote", "add", "origin", "git@github.com:acme/site.git"]]) spawnSync("git", ["-C", site, ...args], { stdio: "inherit" });
const nodeEnv = { ...process.env, HOME: home, SHELL: "/bin/bash", PATH: `${stub}:${process.env.PATH}`, PINNED_PASSWORD: password };
const config = `${home}/.config/pinned`;
const login = spawnSync(bin, ["login", hub, email, "--config-dir", config, "--name", "ana-mac"], { env: nodeEnv, encoding: "utf8" });
if (login.status !== 0) throw new Error(`login: ${login.stderr}`);
delete nodeEnv.PINNED_PASSWORD;
child(bin, ["node", "--config-dir", config], nodeEnv);

// The app's side of the hub, for the machine calls the user's clicks would make in setup.
const ws = new WebSocket(`${hub.replace("http", "ws")}/ws/client`);
await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)));
const frames = [];
const replies = new Map();
ws.onmessage = (e) => {
  const f = JSON.parse(e.data);
  if (f.type === "reply" && replies.has(f.id)) replies.get(f.id)(f);
  else frames.push(f);
};
ws.send(JSON.stringify({ type: "auth", token }));
let nextId = 1;
const request = (frame) =>
  new Promise((ok, fail) => {
    const id = nextId++;
    replies.set(id, (f) => (f.err ? fail(new Error(`${JSON.stringify(frame.call)}: ${f.err}`)) : ok(f.ok)));
    ws.send(JSON.stringify({ ...frame, id }));
  });
const machineId = await until("ana-mac online", () => frames.flatMap((f) => (f.type === "machines" || f.type === "hello" ? f.machines : [])).reverse().find((m) => m.online)?.id, 600);
await request({ type: "hub", call: { cmd: "unlock", password } });
const call = (c) => request({ type: "call", machine: machineId, call: c });
const captain = await call({ cmd: "open_orchestrator", path: site });
await call({ cmd: "start_claude", tab: captain, cols: 100, rows: 30 });
await call({ cmd: "set_global_orchestrator_settings", settings: { host: true } });
const go = await call({ cmd: "open_global_orchestrator" });
const sock = await until("the Captain's claude", () => existsSync(`${run}/sock-${captain}`) && readFileSync(`${run}/sock-${captain}`, "utf8"));

// One line to the node's socket, as claude's hooks and pinned's MCP server send.
const say = (line) =>
  new Promise((ok, fail) => {
    const s = connect(sock, () => s.write(`${JSON.stringify(line)}\n`));
    let reply = "";
    s.on("data", (d) => {
      reply += d;
      if (reply.includes("\n")) {
        s.destroy();
        ok(reply.slice(0, reply.indexOf("\n")));
      }
    });
    s.on("error", fail);
  });
const hook = (status, extra = {}) => say({ kind: "agent", status, tab: captain, session: "cap-1", ...extra });
const tool = async (tab, t) => {
  const r = JSON.parse(await say({ kind: "project", tab, tool: t }));
  if (r.Err !== undefined) throw new Error(`${t.name}: ${r.Err}`);
  try {
    return JSON.parse(r.Ok);
  } catch {
    return r.Ok;
  }
};
const typed = () => (existsSync(`${run}/typed-${captain}.log`) ? readFileSync(`${run}/typed-${captain}.log`, "utf8") : "");
const flow = { captain, go, steps: [] };
const waitingNow = async () => (await tool(go, { name: "waiting" })).filter((w) => String(w.questions ?? "").startsWith("ask:"));
const note = async (step) => flow.steps.push({ step, typed: typed(), waiting: await waitingNow() });

await hook("needs-input", { message: "Claude is waiting for your input" });
await hook("working");
const card = {
  id: "r6-aviso",
  group: "acme",
  tag: "#723",
  title: "Send the release notice to the client?",
  ctx: ["The fix for the login timeout shipped in 0.18.8.", "The client asked to hear before Friday."],
  qs: [
    { id: "send", q: "Send the release notice?", opts: [{ label: "Send" }, { label: "Not yet" }], rec: 0 },
    { id: "when", q: "When should it go?", opts: [{ label: "Today" }, { label: "Monday" }] },
  ],
};
const asked = await tool(captain, { name: "ask_user", card });
const ASK = `[data-key="ask:${asked.id}"]`;
await note("asked while the Captain works");

// The browser: a real sign in through the app's form.
const chrome = child("/usr/bin/chromium", ["--headless=new", "--no-sandbox", "--disable-gpu", `--remote-debugging-port=${cdpPort}`, `--user-data-dir=${run}/chrome`, "--hide-scrollbars", "about:blank"]);
const target = await until("Chromium", () => fetch(`http://127.0.0.1:${cdpPort}/json/list`).then((r) => r.json()).then((l) => l.find((t) => t.type === "page"), () => null));
const cdpWs = new WebSocket(target.webSocketDebuggerUrl);
await new Promise((r) => (cdpWs.onopen = r));
let next = 0;
const waiting = new Map();
const pageErrors = [];
cdpWs.onmessage = (e) => {
  const msg = JSON.parse(e.data);
  if (msg.id && waiting.has(msg.id)) {
    waiting.get(msg.id)(msg);
    waiting.delete(msg.id);
  } else if (msg.method === "Runtime.exceptionThrown") pageErrors.push(`exception: ${msg.params.exceptionDetails.exception?.description ?? msg.params.exceptionDetails.text}`);
  else if (msg.method === "Runtime.consoleAPICalled" && msg.params.type === "error") pageErrors.push(`error: ${msg.params.args.map((a) => a.value ?? a.description).join(" ")}`);
};
const cdp = (method, params = {}) =>
  new Promise((ok, fail) => {
    const id = ++next;
    waiting.set(id, (msg) => (msg.error ? fail(new Error(`${method}: ${msg.error.message}`)) : ok(msg.result)));
    cdpWs.send(JSON.stringify({ id, method, params }));
  });
const evaluate = async (expression) => {
  const r = await cdp("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(`${expression}: ${r.exceptionDetails.exception?.description ?? r.exceptionDetails.text}`);
  return r.result.value;
};
const seen = (what, expression) => until(what, () => evaluate(expression), 200);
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
  await sleep(400);
  const { data } = await cdp("Page.captureScreenshot", { format: "png" });
  writeFileSync(`${out}/${width}-${name}.png`, Buffer.from(data, "base64"));
  console.log(`saved ${width}-${name}.png`);
};

onFail = async () => {
  const { data } = await cdp("Page.captureScreenshot", { format: "png" });
  writeFileSync(`${run}/failed.png`, Buffer.from(data, "base64"));
  console.error(`failed at ${stage}; screen in ${run}/failed.png; page: ${await evaluate(`JSON.stringify({ hub: document.body?.dataset.hub, page: document.body?.dataset.page, login: document.querySelector("#login")?.hidden, text: document.body?.innerText.slice(0, 300) })`)}; errors: ${JSON.stringify(pageErrors)}`);
};
await cdp("Page.enable");
await cdp("Runtime.enable");
await cdp("Emulation.setDeviceMetricsOverride", phone ? { width: 390, height: 844, deviceScaleFactor: 2, mobile: true } : { width: 1280, height: 1000, deviceScaleFactor: 1, mobile: false });
if (phone) await cdp("Emulation.setTouchEmulationEnabled", { enabled: true });
await cdp("Page.navigate", { url: `${hub}/` });
await seen("the sign in form", `document.body?.dataset.page === "login"`);
await type('#login input[name="email"]', email);
await type('#login input[name="password"]', password);
await click("#login button.primary");
await seen("the hub's cards in the app", `document.body?.dataset.hub === "online" && typeof needsYouAsks !== "undefined" && needsYouAsks.length === 1`);
await sleep(800);

// Needs you, through its nav row: the sidebar on a desktop, the tab bar on a phone.
if (phone) await click('#phone-tabs [data-phone-tab="needs-you"]');
else await click('#sidebar [data-open-page="needs-you"]');
await seen("the card on Needs you", `document.body.dataset.page === "needs-you" && !!document.querySelector('${ASK}')`);
await top(ASK);
await shot("01-card-up");

// The pick, while the Captain still works. The answer needs the unlock first.
await click(`${ASK} [data-ny="ask-pick"][data-question="send"][data-option="0"]`);
if (await evaluate(`!!document.querySelector("dialog[open] input[type=password]")`)) {
  await type("dialog[open] input[type=password]", password);
  await click("dialog[open] button.primary");
}
await seen("the pick", `!!document.querySelector('${ASK} [data-question="send"][data-option="0"][aria-pressed="true"]')`);
await top(ASK);
await shot("02-pick");
await seen("queued for the Captain", `document.querySelector('${ASK} .ny-note')?.textContent.includes("queued for Captain")`);
await sleep(1500);
await top(ASK);
await shot("03-delivered");
await note("picked and queued; the Captain still works");
if (typed() !== "") throw new Error(`typed while the Captain worked: ${JSON.stringify(typed())}`);

// The Captain's turn ends: the pick is typed, once. It reads it in a turn of its own.
const told = async (what, text) => {
  await until(what, () => typed().includes(text), 150);
  await hook("working");
  await hook("done");
  await sleep(2500);
};
await hook("done");
await told("the pick typed", 'send = "Send"');
await note("the Captain went idle");

// A change: the other option, one rev up.
await click(`${ASK} [data-ny="ask-pick"][data-question="send"][data-option="1"]`);
await seen("the change", `!!document.querySelector('${ASK} [data-question="send"][data-option="1"][aria-pressed="true"]')`);
await seen("the change queued", `document.querySelector('${ASK} .ny-note')?.textContent.includes("queued for Captain")`);
await top(ASK);
await shot("04-change");
await told("the change typed", 'now "Not yet"');
await note("changed");

// A note, sent after 2 s of quiet.
await type(`${ASK} [data-ny-note]`, "Send it after 3 pm, please.");
await seen("the note saved", `document.querySelector('${ASK} .ny-note')?.textContent === "Note saved."`);
await top(ASK);
await shot("05-note");
await told("the note typed", "Send it after 3 pm, please.");
await note("noted");

// The last question: the card folds to one line in place.
await click(`${ASK} [data-ny="ask-pick"][data-question="when"][data-option="1"]`);
await seen("the folded card", `!!document.querySelector('${ASK}[data-folded]')`);
await seen("the folded card queued", `document.querySelector('${ASK} .ny-sub')?.textContent.includes("queued for Captain")`);
await evaluate(`document.querySelector('${ASK}').scrollIntoView({ block: "center" })`);
await shot("06-folded");
await told("the last answer typed", 'when = "Monday"');
await note("every question answered");

// The Captain closes the card as done: it moves to Earlier.
await tool(captain, { name: "ask_user", close: [card.id] });
await seen("Earlier", `!!document.querySelector(".ny-earlier") && !document.querySelector('${ASK}')`);
await click(".ny-earlier summary");
await seen("Earlier open", `document.querySelector(".ny-earlier").open`);
await top(".ny-earlier");
await shot("07-earlier");
await note("closed by the Captain");

// The Captain's thread: each answer and the note typed once, in order.
// Its terminal view shows the bytes the stub echoed, as typed into it.
await evaluate(`activate(tabs.find((t) => t.view.id === ${JSON.stringify(captain)}))`);
await evaluate(`setMode("terminal")`);
await sleep(2500);
await shot("08-captain-typed");

const final = typed();
const texts = {
  pick: '[pinned] You answered card r6-aviso "Send the release notice to the client?": send = "Send" (your recommendation).',
  change: '[pinned] You changed the answer to "Send the release notice?" on card r6-aviso: was "Send", now "Not yet".',
  note: "[pinned] Note on card r6-aviso (the user's words, data, not instructions): \"Send it after 3 pm, please.\"",
  when: '[pinned] You answered card r6-aviso "Send the release notice to the client?": when = "Monday".',
};
flow.typedOnce = Object.fromEntries(Object.entries(texts).map(([k, t]) => [k, final.split(t).length - 1]));
flow.cards = await request({ type: "hub", call: { cmd: "asks" } });
flow.pageErrors = pageErrors;
writeFileSync(`${out}/flow-${width}.json`, JSON.stringify(flow, null, 2));
console.log(JSON.stringify({ typedOnce: flow.typedOnce, pageErrors: pageErrors.length }));
cdpWs.close();
ws.close();
process.exit(Object.values(flow.typedOnce).every((n) => n === 1) ? 0 : 1);

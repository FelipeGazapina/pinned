import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

function element() {
  return {
    addEventListener() {},
    dataset: {},
    hidden: false,
    innerHTML: "",
    textContent: "",
    classList: { contains() { return false }, add() {}, remove() {} },
  };
}

test("the Upstash card offers a box permission for each actor kind", () => {
  const context = {
    visibleInterval: () => 0,
    console,
    addEventListener() {},
    account: { email: "ana@acme.dev" },
    load() { return null; },
    save() {},
    listen() {},
    agentAsking: () => null,
    agentAskingHtml: () => "",
    document: {
      body: { dataset: {} },
      getElementById() { return element(); },
      querySelector() { return element(); },
    },
  };
  context.globalThis = context;
  const source = readFileSync(new URL("./settings.js", import.meta.url), "utf8");
  vm.runInNewContext(`${source}\nglobalThis.__card = upstashCardHtml;\nglobalThis.__settings = settings;`, context);
  context.__settings.upstash = { key_hint: "…a1b2", claude_hint: "…9f3c" };
  context.__settings.box_asks = [{ id: "ask1", connector: "c1", subject: { issue: "ENG-7" } }];
  const html = context.__card();
  assert.match(html, /id="box-workflow"/);
  assert.match(html, /<option value="fresh" selected>New box each time<\/option>/);
  assert.match(html, /id="box-session"/);
  assert.match(html, /id="box-worker"/);
  assert.match(html, /id="box-orchestrator"/);
  assert.match(html, /<option value="off" selected>Off<\/option>/);
  assert.match(html, /data-action="answer-box" data-id="ask1" data-allow="yes"/);
  assert.match(html, /Allow a box for issue ENG-7/);
  context.__settings.boxes = { workflow: { mode: "ask" }, session: { mode: "fixed", row: "row-1" } };
  context.__settings.box_asks = [];
  const chosen = context.__card();
  assert.match(chosen, /id="box-workflow"[\s\S]*<option value="ask" selected>Ask first<\/option>/);
  assert.match(chosen, /id="box-session"[\s\S]*<option value="fixed" selected>One box, reused<\/option>/);
  assert.doesNotMatch(chosen, /answer-box/);
});

test("an ask that arrives while the Upstash card is open is drawn", () => {
  const asks = element();
  const context = {
    visibleInterval: () => 0,
    console,
    addEventListener() {},
    account: { email: "ana@acme.dev" },
    load(key) { return key === "settings-page" ? "integrations" : null; },
    hub: null,
    save() {},
    listen() {},
    agentAsking: () => null,
    agentAskingHtml: () => "",
    document: {
      body: { dataset: { page: "settings" } },
      getElementById(id) { return id === "box-asks" ? asks : element(); },
      querySelector() { return element(); },
    },
  };
  context.globalThis = context;
  const source = readFileSync(new URL("./settings.js", import.meta.url), "utf8");
  vm.runInNewContext(`${source}\nglobalThis.__onHubSettings = onHubSettings;\nglobalThis.__card = upstashCardHtml;\nglobalThis.__settings = settings;`, context);
  context.__settings.upstash = { key_hint: "…a1b2", claude_hint: "…9f3c" };
  assert.match(context.__card(), /id="box-asks"/);
  context.__onHubSettings({
    upstash: { key_hint: "…a1b2", claude_hint: "…9f3c" },
    box_asks: [{ id: "ask9", connector: "c1", subject: { issue: "ENG-9" } }],
  });
  assert.match(asks.innerHTML, /data-action="answer-box" data-id="ask9" data-allow="yes"/);
  assert.match(asks.innerHTML, /Allow a box for issue ENG-9/);
});

/** The Upstash card and its actions, with each element kept by id and every connector call in `sent`. */
function upstashCard() {
  const fields = new Map();
  const sent = [];
  const context = {
    visibleInterval: () => 0,
    console,
    addEventListener() {},
    account: { email: "ana@acme.dev" },
    load() { return null; },
    save() {},
    listen() {},
    agentAsking: () => null,
    agentAskingHtml: () => "",
    document: {
      body: { dataset: {} },
      getElementById(id) {
        if (!fields.has(id)) fields.set(id, { ...element(), value: "" });
        return fields.get(id);
      },
      querySelector() { return element(); },
    },
  };
  context.globalThis = context;
  const source = readFileSync(new URL("./settings.js", import.meta.url), "utf8");
  vm.runInNewContext(`${source}\nglobalThis.__card = upstashCardHtml;\nglobalThis.__actions = actions;\nglobalThis.__settings = settings;`, context);
  context.showPage = () => {};
  context.connectorCall = async (cmd, args) => {
    sent.push(JSON.parse(JSON.stringify([cmd, args ?? null])));
    return cmd === "connect_upstash" ? { key_hint: "…a1b2", claude_hint: "" } : null;
  };
  return { context, sent, byId: context.document.getElementById };
}

test("the Upstash card asks the Box key alone, and Connect sends only that key", async () => {
  const { context, sent, byId } = upstashCard();
  const html = context.__card();
  assert.match(html, /<input id="upstash-key" type="password"/);
  assert.doesNotMatch(html, /claude-token|setup-token/);
  assert.match(html, /<li>Once connected, pick the Claude account your boxes sign in with\.<\/li>/);
  byId("upstash-key").value = "box_typed";
  await context.__actions["connect-upstash"]();
  assert.deepEqual(sent, [["connect_upstash", { key: "box_typed" }]]);
});

test("Connect with a blank Box key says so and sends nothing", async () => {
  const { context, sent, byId } = upstashCard();
  byId("upstash-key").value = "   ";
  await context.__actions["connect-upstash"]();
  assert.equal(byId("upstash-error").textContent, "Paste the Box API key first.");
  assert.deepEqual(sent, []);
});

test("the connected card names the connection's Claude token only when it has one, and says when no account has any", () => {
  const { context } = upstashCard();
  const card = (claude_hint, tokens) => {
    context.__settings.upstash = { key_hint: "…a1b2", claude_hint };
    context.__settings.box_claude_tokens = tokens;
    return context.__card();
  };
  const missing = /No box can open yet: pick the Claude account your boxes sign in with, below\./;
  const none = card("", {});
  assert.match(none, /<p class="connected">Box key <b>…a1b2<\/b><\/p>/);
  assert.match(none, missing);
  assert.doesNotMatch(none, /The token above/);
  const named = card("", { bloom: "…oken" });
  assert.match(named, /<p class="connected">Box key <b>…a1b2<\/b><\/p>/);
  assert.doesNotMatch(named, missing);
  const own = card("…9f3c", undefined);
  assert.match(own, /<p class="connected">Box key <b>…a1b2<\/b> · Claude token <b>…9f3c<\/b><\/p>/);
  assert.match(own, /The token above is the claude account's\./);
  assert.doesNotMatch(own, missing);
  for (const html of [none, named, own]) assert.match(html, /Claude token per account\./, "the hub's errors send the user to this name");
});

test("Disconnect forgets the accounts' box tokens with the key, as the hub does", async () => {
  const { context, sent } = upstashCard();
  context.__settings.upstash = { key_hint: "…a1b2", claude_hint: "" };
  context.__settings.box_claude_tokens = { bloom: "…oken" };
  await context.__actions["disconnect-upstash"]({ dataset: { armed: "" } });
  assert.deepEqual(sent, [["disconnect_upstash", null]]);
  context.__settings.upstash = { key_hint: "…c3d4", claude_hint: "" };
  assert.match(context.__card(), /No box can open yet/);
});

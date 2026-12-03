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

test("the Upstash card asks the Box key alone, and Connect sends only that key", async () => {
  const fields = new Map();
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
  vm.runInNewContext(`${source}\nglobalThis.__card = upstashCardHtml;\nglobalThis.__actions = actions;`, context);
  const html = context.__card();
  assert.match(html, /<input id="upstash-key" type="password"/);
  assert.doesNotMatch(html, /claude-token|setup-token/);
  assert.match(html, /Boxes sign in with the Claude token of their project's account, made once per account with "Use for boxes" once you connect\./);
  const sent = [];
  context.showPage = () => {};
  context.connectorCall = async (cmd, args) => {
    sent.push([cmd, args]);
    return { key_hint: "…a1b2" };
  };
  context.document.getElementById("upstash-key").value = "box_typed";
  await context.__actions["connect-upstash"]();
  assert.deepEqual(JSON.parse(JSON.stringify(sent)), [["connect_upstash", { key: "box_typed" }]]);
});

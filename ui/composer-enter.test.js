import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

function mq(coarse, fine, { anyCoarse = coarse, narrow = false } = {}) {
  return (query) => ({
    matches:
      query === "(pointer: coarse)"
        ? coarse
        : query === "(any-pointer: fine)"
          ? fine
          : query === "(any-pointer: coarse)"
            ? anyCoarse
            : query === "(max-width: 768px)"
              ? narrow
              : false,
  });
}

function loadComposerEnter() {
  const src = readFileSync(new URL("./gui-composer.js", import.meta.url), "utf8");
  const start = src.indexOf("function enterNeedsMod");
  const end = src.indexOf("const SEND_MOD = IS_MAC");
  const context = { matchMedia: mq(false, true) };
  vm.createContext(context);
  vm.runInContext(`${src.slice(start, end)}`, context);
  return context;
}

function loadTriggerKey() {
  const src = readFileSync(new URL("./gui-composer.js", import.meta.url), "utf8");
  const helpers = src.slice(src.indexOf("function enterNeedsMod"), src.indexOf("const SEND_MOD"));
  const start = src.indexOf("function triggerKey");
  const end = src.indexOf('document.getElementById("stash").insertAdjacentHTML');
  const picks = [];
  const rows = [
    { classList: { add() {}, remove() {} }, dataset: { pick: "/help", url: "" }, scrollIntoView() {} },
  ];
  rows[0].classList.contains = (c) => c === "highlight";
  const composerMenu = { hidden: false, querySelectorAll: () => rows };
  const context = {
    matchMedia: mq(false, true),
    sendShortcut: "enter",
    IS_MAC: true,
    composerMenu,
    prompt: { value: "/he" },
    pickTrigger: (pick) => picks.push(pick),
  };
  vm.createContext(context);
  vm.runInContext(`${helpers}\n${src.slice(start, end)}\nglobalThis.triggerKey = triggerKey;`, context);
  return { triggerKey: context.triggerKey, picks, composerMenu };
}

test("touch devices including phones reporting a fine pointer treat Enter as a newline, not send", () => {
  const { touchComposer, composerEnterIntent } = loadComposerEnter();
  assert.equal(touchComposer(mq(true, false)), true);
  assert.equal(touchComposer(mq(true, true)), true);
  assert.equal(touchComposer(mq(false, true, { anyCoarse: true, narrow: true })), true);
  assert.equal(touchComposer(mq(false, true, { anyCoarse: true, narrow: false })), false);
  assert.equal(touchComposer(mq(false, true, { anyCoarse: false, narrow: true })), false);
  const enter = { key: "Enter", shiftKey: false, isComposing: false, metaKey: false, ctrlKey: false };
  assert.equal(composerEnterIntent(enter, { promptText: "hi", shortcut: "enter", touch: true, isMac: true }), "newline");
  assert.equal(composerEnterIntent(enter, { promptText: "hi", shortcut: "enter", touch: false, isMac: true }), "send");
});

test("desktop send shortcut still sends on Enter when configured", () => {
  const { composerEnterIntent } = loadComposerEnter();
  const enter = { key: "Enter", shiftKey: false, isComposing: false, metaKey: false, ctrlKey: false };
  assert.equal(composerEnterIntent(enter, { promptText: "one line", shortcut: "enter", touch: false, isMac: false }), "send");
  assert.equal(
    composerEnterIntent(enter, { promptText: "line one\nline two", shortcut: "mod-enter-multiline", touch: false, isMac: false }),
    "newline",
  );
  assert.equal(
    composerEnterIntent(
      { ...enter, ctrlKey: true },
      { promptText: "line one\nline two", shortcut: "mod-enter-multiline", touch: false, isMac: false },
    ),
    "send",
  );
});

test("Cmd/Ctrl+Enter sends now while the agent works, and sends as before when it doesn't", () => {
  const { composerEnterIntent } = loadComposerEnter();
  const enter = { key: "Enter", shiftKey: false, isComposing: false, metaKey: false, ctrlKey: false };
  for (const shortcut of ["enter", "mod-enter-multiline", "mod-enter"]) {
    assert.equal(composerEnterIntent({ ...enter, metaKey: true }, { promptText: "hi", shortcut, touch: false, isMac: true, working: true }), "steer", shortcut);
    assert.equal(composerEnterIntent({ ...enter, ctrlKey: true }, { promptText: "hi", shortcut, touch: false, isMac: false, working: true }), "steer", shortcut);
    assert.equal(composerEnterIntent({ ...enter, metaKey: true }, { promptText: "hi", shortcut, touch: false, isMac: true, working: false }), "send", shortcut);
  }
  assert.equal(composerEnterIntent(enter, { promptText: "hi", shortcut: "enter", touch: false, isMac: true, working: true }), "send", "plain Enter still queues");
  assert.equal(composerEnterIntent({ ...enter, ctrlKey: true }, { promptText: "hi", shortcut: "enter", touch: false, isMac: true, working: true }), "send", "Ctrl on a Mac is not the send modifier");
  assert.equal(composerEnterIntent({ ...enter, metaKey: true, altKey: true }, { promptText: "hi", shortcut: "enter", touch: false, isMac: true, working: true }), "new-thread");
});

test("slash menu Enter still picks while touch would newline in the bare prompt", () => {
  const { triggerKey, picks, composerMenu } = loadTriggerKey();
  const handled = triggerKey({ key: "Enter", shiftKey: false });
  assert.equal(handled, true);
  assert.deepEqual(picks, ["/help"]);
  assert.equal(composerMenu.hidden, false);
});

class KeyDown extends Event {
  constructor(init = {}) {
    super("keydown", { cancelable: true });
    Object.assign(this, {
      key: "Enter",
      shiftKey: false,
      altKey: false,
      metaKey: false,
      ctrlKey: false,
      isComposing: false,
      keyCode: 0,
      ...init,
    });
  }
}

function keydown(extra = {}) {
  return new KeyDown(extra);
}

function highlighted(pick) {
  return {
    classList: { add() {}, remove() {}, contains: (cls) => cls === "highlight" },
    dataset: { pick, url: "" },
    scrollIntoView() {},
  };
}

function loadPromptKey({ promptValue, coarse, fine, isMac = true, rows = [], menuHidden = true, shortcut = "enter" }) {
  const src = readFileSync(new URL("./gui-composer.js", import.meta.url), "utf8");
  const helpers = src.slice(src.indexOf("function enterNeedsMod"), src.indexOf("const SEND_MOD"));
  const trigger = src.slice(src.indexOf("function triggerKey"), src.indexOf('document.getElementById("stash").insertAdjacentHTML'));
  const listenerRaw = src.slice(src.indexOf('prompt.addEventListener("keydown", (e) => {'), src.indexOf('document.getElementById("send").onclick'));
  const listener = listenerRaw
    .replace('prompt.addEventListener("keydown", (e) => {', "function onPromptKeyDown(e) {")
    .replace(/\}\);\s*$/, "}");
  const picks = [];
  const sent = [];
  const prompt = { value: promptValue };
  const composerMenu = { hidden: menuHidden, dataset: { kind: rows.length ? "slash" : "" }, querySelectorAll: () => rows };
  const context = {
    matchMedia: mq(coarse, fine),
    prompt,
    composerMenu,
    sendShortcut: shortcut,
    IS_MAC: isMac,
    active: null,
    SHIFT_TAB: "",
    isTrigger: () => rows.length > 0 && !composerMenu.hidden,
    pickTrigger: (pick) => {
      picks.push(pick);
      composerMenu.hidden = true;
      prompt.value = `${pick} `;
    },
    deleteChip: () => false,
    tagKey: () => false,
    promptCodeKey: () => false,
    sendAndNewThread: () => sent.push(`new-thread ${prompt.value}`),
    send: () => sent.push(prompt.value),
    phaseOf: () => "idle",
    stop() {},
    recall: () => false,
    writeTo() {},
  };
  vm.createContext(context);
  vm.runInContext(
    `${helpers}\n${trigger}\n${listener}\nglobalThis.onPromptKeyDown = onPromptKeyDown;\nglobalThis.composerEnterIntent = composerEnterIntent;\nglobalThis.touchComposer = touchComposer;`,
    context,
  );
  const element = new EventTarget();
  element.addEventListener("keydown", (event) => context.onPromptKeyDown(event));
  return {
    ...context,
    prompt,
    composerMenu,
    picks,
    sent,
    element: { dispatch: (event) => element.dispatchEvent(event) },
  };
}

test("Cmd or Ctrl+Enter sends on a touch device with no trackpad", () => {
  const mac = loadPromptKey({ promptValue: "hello", coarse: true, fine: false, isMac: true });
  const cmd = keydown({ metaKey: true });
  mac.element.dispatch(cmd);
  assert.equal(mac.touchComposer(), true);
  assert.equal(mac.composerEnterIntent(cmd, { promptText: "hello", shortcut: "enter", touch: true, isMac: true }), "send");
  assert.equal(cmd.defaultPrevented, true);
  assert.deepEqual(mac.sent, ["hello"]);

  const win = loadPromptKey({ promptValue: "hello", coarse: true, fine: false, isMac: false });
  const ctrl = keydown({ ctrlKey: true });
  win.element.dispatch(ctrl);
  assert.equal(win.composerEnterIntent(ctrl, { promptText: "hello", shortcut: "enter", touch: true, isMac: false }), "send");
  assert.equal(ctrl.defaultPrevented, true);
  assert.deepEqual(win.sent, ["hello"]);

  const plain = loadPromptKey({ promptValue: "hello", coarse: true, fine: false, isMac: true });
  const enter = keydown();
  plain.element.dispatch(enter);
  assert.equal(plain.composerEnterIntent(enter, { promptText: "hello", shortcut: "enter", touch: true, isMac: true }), "newline");
  assert.equal(enter.defaultPrevented, false);
  assert.deepEqual(plain.sent, []);
});

test("a fully typed slash command sends on desktop and is picked on touch", () => {
  const row = highlighted("/help");
  const desk = loadPromptKey({ promptValue: "/help", coarse: false, fine: true, rows: [row], menuHidden: false });
  const deskEnter = keydown();
  desk.element.dispatch(deskEnter);
  assert.equal(desk.composerMenu.hidden, true);
  assert.deepEqual(desk.picks, []);
  assert.deepEqual(desk.sent, ["/help"]);
  assert.equal(deskEnter.defaultPrevented, true);
  assert.equal(desk.prompt.value, "/help");

  const phone = loadPromptKey({ promptValue: "/help", coarse: true, fine: false, rows: [highlighted("/help")], menuHidden: false });
  const phoneEnter = keydown();
  phone.element.dispatch(phoneEnter);
  assert.deepEqual(phone.picks, ["/help"]);
  assert.deepEqual(phone.sent, []);
  assert.equal(phoneEnter.defaultPrevented, true);
  assert.equal(phone.prompt.value, "/help ");
});

function loadPlaceholder(coarse, fine, team) {
  const src = readFileSync(new URL("./gui-composer.js", import.meta.url), "utf8");
  const touch = src.slice(src.indexOf("function touchComposer"), src.indexOf("function composerEnterIntent"));
  const body = src.slice(src.indexOf("function placeholderFor"), src.indexOf("function renderComposer"));
  const context = {
    matchMedia: mq(coarse, fine),
    composer: { dataset: {} },
    machines: { get: () => ({ view: { online: true } }) },
    teamsNow: team,
    agentOf: () => "Claude",
  };
  vm.createContext(context);
  vm.runInContext(`${touch}\n${body}\nglobalThis.placeholderFor = placeholderFor;`, context);
  return context.placeholderFor;
}

test("a stopped claude names the control that starts it", () => {
  const tab = { menu: null, machine: "local", view: { running: false } };
  assert.equal(loadPlaceholder(true, false)(tab), "Claude isn't running. Use the send button to start it.");
  assert.equal(loadPlaceholder(false, true)(tab), "Claude isn't running. Press Enter to start it.");
});

test("a personal thread's prompt says Personal while a team is current, and reads as before with none", () => {
  const tab = { menu: null, machine: "local", view: { running: true } };
  const team = { id: "t1", name: "North Studio" };
  assert.equal(loadPlaceholder(true, false, team)(tab), "Personal · Ask anything, @tag files/folders, $use skills, or / for commands");
  assert.equal(loadPlaceholder(true, false, null)(tab), "Ask anything, @tag files/folders, $use skills, or / for commands");
  assert.equal(loadPlaceholder(true, false)(tab), "Ask anything, @tag files/folders, $use skills, or / for commands");
  const stopped = { menu: null, machine: "local", view: { running: false } };
  assert.equal(loadPlaceholder(true, false, team)(stopped), "Personal · Claude isn't running. Use the send button to start it.");
});

test("teams:changed repaints the prompt label: to no team it reads as before", () => {
  const src = readFileSync(new URL("./gui-composer.js", import.meta.url), "utf8");
  const touch = src.slice(src.indexOf("function touchComposer"), src.indexOf("function composerEnterIntent"));
  const body = src.slice(src.indexOf("function placeholderFor"), src.indexOf("function renderComposer"));
  const at = src.indexOf('document.addEventListener("teams:changed"');
  assert.ok(at >= 0, "the composer listens to teams:changed");
  const listener = src.slice(at, src.indexOf("\n", at));
  const tab = { menu: null, machine: "local", view: { running: true } };
  const context = {
    matchMedia: mq(true, false),
    composer: { dataset: {} },
    machines: { get: () => ({ view: { online: true } }) },
    active: tab,
    teamsNow: { id: "t1", name: "North Studio" },
    shown: [],
    renderComposer: (t) => context.shown.push(context.placeholderFor(t, {})),
    document: { addEventListener: (type, fn) => (context.onTeams = fn) },
  };
  vm.createContext(context);
  vm.runInContext(`${touch}\n${body}\n${listener}\nglobalThis.placeholderFor = placeholderFor;`, context);
  context.onTeams();
  context.teamsNow = null;
  context.onTeams();
  assert.deepEqual(context.shown, ["Personal · Ask anything, @tag files/folders, $use skills, or / for commands", "Ask anything, @tag files/folders, $use skills, or / for commands"]);
});

test("needsMod and Enter share enterNeedsMod", () => {
  const src = readFileSync(new URL("./gui-composer.js", import.meta.url), "utf8");
  const start = src.indexOf("function enterNeedsMod");
  const end = src.indexOf("const SEND_MOD");
  assert.equal(start > 0 && end > start, true);
  const context = { sendShortcut: "mod-enter-multiline", matchMedia: mq(false, true) };
  vm.createContext(context);
  vm.runInContext(`${src.slice(start, end)}\nglobalThis.enterNeedsMod = enterNeedsMod;\nglobalThis.needsMod = needsMod;\nglobalThis.composerEnterIntent = composerEnterIntent;`, context);
  assert.equal(context.enterNeedsMod("enter", "hi"), false);
  assert.equal(context.enterNeedsMod("mod-enter", "hi"), true);
  assert.equal(context.enterNeedsMod("mod-enter-multiline", "hi"), false);
  assert.equal(context.enterNeedsMod("mod-enter-multiline", "one\ntwo"), true);
  assert.equal(context.needsMod("one\ntwo"), true);
  assert.equal(context.needsMod("hi"), false);
  const plain = { key: "Enter", shiftKey: false, isComposing: false, metaKey: false, ctrlKey: false };
  assert.equal(
    context.composerEnterIntent(plain, { promptText: "one\ntwo", shortcut: "mod-enter-multiline", touch: false, isMac: false }),
    "newline",
  );
  const chord = keydown({ ctrlKey: true });
  assert.equal(
    context.composerEnterIntent(chord, { promptText: "one\ntwo", shortcut: "mod-enter-multiline", touch: false, isMac: false }),
    "send",
  );
});

function openSlash(promptValue, { coarse, fine, isMac = true, shortcut = "enter" } = {}) {
  return loadPromptKey({
    promptValue,
    coarse,
    fine,
    isMac,
    shortcut,
    rows: [highlighted("/help")],
    menuHidden: false,
  });
}

test("touch Cmd+Enter with a slash menu open sends the typed command", () => {
  const mac = openSlash("/help", { coarse: true, fine: false, isMac: true });
  const cmd = keydown({ metaKey: true });
  mac.element.dispatch(cmd);
  assert.deepEqual(mac.sent, ["/help"]);
  assert.deepEqual(mac.picks, []);
  assert.equal(mac.prompt.value, "/help");
  assert.equal(mac.composerMenu.hidden, true);
  assert.equal(cmd.defaultPrevented, true);

  const win = openSlash("/help", { coarse: true, fine: false, isMac: false });
  const ctrl = keydown({ ctrlKey: true });
  win.element.dispatch(ctrl);
  assert.deepEqual(win.sent, ["/help"]);
  assert.deepEqual(win.picks, []);
  assert.equal(win.prompt.value, "/help");

  const partial = openSlash("/he", { coarse: true, fine: false, isMac: true });
  const partialCmd = keydown({ metaKey: true });
  partial.element.dispatch(partialCmd);
  assert.deepEqual(partial.sent, ["/he"]);
  assert.deepEqual(partial.picks, []);
  assert.equal(partial.prompt.value, "/he");
});

test("touch Alt+Cmd+Enter with a menu open sends and opens a new thread", () => {
  const mac = openSlash("/help", { coarse: true, fine: false, isMac: true });
  const chord = keydown({ altKey: true, metaKey: true });
  mac.element.dispatch(chord);
  assert.deepEqual(mac.sent, ["new-thread /help"]);
  assert.deepEqual(mac.picks, []);
  assert.equal(mac.prompt.value, "/help");
  assert.equal(chord.defaultPrevented, true);
});

test("Shift+Cmd+Enter with a menu open stays a newline", () => {
  const phone = openSlash("/help", { coarse: true, fine: false });
  const enter = keydown({ shiftKey: true, metaKey: true });
  phone.element.dispatch(enter);
  assert.deepEqual(phone.picks, []);
  assert.deepEqual(phone.sent, []);
  assert.equal(phone.prompt.value, "/help");
  assert.equal(phone.composerMenu.hidden, false);
  assert.equal(enter.defaultPrevented, false);
});

test("a composing Enter with an open menu does not pick", () => {
  const phone = openSlash("/help", { coarse: true, fine: false, isMac: true });
  const enter = keydown({ isComposing: true });
  phone.element.dispatch(enter);
  assert.deepEqual(phone.picks, []);
  assert.deepEqual(phone.sent, []);
  assert.equal(phone.prompt.value, "/help");
  assert.equal(phone.composerMenu.hidden, false);
  assert.equal(enter.defaultPrevented, false);
});

test("desktop with an open menu still sends an exact command and picks a shorter one", () => {
  const exact = openSlash("/help", { coarse: false, fine: true, isMac: true });
  const enter = keydown();
  exact.element.dispatch(enter);
  assert.deepEqual(exact.sent, ["/help"]);
  assert.deepEqual(exact.picks, []);
  assert.equal(exact.prompt.value, "/help");
  assert.equal(exact.composerMenu.hidden, true);

  const chorded = openSlash("/help", { coarse: false, fine: true, isMac: true });
  const chord = keydown({ metaKey: true });
  chorded.element.dispatch(chord);
  assert.deepEqual(chorded.sent, ["/help"]);
  assert.deepEqual(chorded.picks, []);
  assert.equal(chorded.prompt.value, "/help");
  assert.equal(chorded.composerMenu.hidden, true);

  const partial = openSlash("/he", { coarse: false, fine: true, isMac: true });
  const plain = keydown();
  partial.element.dispatch(plain);
  assert.deepEqual(partial.picks, ["/help"]);
  assert.deepEqual(partial.sent, []);
  assert.equal(partial.prompt.value, "/help ");
});

test("Cmd+Enter with a shorter highlight sends the typed text", () => {
  const desk = openSlash("/he", { coarse: false, fine: true, isMac: true });
  const chord = keydown({ metaKey: true });
  desk.element.dispatch(chord);
  assert.deepEqual(desk.sent, ["/he"]);
  assert.deepEqual(desk.picks, []);
  assert.equal(desk.prompt.value, "/he");
});

test("a composing Alt+Cmd+Enter with a menu open does not send", () => {
  for (const surface of [
    { coarse: false, fine: true },
    { coarse: true, fine: false },
  ]) {
    const menu = openSlash("/he", { ...surface, isMac: true });
    const chord = keydown({ altKey: true, metaKey: true, isComposing: true });
    menu.element.dispatch(chord);
    assert.deepEqual(menu.sent, []);
    assert.deepEqual(menu.picks, []);
    assert.equal(menu.prompt.value, "/he");
    assert.equal(menu.composerMenu.hidden, false);
    assert.equal(chord.defaultPrevented, false);
  }
});

test("keyCode 229 does not send or pick", () => {
  const chords = [{}, { metaKey: true }, { altKey: true, metaKey: true }, { key: "Tab" }];
  for (const extra of chords) {
    const menu = openSlash("/he", { coarse: false, fine: true, isMac: true });
    const event = keydown({ ...extra, keyCode: 229, isComposing: false });
    menu.element.dispatch(event);
    assert.deepEqual(menu.sent, []);
    assert.deepEqual(menu.picks, []);
    assert.equal(menu.prompt.value, "/he");
    assert.equal(menu.composerMenu.hidden, false);
    assert.equal(event.defaultPrevented, false);
  }
});

test("Option+Enter with a menu open picks and does not send", () => {
  const desk = openSlash("/he", { coarse: false, fine: true, isMac: true });
  const option = keydown({ altKey: true });
  desk.element.dispatch(option);
  assert.deepEqual(desk.picks, ["/help"]);
  assert.deepEqual(desk.sent, []);
  assert.equal(desk.prompt.value, "/help ");
  assert.equal(option.defaultPrevented, true);

  const phone = openSlash("/he", { coarse: true, fine: false, isMac: true });
  const phoneOption = keydown({ altKey: true });
  phone.element.dispatch(phoneOption);
  assert.deepEqual(phone.picks, ["/help"]);
  assert.deepEqual(phone.sent, []);
  assert.equal(phone.prompt.value, "/help ");
  assert.equal(phoneOption.defaultPrevented, true);

  const macCtrl = openSlash("/he", { coarse: false, fine: true, isMac: true });
  const ctrl = keydown({ ctrlKey: true });
  macCtrl.element.dispatch(ctrl);
  assert.deepEqual(macCtrl.picks, ["/help"]);
  assert.deepEqual(macCtrl.sent, []);

  const winMeta = openSlash("/he", { coarse: false, fine: true, isMac: false });
  const meta = keydown({ metaKey: true });
  winMeta.element.dispatch(meta);
  assert.deepEqual(winMeta.picks, ["/help"]);
  assert.deepEqual(winMeta.sent, []);
});

test("Cmd+Enter and Alt+Cmd+Enter with a menu open still send", () => {
  const desk = openSlash("/he", { coarse: false, fine: true, isMac: true });
  const cmd = keydown({ metaKey: true });
  desk.element.dispatch(cmd);
  assert.deepEqual(desk.sent, ["/he"]);
  assert.deepEqual(desk.picks, []);
  assert.equal(desk.prompt.value, "/he");
  assert.equal(desk.composerMenu.hidden, true);

  const deskNew = openSlash("/he", { coarse: false, fine: true, isMac: true });
  const alt = keydown({ altKey: true, metaKey: true });
  deskNew.element.dispatch(alt);
  assert.deepEqual(deskNew.sent, ["new-thread /he"]);
  assert.deepEqual(deskNew.picks, []);
  assert.equal(deskNew.prompt.value, "/he");
  assert.equal(alt.defaultPrevented, true);

  const phone = openSlash("/he", { coarse: true, fine: false, isMac: true });
  const phoneAlt = keydown({ altKey: true, metaKey: true });
  phone.element.dispatch(phoneAlt);
  assert.deepEqual(phone.sent, ["new-thread /he"]);
  assert.deepEqual(phone.picks, []);
  assert.equal(phone.prompt.value, "/he");

  const win = openSlash("/he", { coarse: false, fine: true, isMac: false });
  const ctrl = keydown({ ctrlKey: true });
  win.element.dispatch(ctrl);
  assert.deepEqual(win.sent, ["/he"]);
  assert.deepEqual(win.picks, []);
  assert.equal(win.composerMenu.hidden, true);

  const configured = openSlash("/he", { coarse: false, fine: true, isMac: true, shortcut: "mod-enter" });
  const configuredCmd = keydown({ metaKey: true });
  configured.element.dispatch(configuredCmd);
  assert.deepEqual(configured.sent, ["/he"]);
  assert.deepEqual(configured.picks, []);

  const configuredPlain = openSlash("/he", { coarse: false, fine: true, isMac: true, shortcut: "mod-enter" });
  const plain = keydown();
  configuredPlain.element.dispatch(plain);
  assert.deepEqual(configuredPlain.picks, ["/help"]);
  assert.deepEqual(configuredPlain.sent, []);
});

test("keyCode 229 does not send", () => {
  const phone = loadPromptKey({ promptValue: "hello", coarse: true, fine: false, isMac: true });
  const cmd = keydown({ metaKey: true, keyCode: 229, isComposing: false });
  phone.element.dispatch(cmd);
  assert.deepEqual(phone.sent, []);
  assert.equal(cmd.defaultPrevented, false);

  const desk = loadPromptKey({ promptValue: "hello", coarse: false, fine: true, isMac: true });
  const enter = keydown({ keyCode: 229, isComposing: false });
  desk.element.dispatch(enter);
  assert.deepEqual(desk.sent, []);
  assert.equal(enter.defaultPrevented, false);
});

function loadSendChrome({ coarse, fine, isMac, shortcut = "enter", promptValue = "hello", anyCoarse = coarse, narrow = false }) {
  const src = readFileSync(new URL("./gui-composer.js", import.meta.url), "utf8");
  const head = src.slice(src.indexOf("function enterNeedsMod"), src.indexOf("function bindSendShortcut"));
  const titleStart = src.indexOf("  const touch = touchComposer();");
  const titleEnd = src.indexOf('  send.setAttribute("aria-label", send.title);');
  const send = {};
  const prompt = { value: promptValue, enterKeyHint: "" };
  const context = {
    matchMedia: mq(coarse, fine, { anyCoarse, narrow }),
    IS_MAC: isMac,
    sendShortcut: shortcut,
    prompt,
    tab: null,
    blocked: false,
    working: false,
    composer: { dataset: {} },
    send,
    t: null,
  };
  vm.createContext(context);
  vm.runInContext(
    `${head}\n${src.slice(titleStart, titleEnd)}\nglobalThis.sendShortcutHtml = sendShortcutHtml;`,
    context,
  );
  return { title: send.title, enterKeyHint: prompt.enterKeyHint, html: context.sendShortcutHtml() };
}

test("touch send copy names the hardware-keyboard chord", () => {
  const mac = loadSendChrome({ coarse: true, fine: false, isMac: true });
  assert.equal(mac.title, "Send (⌘Enter)");
  assert.equal(mac.enterKeyHint, "enter");
  assert.equal(
    mac.html,
    `<div class="look"><label>Send shortcut</label><p class="meta">Enter adds a new line here. ⌘ + Enter on a hardware keyboard sends, and the send button does too.</p></div>`,
  );
  const stylusPhone = loadSendChrome({ coarse: true, fine: true, isMac: false });
  assert.equal(stylusPhone.enterKeyHint, "enter");
  const win = loadSendChrome({ coarse: true, fine: false, isMac: false });
  assert.equal(win.title, "Send (CtrlEnter)");
  assert.equal(win.enterKeyHint, "enter");
  assert.equal(
    win.html,
    `<div class="look"><label>Send shortcut</label><p class="meta">Enter adds a new line here. Ctrl + Enter on a hardware keyboard sends, and the send button does too.</p></div>`,
  );
  const desk = loadSendChrome({ coarse: false, fine: true, isMac: true });
  assert.equal(desk.title, "Send (Enter)");
  assert.equal(desk.enterKeyHint, "send");
  assert.match(desk.html, /id="send-shortcut"/);
  const deskMod = loadSendChrome({ coarse: false, fine: true, isMac: true, shortcut: "mod-enter" });
  assert.equal(deskMod.enterKeyHint, "enter");
});

test("prompt HTML defaults enterkeyhint to enter and composer tool buttons prevent mousedown blur", () => {
  const html = readFileSync(new URL("./index.html", import.meta.url), "utf8");
  assert.match(html, /<textarea[^>]*id="prompt"[^>]*enterkeyhint="enter"/);

  const src = readFileSync(new URL("./gui-composer.js", import.meta.url), "utf8");
  const start = src.indexOf('document.getElementById("send").onclick');
  const end = src.indexOf("/** The thread's prompts", start);
  const sendBtn = { onclick: null };
  const stopBtn = { onclick: null };
  const steerBtn = { onclick: null };
  const tools = new EventTarget();
  const sent = [];
  const context = {
    document: { getElementById: (id) => (id === "send" ? sendBtn : id === "stop" ? stopBtn : id === "steer" ? steerBtn : null) },
    composer: { querySelector: (sel) => (sel === ".tools" ? tools : null) },
    send: () => sent.push("send"),
    stop: () => sent.push("stop"),
    steer: () => sent.push("steer"),
  };
  vm.createContext(context);
  vm.runInContext(src.slice(start, end), context);

  const primary = new Event("mousedown", { cancelable: true });
  Object.defineProperty(primary, "button", { value: 0 });
  Object.defineProperty(primary, "target", { value: { closest: (sel) => (sel === "button" ? sendBtn : null) } });
  tools.dispatchEvent(primary);
  assert.equal(primary.defaultPrevented, true, "tapping Send keeps focus in #prompt until click fires");

  const secondary = new Event("mousedown", { cancelable: true });
  Object.defineProperty(secondary, "button", { value: 2 });
  Object.defineProperty(secondary, "target", { value: { closest: (sel) => (sel === "button" ? sendBtn : null) } });
  tools.dispatchEvent(secondary);
  assert.equal(secondary.defaultPrevented, false, "right-click keeps default behavior");

  const emptySpace = new Event("mousedown", { cancelable: true });
  Object.defineProperty(emptySpace, "button", { value: 0 });
  Object.defineProperty(emptySpace, "target", { value: { closest: () => null } });
  tools.dispatchEvent(emptySpace);
  assert.equal(emptySpace.defaultPrevented, false, "non-button space in .tools is untouched");
});

/** `src` from the declaration `start` through the line that closes it. */
const decl = (src, start) => {
  const from = src.indexOf(start);
  assert.ok(from >= 0, `missing ${start}`);
  const close = src.slice(from).search(/\n\}+;?\n/);
  return src.slice(from, from + close + src.slice(from + close).indexOf("\n", 1) + 1);
};
const line = (src, start) => {
  const from = src.indexOf(start);
  assert.ok(from >= 0, `missing ${start}`);
  return src.slice(from, src.indexOf("\n", from) + 1);
};
/** `src` from the code `from` up to the code `to`, both of which main has too. */
const between = (src, from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  assert.ok(start >= 0 && end > start, `missing ${from} … ${to}`);
  return src.slice(start, end);
};

/** The prompt's focus and input listeners as gui-composer.js adds them, beside the effort button and
 * Phone-Thread's chip as the app draws them. What a keystroke draws is counted, and so is every read
 * of the thread's scroll, which lays the page out. Each part is found by its code, not a comment, so
 * reverting a change makes a test fail on what it asserts. `open()` draws the composer as the app does
 * when the thread opens. */
function typingContext({ traits = null } = {}) {
  const src = readFileSync(new URL("./gui-composer.js", import.meta.url), "utf8");
  const phone = readFileSync(new URL("./gui-phone-thread.js", import.meta.url), "utf8");
  const listeners = {};
  const element = () => {
    const attrs = {};
    return { dataset: {}, style: {}, attrs, classList: { contains: () => true }, addEventListener() {}, setAttribute: (name, value) => (attrs[name] = String(value)), before() {}, prepend() {}, querySelector: () => element() };
  };
  const prompt = { ...element(), value: "", selectionStart: 0, addEventListener: (type, fn) => (listeners[type] ??= []).push(fn) };
  const drawn = { composer: 0, controls: 0, chip: 0, layoutReads: 0 };
  const threadView = { addEventListener() {} };
  for (const name of ["scrollHeight", "scrollTop", "clientHeight"]) Object.defineProperty(threadView, name, { get: () => (drawn.layoutReads++, 0) });
  const nodes = {};
  const tab = { key: "box:t1", machine: "box", view: { running: true }, traits };
  const context = {
    prompt,
    threadView,
    composer: { ...element(), dataset: { compact: "false", slim: "false", resting: "false" } },
    composerMenu: { hidden: true },
    approval: { hidden: true },
    traitsButton: element(),
    composerChip: element(),
    window: { addEventListener() {} },
    document: { activeElement: prompt, getElementById: (id) => (nodes[id] ??= element()) },
    active: tab,
    threadOf: () => ({ recall: null, items: [], attachments: [] }),
    phaseOf: () => "working",
    narrow: () => false,
    saveDraft() {},
    recallable: () => [],
    clearQueuedNote() {},
    showTrigger() {},
    showTagPopover() {},
    fitPrompt() {},
    renderPills() {},
    renderCompactPill() {},
    renderMirror() {},
    sendBlocked: () => null,
    setHtml: (el, html) => (el.innerHTML = html),
    icon: (name) => name,
    phoneSvg: () => "",
    esc: (text) => String(text ?? "").replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`),
    touchComposer: () => false,
    needsMod: () => false,
    SEND_MOD: "⌘",
    compactOffer: () => 0,
    formatTokens: String,
    isGlobalOrchestratorTab: () => false,
    chipModel: () => "Opus",
    modelName: () => "Opus",
    modelOf: () => null,
    agentOf: () => "Claude",
    accountIcon: () => "claude",
    accountOf: () => null,
    bindingLabel: () => null,
    setTimeout,
    clearTimeout,
  };
  vm.createContext(context);
  vm.runInContext(
    [
      // main has no renderSend: its keystroke draws the whole composer, which the context counts.
      src.includes("\nfunction renderSend(") ? decl(src, "function renderSend(") : "",
      line(src, "const REASONING = "),
      line(src, "const ALL_REASONING = "),
      line(src, "const ULTRATHINK = "),
      decl(src, "const MODES = {"),
      line(src, "const ultrathinking = "),
      line(src, "const ultrathinkInText = "),
      decl(src, "function traitsLabel("),
      line(src, "const effortChoice = "),
      decl(src, "function traitEntries("),
      between(src, "const tagHint = ", "const accessEntries = "),
      between(src, "let composerPressed = false;", 'prompt.addEventListener("keydown"'),
      decl(phone, "function phoneChipLabel("),
      decl(phone, "function renderComposerChip("),
    ].join("\n"),
    context,
  );
  for (const [name, count] of [["renderControls", "controls"], ["renderComposerChip", "chip"]]) {
    const draw = context[name];
    context[name] = (...args) => (drawn[count]++, draw(...args));
  }
  // The whole composer, of which only the controls and the chip are drawn here.
  context.renderComposer = (at) => {
    drawn.composer++;
    context.renderControls(at);
    context.renderComposerChip(at);
  };
  const open = () => {
    context.renderComposer(tab);
    Object.assign(drawn, { composer: 0, controls: 0, chip: 0 });
  };
  const fire = (type) => listeners[type].forEach((fn) => fn());
  const type = (text) => {
    prompt.value = text;
    fire("input");
  };
  return { context, drawn, send: (nodes.send = element()), fire, type, open };
}

test("a keystroke in the prompt draws Send for the text, not the whole composer", () => {
  const { context, drawn, send, fire } = typingContext();
  context.prompt.value = "x";
  fire("input");
  assert.equal(drawn.composer, 0);
  assert.equal(String(context.composer.dataset.empty), "false");
  assert.equal(send.innerHTML, "list-plus", "a working thread queues what is typed");
});

test("clicking into the prompt or typing in it reads none of the thread's layout", () => {
  const { context, drawn, fire } = typingContext();
  fire("focus");
  context.prompt.value = "x";
  fire("input");
  assert.equal(drawn.layoutReads, 0);
});

/** The effort the desktop's button names, and what the phone's chip says. */
const effortShown = ({ traitsButton }) => [traitsButton.innerHTML.match(/<span class="name"[^>]*>([^<]*)</)?.[1], traitsButton.attrs["aria-label"]];
const chipShown = ({ composerChip }) => [composerChip.innerHTML.match(/<span class="name">([^<]*)</)?.[1], composerChip.attrs["aria-label"]];

test('typing "ultrathink" in the prompt turns the effort button to Ultrathink, and deleting it turns it back', () => {
  const { context, drawn, type, open } = typingContext({ traits: { effort: "high", ultracode: false, fast: false } });
  open();
  assert.deepEqual(effortShown(context), ["High", "High effort"]);
  type("please");
  assert.equal(drawn.controls, 0, "a key that leaves the effort alone does not draw the controls again");
  type("please ultrathink about this");
  assert.deepEqual(effortShown(context), ["Ultrathink", "Ultrathink"], "the button names what the menu shows locked");
  type("please about this");
  assert.deepEqual(effortShown(context), ["High", "High effort"]);
  assert.equal(drawn.composer, 0, "typing draws the controls, not the whole composer");
});

test('the phone chip follows "ultrathink" typed in the prompt and deleted from it', () => {
  const { context, type, open } = typingContext({ traits: { effort: "high", ultracode: false, fast: true } });
  open();
  assert.deepEqual(chipShown(context), ["Opus · High Fast", "Model and modes: Opus · High Fast"]);
  type("ultrathink: why does this fail");
  assert.deepEqual(chipShown(context), ["Opus · Ultrathink Fast", "Model and modes: Opus · Ultrathink Fast"]);
  type(": why does this fail");
  assert.deepEqual(chipShown(context), ["Opus · High Fast", "Model and modes: Opus · High Fast"]);
});

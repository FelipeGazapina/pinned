import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
const html = read("index.html");
const main = read("main.js");
const windowCss = read("gui-header.css").replace(/\/\*[\s\S]*?\*\//g, "");
const settle = () => new Promise((resolve) => setImmediate(resolve));
/** Values that cross the vm boundary come back with another prototype. */
const plain = (value) => JSON.parse(JSON.stringify(value));

// index.html's first inline script marks the body before anything else paints.
test("the body says which window it is and that it is on macOS, before the first paint", () => {
  const script = /<body[^>]*>\s*<script>([\s\S]*?)<\/script>/.exec(html)?.[1] ?? "";
  const mark = (windowKind, platform) => {
    const body = { dataset: {} };
    const context = { window: windowKind ? { __PINNED_WINDOW: windowKind } : {}, navigator: { platform }, document: { body } };
    vm.createContext(context);
    vm.runInContext(script, context);
    return plain(body.dataset);
  };
  assert.deepEqual(mark("app", "MacIntel"), { window: "app", os: "mac" });
  assert.deepEqual(mark("panel", "MacIntel"), { window: "panel", os: "mac" });
  assert.deepEqual(mark("app", "Win32"), { window: "app" }, "Windows is not marked mac");
  assert.deepEqual(mark(null, "MacIntel"), { os: "mac" }, "the web app has no window kind");
});

// The reserved space is the one rule per top row. Each row keeps its own inset and starts after the buttons.
const rules = [...windowCss.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map(([, selector, body]) => ({ selector: selector.trim(), body }));
const ruleFor = (selector) => rules.find((rule) => rule.selector === selector)?.body ?? "";
const MAC = 'body[data-window="app"][data-os="mac"]:not([data-fullscreen])';
const reserved = [
  [`${MAC} #sidebar .brand`, 12],
  [`${MAC} #settings-nav .head`, 12],
  [`${MAC} #expanded > header`, 12],
  [`${MAC}[data-panel-max="true"] #panel-tabs`, 10],
  [`${MAC}:not([data-phone-screen])[data-sidebar="closed"] #chat-head`, 18],
  [`${MAC}:not([data-phone-screen])[data-sidebar="closed"] #page-view .page-head`, 16],
  [`${MAC}[data-phone-screen] #chat-head`, 6],
  [`${MAC}[data-phone-screen="more"]:not([data-page="more"]) #page-view .page-head`, 16],
];

test("every top row on macOS starts after the buttons, at its own inset", () => {
  assert.match(windowCss, /:root \{ --window-buttons: 78px; \}/);
  for (const [selector, inset] of reserved) {
    assert.ok(ruleFor(selector).includes(`padding-left: calc(var(--window-buttons) + ${inset}px)`), `${selector} reserves ${inset}px after the buttons`);
  }
});

test("full screen has no buttons, so no row reserves their width", () => {
  for (const [selector] of reserved) assert.ok(selector.includes(":not([data-fullscreen])"), `${selector} is off in full screen`);
});

test("only the app window on macOS reserves space, so the panel, the web app and Windows keep their rows", () => {
  for (const [selector] of reserved) assert.ok(selector.startsWith('body[data-window="app"][data-os="mac"]'), selector);
});

test("every top row is 49px high in the app on macOS, the line the buttons are centred on", () => {
  assert.ok(ruleFor('body[data-window="app"][data-os="mac"]').includes("--topbar: 49px"), "the rows that read --topbar");
  assert.ok(ruleFor('body[data-window="app"][data-os="mac"] :is(#chat-head, #expanded > header)').includes("height: 49px"), "the chat head and the terminal header");
});

test("the app window has no border or rounded corners of its own", () => {
  const body = ruleFor('body[data-window="app"] #expanded');
  assert.match(body, /border: 0/);
  assert.match(body, /border-radius: 0/);
});

// main.js runs this block in the page: with a window it follows full screen, and the app's tab row
// drags the window. Without a window (the web app) it does nothing.
function runWindowBlock({ win, windowKind }) {
  const attrs = new Set();
  const tabs = { dataset: {} };
  const body = {
    dataset: windowKind ? { window: windowKind } : {},
    toggleAttribute: (name, on) => (on ? attrs.add(name) : attrs.delete(name)),
  };
  const context = { win, document: { body, getElementById: (id) => (id === "panel-tabs" ? tabs : null) } };
  vm.createContext(context);
  vm.runInContext(main.slice(main.indexOf("// The system's buttons sit"), main.indexOf('document.getElementById("minimize").onclick')), context);
  return { attrs, tabs };
}

test("the full-screen mark follows the window at start and on every resize", async () => {
  let fullscreen = false;
  let onResized = null;
  const win = { isFullscreen: async () => fullscreen, onResized: (handler) => (onResized = handler) };
  const { attrs } = runWindowBlock({ win, windowKind: "app" });
  await settle();
  assert.equal(attrs.has("data-fullscreen"), false);
  fullscreen = true;
  onResized();
  await settle();
  assert.equal(attrs.has("data-fullscreen"), true);
  fullscreen = false;
  onResized();
  await settle();
  assert.equal(attrs.has("data-fullscreen"), false);
});

test("the app's tab row drags the window, and the panel's and the web app's do not", () => {
  const app = runWindowBlock({ win: { isFullscreen: async () => false, onResized() {} }, windowKind: "app" });
  assert.equal(app.tabs.dataset.tauriDragRegion, "");
  const panel = runWindowBlock({ win: { isFullscreen: async () => false, onResized() {} }, windowKind: "panel" });
  assert.equal(panel.tabs.dataset.tauriDragRegion, undefined);
  const web = runWindowBlock({ win: undefined, windowKind: undefined });
  assert.equal(web.tabs.dataset.tauriDragRegion, undefined);
  assert.equal(web.attrs.size, 0);
});

// On macOS ⌘W reaches the page as an event, before the menu bar's Close Window can take it. These run
// the page's own listener and key handler together.
const gui = read("gui.js");
const panel = read("gui-panel.js");
const between = (text, from, to) => text.slice(text.indexOf(from), text.indexOf(to, text.indexOf(from)));

function pressCloseKey({ panelOpen = false, windowKind = "app", recording = false } = {}) {
  const ran = [];
  const keydown = [];
  let onBrowser = null;
  class KeyboardEvent {
    constructor(type, init) {
      Object.assign(this, { type, defaultPrevented: false }, init);
    }
    preventDefault() {
      this.defaultPrevented = true;
    }
    stopPropagation() {}
  }
  const activeElement = {
    closest: (selector) => recording && selector === "[data-keybinding-capture]",
    dispatchEvent(event) {
      event.target = activeElement;
      if (recording) event.preventDefault();
      for (const handler of keydown) handler(event);
      return !event.defaultPrevented;
    },
  };
  const context = {
    KeyboardEvent,
    IS_MAC: true,
    TAURI: { event: { listen: (name, handler) => (onBrowser = handler) } },
    document: { activeElement, body: { dataset: windowKind ? { window: windowKind } : {} }, getElementById: () => ({}) },
    window: { addEventListener: (type, handler) => keydown.push(handler) },
    ui: { panelOpen },
    guiOn: () => true,
    paletteOpen: () => false,
    eventKeys: (e) => new Set([e.key]),
    resolveGuiCommand: (e) => (e.metaKey && e.key === "w" ? "rightPanel.close" : null),
    surfaceById: () => null,
    closeSurface: () => ran.push("surface"),
    invoke: (cmd) => ran.push(cmd),
  };
  vm.createContext(context);
  vm.runInContext(between(gui, "const guiCommands = new Map();", 'onGuiKey(["[", "{"]'), context);
  vm.runInContext(`${between(panel, 'TAURI.event.listen("browser"', "    if (!s) return;")}});`, context);
  return {
    ran,
    byMenuKey: () => onBrowser({ payload: { kind: "close" } }),
    typed: () => activeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "w", metaKey: true })),
  };
}

test("⌘W closes the open side panel's tab, and the window stays", () => {
  const { ran, byMenuKey } = pressCloseKey({ panelOpen: true });
  byMenuKey();
  assert.deepEqual(ran, ["surface"]);
});

test("⌘W closes the window when the page has nothing to close", () => {
  const { ran, byMenuKey } = pressCloseKey({ panelOpen: false });
  byMenuKey();
  assert.deepEqual(ran, ["close_window"]);
});

test("⌘W pressed while a shortcut is recorded is recorded, and the window stays", () => {
  const { ran, byMenuKey } = pressCloseKey({ recording: true });
  byMenuKey();
  assert.deepEqual(ran, []);
});

test("in the panel and on the web the page keeps ⌘W to itself, open side panel or not", () => {
  for (const windowKind of ["panel", null]) {
    for (const panelOpen of [true, false]) {
      const { ran, typed } = pressCloseKey({ panelOpen, windowKind });
      assert.equal(typed(), false, `${windowKind} ${panelOpen}: the key is used`);
      assert.deepEqual(ran, panelOpen ? ["surface"] : []);
    }
  }
});

// Switching Always on top makes a new window where the old one was, and its page boots again.
async function bootInWindow({ placed, size, sizes }) {
  const stored = new Map([["mode", "gui"], ["view-sizes", JSON.stringify(sizes)]]);
  const resized = [];
  const context = {
    window: placed ? { __PINNED_PLACED: true } : {},
    TAURI: { dpi: { LogicalSize: class { constructor(width, height) { Object.assign(this, { width, height }); } } } },
    win: { innerSize: async () => ({ toLogical: () => size }), scaleFactor: async () => 2, setSize: async (to) => resized.push(to) },
    screen: { availWidth: 2560, availHeight: 1440 },
    document: { body: { dataset: {} } },
    load: (key) => stored.get(key) ?? null,
    save: (key, value) => stored.set(key, value),
    console,
  };
  vm.createContext(context);
  vm.runInContext(`${between(gui, "const guiOn", "\n")}\n${between(gui, "async function fitWindowTo", "const ago =")}\n${between(gui, "document.body.dataset.mode = load", 'document.body.dataset.panel = "closed"')}`, context);
  await settle();
  return { resized: plain(resized), sizes: JSON.parse(stored.get("view-sizes")) };
}

test("a window that took another one's place keeps its size, and the sizes of both views stay stored", async () => {
  const sizes = { gui: { width: 1180, height: 760 }, terminal: { width: 760, height: 460 } };
  const booted = await bootInWindow({ placed: true, size: { width: 1500, height: 900 }, sizes });
  assert.deepEqual(booted.resized, []);
  assert.deepEqual(booted.sizes, sizes);
});

test("a window opened at a launch grows to the app view's stored size", async () => {
  const booted = await bootInWindow({ placed: false, size: { width: 760, height: 460 }, sizes: { gui: { width: 1300, height: 800 } } });
  assert.deepEqual(booted.resized, [{ width: 1300, height: 800 }]);
  assert.deepEqual(booted.sizes, { gui: { width: 1300, height: 800 }, terminal: { width: 760, height: 460 } });
});

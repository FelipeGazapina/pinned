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

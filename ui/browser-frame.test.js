import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

function uiSource(name) {
  return readFileSync(new URL(name, import.meta.url), "utf8");
}

function sourceBetween(src, startAt, endAt) {
  const start = src.indexOf(startAt);
  const end = src.indexOf(endAt, start + startAt.length);
  if (start < 0 || end < 0) throw new Error(`missing slice ${startAt}`);
  return src.slice(start, end);
}

const failureScreen = vm.createContext({ IS_MAC: true, URL });
vm.runInContext(sourceBetween(uiSource("./settings.js"), "const esc =", "\n"), failureScreen);
vm.runInContext(sourceBetween(uiSource("./gui-panel.js"), "const hostOf =", "\n};\n") + "\n};", failureScreen);
vm.runInContext(sourceBetween(uiSource("./gui-browser.js"), "const PAGE_ERRORS =", "function showFailure"), failureScreen);

const unframedHtml = (failure) => vm.runInContext("failureHtml", failureScreen)({ failure: { kind: "unframed", ...failure } });

test("a page that refuses a frame names its host and rule and offers the browser", () => {
  const html = unframedHtml({ url: "https://duckduckgo.com/?q=miro", rule: "X-Frame-Options: SAMEORIGIN" });
  assert.match(html, /<h1>This site can’t be shown here<\/h1>/);
  assert.match(html, /<b>duckduckgo\.com<\/b>/);
  assert.match(html, /<p class="code">X-Frame-Options: SAMEORIGIN<\/p>/);
  assert.match(html, /data-failure="open"[^>]*>Open in browser</);
});

test("the rule comes from a page's response, so its markup stays text", () => {
  const html = unframedHtml({ url: "https://evil.example/", rule: "Content-Security-Policy: frame-ancestors <img src=x onerror=alert(1)>" });
  assert.equal(html.includes("<img"), false);
  assert.match(html, /frame-ancestors &#60;img src=x onerror=alert\(1\)&#62;/);
});

const panelSource = uiSource("./gui-panel.js");
const panelFn = (name) => sourceBetween(panelSource, `function ${name}(`, "\n}\n") + "\n}\n";

/** The panel's page box at (0,100)-(600,700), and whatever the app draws over it. */
function pageTargetWith(covers, { hit = (box) => box } = {}) {
  const box = { getBoundingClientRect: () => ({ left: 0, top: 100, right: 600, bottom: 700, width: 600, height: 600 }), contains: () => false };
  const surface = { id: "browser:a", kind: "browser", url: "https://claude.ai/" };
  const page = vm.createContext({
    NATIVE_PAGES: true,
    CSS: { escape: (s) => s },
    guiOn: () => true,
    active: {},
    panelOf: () => ({ open: true, surfaces: [surface] }),
    shownSurface: () => surface,
    isPage: (s) => s?.kind === "browser",
    panelBody: { querySelector: () => box },
    document: { hidden: false, elementFromPoint: () => hit(box), querySelectorAll: () => covers },
  });
  vm.runInContext(sourceBetween(panelSource, "const PAGE_COVERS =", "\n/** Where the shown page's"), page);
  vm.runInContext(panelFn("pageTarget"), page);
  return vm.runInContext("pageTarget()", page);
}
const menuAt = (left, top, right, bottom, hidden = false) => ({ hidden, getBoundingClientRect: () => ({ left, top, right, bottom, width: right - left, height: bottom - top }) });

test("a menu over only the page's top edge takes the native page away, so the whole menu shows", () => {
  assert.ok(pageTargetWith([]), "with nothing over it the page shows");
  assert.equal(pageTargetWith([menuAt(300, 60, 560, 380)]), null, "the Add menu dropped over the page's top hides the page");
  assert.ok(pageTargetWith([menuAt(300, 60, 560, 380, true)]), "a closed menu leaves the page");
  assert.ok(pageTargetWith([menuAt(300, 10, 560, 90)]), "a menu above the page leaves it");
  assert.equal(pageTargetWith([], { hit: () => ({ closest: () => null }) }), null, "a sheet over the page's middle still hides it");
});

test("Browser in the Add menu opens a new tab each time, each with its own page", () => {
  const panel = { open: false, surfaces: [], active: null };
  const tab = {};
  const page = vm.createContext({ active: tab, panelOf: () => panel, savePanel: () => {}, renderPanel: () => {}, threadOf: () => ({ workspace: {} }), shownPr: () => null, hasProject: () => true, isGlobalOrchestratorTab: () => false, isPlanCaptain: () => false });
  vm.runInContext(sourceBetween(panelSource, "const newBrowser =", "\n"), page);
  vm.runInContext(panelFn("addSurface") + panelFn("addMenu"), page);
  const browser = () => vm.runInContext("addMenu()", page).find((m) => m.label === "Browser").run();
  const first = browser();
  first.url = "https://claude.ai/";
  const second = browser();
  assert.equal(panel.surfaces.length, 2);
  assert.notEqual(first.id, second.id, "each tab is its own native page");
  assert.equal(second.url, "", "the new tab starts on its own empty page");
  assert.equal(panel.active, second.id, "the new tab is the one shown");
});

const sessionPage = (globals) => {
  const context = vm.createContext({ WEB_URL: /^https?:\/\//i, esc: (s) => String(s).replace(/</g, "&#60;"), linksOpenInApp: () => false, guiOn: () => true, ...globals });
  const src = uiSource("./gui-browser.js");
  vm.runInContext(sourceBetween(src, "const ARTIFACT_PAGE =", "\n") + "\n" + sourceBetween(src, "function openSessionPage(", "\n}\n") + "\n}\n", context);
  return vm.runInContext("openSessionPage", context);
};

test("an artifact a session publishes opens here, or a notice offers it when the browser blocks it", () => {
  const opened = [];
  const told = [];
  const page = {};
  sessionPage({ TAURI: null, window: { open: (url) => (opened.push(url), page) }, tell: (html) => told.push(html) })("https://claude.ai/code/artifact/a1");
  assert.deepEqual(opened, ["https://claude.ai/code/artifact/a1"]);
  assert.equal(page.opener, null, "the page gets no hold on this one");
  assert.deepEqual(told, []);
  sessionPage({ TAURI: null, window: { open: () => null }, tell: (html) => told.push(html) })("https://claude.ai/code/artifact/a1", "“Fix login”");
  assert.match(told[0], /^“Fix login” published <a href="https:\/\/claude\.ai\/code\/artifact\/a1"/);
  const app = [];
  sessionPage({ TAURI: {}, openLink: (url) => app.push(url), window: { open: () => assert.fail("the app opens it, not a window") } })("https://claude.ai/artifact/b2");
  assert.deepEqual(app, ["https://claude.ai/artifact/b2"]);
  sessionPage({ TAURI: null, window: { open: () => assert.fail("no web address") } })("javascript:alert(1)");
});

test("any other page a session opens waits for a click, naming the thread", () => {
  const told = [];
  const never = () => assert.fail("no page opens without a click");
  for (const url of ["https://example.com/login", "https://claude.ai.evil.example/code/artifact/a1", "https://claude.ai/code/artifact/a1.evil"]) {
    sessionPage({ TAURI: {}, openLink: never, openOutside: never, window: { open: never }, tell: (html) => told.push(html) })(url, "“Fix login”");
  }
  assert.equal(told.length, 3);
  assert.match(told[0], /^“Fix login” wants to open <a href="https:\/\/example\.com\/login"/);
});

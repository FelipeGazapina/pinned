import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
const gui = read("gui.js");
const launch = gui.slice(gui.indexOf("// The window opens at the terminal's size"), gui.indexOf('document.body.dataset.panel = "closed"'));

/** gui-features.js runs in the page, and then gui.js sizes the window: the window is asked through invoke, and an older choice waits in localStorage. */
function loadFeatures({ inApp = true, windowKind = "app", stored = null, appChoice = { on: false, chosen: false }, fail = {}, fit = async () => {} } = {}) {
  const calls = [];
  const saved = {};
  const warnings = [];
  const box = { checked: true, onchange: null };
  const errorLine = { textContent: "" };
  const context = {
    window: windowKind ? { __PINNED_WINDOW: windowKind } : {},
    TAURI: inApp ? { window: {} } : null,
    COMPUTER: "Mac",
    IS_MAC: true,
    LOCAL: "local",
    machineBackgroundHtml: () => "",
    guiOn: () => true,
    fitWindowTo: fit,
    load: () => stored,
    save: (key, value) => {
      saved[key] = value;
    },
    invoke: async (cmd, args) => {
      calls.push(args === undefined ? [cmd] : [cmd, args]);
      if (fail[cmd]) throw fail[cmd];
      if (cmd === "get_always_on_top") return appChoice;
      return false;
    },
    console: { warn: (...args) => warnings.push(args) },
    document: {
      getElementById: (id) => ({ "feature-alwaysOnTop": box, "always-on-top-error": errorLine })[id] ?? null,
    },
  };
  vm.createContext(context);
  vm.runInContext(read("gui-features.js"), context);
  vm.runInContext(launch, context);
  return { context, calls, saved, box, errorLine, warnings };
}

const settle = () => new Promise((resolve) => setImmediate(resolve));
/** Calls cross the vm boundary, so plain objects come back with another prototype. */
const plain = (value) => JSON.parse(JSON.stringify(value));
const olderChoice = (alwaysOnTop) => JSON.stringify({ alwaysOnTop });

test("the web app asks no window and shows no switch", async () => {
  const { context, calls, saved } = loadFeatures({ inApp: false, windowKind: null, stored: olderChoice(true) });
  await settle();
  assert.equal(await context.featuresSettingsHtml(), "");
  context.bindFeaturesSettings();
  assert.deepEqual(calls, []);
  assert.deepEqual(saved, {});
});

test("an older choice is handed to the app once and then forgotten", async () => {
  const { calls, saved } = loadFeatures({ stored: olderChoice(false) });
  await settle();
  assert.deepEqual(plain(calls), [["get_always_on_top"], ["set_always_on_top", { on: false }]]);
  assert.deepEqual(saved, { "gui-features": null });
});

test("an older choice of on replaces the window and is forgotten", async () => {
  const { calls, saved } = loadFeatures({ stored: olderChoice(true) });
  await settle();
  assert.deepEqual(plain(calls).at(-1), ["set_always_on_top", { on: true }]);
  assert.deepEqual(saved, { "gui-features": null });
});

test("an older choice waits until the window has its launch size, which the new window takes", async () => {
  let fitted;
  const { calls } = loadFeatures({ stored: olderChoice(true), fit: () => new Promise((done) => (fitted = done)) });
  await settle();
  assert.deepEqual(calls, []);
  fitted();
  await settle();
  assert.deepEqual(plain(calls), [["get_always_on_top"], ["set_always_on_top", { on: true }]]);
});

test("an older choice is handed over when the window could not be sized", async () => {
  let failed;
  const { calls, saved } = loadFeatures({ stored: olderChoice(true), fit: () => new Promise((_, fail) => (failed = fail)) });
  await settle();
  assert.deepEqual(calls, []);
  failed("no window");
  await settle();
  assert.deepEqual(plain(calls).at(-1), ["set_always_on_top", { on: true }]);
  assert.deepEqual(saved, { "gui-features": null });
});

test("a choice the app already holds only drops the older copy", async () => {
  const { calls, saved } = loadFeatures({ stored: olderChoice(false), appChoice: { on: true, chosen: true } });
  await settle();
  assert.deepEqual(plain(calls), [["get_always_on_top"]]);
  assert.deepEqual(saved, { "gui-features": null });
});

test("a refused choice keeps its older copy for the next start", async () => {
  const { saved, warnings } = loadFeatures({
    stored: olderChoice(true),
    fail: { set_always_on_top: "the window could not be replaced" },
  });
  await settle();
  assert.deepEqual(saved, {});
  assert.equal(warnings[0][0], "always on top");
});

test("without an older choice the app opens its normal window and saves nothing", async () => {
  const { calls, saved } = loadFeatures();
  await settle();
  assert.deepEqual(calls, []);
  assert.deepEqual(saved, {});
});

test("an older value that is not a yes or no is left alone", async () => {
  const { calls, saved } = loadFeatures({ stored: JSON.stringify({ alwaysOnTop: "yes" }) });
  await settle();
  assert.deepEqual(plain(calls), [["get_always_on_top"]]);
  assert.deepEqual(saved, {});
});

test("the switch shows the app's choice", async () => {
  const { context } = loadFeatures({ appChoice: { on: true, chosen: true } });
  const html = await context.featuresSettingsHtml();
  assert.ok(html.includes('id="feature-alwaysOnTop" aria-label="Always on top" checked>'));
  assert.ok(html.includes("Switching opens the window again, and files attached but not yet sent and open browser pages are lost."));
});

test("turning the switch saves the choice in the app", async () => {
  const { context, calls, saved, box, errorLine } = loadFeatures({ appChoice: { on: true, chosen: true } });
  await settle();
  calls.length = 0;
  context.bindFeaturesSettings();
  box.checked = false;
  await box.onchange();
  assert.deepEqual(plain(calls), [["set_always_on_top", { on: false }]]);
  assert.equal(errorLine.textContent, "");
  assert.deepEqual(saved, {});
});

test("a refused save puts the switch back and says why under it", async () => {
  const { context, box, errorLine } = loadFeatures({
    appChoice: { on: true, chosen: true },
    fail: { set_always_on_top: "the window could not be replaced" },
  });
  await settle();
  context.bindFeaturesSettings();
  box.checked = false;
  await box.onchange();
  assert.equal(box.checked, true);
  assert.equal(errorLine.textContent, "the window could not be replaced");
});

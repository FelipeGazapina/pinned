import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
const gui = read("gui.js");
const launch = gui.slice(gui.indexOf("// The window opens at the terminal's size"), gui.indexOf('document.body.dataset.panel = "closed"'));
const dictation = read("gui-dictation.js");
const platformStart = dictation.indexOf("function dictationPlatform()");
const platform = dictation.slice(platformStart, dictation.indexOf("\n}\n", platformStart) + 3);

/** gui-features.js runs in the page, and then gui.js sizes the window: the window is asked through invoke, and an older choice waits in localStorage. */
function loadFeatures({ inApp = true, windowKind = "app", stored = null, appChoice = { on: false, chosen: false }, fail = {}, fit = async () => {}, os = "mac" } = {}) {
  const calls = [];
  const saved = {};
  const warnings = [];
  const box = { checked: true, onchange: null };
  const errorLine = { textContent: "" };
  const quitButton = { onclick: null };
  const quitError = { textContent: "" };
  const context = {
    window: windowKind ? { __PINNED_WINDOW: windowKind } : {},
    TAURI: inApp ? { window: {} } : null,
    COMPUTER: "Mac",
    IS_MAC: os === "mac",
    navigator: { platform: { mac: "MacIntel", windows: "Win32", linux: "Linux x86_64" }[os] },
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
      getElementById: (id) => ({ "feature-alwaysOnTop": box, "always-on-top-error": errorLine, "feature-quit": quitButton, "quit-error": quitError })[id] ?? null,
    },
  };
  vm.createContext(context);
  vm.runInContext(read("gui-features.js"), context);
  vm.runInContext(platform, context);
  vm.runInContext(launch, context);
  return { context, calls, saved, box, errorLine, warnings, quitButton, quitError };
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

test("Optional features offers Quit in the app on Linux, and on no other platform", async () => {
  const { context } = loadFeatures({ os: "linux" });
  const html = await context.featuresSettingsHtml();
  assert.ok(html.includes('<label for="feature-quit">Quit pinned</label>'));
  assert.ok(html.includes("Closing the window leaves pinned and its sessions running. Quitting ends the sessions and keeps them saved for the next launch."));
  assert.ok(html.includes('<button class="secondary" id="feature-quit">Quit</button>'));
  assert.ok(html.includes('<p class="error" id="quit-error"></p>'));
  for (const os of ["mac", "windows"]) {
    const { context: other } = loadFeatures({ os });
    assert.equal((await other.featuresSettingsHtml()).includes("feature-quit"), false);
  }
  const { context: web } = loadFeatures({ inApp: false, windowKind: null, os: "linux" });
  assert.equal(await web.featuresSettingsHtml(), "");
});

test("Quit calls quit_app once and shows no error when the app quits", async () => {
  const { context, calls, quitButton, quitError } = loadFeatures({ os: "linux" });
  await settle();
  calls.length = 0;
  context.bindFeaturesSettings();
  await quitButton.onclick();
  assert.deepEqual(plain(calls), [["quit_app"]]);
  assert.equal(quitError.textContent, "");
});

test("a Quit the app refuses says why under its button", async () => {
  const { context, quitButton, quitError } = loadFeatures({ os: "linux", fail: { quit_app: "the sessions could not be saved" } });
  await settle();
  context.bindFeaturesSettings();
  await quitButton.onclick();
  assert.equal(quitError.textContent, "the sessions could not be saved");
});

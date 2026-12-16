import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const src = readFileSync(new URL("./gui-timeline.js", import.meta.url), "utf8");
const mainSrc = readFileSync(new URL("./main.js", import.meta.url), "utf8");

function runSlice(source, startAt, endAt, extra = "") {
  const start = source.indexOf(startAt);
  const end = source.indexOf(endAt, start + startAt.length);
  const context = {
    console,
    icon: (name, cls = "") => `<svg data-icon="${name}" class="${cls}"></svg>`,
    subagentShown: () => null,
  };
  vm.createContext(context);
  vm.runInContext(`${source.slice(start, end)}\n${extra}`, context);
  return context;
}

function resumeWorld() {
  const context = runSlice(
    src,
    "/** Interrupted tabs dismissed this boot",
    "function renderThread()",
    ";Object.assign(globalThis, { resumeOffered, resumeDismissed, resumeHtml });",
  );
  return context;
}

test("the banner offers interrupted tabs that are not running", () => {
  const context = resumeWorld();
  const tab = (view) => ({ key: "local:1", view });
  const idle = tab({ interrupted: false, running: false });
  const running = tab({ interrupted: true, running: true });
  const waiting = tab({ interrupted: true, running: false });
  assert.equal(context.resumeOffered(idle), false);
  assert.equal(context.resumeOffered(running), false);
  assert.equal(context.resumeOffered(waiting), true);
  assert.equal(context.resumeOffered(null), false);
  context.resumeDismissed.add("local:1");
  assert.equal(context.resumeOffered(waiting), false, "dismissed tabs stay quiet this boot");
});

test("the banner names its buttons for the thread handlers", () => {
  const context = resumeWorld();
  const html = context.resumeHtml();
  assert.match(html, /Continue working from where you stopped\?/);
  assert.match(html, /data-resume-tab/);
  assert.match(html, /data-dismiss-resume/);
});

test("boot asks before continuing interrupted tabs and still brings the hub up", async () => {
  const start = mainSrc.indexOf("  // One unrestorable tab must not take boot down");
  const end = mainSrc.indexOf("if (signedIn.signed_in) connectHub(signedIn);") + "if (signedIn.signed_in) connectHub(signedIn);".length;
  let asked = null;
  let hubbed = null;
  let opened = 0;
  const working = { key: "local:busy", machine: "local", view: { id: "busy", interrupted: true, running: false } };
  const idle = { key: "local:idle", machine: "local", view: { id: "idle", interrupted: false, running: false } };
  const remote = { key: "box:busy", machine: "box", view: { id: "busy", interrupted: true, running: false } };
  const context = { console, LOCAL: "local" };
  vm.createContext(context);
  Object.assign(context, {
    machines: new Map([["local", { tabs: [working.view, idle.view] }]]),
    tabs: [working, idle, remote],
    invoke: async (cmd) => {
      if (cmd === "account") return { signed_in: true };
      throw new Error("a saved session is unreadable");
    },
    refreshTabs: async () => {},
    startTab: async () => assert.fail("a restored tab started without asking"),
    askToContinue: (left) => {
      asked = left.map((tab) => tab.key);
    },
    openTab: async () => {
      opened += 1;
    },
    connectHub: (signedIn) => {
      hubbed = signedIn;
    },
  });
  await vm.runInContext(`(async () => {${mainSrc.slice(start, end)}})()`, context);
  assert.deepEqual(asked, ["local:busy"], "only the tab with work left is asked about");
  assert.equal(opened, 0, "no fresh tab covers the restored ones");
  assert.deepEqual(hubbed, { signed_in: true }, "the hub still connects");
});

function dialogWorld() {
  const calls = [];
  const started = [];
  const buttons = {};
  const context = runSlice(
    src,
    "/** Interrupted tabs dismissed this boot",
    "function renderThread()",
    ";Object.assign(globalThis, { resumeOffered, resumeDismissed, askToContinue });",
  );
  Object.assign(context, {
    esc: (text) => String(text),
    threadTitle: (tab) => tab.title,
    projectName: () => "pinned",
    showDialog: (html) => {
      context.shown = html;
    },
    closeDialog: () => {
      context.closed = true;
    },
    shellDialog: { querySelector: (sel) => (buttons[sel] ??= {}) },
    callOn: async (machine, call) => calls.push([machine, call]),
    startTab: async (tab) => started.push(tab.key),
  });
  return { context, calls, started, buttons };
}
const leftTab = (id) => ({ key: `local:${id}`, machine: "local", title: `Thread ${id}`, view: { id, interrupted: true, running: false } });

test("the boot question lists each thread and continues them on Continue", () => {
  const { context, calls, started, buttons } = dialogWorld();
  const left = [leftTab("a"), leftTab("b")];
  context.askToContinue(left);
  assert.match(context.shown, /Continue working from where you stopped\?/);
  assert.match(context.shown, /These 2 sessions/);
  assert.match(context.shown, /Thread a.*Thread b/s);
  buttons["[data-resume-all]"].onclick();
  assert.equal(context.closed, true);
  assert.deepEqual(started, ["local:a", "local:b"]);
  assert.deepEqual(calls, []);
  assert.equal(context.resumeOffered(left[0]), false, "a continued tab offers no banner");
});

test("declining at boot tells the machine and starts nothing", async () => {
  const { context, calls, started, buttons } = dialogWorld();
  const left = [leftTab("a")];
  context.askToContinue(left);
  assert.match(context.shown, /This session/);
  buttons["[data-decline-resume]"].onclick();
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(started, []);
  assert.equal(JSON.stringify(calls), JSON.stringify([["local", { cmd: "decline_resume", tab: "a" }]]));
  assert.equal(context.resumeOffered(left[0]), false);
});

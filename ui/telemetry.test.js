import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
const perfSrc = read("perf.js");
const telemetrySrc = read("telemetry.js");
const connectionSrc = read("connection.js");
const hubSrc = read("hub.js");
const accountSrc = read("account.js");
const settingsSrc = read("settings.js");
const guiSettingsSrc = read("gui-settings.js");
const indexHtml = read("index.html");

const here = (value) => JSON.parse(JSON.stringify(value));
const fn = (src, name) => {
  const at = src.search(new RegExp(`^(async )?function ${name}\\(`, "m"));
  assert.ok(at >= 0, `${name} is in the source`);
  return src.slice(at, src.indexOf("\n}\n", at) + 2);
};

const HOME = "http://127.0.0.1:4173/";
const build = () => ({ version: "0.18.17", shell: "desktop", os: "macos" });
const ON = {
  state: "on",
  session: "01990000-0000-7000-8000-000000000001",
  acts: { node: ["prompt", "update_self"], hub: ["pin_project", "connect_linear"], team: ["create"] },
};

function makeHarness({ workspace = "personal", page = "", settingsPage = "", home = HOME } = {}) {
  let mono = 1000;
  let wall = 1770000000000;
  const bodyDataset = {
    ...(workspace === "team" ? { team: "on" } : {}),
    ...(page ? { page } : {}),
    ...(settingsPage ? { settingsPage } : {}),
  };
  const pendingRaf = [];
  const pendingTimers = [];
  const doc = {
    hidden: false,
    body: { dataset: bodyDataset },
    getElementsByTagName: () => ({ length: 120 }),
    addEventListener: () => {},
  };
  const env = {
    document: doc,
    tabs: [],
    performance: { now: () => mono },
    Date: { now: () => wall },
    requestAnimationFrame: (cb) => pendingRaf.push(cb),
    setTimeout: (cb) => (pendingTimers.push(cb), pendingTimers.length),
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
  };
  const ctx = { globalThis: {}, URL };
  ctx.globalThis = ctx;
  vm.createContext(ctx);
  for (const src of [perfSrc, telemetrySrc, connectionSrc, hubSrc]) vm.runInContext(src, ctx);
  const perf = ctx.createPerfMonitor(env);
  const telemetry = ctx.createTelemetry({ perf, build, home, now: () => mono });

  const advance = (ms) => {
    mono += ms;
    wall += ms;
  };
  const flushFrames = (paintDelayMs = 0) => {
    while (pendingRaf.length || pendingTimers.length) {
      if (paintDelayMs) advance(paintDelayMs);
      for (const cb of pendingRaf.splice(0)) cb();
      for (const cb of pendingTimers.splice(0)) cb();
    }
  };
  const setContext = ({ team = false, page: nextPage = "", settingsPage: nextSettings = "" } = {}) => {
    if (team) bodyDataset.team = "on";
    else delete bodyDataset.team;
    if (nextPage) bodyDataset.page = nextPage;
    else delete bodyDataset.page;
    if (nextSettings) bodyDataset.settingsPage = nextSettings;
    else delete bodyDataset.settingsPage;
  };
  const makeError = (ctor, message, stack) => {
    const err = vm.runInContext(`new ${ctor}(${JSON.stringify(message)})`, ctx);
    err.stack = stack;
    return err;
  };

  return { ctx, perf, telemetry, advance, flushFrames, setContext, makeError };
}

function fakeHub(respond) {
  const sent = [];
  const hub = {
    online: true,
    async hub(call) {
      sent.push(here(call));
      return respond(call, sent.length);
    },
  };
  return { hub, sent };
}

test("index.html loads telemetry.js right after perf.js", () => {
  const perfTag = '<script src="perf.js"></script>';
  const telemetryTag = '<script src="telemetry.js"></script>';
  const perfAt = indexHtml.indexOf(perfTag);
  const telemetryAt = indexHtml.indexOf(telemetryTag);
  assert.ok(perfAt >= 0 && telemetryAt > perfAt);
  assert.equal(indexHtml.slice(perfAt + perfTag.length, telemetryAt).trim(), "");
});

test("on standing records acts, views, timings and ignores telemetry/set_telemetry and LOCKED", async () => {
  const { perf, telemetry, advance, flushFrames, setContext } = makeHarness();
  const { hub, sent } = fakeHub(() => ON);

  await telemetry.hello(hub);
  assert.equal(telemetry.standing, "on");
  assert.deepEqual(sent, [{ cmd: "telemetry", batch: {} }]);

  const promptDone = perf.startRpc("local-async", "prompt");
  advance(120);
  promptDone(true);

  const readDone = perf.startRpc("hub", "get_settings");
  advance(40);
  readDone(true);

  const selfDone = perf.startRpc("hub", "telemetry");
  advance(15);
  selfDone(true);
  const toggleDone = perf.startRpc("hub", "set_telemetry");
  advance(15);
  toggleDone(true);

  const lockedDone = perf.startRpc("hub", "pin_project");
  advance(25);
  lockedDone(false, "unlock with your password in the app to do this");

  setContext({ page: "settings", settingsPage: "account" });
  const nav = perf.startNav("settings:account");
  nav.syncDone();
  flushFrames(43);

  setContext({ team: true, page: "team-calls" });
  perf.recordInteraction("click:button", 250);
  perf.recordStall(180);

  advance(800);
  await telemetry.flush();
  assert.deepEqual(sent[1], {
    cmd: "telemetry",
    batch: {
      session: "01990000-0000-7000-8000-000000000001",
      build: { version: "0.18.17", shell: "desktop", os: "macos" },
      acts: [
        {
          via: "local",
          op: "prompt",
          outcome: "ok",
          ms: 120,
          place: { page: "thread", team: false },
          ago_ms: 938,
        },
      ],
      views: [
        {
          place: { page: "settings:account", team: false },
          ms: 43,
          ago_ms: 800,
        },
      ],
      timings: [],
      faults: [],
    },
  });

  advance(60_000);
  await telemetry.flush();
  assert.equal(sent.length, 2);

  advance(5 * 60_000);
  await telemetry.flush();
  assert.deepEqual(sent[2], {
    cmd: "telemetry",
    batch: {
      session: "01990000-0000-7000-8000-000000000001",
      build: { version: "0.18.17", shell: "desktop", os: "macos" },
      acts: [],
      views: [],
      timings: [
        {
          what: { kind: "call", via: "local", op: "prompt" },
          spread: { count: 1, failed: 0, total_ms: 120, max_ms: 120, over_100: 1, over_200: 0, over_500: 0, over_1000: 0, over_3000: 0 },
        },
        {
          what: { kind: "call", via: "hub", op: "get_settings" },
          spread: { count: 1, failed: 0, total_ms: 40, max_ms: 40, over_100: 0, over_200: 0, over_500: 0, over_1000: 0, over_3000: 0 },
        },
        {
          what: { kind: "interaction", page: "page:team-calls" },
          spread: { count: 1, failed: 0, total_ms: 250, max_ms: 250, over_100: 1, over_200: 1, over_500: 0, over_1000: 0, over_3000: 0 },
        },
        {
          what: { kind: "stall", page: "page:team-calls" },
          spread: { count: 1, failed: 0, total_ms: 180, max_ms: 180, over_100: 1, over_200: 0, over_500: 0, over_1000: 0, over_3000: 0 },
        },
      ],
      faults: [],
    },
  });

  const quick = perf.startRpc("local-sync", "tabs");
  advance(10);
  quick(true);
  await telemetry.flush({ all: true });
  assert.deepEqual(sent[3].batch.timings, [
    {
      what: { kind: "call", via: "local", op: "tabs" },
      spread: { count: 1, failed: 0, total_ms: 10, max_ms: 10, over_100: 0, over_200: 0, over_500: 0, over_1000: 0, over_3000: 0 },
    },
  ]);
});

test("a settings page opened over the one shown last is one view, and each thread opened is a view of its own", async () => {
  const { perf, telemetry, flushFrames, setContext } = makeHarness();
  const { hub, sent } = fakeHub(() => ON);
  await telemetry.hello(hub);
  const visit = (...labels) => {
    for (const label of labels) perf.startNav(label).syncDone();
    flushFrames(10);
  };
  visit("thread:switch");
  visit("thread:switch");
  setContext({ page: "settings", settingsPage: "account" });
  visit("settings:general", "settings:account");
  setContext({ page: "usage" });
  visit("page:usage");
  setContext({ page: "settings", settingsPage: "account" });
  visit("settings:account");
  await telemetry.flush();
  assert.deepEqual(sent[1].batch.views.map((view) => view.place.page), ["thread", "thread", "settings:account", "page:usage", "settings:account"]);

  visit("settings:account");
  await telemetry.flush();
  assert.equal(sent.length, 2, "a page drawn again after its view was sent is the same view");
});

test("a team switch that opens the team's home is one view", async () => {
  const { perf, telemetry, flushFrames, setContext } = makeHarness();
  const { hub, sent } = fakeHub(() => ON);
  await telemetry.hello(hub);
  const change = perf.markTeamSwitchStart(null, "acme");
  setContext({ team: true, page: "team-calls" });
  perf.startNav("page:team-calls").syncDone();
  change.syncDone();
  flushFrames(10);
  await telemetry.flush();
  assert.deepEqual(sent[1].batch.views.map((view) => view.place), [{ page: "page:team-calls", team: true }]);
});

test("the first timings go after five minutes, and the next ones every thirty", async () => {
  const { perf, telemetry, advance } = makeHarness();
  const { hub, sent } = fakeHub(() => ON);
  await telemetry.hello(hub);
  const sentAfter = async (ms) => {
    perf.startRpc("hub", "get_settings")(true);
    advance(ms);
    await telemetry.flush();
    return sent.length;
  };
  assert.equal(await sentAfter(5 * 60_000 - 1), 1);
  assert.equal(await sentAfter(1), 2);
  assert.equal(await sentAfter(30 * 60_000 - 1), 2);
  assert.equal(await sentAfter(1), 3);
  assert.deepEqual(sent.slice(1).map(({ batch }) => batch.timings[0].spread.count), [2, 2]);
});

test("a clock put right in the middle of a sitting still gives ages the hub can read", async () => {
  const { perf, telemetry, advance } = makeHarness();
  const { hub, sent } = fakeHub(() => ON);
  await telemetry.hello(hub);
  perf.startRpc("hub", "pin_project")(true);
  advance(50 * 365 * 24 * 60 * 60_000);
  await telemetry.flush();
  assert.equal(sent[1].batch.acts[0].ago_ms, 4_294_967_295);
});

test("off and unavailable stop hearing and drop early errors", async () => {
  for (const state of ["off", "unavailable"]) {
    const { perf, telemetry, makeError } = makeHarness();
    telemetry.caught(makeError("TypeError", "early", `TypeError: early\n    at boot (${HOME}main.js:10:2)`));
    const { hub, sent } = fakeHub(() => ({ state }));

    await telemetry.hello(hub);
    assert.equal(telemetry.standing, state);
    const done = perf.startRpc("local-sync", "prompt");
    done(true);
    telemetry.caught(makeError("TypeError", "later", `TypeError: later\n    at boot (${HOME}main.js:11:2)`));
    await telemetry.flush({ all: true });
    assert.deepEqual(sent, [{ cmd: "telemetry", batch: {} }]);
  }
});

test("older hub refusing with Unsupported stops sends until a new hello with a newer hub", async () => {
  const { perf, telemetry, advance } = makeHarness();
  let upgraded = false;
  const { hub, sent } = fakeHub(() => {
    if (!upgraded) return Promise.reject("this hub runs pinned 0.18.10, which can't answer that: unknown variant `telemetry`");
    return ON;
  });

  await telemetry.hello(hub);
  assert.equal(telemetry.standing, "unavailable");
  const missed = perf.startRpc("hub", "pin_project");
  missed(true);
  await telemetry.flush({ all: true });
  assert.equal(sent.length, 1);

  upgraded = true;
  await telemetry.hello(hub);
  assert.equal(telemetry.standing, "on");
  const ok = perf.startRpc("hub", "pin_project");
  advance(50);
  ok(true);
  await telemetry.flush();
  assert.equal(sent.length, 3);
  assert.deepEqual(sent[2].batch.acts, [
    { via: "hub", op: "pin_project", outcome: "ok", ms: 50, place: { page: "thread", team: false }, ago_ms: 0 },
  ]);
});

test("a dropped connection goes on with the session, and a person away for half an hour starts a new one", async () => {
  const { perf, telemetry, advance } = makeHarness();
  const { hub, sent } = fakeHub(({ batch }) => ({ ...ON, session: batch.session || `new-${sent.length}` }));
  const prompt = () => perf.startRpc("local-async", "prompt")(true);
  const flushed = async () => {
    await telemetry.flush();
    return sent.at(-1).batch.session;
  };

  await telemetry.hello(hub);
  prompt();
  assert.equal(await flushed(), "new-1");
  await telemetry.hello(hub);
  prompt();
  assert.equal(await flushed(), "new-1");

  advance(30 * 60_000 - 1);
  prompt();
  assert.equal(await flushed(), "new-1");
  advance(30 * 60_000);
  perf.startRpc("hub", "get_settings")(true);
  assert.equal(await flushed(), "new-1", "a call the app makes by itself brings no one back");
  prompt();
  telemetry.flush();
  await new Promise((resolve) => setImmediate(resolve));
  const back = `new-${sent.length}`;
  assert.deepEqual(sent.at(-1).batch, { session: "" }, "the session starts with the act, not with the send a minute later");
  assert.equal(await flushed(), back);
  prompt();
  assert.equal(await flushed(), back);
});

test("signing out forgets what was not sent, and the next account starts with none of it", async () => {
  const { perf, telemetry, advance, makeError } = makeHarness();
  const first = fakeHub(() => ON);
  const second = fakeHub(() => ({
    state: "on",
    session: "01990000-0000-7000-8000-000000000002",
    acts: { node: ["prompt"], hub: ["pin_project"], team: [] },
  }));

  await telemetry.hello(first.hub);
  const done1 = perf.startRpc("hub", "pin_project");
  advance(30);
  done1(true);
  telemetry.caught(makeError("Error", "acct1", `Error: acct1\n    at a (${HOME}main.js:1:1)`));

  telemetry.leave();
  assert.equal(telemetry.standing, "unavailable", "signed out");
  perf.startRpc("local-sync", "prompt")(true);
  await telemetry.flush({ all: true });
  assert.equal(first.sent.length, 1, "signed out, the app says nothing");

  await telemetry.hello(second.hub);
  await telemetry.flush({ all: true });
  assert.deepEqual(second.sent, [{ cmd: "telemetry", batch: {} }]);

  const done2 = perf.startRpc("local-sync", "prompt");
  advance(20);
  done2(true);
  await telemetry.flush();
  assert.deepEqual(second.sent[1].batch.session, "01990000-0000-7000-8000-000000000002");
  assert.deepEqual(second.sent[1].batch.acts, [
    { via: "local", op: "prompt", outcome: "ok", ms: 20, place: { page: "thread", team: false }, ago_ms: 0 },
  ]);
  assert.deepEqual(second.sent[1].batch.faults, []);
});

test("every call outcome classifies literal hub, link and browser error words and timings count only ok and refused", async () => {
  const { perf, telemetry, advance } = makeHarness();
  const { hub, sent } = fakeHub(() => ON);
  await telemetry.hello(hub);

  const cases = [
    ["local-sync", "prompt", true, null, "ok"],
    ["remote", "prompt", false, "not connected to the hub", "unreachable"],
    ["remote", "prompt", false, "lost the connection to the hub", "unreachable"],
    ["remote", "prompt", false, "the connection to the hub dropped", "unreachable"],
    ["remote", "prompt", false, "this connection closed", "unreachable"],
    ["remote", "prompt", false, "mini is offline", "unreachable"],
    ["remote", "prompt", false, "mini went offline", "unreachable"],
    ["remote", "prompt", false, "mini did not answer", "unreachable"],
    ["remote", "prompt", false, "the conversation's machine is offline", "unreachable"],
    ["remote", "prompt", false, "the hub did not answer within 60 seconds", "unreachable"],
    ["remote", "prompt", false, "the hub stopped answering", "unreachable"],
    ["remote", "prompt", false, "TypeError: Failed to fetch", "unreachable"],
    ["remote", "prompt", false, "Load failed", "unreachable"],
    ["remote", "prompt", false, "tcp connect timed out", "unreachable"],
    ["local-async", "prompt", false, "needs the hub, which is off", "unreachable"],
    ["remote", "update_self", false, "this machine runs pinned 0.17.20, which can't answer that: unknown variant `update_self`", "unsupported"],
    ["hub", "pin_project", false, "this hub runs pinned 0.18.10, which can't answer that: unknown variant `pin_project`", "unsupported"],
    ["hub", "pin_project", false, "not a hub call: unknown variant `pin_project`", "unsupported"],
    ["hub", "pin_project", false, "permission denied", "refused"],
    ["team", "create", false, "a team needs a name", "refused"],
  ];

  for (const [transport, op, ok, err] of cases) {
    const done = perf.startRpc(transport, op);
    advance(10);
    done(ok, err);
  }

  await telemetry.flush({ all: true });
  const batch = sent[1].batch;
  assert.deepEqual(
    batch.acts.map((a) => [a.via, a.op, a.outcome]),
    [
      ["local", "prompt", "ok"],
      ["remote", "prompt", "unreachable"],
      ["remote", "prompt", "unreachable"],
      ["remote", "prompt", "unreachable"],
      ["remote", "prompt", "unreachable"],
      ["remote", "prompt", "unreachable"],
      ["remote", "prompt", "unreachable"],
      ["remote", "prompt", "unreachable"],
      ["remote", "prompt", "unreachable"],
      ["remote", "prompt", "unreachable"],
      ["remote", "prompt", "unreachable"],
      ["remote", "prompt", "unreachable"],
      ["remote", "prompt", "unreachable"],
      ["remote", "prompt", "unreachable"],
      ["local", "prompt", "unreachable"],
      ["remote", "update_self", "unsupported"],
      ["hub", "pin_project", "unsupported"],
      ["hub", "pin_project", "unsupported"],
      ["hub", "pin_project", "refused"],
      ["team", "create", "refused"],
    ],
  );
  assert.deepEqual(batch.timings, [
    {
      what: { kind: "call", via: "local", op: "prompt" },
      spread: { count: 1, failed: 0, total_ms: 10, max_ms: 10, over_100: 0, over_200: 0, over_500: 0, over_1000: 0, over_3000: 0 },
    },
    {
      what: { kind: "call", via: "hub", op: "pin_project" },
      spread: { count: 1, failed: 1, total_ms: 10, max_ms: 10, over_100: 0, over_200: 0, over_500: 0, over_1000: 0, over_3000: 0 },
    },
    {
      what: { kind: "call", via: "team", op: "create" },
      spread: { count: 1, failed: 1, total_ms: 10, max_ms: 10, over_100: 0, over_200: 0, over_500: 0, over_1000: 0, over_3000: 0 },
    },
  ]);
});

test("timing spread counts values strictly over each threshold step", async () => {
  const { perf, telemetry, advance } = makeHarness();
  const { hub, sent } = fakeHub(() => ON);
  await telemetry.hello(hub);

  for (const [ms, ok] of [
    [100, true],
    [101, true],
    [200, true],
    [201, false],
    [501, true],
    [1001, true],
    [3001, false],
  ]) {
    const done = perf.startRpc("hub", "get_settings");
    advance(ms);
    done(ok, ok ? null : "failed");
  }

  await telemetry.flush({ all: true });
  assert.deepEqual(sent[1].batch.timings, [
    {
      what: { kind: "call", via: "hub", op: "get_settings" },
      spread: {
        count: 7,
        failed: 2,
        total_ms: 5105,
        max_ms: 3001,
        over_100: 6,
        over_200: 4,
        over_500: 3,
        over_1000: 2,
        over_3000: 1,
      },
    },
  ]);
});

test("faults parse V8 and JavaScriptCore stacks, strip fake frames in messages, ignore extensions/vendor/strings, and dedupe", async () => {
  const { telemetry, advance, makeError } = makeHarness();
  const { hub, sent } = fakeHub(() => ON);
  await telemetry.hello(hub);

  const v8Err = makeError(
    "TypeError",
    "secret prompt\n    at fake (http://127.0.0.1:4173/gui-fake.js:99:1)",
    [
      "TypeError: secret prompt",
      `    at fake (${HOME}gui-fake.js:99:1)`,
      `    at renderThread (${HOME}gui-timeline.js?v=1:1234:17)`,
      `    at async loadThread (${HOME}gui-timeline.js:50:4)`,
      `    at Object.handle [as onClick] (${HOME}main.js:88:9)`,
      `    at ${HOME}boot.js:1:2`,
      `    at vendorFn (${HOME}vendor/xterm.js:10:5)`,
      "    at extFn (chrome-extension://abcdef/content.js:4:2)",
    ].join("\n"),
  );
  telemetry.caught(v8Err);
  telemetry.caught(
    makeError(
      "TypeError",
      "another secret message",
      `TypeError: another secret message\n    at renderThread (${HOME}gui-timeline.js?v=2:1234:17)\n    at other (${HOME}main.js:5:5)`,
    ),
  );

  const jscHarness = makeHarness({ home: "tauri://localhost/" });
  const jscHub = fakeHub(() => ON);
  await jscHarness.telemetry.hello(jscHub.hub);
  jscHarness.telemetry.caught(
    jscHarness.makeError(
      "RangeError",
      "gui-timeline",
      [
        "renderThread@tauri://localhost/gui-timeline.js:12:3",
        "@tauri://localhost/main.js:4:5",
        "vendor@tauri://localhost/vendor/marked.js:1:1",
      ].join("\n"),
    ),
  );

  telemetry.caught(makeError("Error", "ext", "Error: ext\n    at fn (chrome-extension://xyz/a.js:1:2)"));
  telemetry.caught(
    makeError(
      "Error",
      `bad\n    at fake (${HOME}gui-x.js:1:2)`,
      `Error: bad\n    at fake (${HOME}gui-x.js:1:2)\n    at ext (chrome-extension://xyz/a.js:1:2)`,
    ),
  );
  telemetry.caught("permission denied");
  telemetry.caught({ message: "boom", stack: `Error: boom\n    at x (${HOME}main.js:1:1)` });
  telemetry.caught(null);

  advance(300);
  await telemetry.flush();
  assert.deepEqual(sent[1].batch.faults, [
    {
      name: "TypeError",
      count: 2,
      page: "thread",
      ago_ms: 300,
      frames: [
        { file: "gui-timeline.js", function: "renderThread", line: 1234, column: 17 },
        { file: "gui-timeline.js", function: "loadThread", line: 50, column: 4 },
        { file: "main.js", function: "Object.handle", line: 88, column: 9 },
        { file: "boot.js", function: "", line: 1, column: 2 },
      ],
    },
  ]);

  jscHarness.advance(150);
  await jscHarness.telemetry.flush();
  assert.deepEqual(jscHub.sent[1].batch.faults, [
    {
      name: "RangeError",
      count: 1,
      page: "thread",
      ago_ms: 150,
      frames: [
        { file: "gui-timeline.js", function: "renderThread", line: 12, column: 3 },
        { file: "main.js", function: "", line: 4, column: 5 },
      ],
    },
  ]);
});

test("early errors before the hub's first answer are capped at 20 and sent once the hub answers on", async () => {
  const { telemetry, advance, makeError } = makeHarness();
  for (let i = 1; i <= 25; i++) {
    telemetry.caught(makeError("Error", `boot-${i}`, `Error: boot-${i}\n    at fn${i} (${HOME}main.js:${i}:1)`));
  }
  const { hub, sent } = fakeHub(() => ON);
  await telemetry.hello(hub);
  assert.deepEqual(sent, [{ cmd: "telemetry", batch: {} }]);

  advance(500);
  await telemetry.flush();
  assert.equal(sent[1].batch.faults.length, 20);
  assert.deepEqual(sent[1].batch.faults[0], {
    name: "Error",
    count: 1,
    page: "thread",
    ago_ms: 500,
    frames: [{ file: "main.js", function: "fn1", line: 1, column: 1 }],
  });
  assert.equal(sent[1].batch.faults[19].frames[0].line, 20);
});

test("batch caps enforce 200 acts, 200 views, 150 timing rows, 20 faults, and 10 frames", async () => {
  const { perf, telemetry, flushFrames, makeError } = makeHarness();
  const { hub, sent } = fakeHub(() => ON);
  await telemetry.hello(hub);

  for (let i = 0; i < 220; i++) {
    const done = perf.startRpc("hub", "pin_project");
    done(true);
  }
  for (let i = 0; i < 220; i++) {
    perf.startNav("thread:switch").syncDone();
    flushFrames(1);
  }
  for (let i = 0; i < 160; i++) {
    const done = perf.startRpc("hub", `read_${i}`);
    done(true);
  }
  for (let i = 1; i <= 25; i++) {
    const frames = Array.from({ length: 14 }, (_, j) => `    at f${j} (${HOME}gui-a.js:${i * 100 + j}:1)`).join("\n");
    telemetry.caught(makeError("Error", `e${i}`, `Error: e${i}\n${frames}`));
  }

  await telemetry.flush({ all: true });
  const batch = sent[1].batch;
  assert.equal(batch.acts.length, 200);
  assert.equal(batch.views.length, 200);
  assert.equal(batch.timings.length, 150);
  assert.equal(batch.faults.length, 20);
  assert.equal(batch.faults[0].frames.length, 10);
});

test("nothing to say sends no call, offline hub skips flush, and a failed send drops that batch without changing standing", async () => {
  const { perf, telemetry } = makeHarness();
  let failSend = false;
  const { hub, sent } = fakeHub((call) => {
    if (call.batch && Object.keys(call.batch).length > 0 && failSend) return Promise.reject("lost the connection to the hub");
    return ON;
  });

  await telemetry.hello(hub);
  await telemetry.flush();
  assert.equal(sent.length, 1);

  const offlineAct = perf.startRpc("hub", "pin_project");
  offlineAct(true);
  hub.online = false;
  await telemetry.flush();
  assert.equal(sent.length, 1);

  hub.online = true;
  failSend = true;
  await telemetry.flush();
  assert.equal(sent.length, 2);
  assert.equal(telemetry.standing, "on");

  failSend = false;
  await telemetry.flush();
  assert.equal(sent.length, 2);

  const nextAct = perf.startRpc("hub", "pin_project");
  nextAct(true);
  await telemetry.flush();
  assert.equal(sent.length, 3);
  assert.equal(sent[2].batch.acts.length, 1);
});

test("share sends set_telemetry, follows the hub answer, and rejects on refusal", async () => {
  const { perf, telemetry } = makeHarness();
  let allow = true;
  const { hub, sent } = fakeHub((call) => {
    if (call.cmd === "set_telemetry") {
      if (!allow) return Promise.reject("an agent asked; approve it in the app");
      return call.on ? ON : { state: "off" };
    }
    return ON;
  });

  const changes = [];
  telemetry.onChange((state) => changes.push(state));

  await telemetry.hello(hub);
  assert.equal(telemetry.standing, "on");

  await telemetry.share(false);
  assert.equal(telemetry.standing, "off");
  assert.deepEqual(sent.at(-1), { cmd: "set_telemetry", on: false });

  const ignored = perf.startRpc("hub", "pin_project");
  ignored(true);
  await telemetry.flush({ all: true });
  assert.equal(sent.length, 2);

  allow = false;
  await assert.rejects(() => telemetry.share(true), (e) => e === "an agent asked; approve it in the app");
  assert.equal(telemetry.standing, "off");

  allow = true;
  await telemetry.share(true);
  assert.equal(telemetry.standing, "on");
  assert.deepEqual(changes, ["on", "off", "on"]);
});

test("an answer that was on its way when the person turned the switch does not turn it back", async () => {
  const { perf, telemetry } = makeHarness();
  const late = [];
  let hold = false;
  const { hub } = fakeHub((call) => {
    if (call.cmd === "set_telemetry") return { state: "off" };
    return hold ? new Promise((resolve) => late.push(() => resolve(ON))) : ON;
  });
  await telemetry.hello(hub);
  hold = true;
  perf.startRpc("hub", "pin_project")(true);
  const before = telemetry.flush();
  const turning = telemetry.share(false);
  const during = telemetry.ask();
  await turning;
  for (const answer of late) answer();
  await Promise.all([before, during]);
  assert.equal(telemetry.standing, "off");
});

test("a device that is off hears on its Account page that another one turned it on", async () => {
  const { telemetry } = makeHarness();
  let state = { state: "off" };
  const { hub } = fakeHub(() => state);
  await telemetry.hello(hub);
  state = ON;
  const context = vm.createContext({ document: { getElementById: () => ({}) }, pinnedTelemetry: telemetry });
  vm.runInContext(`${fn(accountSrc, "bindTelemetry")}\nbindTelemetry();`, context);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(telemetry.standing, "on");
});

test("hub.js names a team call wrapping a hub call by the inner hub cmd and forwards errors to perf.startRpc", async () => {
  const sockets = [];
  class WebSocket {
    static OPEN = 1;
    constructor() {
      this.readyState = 1;
      sockets.push(this);
    }
    send() {}
    close() {}
  }
  let mono = 1000;
  const doc = { hidden: false, body: { dataset: { team: "on", page: "team-bot" } }, addEventListener: () => {} };
  const env = {
    document: doc,
    tabs: [],
    performance: { now: () => mono },
    Date: { now: () => 1770000000000 },
    requestAnimationFrame: (cb) => cb(),
    setTimeout: () => 0,
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
  };
  const ctx = { globalThis: {}, WebSocket, setTimeout: () => 0, clearTimeout: () => {}, atob, performance: { now: () => mono }, URL };
  ctx.globalThis = ctx;
  vm.createContext(ctx);
  for (const src of [perfSrc, telemetrySrc, connectionSrc, hubSrc]) vm.runInContext(src, ctx);
  ctx.pinnedPerf = ctx.createPerfMonitor(env);
  const telemetry = ctx.createTelemetry({ perf: ctx.pinnedPerf, build, home: HOME, now: () => mono });
  vm.runInContext(`this.client = new Hub("https://hub.example", "tok", {});`, ctx);

  const ws = sockets[0];
  ws.onopen();
  ws.onmessage({ data: JSON.stringify({ type: "hello", tabs: {} }) });

  const { hub, sent } = fakeHub(() => ON);
  await telemetry.hello(hub);

  const wrapped = ctx.client.hub({ cmd: "team", team: "t1", op: { op: "hub", call: { cmd: "connect_linear", key: "secret" } } });
  mono += 75;
  ws.onmessage({ data: JSON.stringify({ type: "reply", id: 1, err: "invalid linear key" }) });
  await assert.rejects(wrapped, (e) => e === "invalid linear key");

  const direct = ctx.client.hub({ cmd: "team", team: "t1", op: { op: "create", name: "Acme" } });
  mono += 30;
  ws.onmessage({ data: JSON.stringify({ type: "reply", id: 2, err: "mini went offline" }) });
  await assert.rejects(direct, (e) => e === "mini went offline");

  await telemetry.flush({ all: true });
  assert.deepEqual(sent[1].batch.acts, [
    { via: "hub", op: "connect_linear", outcome: "refused", ms: 75, place: { page: "page:team-bot", team: true }, ago_ms: 30 },
    { via: "team", op: "create", outcome: "unreachable", ms: 30, place: { page: "page:team-bot", team: true }, ago_ms: 0 },
  ]);
  assert.deepEqual(sent[1].batch.timings, [
    {
      what: { kind: "call", via: "hub", op: "connect_linear" },
      spread: { count: 1, failed: 1, total_ms: 75, max_ms: 75, over_100: 0, over_200: 0, over_500: 0, over_1000: 0, over_3000: 0 },
    },
  ]);
});

test("Account card hides when unavailable, toggles via share, flips back on refusal, and stays searchable", async () => {
  function accountCard(standing, shareImpl) {
    const input = { checked: standing === "on", onchange: null };
    const error = { textContent: "" };
    const context = {
      globalThis: {},
      document: { getElementById: (id) => ({ "telemetry-share": input, "telemetry-share-error": error })[id] },
    };
    context.globalThis = context;
    context.pinnedTelemetry = { standing, share: shareImpl, ask() {} };
    vm.createContext(context);
    vm.runInContext([fn(accountSrc, "telemetryHtml"), fn(accountSrc, "bindTelemetry")].join("\n"), context);
    return { context, input, error };
  }

  assert.equal(accountCard("unavailable", () => {}).context.telemetryHtml(), "");

  const onHtml = accountCard("on", () => {}).context.telemetryHtml();
  assert.match(onHtml, /Share usage and errors/);
  assert.match(onHtml, /Tells the makers of pinned which features you use, how fast they are and where pinned's own code breaks\. It never includes what you type, your code, file or project names, or the text of an error\./);
  assert.match(onHtml, / checked/);

  const offHtml = accountCard("off", () => {}).context.telemetryHtml();
  assert.match(offHtml, /Share usage and errors/);
  assert.doesNotMatch(offHtml, / checked/);

  const calls = [];
  const okCard = accountCard("off", async (val) => calls.push(val));
  okCard.context.bindTelemetry();
  okCard.input.checked = true;
  await okCard.input.onchange();
  assert.deepEqual(calls, [true]);
  assert.equal(okCard.input.checked, true);
  assert.equal(okCard.error.textContent, "");

  const badCard = accountCard("on", async () => Promise.reject("an agent asked; approve it in the app"));
  badCard.context.bindTelemetry();
  badCard.input.checked = false;
  await badCard.input.onchange();
  assert.equal(badCard.input.checked, true);
  assert.equal(badCard.error.textContent, "an agent asked; approve it in the app");

  const accountSectionLine = settingsSrc.slice(settingsSrc.indexOf('settingsSection({ page: "account"'), settingsSrc.indexOf("\n", settingsSrc.indexOf('settingsSection({ page: "account"')));
  const searchCtx = { globalThis: {}, settingsSections: [], normalize: (s) => String(s).toLowerCase().trim() };
  searchCtx.globalThis = searchCtx;
  vm.createContext(searchCtx);
  vm.runInContext(`function settingsSection(s) { settingsSections.push(s); }\n${accountSectionLine}\n${fn(guiSettingsSrc, "searchSettingsItems")}`, searchCtx);

  searchCtx.pinnedTelemetry = { standing: "unavailable" };
  assert.deepEqual(here(searchCtx.searchSettingsItems("telemetry").map((i) => i.title)), []);

  searchCtx.pinnedTelemetry = { standing: "on" };
  assert.deepEqual(here(searchCtx.searchSettingsItems("telemetry").map((i) => i.title)), ["Share usage and errors"]);
  assert.deepEqual(here(searchCtx.searchSettingsItems("privacy").map((i) => i.title)), ["Share usage and errors"]);
});

test("an open Account page shows the card once the hub answers, and follows another device's switch in place", async () => {
  const { perf, telemetry } = makeHarness();
  let state = ON;
  const { hub, sent } = fakeHub(() => state);
  const listener = accountSrc.slice(accountSrc.indexOf("globalThis.pinnedTelemetry?.onChange("));
  let redraws = 0;
  let input = null;
  const uiCtx = vm.createContext({
    pinnedTelemetry: telemetry,
    account: {},
    settingsOpen: () => true,
    page: "account",
    showAccount: () => {
      redraws++;
      input = telemetry.standing === "unavailable" ? null : { checked: telemetry.standing === "on" };
    },
    document: { getElementById: (id) => (id === "telemetry-share" ? input : null) },
  });
  vm.runInContext(listener.slice(0, listener.indexOf("\n});\n") + 4), uiCtx);

  await telemetry.hello(hub);
  assert.deepEqual([redraws, input], [1, { checked: true }]);

  perf.startRpc("hub", "pin_project")(true);
  state = { state: "off" };
  await telemetry.flush();
  assert.deepEqual([redraws, input], [1, { checked: false }]);

  perf.startRpc("hub", "pin_project")(true);
  await telemetry.flush({ all: true });
  assert.equal(sent.length, 2);

  state = { state: "unavailable" };
  await telemetry.hello(hub);
  assert.deepEqual([redraws, input], [2, null]);

  state = ON;
  await telemetry.hello(hub);
  uiCtx.account = null;
  telemetry.leave();
  assert.equal(redraws, 3, "whoever signs out draws what comes next");
});

test("transport.js forwards invoke errors into perf.startRpc so telemetry classifies local call outcomes", async () => {
  const transportSrc = read("transport.js");
  let mono = 1000;
  const doc = { hidden: false, documentElement: { dataset: {} }, body: { dataset: {} }, addEventListener: () => {} };
  const env = {
    document: doc,
    tabs: [],
    performance: { now: () => mono },
    Date: { now: () => 1770000000000 },
    requestAnimationFrame: (cb) => cb(),
    setTimeout: () => 0,
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
  };
  const answers = ["not connected to the hub", "branch exists", "no such tab"];
  const ctx = {
    globalThis: {},
    window: { __TAURI__: { core: { invoke: () => Promise.reject(answers.shift()), Channel: class {} }, event: { listen: () => {} } } },
    navigator: {},
    performance: { now: () => mono },
    setInterval: () => 1,
    clearInterval: () => {},
    setTimeout: () => 1,
    clearTimeout: () => {},
    URL,
  };
  ctx.globalThis = ctx;
  vm.createContext(ctx);
  for (const src of [perfSrc, telemetrySrc, connectionSrc, hubSrc]) vm.runInContext(src, ctx);
  ctx.pinnedPerf = ctx.createPerfMonitor(env);
  const telemetry = ctx.createTelemetry({ perf: ctx.pinnedPerf, build, home: HOME, now: () => mono });
  ctx.document = doc;
  vm.runInContext(transportSrc, ctx);

  const { hub, sent } = fakeHub(() => ({ ...ON, acts: { ...ON.acts, node: [...ON.acts.node, "close_tab"] } }));
  await telemetry.hello(hub);

  await assert.rejects(() => ctx.localTransport.call({ cmd: "prompt" }), (e) => e === "not connected to the hub");
  await assert.rejects(() => ctx.localTransport.call({ cmd: "update_self" }), (e) => e === "branch exists");
  await assert.rejects(() => ctx.localTransport.close("t1"), (e) => e === "no such tab");

  await telemetry.flush({ all: true });
  assert.deepEqual(
    sent[1].batch.acts.map((a) => [a.via, a.op, a.outcome]),
    [
      ["local", "prompt", "unreachable"],
      ["local", "update_self", "refused"],
      ["local", "close_tab", "refused"],
    ],
  );
  assert.deepEqual(sent[1].batch.timings.slice(0, 1), [
    {
      what: { kind: "call", via: "local", op: "update_self" },
      spread: { count: 1, failed: 1, total_ms: 0, max_ms: 0, over_100: 0, over_200: 0, over_500: 0, over_1000: 0, over_3000: 0 },
    },
  ]);
});

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

// A deferred classic script runs after every plain one, so a plain script that follows it
// and uses its globals throws at boot and the login screen never shows.
test("no plain script follows a deferred one", () => {
  const html = readFileSync(new URL("./index.html", import.meta.url), "utf8");
  const tags = [...html.matchAll(/<script\b([^>]*)>/g)]
    .map((match) => match[1])
    .filter((attrs) => !/type="module"/.test(attrs))
    .map((attrs) => ({ src: /src="([^"]+)"/.exec(attrs)?.[1] ?? "", deferred: /\bdefer\b/.test(attrs) }));
  const first = tags.findIndex((tag) => tag.deferred);
  const early = first < 0 ? [] : tags.slice(first + 1).filter((tag) => !tag.deferred).map((tag) => tag.src);
  assert.deepEqual(early, [], `these run before ${tags[first]?.src}: ${early.join(", ")}`);
});

test("the graph editor loads as a module that settings.js reads when it renders", () => {
  const html = readFileSync(new URL("./index.html", import.meta.url), "utf8");
  assert.match(html, /<script type="module" src="graph-load.js"><\/script>/);
  const settings = readFileSync(new URL("./settings.js", import.meta.url), "utf8");
  const topLevel = settings.split("\n").filter((line) => /^\S/.test(line) && /PinnedGraph/.test(line));
  assert.deepEqual(topLevel, ["const graphApi = () => globalThis.PinnedGraph;"]);
});

test("the schedule rule loads as a module that settings.js reads when it renders", () => {
  const html = readFileSync(new URL("./index.html", import.meta.url), "utf8");
  assert.match(html, /<script type="module" src="schedule-rule-load.js"><\/script>/);
  const settings = readFileSync(new URL("./settings.js", import.meta.url), "utf8");
  const mentions = settings.split("\n").filter((line) => /PinnedSchedule/.test(line));
  assert.deepEqual(mentions, ["const scheduleApi = () => globalThis.PinnedSchedule;"]);
});

// Classic scripts share one global scope. A second top-level `const` of a name throws and its
// whole file never runs, and a second `function` of a name silently replaces the first.
test("no two classic scripts declare the same top-level name", () => {
  const html = readFileSync(new URL("./index.html", import.meta.url), "utf8");
  const files = [...html.matchAll(/<script\b([^>]*)>/g)]
    .map((match) => match[1])
    .filter((attrs) => !/type="module"/.test(attrs))
    .map((attrs) => /src="([^"]+)"/.exec(attrs)?.[1])
    .filter((src) => src && !/^(https?:)?\/\//.test(src));
  const owner = new Map();
  const clashes = [];
  for (const file of files) {
    const source = readFileSync(new URL(`./${file}`, import.meta.url), "utf8");
    for (const [, name] of source.matchAll(/^(?:const|let|var|class|(?:async\s+)?function\*?)\s*([A-Za-z_$][\w$]*)/gm)) {
      if (owner.has(name) && owner.get(name) !== file) clashes.push(`${name} in ${owner.get(name)} and ${file}`);
      else owner.set(name, file);
    }
  }
  assert.deepEqual(clashes, []);
});

// icons.js swaps each <i data-icon> in index.html for its svg as it loads, so an icon that a later
// script adds to ICON_PATHS draws as an empty box there.
test("every icon index.html names is in icons.js when it loads", () => {
  const html = readFileSync(new URL("./index.html", import.meta.url), "utf8");
  const context = { document: { querySelectorAll: () => [] } };
  vm.createContext(context);
  vm.runInContext(`${readFileSync(new URL("./icons.js", import.meta.url), "utf8")}\nthis.paths = ICON_PATHS;`, context);
  const named = [...new Set([...html.matchAll(/data-icon="([^"]+)"/g)].map((match) => match[1]))];
  assert.deepEqual(named.filter((name) => !(name in context.paths) && !["claude", "opencode", "github"].includes(name)), []);
});

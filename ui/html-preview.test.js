import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const source = readFileSync(new URL("./gui-surfaces.js", import.meta.url), "utf8");
const from = source.indexOf("function mountFileFrame(");
const mount = source.slice(from, source.indexOf("\n}\n", from) + 2);

/** Mounts an HTML preview whose loopback URL is `url` (a rejection when null), in an app that permits it or not. */
async function mounted({ url, permitted }) {
  const frame = { isConnected: true, sandbox: "allow-scripts allow-same-origin", removeAttribute() {} };
  const run = new Function("panelBody", "fileUrl", "TAURI", "invoke", "fileTexts", "fileTextKey", `${mount}\nreturn mountFileFrame;`)(
    { querySelector: () => frame },
    async () => url ?? Promise.reject(new Error("no server")),
    {},
    async () => permitted || Promise.reject(new Error("not a loopback page")),
    new Map([["k", { file: { text: "<b>hi</b>" } }]]),
    () => "k",
  );
  run({}, {});
  await new Promise((done) => setTimeout(done));
  return frame;
}

test("an HTML file drawn from its text never has the app's origin", async () => {
  for (const how of [{ url: null }, { url: "http://127.0.0.1:1/a.html", permitted: false }]) {
    const frame = await mounted(how);
    assert.equal(frame.srcdoc, "<b>hi</b>");
    assert.equal(frame.sandbox, "allow-scripts allow-forms allow-popups allow-downloads");
  }
});

test("one the machine serves keeps the origin of its own server", async () => {
  const frame = await mounted({ url: "http://127.0.0.1:1/a.html", permitted: true });
  assert.equal(frame.src, "http://127.0.0.1:1/a.html");
  assert.equal(frame.srcdoc, undefined);
  assert.match(frame.sandbox, /allow-same-origin/);
});

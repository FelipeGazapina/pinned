// Serves the app's ui/ folder (argv[2]) on 127.0.0.1:argv[4], with the fake hub (argv[3]) loaded
// first in index.html. No service worker, so nothing is cached between runs.
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { extname, join, normalize } from "node:path";

const [ui, fake, port] = [process.argv[2], process.argv[3], Number(process.argv[4] ?? 8099)];
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".png": "image/png", ".json": "application/json", ".webmanifest": "application/manifest+json", ".woff2": "font/woff2", ".wasm": "application/wasm" };

createServer(async (req, res) => {
  const path = decodeURIComponent(new URL(req.url, "http://x").pathname);
  try {
    if (path === "/__proof/fake-hub.js") return send(res, ".js", await readFile(fake));
    if (path === "/sw.js") return res.writeHead(404).end();
    const file = normalize(join(ui, path === "/" ? "index.html" : path));
    if (!file.startsWith(ui)) return res.writeHead(403).end();
    let body = await readFile(file);
    if (file.endsWith("index.html")) body = body.toString().replace("<head>", '<head>\n<script src="__proof/fake-hub.js"></script>');
    send(res, extname(file), body);
  } catch {
    res.writeHead(404).end();
  }
}).listen(port, "127.0.0.1", () => console.log(`serving ${ui} on http://127.0.0.1:${port}`));

function send(res, ext, body) {
  res.writeHead(200, { "content-type": TYPES[ext] ?? "application/octet-stream", "cache-control": "no-store" });
  res.end(body);
}

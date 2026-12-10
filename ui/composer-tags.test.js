import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import { groupProjects } from "./project-groups.js";

const context = {};
vm.createContext(context);
vm.runInContext(readFileSync(new URL("./composer-tags.js", import.meta.url), "utf8"), context);

// Objects built inside the vm carry its prototypes; a JSON round trip makes them comparable here.
const here = (value) => (value === undefined ? value : JSON.parse(JSON.stringify(value)));
const call = (name) => (...args) => here(context[name](...args));
const isGlobalOrchestratorTab = call("isGlobalOrchestratorTab");
const tagSlug = call("tagSlug");
const hasTags = call("hasTags");
const composerParagraphs = call("composerParagraphs");
const tagTokenAt = call("tagTokenAt");
const paragraphTags = call("paragraphTags");
const routeParagraph = call("routeParagraph");
const routePreview = call("routePreview");
const tagParagraph = call("tagParagraph");
const insertTagText = call("insertTagText");
const tagPopoverKey = call("tagPopoverKey");
const tagOptions = call("tagOptions");
const tagCatalog = call("tagCatalog");
const tagLineHtml = call("tagLineHtml");
const composerTagPopoverHtml = call("composerTagPopoverHtml");

const host = (id, name, slug, online, captain = "none") => ({ id, name, slug, online, captain });
const catalog = {
  projects: [
    { slug: "pinned", name: "pinned", repo: "github.com/felipe/pinned", machines: [host("mm", "Mac mini", "mac-mini", true, "idle")] },
    {
      slug: "site",
      name: "site",
      repo: "github.com/felipe/site",
      machines: [host("mb", "MacBook", "macbook", true, "working"), host("mm", "Mac mini", "mac-mini", true)],
    },
    { slug: "sistema-notas", name: "sistema-notas", repo: "", machines: [host("mm", "Mac mini", "mac-mini", true)] },
    { slug: "infra", name: "infra", repo: "github.com/felipe/infra", machines: [host("vps", "Linux VPS", "linux-vps", false)] },
  ],
  machines: [
    { slug: "mac-mini", name: "Mac mini", online: true },
    { slug: "macbook", name: "MacBook", online: true },
    { slug: "linux-vps", name: "Linux VPS", online: false },
  ],
  name: "Orchestrator",
};

test("only a tab whose view says orchestrator_global is the global orchestrator", () => {
  assert.equal(isGlobalOrchestratorTab({ view: { orchestrator_global: true } }), true);
  assert.equal(isGlobalOrchestratorTab({ view: { role: "orchestrator" } }), false);
  assert.equal(isGlobalOrchestratorTab({ view: { orchestrator_global: false } }), false);
  assert.equal(isGlobalOrchestratorTab({ view: {} }), false);
  assert.equal(isGlobalOrchestratorTab(null), false);
});

test("a slug is lower case, without accents, words joined by one hyphen", () => {
  assert.equal(tagSlug("MacBook Pro"), "macbook-pro");
  assert.equal(tagSlug("Mac mini"), "mac-mini");
  assert.equal(tagSlug("sistema-notas"), "sistema-notas");
  assert.equal(tagSlug("  Site  "), "site");
  assert.equal(tagSlug("São Paulo"), "sao-paulo");
  assert.equal(tagSlug("A/B_test.v2"), "a-b-test-v2");
  assert.equal(tagSlug("Felipe's Mac"), "felipes-mac");
  assert.equal(tagSlug(""), "");
});

test("a tag starts the text or follows whitespace, so an email is not one", () => {
  assert.equal(hasTags("no #site"), true);
  assert.equal(hasTags("@macbook faz"), true);
  assert.equal(hasTags("manda pra felipe@gazapina.com"), false);
  assert.equal(hasTags("cor a#b"), false);
  assert.deepEqual(paragraphTags("escreve pra felipe@macbook no #site"), { project: "site", machine: "" });
});

test("paragraphs split on blank lines and keep where they sit in the text", () => {
  assert.deepEqual(composerParagraphs("no #site, corrige o login.\n\nno #pinned, sobe a versão.\n\n"), [
    { text: "no #site, corrige o login.", start: 0, end: 26, index: 0 },
    { text: "no #pinned, sobe a versão.", start: 28, end: 54, index: 1 },
  ]);
  assert.deepEqual(composerParagraphs("uma linha\noutra linha\n \nterceira"), [
    { text: "uma linha\noutra linha", start: 0, end: 21, index: 0 },
    { text: "terceira", start: 24, end: 32, index: 1 },
  ]);
  assert.deepEqual(composerParagraphs("   \n\n  \n"), []);
});

test("the token at the caret opens only on a sign that starts a word", () => {
  assert.deepEqual(tagTokenAt("no #si", 6), { sign: "#", query: "si", start: 3, end: 6 });
  assert.deepEqual(tagTokenAt("no #si agora", 5), { sign: "#", query: "s", start: 3, end: 6 });
  assert.deepEqual(tagTokenAt("@", 1), { sign: "@", query: "", start: 0, end: 1 });
  assert.deepEqual(tagTokenAt("vai @Mac", 8), { sign: "@", query: "mac", start: 4, end: 8 });
  assert.equal(tagTokenAt("email felipe@mac", 16), null);
  assert.equal(tagTokenAt("nada aqui", 9), null);
});

test("the first # and the first @ of a paragraph decide it", () => {
  assert.deepEqual(paragraphTags("no #Site @macbook e também #pinned @mac-mini"), { project: "site", machine: "macbook" });
  assert.deepEqual(paragraphTags("sem tag nenhuma"), { project: "", machine: "" });
});

test("a paragraph routes to its project's Captain on the one machine it is on", () => {
  assert.deepEqual(routeParagraph("sobe a v0.17.19 no #pinned", catalog), {
    preview: "sobe a v0.17.19 no #pinned",
    kind: "routed",
    text: "Goes to Captain pinned on Mac mini.",
    project: "pinned",
    machine: "Mac mini",
    captain: "idle",
  });
});

test("a project whose machine has no Captain says one starts", () => {
  assert.equal(routeParagraph("limpa as notas no #sistema-notas", catalog).text, "Goes to Captain sistema-notas on Mac mini. It has no Captain yet, so one starts.");
  assert.equal(routeParagraph("#site @mac-mini publica", catalog).captain, "none");
  assert.equal(routeParagraph("#site @macbook publica", catalog).captain, "working");
});

test("a repo on two machines with no @ is ambiguous and offers each machine", () => {
  assert.deepEqual(routeParagraph("corrige o login no #site", catalog), {
    preview: "corrige o login no #site",
    kind: "ambiguous",
    text: "site is on 2 machines",
    choices: ["macbook", "mac-mini"],
  });
});

test("an @ picks the machine for its paragraph", () => {
  assert.equal(routeParagraph("#site @mac-mini publica", catalog).text, "Goes to Captain site on Mac mini. It has no Captain yet, so one starts.");
  assert.equal(routeParagraph("#site @macbook publica", catalog).text, "Goes to Captain site on MacBook.");
  assert.equal(routeParagraph("#pinned @linux-vps sobe", catalog).text, "Goes to Captain pinned on Linux VPS. It has no Captain yet, so one starts.");
});

test("an untagged paragraph is the orchestrator's call, and an unknown project is flagged", () => {
  assert.deepEqual(routeParagraph("olha isso aqui", catalog), {
    preview: "olha isso aqui",
    kind: "untagged",
    text: "no project: Orchestrator decides",
  });
  assert.equal(routeParagraph("olha isso", { ...catalog, name: "Admiral" }).text, "no project: Admiral decides");
  assert.deepEqual(routeParagraph("no #fantasma", catalog), {
    preview: "no #fantasma",
    kind: "unknown",
    text: "unknown project #fantasma",
  });
  assert.equal(
    routeParagraph("uma frase bem comprida que passa de cinquenta letras no #pinned", catalog).preview,
    "uma frase bem comprida que passa de cinquenta letr…",
  );
});

test("a tag routes only its own paragraph", () => {
  const text = "no #site @macbook, corrige o login.\n\nsobe a versão.\n\nno #site, publica.\n\nno #fantasma, nada.";
  assert.deepEqual(
    routePreview(text, catalog).map((row) => [row.index, row.kind, row.text]),
    [
      [0, "routed", "Goes to Captain site on MacBook."],
      [1, "untagged", "no project: Orchestrator decides"],
      [2, "ambiguous", "site is on 2 machines"],
      [3, "unknown", "unknown project #fantasma"],
    ],
  );
});

test("a machine button writes @slug into its paragraph only", () => {
  const text = "no #site, corrige.\n\nno #site, publica.";
  const first = tagParagraph(text, 0, "macbook");
  assert.equal(first, "no #site @macbook, corrige.\n\nno #site, publica.");
  assert.equal(tagParagraph(first, 1, "mac-mini"), "no #site @macbook, corrige.\n\nno #site @mac-mini, publica.");
  assert.equal(tagParagraph(first, 0, "mac-mini"), first);
  assert.equal(tagParagraph("sem projeto\n\noutro", 1, "mac-mini"), "sem projeto\n\n@mac-mini outro");
  assert.equal(tagParagraph("só um", 4, "mac-mini"), "só um");
});

test("inserting replaces the partial tag with the full one and a space", () => {
  assert.deepEqual(insertTagText("no #si agora", 6, "site"), { text: "no #site agora", caret: 9 });
  assert.deepEqual(insertTagText("vai @mac", 8, "macbook"), { text: "vai @macbook ", caret: 13 });
  assert.deepEqual(insertTagText("#", 1, "pinned"), { text: "#pinned ", caret: 8 });
  assert.equal(insertTagText("nada", 4, "site"), null);
});

test("popover keys move, insert and close only while it is open", () => {
  assert.deepEqual(tagPopoverKey("ArrowDown", { open: true, count: 3, hi: 0 }), { handled: true, hi: 1, action: "move" });
  assert.deepEqual(tagPopoverKey("ArrowDown", { open: true, count: 3, hi: 2 }), { handled: true, hi: 0, action: "move" });
  assert.deepEqual(tagPopoverKey("ArrowUp", { open: true, count: 3, hi: 0 }), { handled: true, hi: 2, action: "move" });
  assert.deepEqual(tagPopoverKey("Enter", { open: true, count: 3, hi: 1 }), { handled: true, hi: 1, action: "insert" });
  assert.deepEqual(tagPopoverKey("Tab", { open: true, count: 3, hi: 5 }), { handled: true, hi: 2, action: "insert" });
  assert.deepEqual(tagPopoverKey("Escape", { open: true, count: 3, hi: 1 }), { handled: true, hi: 1, action: "close" });
  assert.deepEqual(tagPopoverKey("Enter", { open: true, count: 0, hi: 0 }), { handled: false, hi: 0, action: "none" });
  assert.deepEqual(tagPopoverKey("Enter", { open: false, count: 3, hi: 0 }), { handled: false, hi: 0, action: "none" });
  assert.deepEqual(tagPopoverKey("a", { open: true, count: 3, hi: 0 }), { handled: false, hi: 0, action: "none" });
  assert.deepEqual(tagPopoverKey("Enter", { open: true, count: 1, hi: 0, typed: true }), { handled: false, hi: 0, action: "none" });
  assert.deepEqual(tagPopoverKey("Tab", { open: true, count: 1, hi: 0, typed: true }), { handled: true, hi: 0, action: "insert" });
});

test("# filters projects by slug and @ filters machines by slug or name", () => {
  assert.deepEqual(tagOptions({ sign: "#", query: "si" }, catalog).map((p) => p.slug), ["site", "sistema-notas"]);
  assert.deepEqual(tagOptions({ sign: "#", query: "" }, catalog).map((p) => p.slug), ["pinned", "site", "sistema-notas", "infra"]);
  assert.deepEqual(tagOptions({ sign: "#", query: "zzz" }, catalog), []);
  assert.deepEqual(tagOptions({ sign: "@", query: "mac" }, catalog).map((m) => m.slug), ["mac-mini", "macbook"]);
  assert.deepEqual(tagOptions({ sign: "@", query: "linux" }, catalog).map((m) => m.slug), ["linux-vps"]);
  assert.deepEqual(tagOptions(null, catalog), []);
});

test("the catalog groups projects by repo as the sidebar does and reads each Captain", () => {
  const capWorking = { machine: "mb", view: { role: "orchestrator", status: "working" } };
  const capIdle = { machine: "mm", view: { role: "orchestrator", status: "idle" } };
  const global = { machine: "mm", view: { orchestrator_global: true } };
  const groups = groupProjects({
    threads: [
      { machine: "mb", path: "/Users/f/site", name: "site", repo: "github.com/felipe/site", thread: capWorking },
      { machine: "mm", path: "/Users/f/pinned", name: "pinned", repo: "github.com/felipe/pinned", thread: capIdle },
      { machine: "mm", path: "/Users/f/.pinned/orquestrador", name: "orquestrador", repo: null, thread: global },
    ],
    listed: {
      mm: [
        { path: "/Users/f/site", name: "site", repo: "github.com/felipe/site" },
        { path: "/Users/f/notas", name: "Sistema Notas", repo: null },
      ],
      vps: [{ path: "/srv/infra", name: "infra", repo: "github.com/felipe/infra" }],
    },
    grouping: true,
  });
  const repos = { "mb:/Users/f/site": "github.com/felipe/site", "mm:/Users/f/site": "github.com/felipe/site", "mm:/Users/f/pinned": "github.com/felipe/pinned", "vps:/srv/infra": "github.com/felipe/infra" };
  const built = here(
    context.tagCatalog({
      groups,
      directory: { localId: "mm", localName: "Mac mini", names: { mm: "This Mac", mb: "MacBook", vps: "Linux VPS" }, online: { mm: true, mb: true, vps: false } },
      phase: (tab) => tab.view.status,
      repoAt: (machine, path) => repos[`${machine}:${path}`] ?? null,
    }),
  );
  assert.deepEqual(built, {
    projects: [
      {
        slug: "site",
        name: "site",
        repo: "github.com/felipe/site",
        machines: [
          { id: "mb", slug: "macbook", name: "MacBook", online: true, captain: "working" },
          { id: "mm", slug: "mac-mini", name: "Mac mini", online: true, captain: "none" },
        ],
      },
      {
        slug: "pinned",
        name: "pinned",
        repo: "github.com/felipe/pinned",
        machines: [{ id: "mm", slug: "mac-mini", name: "Mac mini", online: true, captain: "idle" }],
      },
      {
        slug: "sistema-notas",
        name: "Sistema Notas",
        repo: "",
        machines: [{ id: "mm", slug: "mac-mini", name: "Mac mini", online: true, captain: "none" }],
      },
      {
        slug: "infra",
        name: "infra",
        repo: "github.com/felipe/infra",
        machines: [{ id: "vps", slug: "linux-vps", name: "Linux VPS", online: false, captain: "none" }],
      },
    ],
    machines: [
      { slug: "mac-mini", name: "Mac mini", online: true },
      { slug: "macbook", name: "MacBook", online: true },
      { slug: "linux-vps", name: "Linux VPS", online: false },
    ],
    name: "Orchestrator",
  });
  assert.equal(tagCatalog({ groups: [], directory: { localId: "local", localName: "This Mac", names: {}, online: {} }, phase: () => "idle", repoAt: () => null }).machines.length, 0);
});

test("a workers callback counts each host's running workers, and without it the host entries stand as they were", () => {
  const captain = { machine: "mm", view: { role: "orchestrator", status: "working" } };
  const groups = groupProjects({
    threads: [{ machine: "mm", path: "/Users/f/site", name: "site", repo: "github.com/felipe/site", thread: captain }],
    listed: { mm: [{ path: "/Users/f/site", name: "site", repo: "github.com/felipe/site" }] },
    grouping: true,
  });
  const args = {
    groups,
    directory: { localId: "mm", localName: "Mac mini", names: { mm: "Mac mini" }, online: { mm: true } },
    phase: () => "working",
    repoAt: () => "github.com/felipe/site",
  };
  assert.deepEqual(tagCatalog({ ...args, workers: () => 2 }).projects[0].machines, [
    { id: "mm", slug: "mac-mini", name: "Mac mini", online: true, captain: "working", workers: 2 },
  ]);
  assert.deepEqual(tagCatalog(args).projects[0].machines, [{ id: "mm", slug: "mac-mini", name: "Mac mini", online: true, captain: "working" }]);
});

test("the mirror paints a known project blue, a known machine green and an unknown tag red, letter for letter", () => {
  const known = { project: new Set(["site"]), machine: new Set(["macbook"]) };
  const esc = (text) => text.replace(/&/g, "&amp;").replace(/</g, "&lt;");
  assert.equal(
    tagLineHtml("no #site @macbook e #x <b> a@b", known, esc),
    'no <span class="tag project">#site</span> <span class="tag machine">@macbook</span> e <span class="tag project unknown">#x</span> &lt;b> a@b',
  );
});

test("the popover lists repo or no remote, machines with offline ones dimmed, and the Captain state", () => {
  const esc = (text) => text;
  const projects = tagOptions({ sign: "#", query: "" }, catalog);
  const html = composerTagPopoverHtml({ sign: "#", query: "" }, projects, 1, esc);
  assert.match(html, /^<p class="heading">Projects<\/p>/);
  assert.match(html, /<button type="button" class="highlight"><span class="sigil project">#<\/span><span class="text"><span class="name">site<\/span><span class="about">github.com\/felipe\/site · <span class="">MacBook<\/span> · <span class="">Mac mini<\/span><\/span><\/span><span class="state working">working<\/span><\/button>/);
  assert.match(html, /<span class="name">pinned<\/span>.*<span class="state idle">idle<\/span>/);
  assert.match(html, /<span class="about">no remote · <span class="">Mac mini<\/span><\/span><\/span><span class="state none">none<\/span>/);
  assert.match(html, /<button type="button" class="" data-offline="true">.*<span class="about">github.com\/felipe\/infra · <span class="off">Linux VPS<\/span><\/span><\/span><span class="state offline">offline<\/span>/);
  const machinesHtml = composerTagPopoverHtml({ sign: "@", query: "" }, tagOptions({ sign: "@", query: "" }, catalog), 0, esc);
  assert.match(machinesHtml, /<span class="name">Linux VPS<\/span><span class="about">offline<\/span><\/span><span class="state">@linux-vps<\/span>/);
  assert.equal(composerTagPopoverHtml({ sign: "#", query: "zz" }, [], 0, esc), `<p class="heading">Projects</p><p class="none">No project matches 'zz'</p>`);
});

const routedLine = call("routedLine");
const tagsInHtml = call("tagsInHtml");
const composerRoutingHtml = call("composerRoutingHtml");

test("a sent message names the Captain of each tagged paragraph, joined as a sentence", () => {
  assert.equal(routedLine("#pinned sobe a versão.\n\n#site @macbook publica a v2.", catalog), "Routed to Captain pinned on Mac mini and Captain site on MacBook");
  assert.equal(routedLine("#pinned a.\n\n#site @macbook b.\n\n#infra c.", catalog), "Routed to Captain pinned on Mac mini, Captain site on MacBook and Captain infra on Linux VPS");
  assert.equal(routedLine("#pinned a.\n\nsem tag aqui.\n\n#pinned b.", catalog), "Routed to Captain pinned on Mac mini");
});

test("a sent message draws no routed line when a tag no longer resolves to one Captain", () => {
  assert.equal(routedLine("só texto", catalog), null);
  assert.equal(routedLine("#pinned a.\n\n#site b.", catalog), null, "site is on two machines and no @ picks one");
  assert.equal(routedLine("#pinned a.\n\n#apagado b.", catalog), null, "a project that left the catalog");
  assert.equal(routedLine("#pinned a.", { ...catalog, projects: [] }), null);
});

test("a sent message paints its tags as the mirror does, but not inside code or links", () => {
  const known = { project: new Set(["pinned"]), machine: new Set(["macbook"]) };
  assert.equal(
    tagsInHtml('<p>#pinned release it @macbook, a #x and it&#39;s <code>#pinned</code> <a href="#pinned">#pinned</a></p>', known),
    '<p><span class="tag project">#pinned</span> release it <span class="tag machine">@macbook</span>, a <span class="tag project unknown">#x</span> and it&#39;s <code>#pinned</code> <a href="#pinned">#pinned</a></p>',
  );
  assert.equal(tagsInHtml("<p>no tags</p>", known), "<p>no tags</p>");
});

test("the routing strip says where a paragraph goes, and that a missing Captain starts", () => {
  const esc = (text) => text;
  const one = composerRoutingHtml(routePreview("#sistema-notas limpa", catalog), esc);
  assert.match(one, /<span class="where">Goes to <b>Captain sistema-notas<\/b> on Mac mini\. It has no Captain yet, so one starts\.<\/span>/);
  assert.doesNotMatch(one, /class="preview"/, "one paragraph needs no preview");
  const two = composerRoutingHtml(routePreview("#pinned sobe\n\n#site publica", catalog), esc);
  assert.match(two, /<span class="preview">#pinned sobe<\/span><span class="where">Goes to <b>Captain pinned<\/b> on Mac mini\.<\/span>/);
  assert.match(two, /<div class="route ambiguous" data-index="1">.*<span class="where">site is on 2 machines<\/span><span class="choices"><button type="button" data-machine="macbook">@macbook<\/button>/);
});

function splitSelectors(header) {
  const out = [];
  let depth = 0;
  let quote = "";
  let start = 0;
  for (let i = 0; i < header.length; i++) {
    const ch = header[i];
    if (quote) {
      if (ch === "\\" && i + 1 < header.length) i++;
      else if (ch === quote) quote = "";
      continue;
    }
    if (ch === '"' || ch === "'") quote = ch;
    else if (ch === "(" || ch === "[") depth++;
    else if (ch === ")" || ch === "]") depth = Math.max(0, depth - 1);
    else if (ch === "," && depth === 0) {
      const part = header.slice(start, i).trim();
      if (part) out.push(part);
      start = i + 1;
    }
  }
  const tail = header.slice(start).trim();
  if (tail) out.push(tail);
  return out;
}

function cssRules(source, atRules = []) {
  const css = source.replace(/\/\*[\s\S]*?\*\//g, "");
  const rules = [];
  const len = css.length;
  let i = 0;
  while (i < len) {
    while (i < len && /\s/.test(css[i])) i++;
    if (i >= len) break;
    const headerStart = i;
    let quote = "";
    let depth = 0;
    while (i < len) {
      const ch = css[i];
      if (quote) {
        if (ch === "\\" && i + 1 < len) i++;
        else if (ch === quote) quote = "";
        i++;
        continue;
      }
      if (ch === '"' || ch === "'") quote = ch;
      else if (ch === "(" || ch === "[") depth++;
      else if (ch === ")" || ch === "]") depth = Math.max(0, depth - 1);
      else if (depth === 0 && (ch === "{" || ch === ";")) break;
      i++;
    }
    if (i >= len) break;
    const header = css.slice(headerStart, i).trim();
    if (css[i] === ";") {
      i++;
      continue;
    }
    i++;
    const bodyStart = i;
    let brace = 1;
    quote = "";
    while (i < len && brace > 0) {
      const ch = css[i];
      if (quote) {
        if (ch === "\\" && i + 1 < len) i++;
        else if (ch === quote) quote = "";
      } else if (ch === '"' || ch === "'") quote = ch;
      else if (ch === "{") brace++;
      else if (ch === "}") brace--;
      i++;
    }
    const body = css.slice(bodyStart, i - 1);
    if (header.startsWith("@")) {
      if (/^@(?:media|supports|container|layer)\b/i.test(header)) {
        rules.push(...cssRules(body, [...atRules, header]));
      }
      continue;
    }
    for (const selector of splitSelectors(header)) {
      rules.push({ selector, body, atRules });
    }
  }
  return rules;
}

test("no stylesheet loaded by index.html leaks .pl or .mention rules onto #prompt-mirror", () => {
  assert.deepEqual(
    cssRules(`.a { color: red; }\n@media (min-width: 769px) { :is(.x, .pl) { font-size: 13px; } }`).map((r) => r.selector),
    [".a", ":is(.x, .pl)"],
  );
  const index = readFileSync(new URL("./index.html", import.meta.url), "utf8");
  const hrefs = [...index.matchAll(/<link rel="stylesheet" href="([^"]+)">/g)].map((m) => m[1]).filter((h) => !h.startsWith("vendor/"));
  const leaks = [];
  const targetsClass = (selector, cls) => new RegExp(`(?:^|[\\s>+~,(])(?:[a-z*][\\w-]*)?\\.${cls}(?=$|[\\s>+~.,:#[)])`, "i").test(selector);
  for (const href of hrefs) {
    const css = readFileSync(new URL(`./${href}`, import.meta.url), "utf8");
    for (const { selector } of cssRules(css)) {
      if (targetsClass(selector, "pl") && !/^#panel-body\[data-kind="plan"\]\s/.test(selector) && !/^#prompt-mirror\b/.test(selector)) {
        leaks.push(`${href}: ${selector}`);
      }
      if (targetsClass(selector, "mention") && !/^\.md\s/.test(selector) && !/^#prompt-mirror\b/.test(selector)) {
        leaks.push(`${href}: ${selector}`);
      }
    }
  }
  assert.deepEqual(leaks, []);
});

test("#prompt-mirror stays aligned with #prompt across custom fonts, chips, resting/slim and coarse pointers", () => {
  const composerRules = cssRules(readFileSync(new URL("./gui-composer.css", import.meta.url), "utf8"));
  const styleRules = cssRules(readFileSync(new URL("./style.css", import.meta.url), "utf8"));

  const baseMirror = composerRules.find((r) => r.selector === "#prompt-mirror" && !r.atRules.length);
  assert.ok(baseMirror, "standalone #prompt-mirror rule exists");
  assert.match(baseMirror.body, /var\(--prompt-size,\s*14px\)/);
  assert.match(baseMirror.body, /var\(--prompt-font,\s*var\(--g-sans\)\)/);

  const chipRule = composerRules.find((r) => r.selector === "#prompt-mirror .chip" && !r.atRules.length);
  assert.ok(chipRule, "#prompt-mirror .chip rule exists");
  assert.match(chipRule.body, /\bborder:\s*0\b/);
  assert.match(chipRule.body, /\bmin-width:\s*0\b/);
  assert.match(chipRule.body, /\bmin-height:\s*0\b/);

  const transparentPrompt = composerRules.find((r) => r.selector.includes('[data-chips="true"]') && r.selector.endsWith("#prompt"));
  assert.ok(transparentPrompt, "transparent prompt rule for chips exists");
  assert.match(transparentPrompt.selector, /:not\(\[data-resting="true"\],\s*\[data-slim="true"\]\)/);

  const coarseTextarea = styleRules.find((r) => r.atRules.some((a) => a.includes("pointer: coarse")) && /\btextarea\b/.test(r.selector));
  assert.ok(coarseTextarea, "coarse-pointer textarea rule exists");
  assert.match(coarseTextarea.selector, /textarea:not\(#prompt\)/);

  const coarsePrompt = composerRules.find((r) => r.atRules.some((a) => a.includes("pointer: coarse")) && r.selector === "#prompt");
  const coarseMirror = composerRules.find((r) => r.atRules.some((a) => a.includes("pointer: coarse")) && r.selector === "#prompt-mirror");
  assert.ok(coarsePrompt && coarseMirror, "coarse-pointer font-size rule covers both #prompt and #prompt-mirror");
  assert.match(coarsePrompt.body, /font-size:\s*max\(16px,\s*var\(--prompt-size,\s*16px\)\)/);
  assert.match(coarseMirror.body, /font-size:\s*max\(16px,\s*var\(--prompt-size,\s*16px\)\)/);
});

test("desktop #prompt stays easy to click and never shows spurious scrollbars", async () => {
  const vm = await import("node:vm");
  const guiRules = cssRules(readFileSync(new URL("./gui.css", import.meta.url), "utf8"));
  const composerRules = cssRules(readFileSync(new URL("./gui-composer.css", import.meta.url), "utf8"));
  const composerJs = readFileSync(new URL("./gui-composer.js", import.meta.url), "utf8");

  const baseBox = guiRules.find((r) => r.selector === "#composer .box" && !r.atRules.length);
  assert.ok(baseBox && /\bcursor:\s*text\b/.test(baseBox.body), "#composer .box advertises text cursor on empty space");

  const basePrompt = guiRules.find((r) => r.selector === "#prompt" && !r.atRules.length);
  assert.ok(basePrompt, "base #prompt rule exists");
  assert.match(basePrompt.body, /\boverflow-x:\s*hidden\b/);
  assert.match(basePrompt.body, /\boverflow-y:\s*hidden\b/);

  const overflowPrompt = guiRules.find((r) => r.selector.includes('#prompt[data-overflow="true"]'));
  assert.ok(overflowPrompt, "overflow-y auto is gated on data-overflow and expanded state");
  assert.match(overflowPrompt.selector, /:not\(\[data-resting="true"\],\s*\[data-slim="true"\]\)/);
  assert.match(overflowPrompt.body, /\boverflow-y:\s*auto\b/);

  const desktop = (r) => r.atRules.some((a) => a.includes("min-width: 769px"));
  const deskPrompt = composerRules.find((r) => desktop(r) && r.selector === "#composer #prompt" && /\bmin-height:/.test(r.body));
  assert.ok(deskPrompt, "desktop #prompt sets an explicit min-height");
  const minHeight = Number(deskPrompt.body.match(/\bmin-height:\s*(\d+)px/)?.[1] ?? 0);
  assert.ok(minHeight >= 48, `desktop #prompt min-height (${minHeight}px) is large enough to click comfortably`);

  const deskPadding = composerRules.find((r) => desktop(r) && r.selector === "#prompt-mirror" && /\bpadding:/.test(r.body));
  const deskPromptPad = composerRules.find((r) => desktop(r) && r.selector === "#composer #prompt" && /\bpadding:/.test(r.body));
  assert.ok(deskPadding && deskPromptPad && deskPadding.body === deskPromptPad.body, "desktop #prompt and #prompt-mirror share padding and line-height");

  const slimPrompt = composerRules.find((r) => desktop(r) && r.selector === '#composer[data-slim="true"] #prompt');
  const restingPrompt = composerRules.find((r) => !r.atRules.length && r.selector === '#composer[data-resting="true"] #prompt');
  assert.match(slimPrompt?.body ?? "", /\bmin-height:\s*0\b/);
  assert.match(restingPrompt?.body ?? "", /\bmin-height:\s*0\b/);

  const start = composerJs.indexOf("const PROMPT_MAX_HEIGHT");
  const end = composerJs.indexOf("\n\n", start);
  const ctx = {
    composer: { dataset: {} },
    prompt: { dataset: {}, style: {}, scrollHeight: 58 },
  };
  vm.createContext(ctx);
  vm.runInContext(`${composerJs.slice(start, end)}\nglobalThis.fitPrompt = fitPrompt;`, ctx);

  ctx.composer.dataset.resting = "true";
  ctx.prompt.scrollHeight = 32;
  ctx.fitPrompt();
  assert.equal(ctx.prompt.style.height, undefined, "fitPrompt does not measure while resting");

  ctx.composer.dataset.resting = "false";
  ctx.composer.dataset.slim = "true";
  ctx.prompt.scrollHeight = 46;
  ctx.fitPrompt();
  assert.equal(ctx.prompt.style.height, undefined, "fitPrompt does not measure while slim");

  ctx.composer.dataset.slim = "false";
  ctx.prompt.scrollHeight = 0;
  ctx.fitPrompt();
  assert.equal(ctx.prompt.style.height, "", "hidden prompt clears inline height instead of pinning 0px");

  ctx.prompt.scrollHeight = 58;
  ctx.fitPrompt();
  assert.equal(ctx.prompt.style.height, "58px");
  assert.equal(ctx.prompt.dataset.overflow, undefined);

  ctx.prompt.scrollHeight = 300;
  ctx.fitPrompt();
  assert.equal(ctx.prompt.style.height, "208px");
  assert.equal(ctx.prompt.dataset.overflow, "true");

  ctx.prompt.scrollHeight = 58;
  ctx.fitPrompt();
  assert.equal(ctx.prompt.style.height, "58px");
  assert.equal(ctx.prompt.dataset.overflow, undefined);
});

test("the composer fits its prompt only when it leaves its rest, and reads the thread's layout only while it could rest", () => {
  const composerJs = readFileSync(new URL("./gui-composer.js", import.meta.url), "utf8");
  const start = composerJs.indexOf("let composerPressed = false;");
  const end = composerJs.indexOf("const BOX_NON_PROMPT", start);
  let layoutReads = 0;
  let fits = 0;
  const scroll = { height: 2000, top: 0, client: 600 };
  const threadView = {};
  for (const [name, key] of [["scrollHeight", "height"], ["scrollTop", "top"], ["clientHeight", "client"]]) {
    Object.defineProperty(threadView, name, { get: () => (layoutReads++, scroll[key]) });
  }
  const prompt = { value: "" };
  const thread = { attachments: [] };
  const ctx = {
    threadView,
    prompt,
    active: { key: "t" },
    threadOf: () => thread,
    narrow: () => false,
    composer: { dataset: new Proxy({ compact: "false", slim: "false", resting: "true" }, { set: (data, key, value) => ((data[key] = String(value)), true) }) },
    composerMenu: { hidden: true },
    approval: { hidden: true },
    document: { activeElement: prompt, getElementById: () => ({ dataset: {} }) },
    hostControls() {},
    fitPrompt: () => fits++,
    renderMirror() {},
  };
  vm.createContext(ctx);
  vm.runInContext(`${composerJs.slice(start, end)}\nglobalThis.rest = rest;`, ctx);

  ctx.rest();
  assert.equal(ctx.composer.dataset.resting, "false", "a focused prompt wakes the composer");
  assert.equal(fits, 1);
  ctx.rest();
  assert.equal(fits, 1, "a click's second rest changes nothing and fits nothing");
  assert.equal(layoutReads, 0, "a focused prompt never rests, so the thread's layout is not read");

  ctx.document.activeElement = null;
  ctx.rest();
  assert.equal(ctx.composer.dataset.resting, "true", "a blurred prompt over a thread scrolled up rests");
  assert.ok(layoutReads > 0);
  assert.equal(fits, 1, "a resting composer does not fit its prompt");
  scroll.top = 1400;
  ctx.rest();
  assert.equal(ctx.composer.dataset.resting, "false", "scrolled to the end it wakes");
  assert.equal(fits, 2);
  ctx.rest();
  assert.equal(fits, 2);
});

test("composer controls do not shrink into #tag-hint, and #tag-hint hides when space is tight", () => {
  const composerRules = cssRules(readFileSync(new URL("./gui-composer.css", import.meta.url), "utf8"));
  const orchestratorRules = cssRules(readFileSync(new URL("./gui-orchestrator.css", import.meta.url), "utf8"));

  const controls = composerRules.find((r) => r.selector === "#composer .controls" && !r.atRules.length);
  assert.ok(controls, "#composer .controls rule exists");
  assert.match(controls.body, /\bflex:\s*none\b/);

  const hideTagHint = orchestratorRules.find((r) => r.selector.includes("#tag-hint") && r.selector.includes('[data-narrow="true"]'));
  assert.ok(hideTagHint, "#tag-hint hides in narrow/compact/resting/slim composer states");
  assert.match(hideTagHint.selector, /\[data-compact="true"\]/);
  assert.match(hideTagHint.selector, /\[data-resting="true"\]/);
  assert.match(hideTagHint.selector, /\[data-slim="true"\]/);
  assert.match(hideTagHint.body, /\bdisplay:\s*none\b/);
});

test("dropped macOS temp screenshots are uploaded in chat UI on LOCAL so the orchestrator can read them, while terminal mode pastes paths", async () => {
  const vm = await import("node:vm");
  const mainJs = readFileSync(new URL("./main.js", import.meta.url), "utf8");
  const start = mainJs.indexOf("const DROPPED_IMAGE_MIME");
  const end = mainJs.indexOf("TAURI?.webview.getCurrentWebview().onDragDropEvent", start);
  assert.ok(start >= 0 && end > start, "dropPaths block exists in ui/main.js");

  const pasteStart = mainJs.indexOf("function pastePaths(");
  const pasteEnd = mainJs.indexOf("\n\n", pasteStart);

  const tmpShot = "/var/folders/ab/cdef/T/TemporaryItems/NSIRD_screencaptureui_123/Screenshot 2026-12-04 at 16.32.47.png";
  const state = {
    gui: true,
    readCalls: [],
    attached: [],
    pasted: [],
    inserted: [],
    notes: [],
  };
  const ctx = {
    LOCAL: "local",
    File,
    guiOn: () => state.gui,
    agentOf: () => "Claude",
    showAttachNote: (text, error) => state.notes.push({ text, error }),
    invoke: async (cmd, args) => {
      state.readCalls.push({ cmd, args });
      return new Uint8Array([0x89, 0x50, 0x4e, 0x47]).buffer;
    },
    attachFiles: async (tab, files) => state.attached.push({ tab, files }),
    insertPaths: (paths, files, tab) => state.inserted.push({ paths, files, tab }),
    pasteInto: (tab, text) => state.pasted.push({ tab, text }),
  };
  vm.createContext(ctx);
  vm.runInContext(`${mainJs.slice(pasteStart, pasteEnd)}\n${mainJs.slice(start, end)}\nglobalThis.dropPaths = dropPaths;\nglobalThis.pastePaths = pastePaths;`, ctx);

  const localTab = { machine: "local", view: { running: true }, term: { focus() {} } };

  // Chat UI on LOCAL: reads dropped file immediately and uploads via attachFiles with image/png MIME type
  state.gui = true;
  await ctx.dropPaths(localTab, [tmpShot]);
  assert.equal(state.readCalls.length, 1);
  assert.equal(state.readCalls[0].cmd, "read_dropped");
  assert.equal(state.readCalls[0].args.path, tmpShot);
  assert.equal(state.attached.length, 1);
  assert.equal(state.attached[0].files[0].name, "Screenshot 2026-12-04 at 16.32.47.png");
  assert.equal(state.attached[0].files[0].type, "image/png");
  assert.equal(state.attached[0].files[0].size, 4);
  assert.equal(state.pasted.length, 0);

  // Terminal mode on LOCAL: pastes escaped path directly into terminal without reading/uploading
  state.gui = false;
  state.readCalls.length = 0;
  state.attached.length = 0;
  await ctx.dropPaths(localTab, [tmpShot]);
  assert.equal(state.readCalls.length, 0);
  assert.equal(state.attached.length, 0);
  assert.equal(state.pasted.length, 1);
  assert.match(state.pasted[0].text, /Screenshot\\ 2026-12-04\\ at\\ 16\.32\.47\.png /);

  // Stopped tab in chat UI: warns without calling read_dropped
  state.gui = true;
  const stoppedTab = { machine: "local", view: { running: false } };
  await ctx.dropPaths(stoppedTab, [tmpShot]);
  assert.equal(state.readCalls.length, 0);
  assert.deepEqual(state.notes, [{ text: "Start Claude in this tab first.", error: true }]);

  // pastePaths in GUI routes to the target tab (not terminal) even when another tab is active
  const bgTab = { machine: "local", view: { running: true }, term: { focus() {} } };
  ctx.pastePaths(bgTab, ["/Users/f/Library/Application Support/pinned/uploads/shot.png"], []);
  assert.equal(state.inserted.length, 1);
  assert.equal(state.inserted[0].tab, bgTab);
});

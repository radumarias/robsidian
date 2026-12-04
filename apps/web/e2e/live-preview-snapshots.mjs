// Proves P1-06b's "Visual snapshot tests pass": Live Preview inline syntax (headings, emphasis,
// links, lists, quotes, task checkboxes, rules) is drawn as the committed baseline PNGs in
// e2e/snapshots/ (e2e/snapshots-ci/ on CI) show, with the cursor away from the syntax (rendered) and on it (revealed).
// Then it checks the two interactions a picture cannot: a checkbox click flips `[ ]`/`[x]` in the
// document, and Ctrl-click on a link opens it.
//
// P1-06c adds wikilinks and embeds (scenes `links-*`). The sample vault has no core, so those
// scenes run with a stand-in `LinkHost` that a page script puts at `__robsidianTestLinkHost`: a
// fixed table of notes, a generated picture and a log of what was opened or created. The real
// core is exercised by e2e/live-preview-links.mjs.
//
// Usage: pnpm --filter web build && node e2e/live-preview-snapshots.mjs
//        UPDATE_SNAPSHOTS=1 node e2e/live-preview-snapshots.mjs   writes the baselines (with CI=1: the CI set)
// Starts `vite preview` itself unless E2E_URL is set. A failing scene leaves the actual image and
// a diff in e2e/snapshots/__failures__/ (not committed).
//
// What keeps the pictures stable: Chromium at a 1000x900 viewport and device scale factor 1, the
// light theme, DejaVu Sans and DejaVu Mono in place of the system fonts, no animation, a steady
// caret. The comparison is pixelmatch with a per-pixel threshold of 0.1 and at most 0.2% of the
// pixels different, which absorbs anti-aliasing noise but not a missing underline or checkbox.
// Baselines are rendered on Linux with DejaVu installed; regenerate them on another platform.
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import path from "node:path";
import assert from "node:assert/strict";
import { baselineDir, launchOptions, mayWriteMissing } from "./lib/snapshot-env.mjs";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
const { PNG } = require("pngjs");
const pixelmatch = (await import("pixelmatch")).default;

const PORT = 4178;
// The in-memory sample vault (`?vault=sample`): these tests need no saved vault.
const url = new URL("?vault=sample", process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`).href;
const UPDATE = process.env.UPDATE_SNAPSHOTS === "1";
const MAX_DIFF_RATIO = 0.002;
const here = path.dirname(fileURLToPath(import.meta.url));
const snapshots = path.join(here, "snapshots");
const failures = path.join(snapshots, "__failures__");
// Text is anti-aliased differently on the CI runner (same fonts, same layout, lighter glyph
// edges: 0.3-0.5% of pixels differ from the local pictures even with hinting off), so CI compares
// against its own baselines, taken from the runner's actual output.
const baselines = baselineDir(here);

/** `¦` marks the cursor. */
const INLINE = [
  "# Heading one",
  "## Heading two",
  "### Heading three",
  "",
  "Plain text with **bold**, *italic*, ***both***, ~~struck~~, ==highlighted== and `inline code`.",
  "",
  'A [link to the docs](https://example.com/docs "Docs"), an <https://example.com/auto> autolink, a bare https://example.com/bare URL and www.example.org.',
  "",
  "Setext heading",
  "--------------",
  "",
  "A [link with **bold** text](https://example.com/bold) ends the note.",
  "",
  "Cursor parking line.",
].join("\n");

const BLOCKS = [
  "- Bullet one with **bold**",
  "- Bullet two",
  "\t- Nested bullet",
  "\t\t- Deeper bullet",
  "",
  "1. First",
  "2. Second",
  "",
  "- [ ] Open task",
  "- [x] Done task",
  "- [-] Cancelled task",
  "- [>] Rescheduled task",
  "",
  "> A quote with *emphasis*",
  "> > A nested quote",
  "> Back on level one",
  "",
  "---",
  "",
  "Cursor parking line.",
].join("\n");

// Links and embeds. The note embeds below are drawn from the stand-in host's notes.
const LINKS = [
  "A [[Plan]] link, an alias [[Plan|the plan]], a heading [[Plan#Goals]], a block [[Plan#^b1]],",
  "this note's own [[#Local heading]], a missing [[Nowhere]] and [[Plan#Missing heading|a bad heading]].",
  "",
  "A link to a note, [Plan](Projects/Plan.md), and to nothing, [Gone](Gone.md).",
  "",
  "Inline: ![[pic.png|120x60]] a picture, ![[Plan]] a note, ![[paper.pdf]] a PDF, ![[gone.png]] nothing.",
  "",
  "## Local heading",
  "",
  "![[Plan#Goals]]",
  "",
  "![[pic.png|200]]",
  "",
  "![[paper.pdf]]",
  "",
  "![[Nowhere]]",
  "",
  "![[Looping]]",
  "",
  "Cursor parking line.",
].join("\n");

/** Place the cursor: before the first occurrence of `at` plus `offset`, or at the end (`null`). */
const scenes = [
  { name: "inline-cursor-off", doc: INLINE, at: null },
  { name: "inline-cursor-in-bold", doc: INLINE, at: "bold**,", offset: 2 },
  { name: "inline-cursor-in-link", doc: INLINE, at: "to the docs", offset: 4 },
  { name: "inline-cursor-on-heading", doc: INLINE, at: "Heading two", offset: 4 },
  { name: "inline-cursor-on-setext", doc: INLINE, at: "Setext heading", offset: 3 },
  { name: "blocks-cursor-off", doc: BLOCKS, at: null },
  { name: "blocks-cursor-off-dark", doc: BLOCKS, at: null, theme: "dark" },
  { name: "blocks-cursor-on-bullet", doc: BLOCKS, at: "Bullet two", offset: 3 },
  { name: "blocks-cursor-on-task", doc: BLOCKS, at: "Open task", offset: 2 },
  { name: "blocks-cursor-in-quote", doc: BLOCKS, at: "A quote with", offset: 4 },
  { name: "blocks-cursor-on-rule", doc: BLOCKS, at: "---", offset: 1 },
  { name: "links-cursor-off", doc: LINKS, at: null, links: true },
  { name: "links-cursor-off-dark", doc: LINKS, at: null, links: true, theme: "dark" },
  { name: "links-cursor-in-wikilink", doc: LINKS, at: "Plan#Goals]],", offset: 8, links: true },
  { name: "links-cursor-on-embed", doc: LINKS, at: "![[Plan#Goals]]", offset: 4, links: true },
];

let server;
if (!process.env.E2E_URL) {
  server = spawn("pnpm", ["exec", "vite", "preview", "--port", String(PORT), "--strictPort", "--host", "127.0.0.1", "--bypass-lock"], {
    stdio: "ignore",
    detached: true,
  });
  let up = false;
  for (let i = 0; i < 50 && !up; i++) {
    try {
      up = (await fetch(url)).ok;
    } catch {
      await new Promise((r) => setTimeout(r, 200));
    }
  }
  assert.ok(up, "vite preview did not start; run `pnpm --filter web build` first");
}

rmSync(failures, { recursive: true, force: true });
mkdirSync(baselines, { recursive: true });

const browser = await chromium.launch(launchOptions);
let failed = 0;
try {
  const ctx = await browser.newContext({ viewport: { width: 1000, height: 1400 }, deviceScaleFactor: 1, colorScheme: "light", reducedMotion: "reduce" });
  const page = await ctx.newPage();
  const problems = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  await page.addInitScript(() => {
    // Records what a Ctrl-click on a link opens, instead of opening a window.
    window.__opened = [];
    window.open = (...args) => {
      window.__opened.push(args[0]);
      return null;
    };

    // A stand-in for the vault the editor's links talk to (src/editor/links/host.ts).
    const FILES = {
      plan: { id: 1, path: "Projects/Plan.md", text: "---\naliases: [Roadmap]\n---\n# Plan\n\nShip **links** this week.\n\n## Goals\n\n- [ ] snapshots\n- [x] autocomplete\n\n## Later\n\nMore. ^b1\n", headings: ["Plan", "Goals", "Later"] },
      looping: { id: 2, path: "Looping.md", text: "# Loop\n\nI embed myself:\n\n![[Looping]]\n", headings: ["Loop"] },
      home: { id: 3, path: "Home.md", text: "", headings: ["Local heading"] },
      "pic.png": { id: 4, path: "Media/pic.png", text: null },
      "paper.pdf": { id: 5, path: "Media/paper.pdf", text: null },
    };
    window.__linkCalls = { open: [], create: [], resolve: 0 };
    window.__robsidianTestLinkHost = {
      async resolve(_from, targets) {
        window.__linkCalls.resolve++;
        return targets.map((t) => {
          const key = t.path.toLowerCase().replace(/\.md$/, "").replace(/^.*\//, "");
          const file = t.path === "" ? FILES.home : FILES[key] ?? FILES[t.path.toLowerCase()];
          if (!file) return { resolution: { state: "unresolved" }, range: null };
          let fragment = "none";
          let range = null;
          if (t.heading) {
            const found = file.headings?.includes(t.heading);
            fragment = found ? "heading" : "missingHeading";
            if (found && file.text) {
              const at = file.text.indexOf(`## ${t.heading}`);
              const end = file.text.indexOf("\n## ", at + 1);
              range = { start: at, end: end < 0 ? file.text.length : end, line: 1 };
            }
          } else if (t.block) fragment = "block";
          return { resolution: { state: "resolved", id: file.id, path: file.path, fragment }, range };
        });
      },
      async suggest() {
        return [];
      },
      async readText(id) {
        return Object.values(FILES).find((f) => f.id === id)?.text ?? "";
      },
      async readBytes() {
        // A fixed picture: three colour bands.
        const canvas = document.createElement("canvas");
        canvas.width = 240;
        canvas.height = 120;
        const g = canvas.getContext("2d");
        ["#d9534f", "#f0ad4e", "#5cb85c"].forEach((c, i) => {
          g.fillStyle = c;
          g.fillRect(i * 80, 0, 80, 120);
        });
        const blob = await new Promise((r) => canvas.toBlob(r, "image/png"));
        return new Uint8Array(await blob.arrayBuffer());
      },
      async query() {
        return { type: "hits", hits: [], truncated: false };
      },
      open(path, options) {
        window.__linkCalls.open.push([path, options?.heading ?? null, options?.block ?? null]);
      },
      async create(path) {
        window.__linkCalls.create.push(path);
        return path;
      },
      subscribe() {
        return () => {};
      },
    };
  });
  await page.goto(url);
  await page.getByRole("button", { name: "Files", exact: true }).click();
  await page.locator('[role="treeitem"][data-path="Welcome.md"]').click();
  await page.locator(".cm-content").waitFor();
  await page.addStyleTag({
    content: `
      :root { --font-ui: "DejaVu Sans", sans-serif !important; --font-mono: "DejaVu Sans Mono", monospace !important; }
      *, *::before, *::after { animation: none !important; transition: none !important; }
      .cm-cursorLayer { animation: none !important; }
      .cm-placeholder { display: none !important; }
    `,
  });

  // The editor's view, through `cmTile` (see e2e/editor.mjs).
  const setNote = async (doc, at, offset, theme) => {
    await page.evaluate(
      ([doc, at, offset, theme]) => {
        document.documentElement.dataset.theme = theme;
        const view = document.querySelector(".cm-content").cmTile.root.view;
        const anchor = at === null ? doc.length : doc.indexOf(at) + offset;
        if (anchor < 0) throw new Error(`no ${at} in the note`);
        view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: doc }, selection: { anchor } });
        view.focus();
        view.scrollDOM.scrollTop = 0;
      },
      [doc, at, offset ?? 0, theme ?? "light"],
    );
    await page.evaluate(() => document.fonts.ready);
    await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  };

  /** Links and embeds: wait for the core's answers, the pictures and the embedded notes. */
  const settleLinks = async () => {
    await page.waitForFunction(
      () => {
        if (document.querySelector(".cm-lp-embed-pending")) return false;
        for (const img of document.querySelectorAll("img.cm-lp-image")) if (!img.complete || img.naturalWidth === 0) return false;
        const notes = document.querySelectorAll(".cm-lp-embed-note");
        for (const n of notes) if (!n.querySelector(".cm-lp-embed-body .cm-content")) return false;
        return notes.length > 0 && document.querySelector(".cm-lp-embed-image") !== null;
      },
      null,
      { timeout: 10000 },
    );
    await page.evaluate(() => document.fonts.ready);
    await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  };

  /** The note's own box: from the top of the content to the bottom of the last line. */
  const noteBox = () =>
    page.evaluate(() => {
      const content = document.querySelector(".cm-content").getBoundingClientRect();
      const lines = document.querySelectorAll(".cm-content .cm-line");
      const last = lines[lines.length - 1].getBoundingClientRect();
      return { x: Math.floor(content.left), y: Math.floor(content.top), width: Math.ceil(content.width), height: Math.ceil(last.bottom - content.top) + 8 };
    });

  // SNAPSHOT_FILTER=links- limits the scenes (and `UPDATE_SNAPSHOTS=1` rewriting) to the names it is part of.
  for (const scene of scenes.filter((s) => s.name.includes(process.env.SNAPSHOT_FILTER ?? ""))) {
    await setNote(scene.doc, scene.at, scene.offset, scene.theme);
    if (scene.links) await settleLinks();
    const actual = await page.screenshot({ clip: await noteBox() });
    const file = path.join(baselines, `${scene.name}.png`);
    if (UPDATE || mayWriteMissing(file, actual)) {
      if (!UPDATE) {
        console.log(`FAIL ${scene.name}: no baseline; run with UPDATE_SNAPSHOTS=1 to write it`);
        failed++;
        continue;
      }
      writeFileSync(file, actual);
      console.log(`wrote ${path.relative(process.cwd(), file)}`);
      continue;
    }
    const want = PNG.sync.read(readFileSync(file));
    const got = PNG.sync.read(actual);
    let diffPixels = Infinity;
    const diff = new PNG({ width: got.width, height: got.height });
    if (want.width === got.width && want.height === got.height) diffPixels = pixelmatch(want.data, got.data, diff.data, got.width, got.height, { threshold: 0.1 });
    const ratio = diffPixels / (got.width * got.height);
    if (ratio > MAX_DIFF_RATIO) {
      failed++;
      mkdirSync(failures, { recursive: true });
      writeFileSync(path.join(failures, `${scene.name}.actual.png`), actual);
      if (diffPixels !== Infinity) writeFileSync(path.join(failures, `${scene.name}.diff.png`), PNG.sync.write(diff));
      const why = diffPixels === Infinity ? `size ${got.width}x${got.height}, baseline ${want.width}x${want.height}` : `${diffPixels} pixels differ (${(ratio * 100).toFixed(2)}%)`;
      console.log(`FAIL ${scene.name}: ${why}; see e2e/snapshots/__failures__/`);
    } else {
      console.log(`ok   ${scene.name} (${diffPixels} pixels differ)`);
    }
  }

  // ---- Interactions ----------------------------------------------------------------------
  const text = () => page.evaluate(() => document.querySelector(".cm-content").cmTile.root.view.state.doc.toString());
  const cursor = () => page.evaluate(() => document.querySelector(".cm-content").cmTile.root.view.state.selection.main.head);
  const doc = "- [ ] Open\n- [x] Done\n\n[docs](https://example.com/docs) and https://example.com/bare\n\nend";
  await setNote(doc, null, 0, "light");
  const before = await cursor();
  const boxes = page.locator(".cm-lp-checkbox");
  assert.equal(await boxes.count(), 2, "two checkboxes are drawn");
  await boxes.nth(0).click();
  assert.equal(await text(), doc.replace("- [ ] Open", "- [x] Open"), "a click checks the task");
  await boxes.nth(1).click();
  assert.equal(await text(), doc.replace("- [ ] Open", "- [x] Open").replace("- [x] Done", "- [ ] Done"), "a click unchecks the task");
  assert.equal(await cursor(), before, "clicking a checkbox leaves the cursor where it was");
  assert.equal(await page.locator(".cm-lp-checkbox.cm-lp-checked").count(), 1, "the checkbox state is drawn");

  await page.locator(".cm-lp-link", { hasText: "docs" }).click();
  assert.deepEqual(await page.evaluate(() => window.__opened), [], "a plain click on a link does not open it");
  await page.locator(".cm-lp-link", { hasText: "docs" }).first().click({ modifiers: ["Control"] });
  await page.locator(".cm-lp-link", { hasText: "https://example.com/bare" }).click({ modifiers: ["Control"] });
  assert.deepEqual(await page.evaluate(() => window.__opened), ["https://example.com/docs", "https://example.com/bare"], "Ctrl-click opens links");

  // ---- Links: Ctrl-click follows, a plain click only edits ---------------------------------
  const linkDoc = "See [[Plan#Goals]] and [[Plan|the plan]] and [[Brand new]] and [md](Projects/Plan.md#Later) and ![[pic.png]] done.\n\nend";
  await setNote(linkDoc, null, 0, "light");
  await page.waitForFunction(() => document.querySelectorAll(".cm-lp-unresolved").length === 1);
  const calls = () => page.evaluate(() => JSON.parse(JSON.stringify(window.__linkCalls)));
  await page.locator(".cm-lp-wikilink", { hasText: "Plan > Goals" }).click();
  assert.deepEqual((await calls()).open, [], "a plain click on a wikilink opens nothing");
  assert.ok((await cursor()) <= linkDoc.indexOf("]]") + 2, "the cursor went into the link");
  await setNote(linkDoc, null, 0, "light");
  await page.locator(".cm-lp-wikilink", { hasText: "Plan > Goals" }).click({ modifiers: ["Control"] });
  await page.locator(".cm-lp-wikilink", { hasText: "the plan" }).click({ modifiers: ["Control"] });
  await page.locator(".cm-lp-wikilink", { hasText: "Brand new" }).click({ modifiers: ["Control"] });
  await page.locator(".cm-lp-link", { hasText: "md" }).click({ modifiers: ["Control"] });
  await page.waitForFunction(() => window.__linkCalls.create.length === 1);
  assert.deepEqual(
    await calls().then((c) => ({ open: c.open, create: c.create })),
    {
      open: [
        ["Projects/Plan.md", "Goals", null],
        ["Projects/Plan.md", null, null],
        ["Projects/Plan.md", "Later", null],
      ],
      create: ["Brand new.md"],
    },
    "Ctrl-click opens a note, with its heading, and makes one that is not there",
  );

  assert.deepEqual(problems, [], "no page errors");
  console.log(failed ? `${failed} snapshot(s) failed` : "visual snapshot tests pass");
} finally {
  await browser.close();
  if (server) process.kill(-server.pid);
}
process.exit(failed ? 1 : 0);

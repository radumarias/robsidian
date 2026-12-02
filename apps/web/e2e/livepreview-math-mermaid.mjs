// Proves P1-06e's "Snapshot tests pass for inline and block math and three diagram types":
// loads a note into the editor, waits for KaTeX and Pele to render, and compares a screenshot
// of the editor with the committed baseline in e2e/snapshots/ (Chromium, deviceScaleFactor 1).
// Also checks that the cursor reveals the source and that a bad formula or diagram does not
// throw.
//
// Usage: pnpm --filter web build && node e2e/livepreview-math-mermaid.mjs
//   E2E_UPDATE=1 writes the baselines instead of comparing. A mismatch writes the actual image and a diff
//   to snapshots/__failures__/ (not committed). Starts `vite preview` itself unless E2E_URL is set.
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
import { baselineDir, launchOptions } from "./lib/snapshot-env.mjs";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
const { PNG } = require("pngjs");
const pixelmatch = (await import("pixelmatch")).default;
// Compared with pixelmatch, not byte for byte: PNG encoders and anti-aliasing differ between
// machines (a CI runner is not this one) while the pictures are the same. At most 0.2% of the
// pixels may differ, as in live-preview-snapshots.mjs.
const MAX_DIFF_RATIO = 0.002;
const PORT = 4178;
// The in-memory sample vault (`?vault=sample`): these tests need no saved vault.
const url = new URL("?vault=sample", process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`).href;
const update = !!process.env.E2E_UPDATE;
const snapshots = join(dirname(fileURLToPath(import.meta.url)), "snapshots");
const dir = baselineDir(dirname(fileURLToPath(import.meta.url)));

const cases = {
  math: [
    "Inline math $E = mc^2$ sits in a sentence, so does $$\\alpha + \\beta$$ and $\\frac{a}{b}$.",
    "",
    "Money is not math: it costs $5 and $10, and \\$x\\$ is escaped.",
    "",
    "$$",
    "\\int_0^1 x^2\\,dx = \\frac{1}{3}",
    "$$",
    "",
    "$$ \\sum_{k=1}^{n} k = \\frac{n(n+1)}{2} $$",
    "",
    "A broken one: $\\frac{1$ stays inline.",
    "",
    "End.",
  ],
  flowchart: ["Before", "", "```mermaid", "flowchart TD", "  A[Start] --> B{Ready?}", "  B -->|yes| C[Ship it]", "  B -->|no| D[Fix] --> A", "```", "", "After"],
  sequence: [
    "```mermaid",
    "sequenceDiagram",
    "  participant A as Alice",
    "  participant B as Bob",
    "  A->>B: Hello Bob",
    "  B-->>A: Hi Alice",
    "  Note over A,B: A short chat",
    "```",
    "",
    "After",
  ],
  class: [
    "```mermaid",
    "classDiagram",
    "  class Animal {",
    "    +String name",
    "    +eat()",
    "  }",
    "  class Dog",
    "  Animal <|-- Dog",
    "```",
    "",
    "After",
  ],
  state: ["```mermaid", "stateDiagram-v2", "  [*] --> Idle", "  Idle --> Busy: start", "  Busy --> Idle: done", "  Busy --> [*]", "```", "", "After"],
};

let server;
if (!process.env.E2E_URL) {
  server = spawn("pnpm", ["exec", "vite", "preview", "--port", String(PORT), "--strictPort", "--host", "127.0.0.1"], { stdio: "ignore", detached: true });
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

const browser = await chromium.launch(launchOptions);
let failed = 0;
try {
  const ctx = await browser.newContext({ viewport: { width: 900, height: 700 }, deviceScaleFactor: 1, colorScheme: "light" });
  const page = await ctx.newPage();
  const problems = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  await page.goto(url);
  await page.getByRole("button", { name: "Files", exact: true }).click();
  await page.locator('[role="treeitem"][data-path="Welcome.md"]').click();
  await page.locator(".cm-content").waitFor();

  const load = (text) =>
    page.evaluate((t) => {
      const view = document.querySelector(".cm-content").cmTile.root.view;
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: t }, selection: { anchor: t.length } });
      view.contentDOM.blur();
    }, text);
  const settle = async () => {
    await page.waitForFunction(() => !document.querySelector(".cm-lp-math-pending, .cm-lp-mermaid-pending"), null, { timeout: 15000 });
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(300);
  };

  for (const [name, lines] of Object.entries(cases)) {
    await load(lines.join("\n"));
    await settle();
    if (name === "math") {
      assert.equal(await page.locator(".cm-lp-math-inline .katex").count(), 3, "three formulas render inline");
      assert.equal(await page.locator(".cm-lp-math-block .katex-display").count(), 2, "two block formulas");
      assert.equal(await page.locator(".cm-lp-math-inline .katex-error").count(), 1, "the broken formula shows KaTeX's error");
      assert.match(await page.locator(".cm-content").innerText(), /\$5 and \$10/, "currency stays text");
    } else {
      assert.equal(await page.locator(".cm-lp-mermaid svg").count(), 1, `${name}: one diagram svg`);
      assert.equal(await page.locator(".cm-lp-mermaid-error").count(), 0, `${name}: no diagram error`);
    }
    const png = await page.locator(".cm-editor").screenshot({ animations: "disabled" });
    const file = join(dir, `livepreview-${name}.png`);
    if (update || !existsSync(file)) {
      writeFileSync(file, png);
      console.log(`wrote ${file}`);
      console.log(`TMPPNG ${file.split("/").pop()} ${png.toString("base64")} ENDPNG`);
    } else {
      const want = PNG.sync.read(readFileSync(file));
      const got = PNG.sync.read(png);
      const same = want.width === got.width && want.height === got.height;
      const diff = new PNG({ width: got.width, height: got.height });
      const differing = same ? pixelmatch(want.data, got.data, diff.data, got.width, got.height, { threshold: 0.1 }) : Infinity;
      if (differing / (got.width * got.height) > MAX_DIFF_RATIO) {
        mkdirSync(join(snapshots, "__failures__"), { recursive: true });
        writeFileSync(join(snapshots, "__failures__", `livepreview-${name}.actual.png`), png);
        if (same) writeFileSync(join(snapshots, "__failures__", `livepreview-${name}.diff.png`), PNG.sync.write(diff));
        console.error(`FAIL snapshot ${name}: differs from the baseline (${same ? `${differing} pixels` : "size"}; see snapshots/__failures__/)`);
        failed++;
      } else console.log(`ok snapshot ${name} (${differing} pixels differ)`);
    }
  }

  // The cursor reveals the source of a rendered block, and leaving shows the render again.
  await load(cases.flowchart.join("\n"));
  await settle();
  await page.evaluate(() => {
    const view = document.querySelector(".cm-content").cmTile.root.view;
    view.dispatch({ selection: { anchor: view.state.doc.line(4).from } });
  });
  assert.equal(await page.locator(".cm-lp-mermaid").count(), 0, "cursor in the fence shows the source");
  await load("```mermaid\nflowchart LR\n  A -->\n```\n\n$$\n\\frac{1\n$$\n\nend");
  await settle();
  assert.equal(await page.locator(".cm-lp-mermaid-error").count(), 1, "a diagram that does not parse shows an error and its source");

  // Script in a diagram's text stays text.
  await load('```mermaid\nflowchart LR\n  A["<img src=x onerror=window.__xss=1>"] --> B\n```\n\nend');
  await settle();
  assert.equal(await page.evaluate(() => window.__xss), undefined, "no script ran");
  assert.equal(await page.locator(".cm-lp-mermaid img, .cm-lp-mermaid script").count(), 0);

  assert.deepEqual(problems, [], "no page errors");
} finally {
  await browser.close();
  if (server) try { process.kill(-server.pid); } catch { /* already gone */ }
}
if (failed) process.exit(1);
console.log("livepreview math + mermaid e2e passed");

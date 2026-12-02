// Checks P1-06d: Live Preview code blocks (highlighting, hidden fences, copy button) and
// callouts, as screenshots against the baselines in e2e/snapshots/ (viewport 1280x800 CSS
// pixels at deviceScaleFactor 1, light and dark), plus a few DOM assertions.
// Usage: pnpm --filter web build && node e2e/live-preview-blocks.mjs
//        UPDATE_SNAPSHOTS=1 node e2e/live-preview-blocks.mjs   rewrites the baselines.
// Tolerance: a pixel differs when a channel is off by more than 24; the check fails when more
// than 0.5% of the pixels differ. Starts `vite preview` itself unless E2E_URL is set.
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
import { baselineDir, launchOptions } from "./lib/snapshot-env.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4178;
// The in-memory sample vault (`?vault=sample`): these tests need no saved vault.
const url = new URL("?vault=sample", process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`).href;
const snapshots = join(dirname(fileURLToPath(import.meta.url)), "snapshots");
const dir = baselineDir(dirname(fileURLToPath(import.meta.url)));
const update = process.env.UPDATE_SNAPSHOTS === "1";
const MAX_FRACTION = 0.005;
const CHANNEL_TOLERANCE = 24;

const NOTE = [
  "# Blocks",
  "",
  "Text before the code.",
  "",
  "```ts",
  "interface User { id: number; name: string }",
  "// a comment",
  "export function greet(u: User): string {",
  '  return `Hello, ${u.name}` + "!";',
  "}",
  "```",
  "",
  "```python",
  "def fib(n):",
  "    return n if n < 2 else fib(n - 1) + fib(n - 2)",
  "```",
  "",
  "> [!note] A note",
  "> Body text of the note.",
  "",
  "> [!tip]+ Open tip",
  "> Foldable and open.",
  "",
  "> [!warning]- Closed warning",
  "> Hidden until opened.",
  "",
  "> [!bug]",
  "> No title given.",
  "",
  "> [!faq] Aliases work",
  "> `faq` looks like a question.",
  "",
  "> [!danger] Danger",
  "> Red.",
  "",
  "> [!example] Example",
  "> Purple.",
  "",
  "End.",
].join("\n");

let server;
if (!process.env.E2E_URL) {
  server = spawn("pnpm", ["exec", "vite", "preview", "--port", String(PORT), "--strictPort", "--host", "127.0.0.1", "--bypass-lock"], { stdio: "ignore", detached: true });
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
const failures = [];
try {
  mkdirSync(dir, { recursive: true });
  for (const scheme of ["light", "dark"]) {
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 1500 }, deviceScaleFactor: 1, colorScheme: scheme });
    await ctx.grantPermissions(["clipboard-read", "clipboard-write"], { origin: new URL(url).origin });
    const page = await ctx.newPage();
    const problems = [];
    page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
    page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
    await page.goto(url);
    await page.getByRole("button", { name: "Files", exact: true }).click();
    await page.locator('[role="treeitem"][data-path="Welcome.md"]').click();
    await page.locator(".cm-content").waitFor();
    const run = (fn, arg) =>
      page.evaluate(
        ([src, a]) => {
          const view = document.querySelector(".cm-content").cmTile.root.view;
          return new Function("view", "arg", `return (${src})(view, arg)`)(view, a);
        },
        [fn.toString(), arg],
      );
    await run((view, text) => view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text }, selection: { anchor: 0 } }), NOTE);
    await page.waitForLoadState("networkidle");
    await page.waitForTimeout(600); // lazy language packs
    // Freeze the caret and animations so the screenshot is stable.
    await page.addStyleTag({ content: "*{caret-color:transparent!important;transition:none!important}" });
    const el = page.locator(".cm-content");
    const shoot = async (name) => {
      const png = await el.screenshot({ animations: "disabled" });
      const file = join(dir, `live-preview-blocks-${name}-${scheme}.png`);
      if (update || !existsSync(file)) {
        writeFileSync(file, png);
        console.log(`wrote ${file}`);
        console.log(`TMPPNG ${file.split("/").pop()} ${png.toString("base64")} ENDPNG`);
        return;
      }
      const base = readFileSync(file);
      const res = await page.evaluate(
        async ([a, b, tol]) => {
          const load = async (b64) => {
            const img = new Image();
            img.src = "data:image/png;base64," + b64;
            await img.decode();
            const c = document.createElement("canvas");
            c.width = img.width;
            c.height = img.height;
            const g = c.getContext("2d");
            g.drawImage(img, 0, 0);
            return g.getImageData(0, 0, img.width, img.height);
          };
          const x = await load(a);
          const y = await load(b);
          if (x.width !== y.width || x.height !== y.height) return { size: [x.width, x.height, y.width, y.height], fraction: 1 };
          let diff = 0;
          for (let i = 0; i < x.data.length; i += 4)
            if (Math.abs(x.data[i] - y.data[i]) > tol || Math.abs(x.data[i + 1] - y.data[i + 1]) > tol || Math.abs(x.data[i + 2] - y.data[i + 2]) > tol) diff++;
          return { fraction: diff / (x.width * x.height) };
        },
        [png.toString("base64"), base.toString("base64"), CHANNEL_TOLERANCE],
      );
      if (res.fraction > MAX_FRACTION) {
        mkdirSync(join(snapshots, "__failures__"), { recursive: true });
        writeFileSync(join(snapshots, "__failures__", `live-preview-blocks-${name}-${scheme}.actual.png`), png);
        failures.push(`${name} (${scheme}): ${(res.fraction * 100).toFixed(2)}% of pixels differ${res.size ? ` (size ${res.size})` : ""}`);
      } else console.log(`ok ${name} (${scheme}) ${(res.fraction * 100).toFixed(3)}%`);
    };

    await shoot("outside");
    // DOM facts, once.
    if (scheme === "light") {
      assert.equal(await page.locator(".cm-lp-code-copy").count(), 2, "a copy button per code block");
      assert.ok((await page.locator(".cm-lp-code .cm-line, .cm-line.cm-lp-code span[class]").count()) > 0);
      assert.ok(await page.evaluate(() => [...document.querySelectorAll(".cm-lp-code span")].some((s) => getComputedStyle(s).color !== getComputedStyle(document.querySelector(".cm-lp-code")).color)), "code is highlighted");
      assert.equal(await page.locator(".cm-lp-callout-title").count(), 7, "seven callout titles");
      // Copy button copies the code.
      await page.locator(".cm-lp-code-copy").first().click();
      const clip = await page.evaluate(() => navigator.clipboard.readText());
      assert.ok(clip.startsWith("interface User") && clip.endsWith("}") && !clip.includes("```"), "copied the code only");
      // Clicking a fold chevron flips the marker in the document.
      await page.locator(".cm-lp-callout-fold").first().click();
      assert.ok((await run((v) => v.state.doc.toString())).includes("> [!tip]- Open tip"), "fold click rewrote + to -");
      await page.locator(".cm-lp-callout-fold").first().click();
      assert.ok((await run((v) => v.state.doc.toString())).includes("> [!tip]+ Open tip"));
    }
    // Cursor inside the first code block and inside the folded callout: raw syntax shows.
    await run((view) => {
      const t = view.state.doc.toString();
      view.dispatch({ selection: { anchor: t.indexOf("// a comment") } });
    });
    await shoot("code-revealed");
    await run((view) => {
      const t = view.state.doc.toString();
      view.dispatch({ selection: { anchor: t.indexOf("Hidden until") } });
    });
    await shoot("callout-revealed");
    assert.deepEqual(problems, [], "no page errors");
    await ctx.close();
  }
  assert.deepEqual(failures, [], "snapshots match");
  console.log("PASS Live Preview code blocks and callouts match their snapshots");
} finally {
  await browser.close();
  if (server?.pid) {
    try {
      process.kill(-server.pid);
    } catch {
      /* gone */
    }
  }
}

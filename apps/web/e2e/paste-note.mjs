// Proves "The shell shows parsed metadata for a pasted note".
// Usage: pnpm --filter web e2e   (builds first)   or   pnpm --filter web build && node e2e/paste-note.mjs
// Starts `vite preview` itself unless E2E_URL is set. Set E2E_SHOT=/path.png for a screenshot.
// Needs the `playwright` package resolvable and a Chromium that Playwright can find.
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4174;
// The in-memory sample vault (`?vault=sample`): these tests need no saved vault.
const url = new URL("?vault=sample", process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`).href;
const shot = process.env.E2E_SHOT;
const note = readFileSync(new URL("../../../fixtures/vaults/sample/Welcome.md", import.meta.url), "utf8");

let server;
if (!process.env.E2E_URL) {
  // Its own process group, so the whole `pnpm exec vite` tree can be stopped.
  server = spawn("pnpm", ["exec", "vite", "preview", "--port", String(PORT), "--strictPort", "--host", "127.0.0.1"], {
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

const browser = await chromium.launch();
try {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 2, colorScheme: "light" });
  const page = await ctx.newPage();
  const problems = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  await page.goto(url);

  // Open the view from its sidebar panel.
  await page.getByRole("button", { name: "Paste a note", exact: true }).click();
  await page.getByRole("button", { name: "Open Paste a note" }).click();
  await page.getByRole("tab", { name: "Paste a note" }).waitFor();

  // The worker loads the Wasm core and answers hello.
  const status = page.getByTestId("core-status");
  await page.waitForFunction(() => document.querySelector('[data-testid="core-status"]')?.getAttribute("data-state") === "ready");
  const statusText = await status.textContent();
  assert.match(statusText, /Core ready · v\d+\.\d+\.\d+ · protocol 1/);

  // Paste a note from the sample vault.
  await page.getByLabel("Markdown").fill(note);
  const section = (id) => page.getByTestId(`meta-${id}`);
  await section("tags").waitFor();

  const tags = await section("tags").locator(".chip").allTextContents();
  assert.deepEqual(tags, ["#meta", "#index"], "frontmatter and inline tags, each once");

  const links = await section("links").locator("li code").allTextContents();
  for (const target of ["Projects/Robsidian Roadmap", "Projects/Kanban Board", "Daily/2026-12-01", "Ada Lovelace", "Grace Hopper", "日本語のノート", "Ünïcode Café", "Заметки", "Tags Showcase", "Projects/Website Redesign.md"]) {
    assert.ok(links.includes(target), `link ${target} in ${JSON.stringify(links)}`);
  }
  assert.deepEqual(await section("embeds").locator("li code").allTextContents(), ["pixel.png"]);
  assert.ok((await section("properties").textContent()).includes("Welcome to the vault"));
  assert.deepEqual(await section("aliases").locator(".chip").allTextContents(), ["Home", "Start here"]);
  assert.ok((await section("headings").textContent()).includes("Where to go next"));
  assert.match(await section("callouts").textContent(), /tip\s*Tags/);

  // Ranges cross as UTF-16 code units: slicing the pasted string with a span gives the link,
  // after non-ASCII text (this note) and after an emoji, a surrogate pair (below).
  const where = await section("links").locator("li", { hasText: "Ünïcode Café" }).locator(".meta-where").getAttribute("title");
  const [, start, end] = /UTF-16 units (\d+) to (\d+)/.exec(where);
  assert.equal(note.slice(Number(start), Number(end)), "[[Ünïcode Café]]");
  const pageText = await page.getByLabel("Markdown").inputValue();
  assert.equal(pageText, note);

  await page.getByLabel("Markdown").fill("😀😀 [[After emoji]] ✓ #t\n");
  const emoji = page.getByTestId("meta-links").locator("li", { hasText: "After emoji" });
  await emoji.waitFor();
  const [, es, ee] = /UTF-16 units (\d+) to (\d+)/.exec(await emoji.locator(".meta-where").getAttribute("title"));
  assert.equal("😀😀 [[After emoji]] ✓ #t\n".slice(Number(es), Number(ee)), "[[After emoji]]");

  // Changing the text updates the result (debounced).
  await page.getByLabel("Markdown").fill("# Only a heading #solo\n");
  await page.waitForFunction(() => document.querySelector('[data-testid="meta-tags"]')?.textContent?.includes("#solo"));
  assert.equal(await page.getByTestId("meta-links").count(), 0);

  await page.getByLabel("Markdown").fill(note);
  await section("links").waitFor();
  await page.getByLabel("Markdown").evaluate((el) => (el.scrollTop = 0));
  if (shot) await page.screenshot({ path: shot });

  assert.deepEqual(problems, [], "no page errors");
  console.log("PASS the shell shows parsed metadata for a pasted note");
  console.log(statusText);
  console.log(JSON.stringify({ tags, links: links.length }));
} finally {
  await browser.close();
  if (server?.pid) {
    try {
      process.kill(-server.pid);
    } catch {
      /* already gone */
    }
  }
}

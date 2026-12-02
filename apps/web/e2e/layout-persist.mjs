// Proves "Layout state survives a reload". Usage: pnpm --filter web build && pnpm --filter web e2e
// Starts `vite preview` itself unless E2E_URL is set. Needs the `playwright` package resolvable.
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { openFromTree } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4173;
// The in-memory sample vault (`?vault=sample`): these tests need no saved vault.
const url = new URL("?vault=sample", process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`).href;
const shot = process.env.E2E_SHOT;

let server;
if (!process.env.E2E_URL) {
  server = spawn("pnpm", ["exec", "vite", "preview", "--port", String(PORT), "--strictPort", "--host", "127.0.0.1"], {
    stdio: "ignore",
  });
  for (let i = 0; i < 50; i++) {
    try {
      if ((await fetch(url)).ok) break;
    } catch {
      await new Promise((r) => setTimeout(r, 200));
    }
  }
}

const browser = await chromium.launch();
try {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 2, colorScheme: "light" });
  const page = await ctx.newPage();
  await page.goto(url);

  const snapshot = () =>
    page.evaluate(() => {
      const w = (sel) => [...document.querySelectorAll(sel)].map((e) => Math.round(e.getBoundingClientRect().width));
      return {
        theme: document.documentElement.getAttribute("data-theme"),
        tabs: [...document.querySelectorAll("[data-pane-id]")].map((p) => ({
          pane: p.getAttribute("data-pane-id"),
          tabs: [...p.querySelectorAll('[role="tab"]')].map((t) => t.textContent),
          active: p.querySelector('[role="tab"][aria-selected="true"]')?.textContent ?? null,
        })),
        paneWidths: w("[data-pane-id]"),
        leftSidebar: w('aside[aria-label="Left sidebar"]'),
        rightSidebar: w('aside[aria-label="Right sidebar"]'),
        activePanel: document.querySelector('aside[aria-label="Left sidebar"] h2')?.textContent ?? null,
      };
    });

  // Open tabs from the file tree.
  for (const name of ["Welcome.md", "Ideas.md", "Projects/Robsidian.md"]) await openFromTree(page, name);
  // Split right, open another note in the new pane.
  await page.getByRole("button", { name: "Split right" }).first().click();
  await openFromTree(page, "Daily/2026-12-02.md");
  // Split the new pane down.
  await page.getByRole("button", { name: "Split down" }).last().click();
  await page.getByRole("tab", { name: "Welcome" }).click();
  // Resize the pane divider by dragging, and the left sidebar by keyboard.
  const sep = page.getByRole("separator", { name: "Resize panes" }).first();
  const box = await sep.boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + 200);
  await page.mouse.down();
  await page.mouse.move(box.x - 150, box.y + 200, { steps: 8 });
  await page.mouse.up();
  const sidebarSep = page.getByRole("separator", { name: "Resize left sidebar" });
  await sidebarSep.focus();
  for (let i = 0; i < 4; i++) await page.keyboard.press("ArrowRight");
  // Right sidebar open, left panel switched to Search, theme to dark.
  await page.getByRole("button", { name: "Show right sidebar" }).click();
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await page.getByTestId("theme-toggle").click(); // system -> light
  await page.getByTestId("theme-toggle").click(); // light -> dark

  await page.waitForTimeout(400); // debounce
  const before = await snapshot();
  assert.equal(before.theme, "dark");
  assert.equal(before.tabs.length, 3, "three panes");
  assert.ok(before.leftSidebar[0] > 260, "left sidebar widened");
  assert.ok(before.rightSidebar.length === 1, "right sidebar open");
  assert.equal(before.activePanel, "Search");
  assert.notEqual(before.paneWidths[0], before.paneWidths[1] * 1, "panes resized unequally");

  if (shot) await page.screenshot({ path: shot });

  await page.reload();
  await page.waitForSelector("[data-pane-id]");
  const after = await snapshot();
  assert.deepEqual(after, before);
  assert.equal(await page.evaluate(() => getComputedStyle(document.body).backgroundColor), "rgb(30, 30, 30)");

  // A fresh context has no state: default layout, system theme.
  const fresh = await (await browser.newContext()).newPage();
  await fresh.goto(url);
  assert.equal(await fresh.evaluate(() => document.documentElement.getAttribute("data-theme")), null);
  console.log("PASS layout state survives a reload");
  console.log(JSON.stringify(after));
} finally {
  await browser.close();
  server?.kill();
}

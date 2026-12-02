// Proves "Every command is reachable from the palette" in the real app, and the quick switcher:
// open the palette with Ctrl-p, run commands, reopen with the recent command first; Ctrl-o opens
// a note by fuzzy name, and Shift-Enter creates one.
// Usage: pnpm --filter web build && node e2e/command-palette.mjs   (starts `vite preview` unless E2E_URL is set)
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import assert from "node:assert/strict";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4177;
// The in-memory sample vault (`?vault=sample`): these tests need no saved vault.
const url = new URL("?vault=sample", process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`).href;

let server;
if (!process.env.E2E_URL) {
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
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "light" });
  const page = await ctx.newPage();
  const problems = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  page.on("dialog", (d) => d.accept("E2E Project"));
  await page.goto(url);
  await page.getByTestId("open-file").waitFor();

  const palette = page.getByTestId("palette");
  const input = page.getByTestId("palette-input");
  const names = () => page.locator('[data-testid="palette"] .picker-name').allTextContents();
  const runFromPalette = async (query) => {
    await page.keyboard.press("Control+p");
    await palette.waitFor();
    await input.fill(query);
    await page.keyboard.press("Enter");
    await palette.waitFor({ state: "detached" });
  };

  // Mod-p opens the palette, which lists commands with their hotkeys; Escape closes it.
  await page.keyboard.press("Control+p");
  await palette.waitFor();
  const first = await names();
  assert.ok(first.length >= 20, `the palette lists the commands: ${first.length} ${first.slice(0, 3)}`);
  const row = page.locator('[data-testid="palette"] .picker-item', { hasText: "Open quick switcher" });
  assert.match(await row.textContent(), /Ctrl\+O/);
  const open = page.locator('[data-testid="palette"] .picker-item', { hasText: "File: Open file…" });
  assert.match(await open.textContent(), /Ctrl\+Shift\+O/);
  await page.keyboard.press("Escape");
  await palette.waitFor({ state: "detached" });

  // Fuzzy match + Enter runs a command: split right makes a second pane.
  assert.equal(await page.locator(".pane").count(), 1);
  await runFromPalette("splt rgt");
  assert.equal(await page.locator(".pane").count(), 2);
  await runFromPalette("close pane");
  assert.equal(await page.locator(".pane").count(), 1);

  // Keyboard navigation: Down twice then Up once selects the second item.
  await page.keyboard.press("Control+p");
  await input.fill("sidebar");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowUp");
  const selected = await page.locator('[data-testid="palette"] [aria-selected="true"]').textContent();
  assert.equal(selected, (await names())[1] + (await page.locator('[data-testid="palette"] .picker-item').nth(1).locator("kbd").allTextContents()).join(""));
  await page.keyboard.press("Escape");

  // Theme cycle runs from the palette; the recent command comes first on the next open.
  await runFromPalette("cycle theme");
  assert.equal(await page.evaluate(() => document.documentElement.getAttribute("data-theme")), "light");
  await page.keyboard.press("Control+p");
  await palette.waitFor();
  assert.match((await names())[0], /Cycle theme/, "the command just run is listed first");
  await page.keyboard.press("Escape");

  // Toggle the left sidebar with its palette command and with its hotkey.
  const sidebar = page.getByRole("complementary", { name: /left/i });
  await sidebar.waitFor();
  await runFromPalette("toggle left sidebar");
  await sidebar.waitFor({ state: "hidden" });
  await page.keyboard.press("Control+b");
  await sidebar.waitFor();

  // Settings from the palette.
  await runFromPalette("open settings");
  await page.getByRole("heading", { name: "Settings" }).waitFor();
  await page.keyboard.press("Escape");

  // Quick switcher: Mod-o, fuzzy file name, Enter opens the note.
  await page.keyboard.press("Control+o");
  const switcher = page.getByTestId("switcher");
  await switcher.waitFor();
  await page.getByTestId("switcher-input").fill("rbsd");
  assert.match(await switcher.locator(".picker-item").first().textContent(), /Robsidian/);
  await page.keyboard.press("Enter");
  await page.getByRole("tab", { name: "Robsidian" }).waitFor();
  const editor = page.getByRole("textbox", { name: "Editing Projects/Robsidian.md" });
  await editor.waitFor();

  // Editor commands act on the note after the palette closes: type, select, bold from the palette.
  await editor.click();
  await page.keyboard.type("hello");
  await page.keyboard.press("Control+a");
  await runFromPalette("toggle bold");
  await page.waitForFunction(() => /\*\*hello\*\*/.test(document.querySelector('[data-testid="editor"]')?.textContent ?? ""));
  await page.keyboard.press("Control+e"); // source mode, to see the markers
  assert.match(await editor.innerText(), /\*\*hello\*\*/);
  // In the editor, Mod-b is bold, not the sidebar toggle.
  await sidebar.waitFor();
  await page.keyboard.press("Control+b");
  await sidebar.waitFor();
  assert.doesNotMatch(await editor.innerText(), /\*\*/, "Ctrl-b in the editor toggled bold off");

  // Shift-Enter creates a note from what was typed, when none matches.
  await page.keyboard.press("Control+o");
  await page.getByTestId("switcher-input").fill("Brand new thought");
  await page.getByTestId("switcher-create").waitFor();
  await page.keyboard.press("Shift+Enter");
  await page.getByRole("tab", { name: "Brand new thought" }).waitFor();

  // "Open file…" moved to Mod-Shift-o and still opens the file chooser.
  await page.evaluate(() => {
    delete window.showOpenFilePicker;
  });
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.press("Control+Shift+O");
  await chooser;

  // Bookmark and project commands.
  await runFromPalette("bookmark this note");
  await runFromPalette("new project");
  await runFromPalette("show the whole vault");

  assert.deepEqual(problems, [], "no console errors");
  console.log("command palette and quick switcher e2e passed");
} finally {
  await browser.close();
  if (server?.pid) {
    try {
      process.kill(-server.pid);
    } catch {
      /* already stopped */
    }
  }
}

// Proves P1-12's "Done when": the Search panel's results match the fixture's expected results.
// Loads fixtures/vaults/sample into a fresh vault, runs each query of expected-queries.json
// through the panel, and compares the files listed. Also: the shortcut, keyboard navigation,
// click-to-open with the first match selected, safe snippets, and a refresh on index change.
// Usage: pnpm build && node e2e/search-panel.mjs   (starts a vite preview unless E2E_URL is set)
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { loadFixtureVault, SAMPLE_VAULT, tapCore } from "./lib/loadFixtureVault.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4412;
const url = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;

let server;
if (!process.env.E2E_URL) {
  const { preview } = await import("vite");
  server = await preview({ preview: { port: PORT, strictPort: true, host: "127.0.0.1" } });
}

const expected = JSON.parse(await readFile(new URL("../../../fixtures/vaults/expected-queries.json", import.meta.url), "utf8")).search;
assert.ok(expected.length >= 20, "the fixture has its search queries");

const browser = await chromium.launch();
try {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "light" });
  await tapCore(ctx);
  const page = await ctx.newPage();
  const problems = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));

  await page.goto(url);
  await page.getByTestId("vault-picker").waitFor();
  await page.getByRole("button", { name: "Create vault" }).click();
  await page.getByRole("tree", { name: "Files" }).waitFor();
  const count = await loadFixtureVault(page);
  assert.ok(count > 30, `the fixture's notes were written (${count})`);

  // The shortcut shows the panel and puts the cursor in the input.
  await page.getByRole("tree", { name: "Files" }).click({ position: { x: 5, y: 5 } }).catch(() => {});
  await page.keyboard.press("Control+Shift+F");
  const input = page.getByRole("combobox", { name: "Search the vault" });
  await input.waitFor();
  await page.waitForFunction(() => document.activeElement?.getAttribute("aria-label") === "Search the vault");

  const results = page.getByRole("listbox", { name: "Search results" });
  const status = page.getByTestId("search-count");
  const paths = () => results.locator('[role="option"]').evaluateAll((els) => els.map((e) => e.dataset.path));
  /** Type a query and wait for the answer to it (the status settles; the debounce is 200 ms). */
  const run = async (q) => {
    await input.fill(q);
    await page.waitForFunction((want) => document.querySelector("#search-results")?.dataset.answered === want, q);
    return paths();
  };

  for (const row of expected) {
    const got = await run(row.query);
    assert.deepEqual([...got].sort(), row.notes, `query ${JSON.stringify(row.query)}`);
    if (row.notes.length > 0) {
      const n = row.notes.length;
      assert.equal((await status.textContent()).trim(), `${n} ${n === 1 ? "result" : "results"}`, `count for ${row.query}`);
    } else if (/[\p{L}\p{N}]/u.test(row.query)) {
      assert.equal((await status.textContent()).trim(), "No results");
    }
  }
  console.log(`search-panel: ${expected.length} fixture queries match`);

  // Snippets are rendered with <mark>, from text, never as HTML.
  await run("kanban");
  assert.ok((await results.locator("mark").count()) > 0, "matches are highlighted");
  const markText = (await results.locator("mark").allTextContents()).map((t) => t.toLowerCase());
  assert.ok(markText.every((t) => t.startsWith("kanban")), `marks hold the match: ${markText}`);

  // Keyboard: down, down, up selects the second row; Enter opens it with the match selected.
  const rows = await paths();
  await input.press("ArrowDown");
  await input.press("ArrowDown");
  await input.press("ArrowUp");
  const selectedPath = await results.locator('[aria-selected="true"]').getAttribute("data-path");
  assert.equal(selectedPath, rows[0], "down, down, up lands on the first row");
  await input.press("ArrowDown");
  const second = await results.locator('[aria-selected="true"]').getAttribute("data-path");
  assert.equal(second, rows[1]);
  await input.press("Enter");
  await page.getByRole("textbox", { name: `Editing ${second}` }).waitFor();
  const selection = async () => {
    await page.locator(".cm-editor[data-doc-sync='synced']").waitFor();
    return page.evaluate(() => getSelection()?.toString() ?? "");
  };
  await page.waitForFunction(() => /^kanban/i.test(getSelection()?.toString() ?? ""), null, { timeout: 10_000 });
  assert.match(await selection(), /^kanban/i, "the first match is selected in the editor");

  // A click opens a note too, and "search selection" takes the selected word.
  await run("grace compiler");
  await results.locator('[role="option"]').first().click();
  await page.getByRole("textbox", { name: /Editing (Inbox|People\/Grace Hopper)\.md/ }).waitFor();
  await page.waitForFunction(() => /^(grace|compiler)/i.test(getSelection()?.toString() ?? ""), null, { timeout: 10_000 });
  await page.keyboard.press("Control+p");
  await page.keyboard.type("Search for selection");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => /^(grace|compiler)/i.test(document.querySelector('[aria-label="Search the vault"]')?.value ?? ""), null, { timeout: 5000 });

  // The panel re-runs on index changes: a new note shows up without typing.
  await run("zebracrossing");
  assert.deepEqual(await paths(), []);
  await loadFixtureVault(page, { notes: [{ path: "Notes/Zebra.md", text: "A zebracrossing note.\n" }] });
  await page.waitForFunction(() => document.querySelector('[role="option"][data-path="Notes/Zebra.md"]'), null, { timeout: 10_000 });
  assert.deepEqual(await paths(), ["Notes/Zebra.md"]);

  // Note text that looks like HTML stays text.
  await loadFixtureVault(page, { notes: [{ path: "Notes/Markup.md", text: "payload <img src=x onerror=window.__xss=1> payload\n" }] });
  await run("payload");
  assert.equal(await results.locator("img").count(), 0, "no element made from note text");
  assert.equal(await page.evaluate(() => window.__xss), undefined);

  assert.deepEqual(problems, [], "no page errors");
  console.log("search-panel: ok");
} finally {
  await browser.close();
  await server?.close();
}

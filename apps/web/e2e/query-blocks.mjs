// Proves P5-02's "Done when": a fenced ```query block in a note is drawn as the list of notes its
// query finds (through the core's `query` request), and the list updates without a reload when a
// matching note is edited, created, renamed or deleted. A query that does not parse shows its
// errors inside the block, a click on a result opens that note, and the Markdown file is never
// changed by any of it (read back through the core).
// Usage: pnpm --filter web build && node e2e/query-blocks.mjs   (starts `vite preview` unless E2E_URL is set)
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { openFromTree } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4490; // not one of the other e2e scripts' ports: other worktrees run them too
const url = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;

const DASHBOARD = "# Dashboard\n\nOpen projects:\n\n```query\ntag:#project\n```\n\nBroken:\n\n```query\n\"unclosed\n```\n\nThe end.\n";
const NOTES = {
  "Dashboard.md": DASHBOARD,
  "Projects/Alpha.md": "# Alpha\n\nA project. #project\n",
  "Projects/Beta.md": "# Beta\n\nNot tagged yet.\n",
  "Notes/Gamma.md": "# Gamma\n\nAnother one. #project\n",
};

let server;
if (!process.env.E2E_URL) {
  const { preview } = await import("vite");
  server = await preview({ preview: { port: PORT, strictPort: true, host: "127.0.0.1" } });
}

const browser = await chromium.launch();
try {
  const ctx = await browser.newContext({ viewport: { width: 1400, height: 900 }, colorScheme: "light" });
  const page = await ctx.newPage();
  const problems = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  await page.goto(`${url}?e2e=1`);
  await page.getByTestId("vault-picker").waitFor({ timeout: 15000 });
  await page.getByLabel("Create your first vault").fill("Queries");
  await page.getByRole("button", { name: "Create vault" }).click();
  await page.getByRole("tree", { name: "Files" }).waitFor({ timeout: 15000 });

  const core = (request) => page.evaluate((r) => window.__robsidianCore.request(r), request);
  const idOf = async (path) => (await core({ type: "idForPath", path })).value;
  const readNote = async (path) => (await core({ type: "readText", id: await idOf(path) })).value;
  const writeNote = (path, text) =>
    page.evaluate(
      ({ path, text }) => window.__robsidianCore.request({ type: "writeFile", path, bytes: new TextEncoder().encode(text), overwrite: true, modified: null }),
      { path, text },
    );
  const eventually = async (fn, what, ms = 10000) => {
    const end = Date.now() + ms;
    for (;;) {
      try {
        return await fn();
      } catch (e) {
        if (Date.now() > end) throw new Error(`${what}: ${e.message}`);
        await page.waitForTimeout(50);
      }
    }
  };

  for (const [path, text] of Object.entries(NOTES)) await core({ type: "createNote", path, text });

  await openFromTree(page, "Dashboard.md");
  await page.getByRole("textbox", { name: "Editing Dashboard.md" }).waitFor({ timeout: 15000 });
  const blocks = page.locator(".cm-lp-query");
  const results = blocks.nth(0);
  /** The first block's results as `path:title`, in screen order. */
  const listed = () => results.locator("a.cm-lp-query-hit").evaluateAll((els) => els.map((e) => `${e.dataset.path}:${e.textContent}`));
  const expectListed = (want, what) => eventually(async () => assert.deepEqual(await listed(), want, what), what);

  // ---- The block is drawn as the exact result list ----
  await expectListed(["Notes/Gamma.md:Gamma", "Projects/Alpha.md:Alpha"], "the matching notes");
  assert.equal(await results.getAttribute("data-state"), "ready");
  assert.equal((await results.locator(".cm-lp-query-count").textContent()).trim(), "2 notes");
  assert.equal(await blocks.count(), 2, "two query blocks, nothing else drawn as one");

  // ---- A query that does not parse shows its error in the block, and the editor still works ----
  const broken = blocks.nth(1);
  await eventually(async () => assert.equal(await broken.getAttribute("data-state"), "invalid"), "the error state");
  assert.match(await broken.textContent(), /Query error/);
  assert.match(await broken.textContent(), /"/);
  assert.equal(await broken.locator("a").count(), 0);

  // ---- The file is plain Markdown, untouched ----
  assert.equal(await readNote("Dashboard.md"), DASHBOARD);

  // ---- An edit makes a note match: no reload ----
  await writeNote("Projects/Beta.md", "# Beta\n\nTagged now. #project\n");
  await expectListed(["Notes/Gamma.md:Gamma", "Projects/Alpha.md:Alpha", "Projects/Beta.md:Beta"], "an edited note starts matching");
  assert.equal((await results.locator(".cm-lp-query-count").textContent()).trim(), "3 notes");

  // ---- An edit makes a note stop matching ----
  await writeNote("Projects/Alpha.md", "# Alpha\n\nNo longer a project.\n");
  await expectListed(["Notes/Gamma.md:Gamma", "Projects/Beta.md:Beta"], "an edited note stops matching");

  // ---- A new note ----
  await core({ type: "createNote", path: "Inbox/Delta.md", text: "# Delta\n\nNew. #project\n" });
  await expectListed(["Inbox/Delta.md:Delta", "Notes/Gamma.md:Gamma", "Projects/Beta.md:Beta"], "a created note");

  // ---- A rename ----
  await core({ type: "rename", id: await idOf("Inbox/Delta.md"), to: "Zeta/Delta.md", options: { updateLinks: true } });
  await expectListed(["Notes/Gamma.md:Gamma", "Projects/Beta.md:Beta", "Zeta/Delta.md:Delta"], "a renamed note");

  // ---- A delete ----
  await core({ type: "delete", id: await idOf("Notes/Gamma.md"), mode: "trash" });
  await expectListed(["Projects/Beta.md:Beta", "Zeta/Delta.md:Delta"], "a deleted note");

  // ---- Nothing matches: say so ----
  await writeNote("Projects/Beta.md", "# Beta\n");
  await core({ type: "delete", id: await idOf("Zeta/Delta.md"), mode: "trash" });
  await expectListed([], "no matches");
  assert.match(await results.textContent(), /No results/);
  await writeNote("Projects/Beta.md", "# Beta\n\n#project again\n");
  await expectListed(["Projects/Beta.md:Beta"], "a match again");

  // ---- A click on the block shows the source; moving away draws the results again ----
  await results.click({ position: { x: 4, y: 4 } });
  await eventually(async () => assert.equal(await blocks.count(), 1), "the source is shown under the cursor");
  await page.keyboard.press("Control+End");
  await eventually(async () => assert.equal(await blocks.count(), 2), "results are back");
  await expectListed(["Projects/Beta.md:Beta"], "the list after the round trip");

  // ---- Editing the query in the note re-runs it ----
  await results.click({ position: { x: 4, y: 4 } });
  await eventually(async () => assert.equal(await blocks.count(), 1), "source shown again");
  await page.getByRole("textbox", { name: "Editing Dashboard.md" }).locator(".cm-line", { hasText: "tag:#project" }).click();
  await page.keyboard.press("End");
  await page.keyboard.type(" OR path:Alpha");
  await page.keyboard.press("Control+End");
  await expectListed(["Projects/Alpha.md:Alpha", "Projects/Beta.md:Beta"], "the edited query");
  const dashboard = await readNote("Dashboard.md");
  assert.equal(dashboard, DASHBOARD.replace("tag:#project\n", "tag:#project OR path:Alpha\n"), "only the query line changed");

  // ---- A click on a result opens that note ----
  await results.locator('a[data-path="Projects/Beta.md"]').click();
  await page.getByRole("textbox", { name: "Editing Projects/Beta.md" }).waitFor({ timeout: 15000 });

  assert.deepEqual(problems, []);
  console.log("query-blocks e2e passed");
} finally {
  await browser.close();
  await server?.close();
}

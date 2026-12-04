// Proves "End-to-end test passes" for P1-09: bookmark notes, make a group, reorder, create a
// project, reload, and the state is still there.
// Usage: pnpm --filter web build && node e2e/bookmarks-projects.mjs
// Starts `vite preview` itself unless E2E_URL is set. Set E2E_SHOT=/path.png for a screenshot.
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { openFromTree, revealRow, rowPaths } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4391; // not the shared 4173-4175: other worktrees run previews too
// The in-memory sample vault (`?vault=sample`): these tests need no saved vault.
const url = new URL("?vault=sample", process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`).href;
const shot = process.env.E2E_SHOT;

// Vite's own preview server, in this process: nothing outlives the script, and it does not
// trip over another worktree's `vite preview`.
let server;
if (!process.env.E2E_URL) {
  const { preview } = await import("vite");
  server = await preview({ preview: { port: PORT, strictPort: true, host: "127.0.0.1" } });
}

const browser = await chromium.launch();
try {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "light" });
  const page = await ctx.newPage();
  const problems = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  await page.goto(url);

  const left = page.locator('aside[aria-label="Left sidebar"]');
  const labels = async () => (await left.locator(".bm-label").allTextContents()).map((t) => t.slice(1));
  const stored = () => page.evaluate(() => JSON.parse(localStorage.getItem("robsidian.vault.bookmarks.json") ?? "null"));
  const row = (label) => left.locator(".bm-row", { has: page.locator(".bm-label", { hasText: label }) });

  // Bookmark notes: from the file list, and from a tab's star.
  for (const [name, title] of [["Welcome.md", "Welcome"], ["Ideas.md", "Ideas"], ["Daily/2026-12-02.md", "2026-12-02"]]) {
    await revealRow(page, name);
    await left.getByRole("button", { name: `Bookmark ${title}`, exact: true }).click();
  }
  await openFromTree(page, "Projects/Robsidian.md"); // opens a tab
  await page.getByRole("tablist").getByRole("button", { name: "Bookmark Robsidian", includeHidden: true }).click();
  await page.getByRole("tablist").getByRole("button", { name: "Remove bookmark Robsidian", includeHidden: true }).waitFor();

  // The Bookmarks panel lists them, favourites at the top level.
  await page.getByRole("button", { name: "Bookmarks", exact: true }).click();
  assert.deepEqual(await labels(), ["Welcome.md", "Ideas.md", "Daily/2026-12-02.md", "Projects/Robsidian.md"]);

  // Make a group, then drag a note into it.
  await left.getByLabel("New group name").fill("Reading");
  await left.getByRole("button", { name: "Add group" }).click();
  assert.deepEqual(await labels(), ["Welcome.md", "Ideas.md", "Daily/2026-12-02.md", "Projects/Robsidian.md", "Reading"]);
  await row("Ideas.md").dragTo(row("Reading")); // centre of a group row: into it
  assert.deepEqual(await labels(), ["Welcome.md", "Daily/2026-12-02.md", "Projects/Robsidian.md", "Reading", "Ideas.md"]);
  // Reorder: Robsidian goes above Welcome (drop on the top edge).
  await row("Projects/Robsidian.md").dragTo(row("Welcome.md"), { targetPosition: { x: 40, y: 2 } });
  assert.deepEqual(await labels(), ["Projects/Robsidian.md", "Welcome.md", "Daily/2026-12-02.md", "Reading", "Ideas.md"]);

  // The bookmarks file is Obsidian's format.
  const file = await stored();
  assert.deepEqual(
    file.items.map((i) => [i.type, i.path ?? i.title]),
    [["file", "Projects/Robsidian.md"], ["file", "Welcome.md"], ["file", "Daily/2026-12-02.md"], ["group", "Reading"]],
  );
  assert.deepEqual(file.items[3].items.map((i) => i.path), ["Ideas.md"]);
  assert.equal(typeof file.items[0].ctime, "number");

  // Clicking a bookmark opens its note.
  await left.getByRole("button", { name: "Welcome.md" }).click();
  assert.equal(await page.getByRole("tab", { name: "Welcome", selected: true }).count(), 1);

  // Rename the group and keep it after a reload.
  await row("Reading").hover(); // row actions show on hover
  await left.getByRole("button", { name: "Rename Reading" }).click();
  await left.getByRole("textbox", { name: "Rename Reading" }).fill("To read");
  await left.getByRole("textbox", { name: "Rename Reading" }).press("Enter");

  // Projects: create one, add a folder, activate it; the file list narrows to it.
  await page.getByRole("button", { name: "Projects", exact: true }).click();
  await left.getByRole("button", { name: "New project" }).click();
  await left.getByLabel("New project name").press("Escape"); // Escape cancels
  assert.equal(await left.getByLabel("New project name").count(), 0);
  assert.equal(await left.getByTestId("all-notes").getAttribute("data-active"), "true", "All notes is active before any project");
  await left.getByRole("button", { name: "New project" }).click();
  await left.getByLabel("New project name").fill("Journal");
  await left.getByLabel("New project name").press("Enter");
  assert.equal(await left.getByTestId("all-notes").getAttribute("data-active"), "false");
  await left.getByText("No folders or notes yet.").waitFor();
  // The actions menu: Escape closes it and hands focus back to the button.
  const actions = left.getByRole("button", { name: "Actions for project Journal" });
  await actions.click();
  const projectMenu = page.getByRole("menu", { name: "Project actions" });
  assert.deepEqual(await projectMenu.getByRole("menuitem").allTextContents(), ["Rename", "Add folder\u2026", "Add open note", "Delete"]);
  await page.keyboard.press("Escape");
  assert.equal(await projectMenu.count(), 0);
  assert.ok(await actions.evaluate((el) => el === document.activeElement), "focus returns to the actions button");
  await actions.click();
  await projectMenu.getByRole("menuitem", { name: "Add folder\u2026" }).click();
  await left.getByLabel("Folder to add to Journal").fill("Daily");
  await left.getByLabel("Folder to add to Journal").press("Enter");
  await left.getByRole("button", { name: "Remove Folder Daily from Journal" }).waitFor();
  // Clicking a folder entry shows it in Files; clicking a note entry opens it.
  await left.getByRole("button", { name: "Show folder Daily in Files" }).click();
  assert.deepEqual(await rowPaths(page), ["Daily", "Daily/2026-12-02.md"]);
  await page.getByRole("button", { name: "Projects", exact: true }).click();
  await actions.click();
  await projectMenu.getByRole("menuitem", { name: "Add open note" }).click();
  await page.getByRole("tab", { name: "Robsidian" }).click();
  assert.equal(await page.getByRole("tab", { name: "Welcome", selected: true }).count(), 0);
  await left.getByRole("button", { name: "Open note Welcome.md" }).click();
  await page.getByRole("tab", { name: "Welcome", selected: true }).waitFor();
  await left.getByRole("button", { name: "Remove Note Welcome.md from Journal" }).click();
  await page.getByRole("button", { name: "Files", exact: true }).click();
  assert.deepEqual(await rowPaths(page), ["Daily", "Daily/2026-12-02.md"]);
  await page.getByRole("button", { name: "Bookmarks", exact: true }).click();
  await row("To read").waitFor();

  if (shot) await page.screenshot({ path: shot });

  // Reload: bookmarks, the group name and the active project all come back.
  await page.reload();
  await page.waitForSelector("[data-pane-id]");
  await page.getByRole("button", { name: "Bookmarks", exact: true }).click();
  assert.deepEqual(await labels(), ["Projects/Robsidian.md", "Welcome.md", "Daily/2026-12-02.md", "To read", "Ideas.md"]);
  await page.getByRole("button", { name: "Projects", exact: true }).click();
  const card = left.getByTestId("project");
  assert.equal(await card.count(), 1);
  assert.equal(await card.getAttribute("data-active"), "true");
  assert.equal(await card.locator(".proj-name").textContent(), "Journal");
  await page.getByRole("button", { name: "Files", exact: true }).click();
  assert.equal(await left.getByTestId("project-scope").textContent(), "Project: Journal");
  assert.deepEqual(await rowPaths(page), ["Daily", "Daily/2026-12-02.md"]);
  assert.equal(await page.getByRole("tablist").getByRole("button", { name: "Remove bookmark Welcome", includeHidden: true }).count(), 1, "tab star is on after reload");

  // Deactivate, then delete the project.
  await page.getByRole("button", { name: "Projects", exact: true }).click();
  await left.getByRole("button", { name: "Actions for project Journal" }).click();
  await page.getByRole("menu", { name: "Project actions" }).getByRole("menuitem", { name: "Delete" }).click();
  const confirm = left.getByRole("alertdialog", { name: "Delete project Journal" });
  await confirm.getByRole("button", { name: "Cancel" }).click();
  assert.equal(await left.getByTestId("project").count(), 1, "cancel keeps the project");
  await left.getByRole("button", { name: "Actions for project Journal" }).click();
  await page.getByRole("menu", { name: "Project actions" }).getByRole("menuitem", { name: "Delete" }).click();
  await confirm.getByRole("button", { name: "Delete" }).click();
  assert.equal(await left.getByTestId("project").count(), 0);
  assert.equal(await left.getByTestId("all-notes").getAttribute("data-active"), "true", "deleting the active project shows all notes");
  await page.getByRole("button", { name: "Files", exact: true }).click();
  assert.equal(await left.locator('[role="treeitem"][data-type="file"]').count(), 4);

  assert.deepEqual(problems, []);
  console.log("PASS bookmarks, groups, reorder and projects survive a reload");
} finally {
  await browser.close();
  await server?.close();
}

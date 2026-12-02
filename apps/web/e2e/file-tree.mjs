// Proves "End-to-end test passes" for P1-08b on the in-memory vault: create a note and a
// folder, rename, drag a note into a folder and a folder into another, delete, keyboard
// navigation, and open tabs following renames and moves.
// Usage: pnpm --filter web build && node e2e/file-tree.mjs
// Starts a vite preview itself unless E2E_URL is set. Set E2E_SHOT=/path.png for a screenshot.
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { openFromTree, row, rowPaths } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4392;
// The in-memory sample vault (`?vault=sample`): these tests need no saved vault.
const url = new URL("?vault=sample", process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`).href;
const shot = process.env.E2E_SHOT;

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
  await page.getByRole("tree", { name: "Files" }).waitFor();

  const left = page.locator('aside[aria-label="Left sidebar"]');
  const tabs = async () => (await page.getByRole("tablist").getByRole("tab").allTextContents()).map((t) => t.trim());
  const activeTab = async () => (await page.getByRole("tab", { selected: true }).textContent()).trim();

  // Folders first, then notes, natural and case-insensitive.
  assert.deepEqual(await rowPaths(page), ["Daily", "Projects", "Ideas.md", "Welcome.md"]);
  assert.equal(await row(page, "Daily").getAttribute("data-icon"), "folder");
  assert.equal(await row(page, "Welcome.md").getAttribute("data-icon"), "note");

  // Create a note: it appears as "Untitled" in rename mode, and opens in a tab.
  await left.getByRole("button", { name: "New note" }).click();
  const input = left.getByRole("textbox", { name: "Rename Untitled" });
  await input.waitFor();
  assert.equal(await activeTab(), "Untitled");
  // Validation: forbidden characters block the rename, # only warns.
  await input.fill("bad/name");
  assert.match(await left.getByRole("status").textContent(), /cannot contain/);
  await input.fill("Welcome"); // collides with Welcome.md, case-insensitively below
  assert.match(await left.getByRole("status").textContent(), /already exists/);
  await input.fill("welcome");
  assert.match(await left.getByRole("status").textContent(), /already exists/);
  await input.fill("Plan #1");
  assert.match(await left.getByRole("status").textContent(), /break links/);
  await input.fill("My Note");
  await input.press("Enter");
  await row(page, "My Note.md").waitFor();
  assert.deepEqual(await tabs(), ["My Note"]);
  assert.equal(await row(page, "My Note.md").getAttribute("aria-selected"), "true", "the active note is highlighted");

  // Create a folder.
  await left.getByRole("button", { name: "New folder" }).click();
  const folderInput = left.getByRole("textbox", { name: "Rename New folder" });
  await folderInput.fill("Archive");
  await folderInput.press("Enter");
  assert.deepEqual(await rowPaths(page), ["Archive", "Daily", "Projects", "Ideas.md", "My Note.md", "Welcome.md"]);

  // Rename with F2; the open tab follows, and so does its editor.
  await openFromTree(page, "Ideas.md");
  await page.getByRole("textbox", { name: "Editing Ideas.md" }).waitFor();
  await row(page, "Ideas.md").focus();
  await page.keyboard.press("F2");
  const rename = left.getByRole("textbox", { name: "Rename Ideas" });
  await rename.fill("my note");
  await rename.press("Enter");
  assert.match(await left.getByRole("status").textContent(), /already exists/, "a collision is refused");
  await rename.fill("Thoughts");
  await rename.press("Enter");
  await row(page, "Thoughts.md").waitFor();
  assert.deepEqual(await tabs(), ["My Note", "Thoughts"]);
  assert.equal(await activeTab(), "Thoughts");
  await page.getByRole("textbox", { name: "Editing Thoughts.md" }).waitFor();
  // Escape cancels a rename.
  await row(page, "Thoughts.md").focus();
  await page.keyboard.press("F2");
  await left.getByRole("textbox", { name: "Rename Thoughts" }).fill("zzz");
  await page.keyboard.press("Escape");
  await row(page, "Thoughts.md").waitFor();
  // A rename confirmed and the next one opened before the next frame: the first rename's
  // focus return (one frame later) must not take focus from the second rename's input,
  // which would then commit itself unchanged and vanish. On a busy machine that frame came
  // late enough to do so, once on CI.
  await row(page, "Thoughts.md").focus();
  await page.keyboard.press("F2");
  await left.getByRole("textbox", { name: "Rename Thoughts" }).fill("Thoughts 2");
  await page.evaluate(async () => {
    const key = (el, k) => el.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true }));
    key(document.querySelector('input[aria-label="Rename Thoughts"]'), "Enter");
    await new Promise((done) => queueMicrotask(done)); // React renders in a microtask, before any frame
    const renamed = document.querySelector('[role="treeitem"][data-path="Thoughts 2.md"]');
    renamed.focus();
    key(renamed, "F2");
  });
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  const second = left.getByRole("textbox", { name: "Rename Thoughts 2" });
  assert.equal(await second.count(), 1, "the second rename is still open after the first one's frame");
  assert.ok(await second.evaluate((el) => el === document.activeElement), "the second rename keeps its focus");
  await second.fill("Thoughts");
  await second.press("Enter");
  await row(page, "Thoughts.md").waitFor();
  assert.deepEqual(await tabs(), ["My Note", "Thoughts"]);

  // Drag a note into a folder: its tab keeps working at the new path.
  await row(page, "My Note.md").dragTo(row(page, "Archive"));
  assert.deepEqual(await rowPaths(page), ["Archive", "Archive/My Note.md", "Daily", "Projects", "Thoughts.md", "Welcome.md"]);
  await page.getByRole("tab", { name: "My Note" }).click();
  await page.getByRole("textbox", { name: "Editing Archive/My Note.md" }).waitFor();

  // Drag a folder into another; a folder cannot go into itself or a folder inside it.
  await openFromTree(page, "Daily/2026-12-02.md");
  await row(page, "Daily").dragTo(row(page, "Projects"));
  assert.ok((await rowPaths(page)).includes("Projects/Daily/2026-12-02.md"), "the folder moved with its notes");
  assert.ok(!(await rowPaths(page)).includes("Daily"));
  assert.equal(await activeTab(), "2026-12-02");
  await page.getByRole("textbox", { name: "Editing Projects/Daily/2026-12-02.md" }).waitFor();
  await row(page, "Projects").dragTo(row(page, "Projects/Daily"));
  assert.ok((await rowPaths(page)).includes("Projects"), "Projects stays at the top level");
  assert.ok(!(await rowPaths(page)).includes("Projects/Daily/Projects"));
  // Dropping on empty space moves to the vault root.
  await row(page, "Projects/Daily").dragTo(left.getByRole("tree", { name: "Files" }), { targetPosition: { x: 100, y: 390 } });
  assert.ok((await rowPaths(page)).includes("Daily"), "dropping on empty space moves to the root");
  assert.equal(await activeTab(), "2026-12-02");

  // Context menu: New note inside a folder, Rename, Bookmark, Delete.
  await row(page, "Archive").click({ button: "right" });
  const menu = page.getByRole("menu", { name: "File actions" });
  assert.deepEqual(await menu.getByRole("menuitem").allTextContents(), ["New note", "New folder", "Rename", "Delete", "Copy path", "Reveal in file tree"]);
  await menu.getByRole("menuitem", { name: "New note" }).click();
  const inside = left.getByRole("textbox", { name: "Rename Untitled" });
  await inside.fill("Inside");
  await inside.press("Enter");
  await row(page, "Archive/Inside.md").waitFor();
  await row(page, "Welcome.md").click({ button: "right" });
  assert.deepEqual(await menu.getByRole("menuitem").allTextContents(), ["New note", "New folder", "Rename", "Delete", "Bookmark", "Copy path", "Reveal in file tree"]);
  await menu.getByRole("menuitem", { name: "Bookmark" }).click();
  await left.getByRole("button", { name: "Remove bookmark Welcome" }).waitFor();

  // Delete asks first; cancel keeps the note, confirm removes it and closes its tab.
  await openFromTree(page, "Welcome.md");
  assert.ok((await tabs()).includes("Welcome"));
  await row(page, "Welcome.md").focus();
  await page.keyboard.press("Delete");
  const dialog = page.getByRole("alertdialog");
  assert.match(await dialog.textContent(), /moved to the trash/);
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await row(page, "Welcome.md").waitFor();
  await row(page, "Welcome.md").focus();
  await page.keyboard.press("Delete");
  await dialog.getByRole("button", { name: "Delete" }).click();
  await row(page, "Welcome.md").waitFor({ state: "detached" });
  assert.ok(!(await tabs()).includes("Welcome"), "its tab closed");
  // Deleting a folder closes the tabs of the notes inside it.
  assert.ok((await tabs()).includes("2026-12-02"));
  await row(page, "Daily").click({ button: "right" });
  await menu.getByRole("menuitem", { name: "Delete" }).click();
  assert.match(await dialog.textContent(), /and the 1 item in it/);
  await dialog.getByRole("button", { name: "Delete" }).click();
  await row(page, "Daily").waitFor({ state: "detached" });
  assert.deepEqual(await tabs(), ["My Note", "Thoughts", "Inside"]);

  // Keyboard navigation.
  await row(page, "Archive").focus();
  await page.keyboard.press("ArrowLeft"); // collapse
  assert.equal(await row(page, "Archive").getAttribute("aria-expanded"), "false");
  await page.keyboard.press("ArrowRight"); // expand
  assert.equal(await row(page, "Archive").getAttribute("aria-expanded"), "true");
  await page.keyboard.press("ArrowRight"); // into the folder
  const focused = () => page.evaluate(() => document.activeElement?.getAttribute("data-path"));
  assert.equal(await focused(), "Archive/Inside.md");
  await page.keyboard.press("ArrowDown");
  assert.equal(await focused(), "Archive/My Note.md");
  await page.keyboard.press("ArrowLeft"); // up to the parent
  assert.equal(await focused(), "Archive");
  await page.keyboard.press("End");
  assert.equal(await focused(), "Thoughts.md");
  await page.keyboard.press("Home");
  assert.equal(await focused(), "Archive");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter"); // opens Inside.md
  await page.getByRole("tab", { name: "Inside", selected: true }).waitFor();
  await row(page, "Archive").focus();
  await page.keyboard.press("Enter"); // folders toggle
  assert.equal(await row(page, "Archive").getAttribute("aria-expanded"), "false");

  // Collapse / expand all, and the sort order menu.
  await row(page, "Archive").click(); // open it again
  await left.getByRole("button", { name: "Collapse all folders" }).click();
  assert.equal(await row(page, "Archive").getAttribute("aria-expanded"), "false", "collapse all closes every folder");
  await left.getByRole("button", { name: "Expand all folders" }).click();
  assert.equal(await row(page, "Archive").getAttribute("aria-expanded"), "true", "expand all opens every folder");
  await left.getByRole("button", { name: "Collapse all folders" }).click();
  await left.getByRole("button", { name: "Change sort order" }).click();
  const sortMenu = page.getByRole("menu", { name: "Sort order" });
  assert.deepEqual(await sortMenu.getByRole("menuitemradio").allTextContents(), [
    "\u2713File name (A to Z)",
    "File name (Z to A)",
    "Modified time (new to old)",
    "Modified time (old to new)",
  ]);
  await sortMenu.getByRole("menuitemradio", { name: "File name (Z to A)" }).click();
  const topLevel = (await rowPaths(page)).filter((p) => !p.includes("/"));
  assert.deepEqual(topLevel, [...topLevel].filter((p) => !p.endsWith(".md")).sort().reverse().concat([...topLevel].filter((p) => p.endsWith(".md")).sort().reverse()), "Z to A, folders still first");
  await left.getByRole("button", { name: "Change sort order" }).click();
  await sortMenu.getByRole("menuitemradio", { name: "File name (A to Z)" }).click();

  if (shot) await page.screenshot({ path: shot });

  // Open folders survive a reload (the in-memory vault itself starts over).
  await row(page, "Archive").click();
  await page.reload();
  await page.waitForSelector("[data-pane-id]");
  assert.equal(await row(page, "Archive").count(), 0, "the vault is in memory, so it starts over");
  assert.equal(await row(page, "Daily").count(), 1);

  assert.deepEqual(problems, []);
  console.log("PASS file tree: create, rename, move, delete, keyboard and tabs");
} finally {
  await browser.close();
  await server?.close();
}

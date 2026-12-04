// Proves P1-01c's "Done when": the web app opens a vault in OPFS, creates, edits, renames and
// deletes notes through the core, and they survive a reload. Also: a second tab on the same
// vault follows the first (P1-01d), and the picker deletes a vault after asking.
// Usage: pnpm --filter web build && node e2e/vault.mjs
// Starts a vite preview itself unless E2E_URL is set (OPFS needs a secure context: 127.0.0.1
// is one). Set E2E_SHOT=/path.png for a screenshot.
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { openFromTree, row, rowPaths } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4393;
const url = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;
const shot = process.env.E2E_SHOT;

let server;
if (!process.env.E2E_URL) {
  const { preview } = await import("vite");
  server = await preview({ preview: { port: PORT, strictPort: true, host: "127.0.0.1" } });
}

const browser = await chromium.launch();
try {
  // One context is one browser profile: its tabs share OPFS, IndexedDB and Web Locks.
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "light" });
  const page = await ctx.newPage();
  const problems = [];
  const watch = (p) => {
    p.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
    p.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  };
  watch(page);

  const left = page.locator('aside[aria-label="Left sidebar"]');
  const tabs = async (p = page) => (await p.getByRole("tablist").getByRole("tab").allTextContents()).map((t) => t.trim());
  /** The note's text as the editor holds it, once the vault has loaded it. */
  const editorText = async (path, p = page) => {
    const box = p.getByRole("textbox", { name: `Editing ${path}` });
    await box.waitFor();
    // The note's document has arrived from the core (the editor is read-only until then).
    await p.locator(".cm-editor[data-doc-sync='synced']").waitFor();
    return box.evaluate((el) =>
      [...el.querySelectorAll(".cm-line")]
        .map((line) => {
          const copy = line.cloneNode(true);
          for (const p of copy.querySelectorAll(".cm-placeholder")) p.remove();
          return copy.textContent;
        })
        .join("\n"),
    );
  };
  /** Every edit is applied in the core, which keeps it in its state store (OPFS). */
  const saved = () => page.locator(".cm-editor[data-doc-sync='synced']").waitFor();

  // First run: the picker, with nothing in it yet.
  await page.goto(url);
  await page.getByTestId("vault-picker").waitFor();
  assert.equal(await page.getByRole("list", { name: "Vaults" }).count(), 0, "no vault yet");
  assert.equal(await page.getByLabel("Create your first vault").inputValue(), "My vault");
  await page.getByRole("button", { name: "Create vault" }).click();
  await page.getByRole("tree", { name: "Files" }).waitFor();
  assert.equal((await page.getByTestId("switch-vault").textContent()).trim(), "My vault");
  assert.deepEqual(await rowPaths(page), [], "a new vault is empty");

  // A folder.
  await left.getByRole("button", { name: "New folder" }).click();
  const folderInput = left.getByRole("textbox", { name: "Rename New folder" });
  await folderInput.fill("Projects");
  await folderInput.press("Enter");
  await row(page, "Projects").waitFor();

  // A note in the folder, through the context menu, with text.
  await row(page, "Projects").click({ button: "right" });
  await page.getByRole("menu", { name: "File actions" }).getByRole("menuitem", { name: "New note" }).click();
  const noteInput = left.getByRole("textbox", { name: "Rename Untitled" });
  await noteInput.fill("Plan");
  await noteInput.press("Enter");
  await row(page, "Projects/Plan.md").waitFor();
  assert.equal(await editorText("Projects/Plan.md"), "");
  await page.getByRole("textbox", { name: "Editing Projects/Plan.md" }).click();
  await page.keyboard.type("Ship the vault");
  await page.keyboard.press("Enter");
  await page.keyboard.type("in the browser.");
  await saved();

  // Two notes at the root: one is renamed, one deleted.
  for (const name of ["Ideas", "Scratch"]) {
    // The context menu of the tree's empty space makes a note at the root.
    await left.getByRole("tree", { name: "Files" }).click({ button: "right", position: { x: 100, y: 390 } });
    await page.getByRole("menu", { name: "File actions" }).getByRole("menuitem", { name: "New note" }).click();
    const input = left.getByRole("textbox", { name: "Rename Untitled" });
    await input.fill(name);
    await input.press("Enter");
    await row(page, `${name}.md`).waitFor();
  }
  await openFromTree(page, "Ideas.md");
  await editorText("Ideas.md");
  await page.getByRole("textbox", { name: "Editing Ideas.md" }).click();
  await page.keyboard.type("A first idea");
  await saved();

  await row(page, "Ideas.md").focus();
  await page.keyboard.press("F2");
  const rename = left.getByRole("textbox", { name: "Rename Ideas" });
  await rename.fill("Thoughts");
  await rename.press("Enter");
  await row(page, "Thoughts.md").waitFor();
  await row(page, "Ideas.md").waitFor({ state: "detached" });
  assert.equal(await editorText("Thoughts.md"), "A first idea", "the renamed note keeps its text");
  // An edit after the rename is saved at the new path.
  await page.getByRole("textbox", { name: "Editing Thoughts.md" }).click();
  await page.keyboard.press("End");
  await page.keyboard.type(", renamed");
  await saved();

  await row(page, "Scratch.md").focus();
  await page.keyboard.press("Delete");
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete" }).click();
  await row(page, "Scratch.md").waitFor({ state: "detached" });
  assert.deepEqual(await rowPaths(page), ["Projects", "Projects/Plan.md", "Thoughts.md"]);

  // The quick switcher reads the vault.
  await page.keyboard.press("Control+o");
  const switcher = page.getByTestId("switcher");
  await switcher.waitFor();
  await page.keyboard.type("plan");
  await switcher.getByRole("option", { name: /Plan/ }).first().waitFor();
  await page.keyboard.press("Escape");

  // Reload: the same vault opens, with everything in it.
  await page.reload();
  await page.getByRole("tree", { name: "Files" }).waitFor();
  assert.equal((await page.getByTestId("switch-vault").textContent()).trim(), "My vault");
  await row(page, "Thoughts.md").waitFor();
  if ((await row(page, "Projects/Plan.md").count()) === 0) await row(page, "Projects").click();
  assert.deepEqual(await rowPaths(page), ["Projects", "Projects/Plan.md", "Thoughts.md"], "the tree survived the reload");
  await openFromTree(page, "Projects/Plan.md");
  assert.equal(await editorText("Projects/Plan.md"), "Ship the vault\nin the browser.");
  await openFromTree(page, "Thoughts.md");
  assert.equal(await editorText("Thoughts.md"), "A first idea, renamed");
  assert.ok(!(await tabs()).includes("Scratch"));

  // A second tab on the same vault follows the first (P1-01d): it opens the vault and its notes.
  const second = await ctx.newPage();
  watch(second);
  await second.goto(url);
  await second.getByRole("tree", { name: "Files" }).waitFor({ timeout: 15_000 });
  assert.equal((await second.getByTestId("switch-vault").textContent()).trim(), "My vault");
  await openFromTree(second, "Thoughts.md");
  assert.equal(await editorText("Thoughts.md", second), "A first idea, renamed");
  // The first tab still works, and its edit reaches the second.
  await page.getByRole("textbox", { name: "Editing Thoughts.md" }).click();
  await page.keyboard.press("End");
  await page.keyboard.type("!");
  await saved();
  await second.waitForFunction(() => document.querySelector(".cm-content")?.textContent?.endsWith("renamed!"));

  // Switching vault in the first tab leaves the vault open for the second.
  await page.getByTestId("switch-vault").click();
  await page.getByTestId("vault-picker").waitFor();
  await second.getByRole("textbox", { name: "Editing Thoughts.md" }).click();
  await second.keyboard.press("End");
  await second.keyboard.type("?");
  await second.locator(".cm-editor[data-doc-sync='synced']").waitFor();
  assert.equal(await editorText("Thoughts.md", second), "A first idea, renamed!?");

  // The picker in the first tab: a second vault, and delete with confirmation.
  await page.getByLabel("New vault").fill("Throwaway");
  await page.getByRole("button", { name: "Create vault" }).click();
  await page.getByRole("tree", { name: "Files" }).waitFor();
  assert.deepEqual(await rowPaths(page), []);
  await page.getByTestId("switch-vault").click();
  const list = page.getByRole("list", { name: "Vaults" });
  await list.waitFor();
  assert.deepEqual(
    (await list.locator(".vault-name").allTextContents()).map((t) => t.trim()),
    ["Throwaway", "My vault"],
    "most recently opened first",
  );
  // "My vault" is open in the second tab, so it is not deleted.
  await page.getByRole("button", { name: "Delete My vault" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete vault" }).click();
  await page.getByText("That vault is open in another tab").waitFor();
  // Cancel keeps a vault; confirming deletes it.
  await page.getByRole("button", { name: "Delete Throwaway" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Cancel" }).click();
  assert.equal(await list.locator(".vault-name").count(), 2);
  await page.getByRole("button", { name: "Delete Throwaway" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete vault" }).click();
  await page.waitForFunction(() => document.querySelectorAll(".vault-name").length === 1);
  assert.deepEqual((await list.locator(".vault-name").allTextContents()).map((t) => t.trim()), ["My vault"]);
  await page.reload();
  await page.getByRole("list", { name: "Vaults" }).waitFor();
  assert.deepEqual(
    (await page.locator(".vault-name").allTextContents()).map((t) => t.trim()),
    ["My vault"],
    "the deleted vault stays deleted",
  );

  if (shot) await page.screenshot({ path: shot });
  assert.deepEqual(problems, []);
  console.log("PASS vault: create, edit, rename and delete notes in OPFS, survive a reload; a second tab follows the first");
} finally {
  await browser.close();
  await server?.close();
}

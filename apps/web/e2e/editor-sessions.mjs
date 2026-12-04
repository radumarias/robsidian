// Proves P1-05a's "Two tabs editing one note converge; undo never removes the other tab's
// text" end to end, through the real core in its worker: one note open in two editor panes
// (split view), each its own document session in the core. Both type with real keystrokes,
// they converge, and undo in one pane removes only that pane's own text, in both panes.
// Here the two "tabs" are two editors in one page; to the core they are two sessions on one
// note, as two browser tabs are. Two real browser tabs are checked by e2e/two-tabs.mjs (P1-01d).
//
// The note is in a real vault in OPFS: the test creates the vault from the picker and
// Welcome.md in it, as a user would.
// Usage: pnpm --filter web build && node e2e/editor-sessions.mjs
// Starts `vite preview` itself unless E2E_URL is set. Set E2E_SHOT=/path.png for a screenshot.
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { openFromTree, row } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4396;
const base = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;
const shot = process.env.E2E_SHOT;

let server;
if (!process.env.E2E_URL) {
  server = spawn("pnpm", ["exec", "vite", "preview", "--port", String(PORT), "--strictPort", "--host", "127.0.0.1"], {
    stdio: "ignore",
    detached: true,
  });
  let up = false;
  for (let i = 0; i < 50 && !up; i++) {
    try {
      up = (await fetch(base)).ok;
    } catch {
      await new Promise((r) => setTimeout(r, 200));
    }
  }
  assert.ok(up, "vite preview did not start; run `pnpm --filter web build` first");
}

const browser = await chromium.launch();
try {
  const ctx = await browser.newContext({ viewport: { width: 1400, height: 800 }, colorScheme: "light" });
  const page = await ctx.newPage();
  const problems = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  await page.goto(base);
  // A new vault, opened, with one note in it.
  await page.getByTestId("vault-picker").waitFor({ timeout: 15000 });
  await page.getByLabel("Create your first vault").fill("Sessions");
  await page.getByRole("button", { name: "Create vault" }).click();
  const tree = page.getByRole("tree", { name: "Files" });
  await tree.waitFor({ timeout: 15000 });
  await tree.click({ button: "right", position: { x: 100, y: 390 } });
  await page.getByRole("menu", { name: "File actions" }).getByRole("menuitem", { name: "New note" }).click();
  const name = page.getByRole("textbox", { name: "Rename Untitled" });
  await name.fill("Welcome");
  await name.press("Enter");
  await row(page, "Welcome.md").waitFor();
  // Only the created note is open.
  await page.getByRole("tab", { name: /Welcome/ }).waitFor();

  // The document text of every editor on the page, left to right.
  const texts = () =>
    page.evaluate(() => [...document.querySelectorAll(".cm-content")].map((el) => el.cmTile.root.view.state.doc.toString()));
  const until = async (check, what) => {
    let last;
    for (let i = 0; i < 100; i++) {
      last = await texts();
      if (check(last)) return last;
      await page.waitForTimeout(50);
    }
    assert.fail(`${what}: ${JSON.stringify(last)}`);
  };
  const editors = page.getByRole("textbox", { name: "Editing Welcome.md" });
  const editable = async (i) => {
    await editors.nth(i).waitFor();
    // Read-only until the note's snapshot has arrived from the core.
    await page.waitForFunction((n) => document.querySelectorAll(".cm-content")[n]?.getAttribute("aria-readonly") !== "true", i);
  };

  // One note in two panes: open it, then open it again in a split to the right.
  const splitWithNote = async () => {
    await page.keyboard.press("Control+p");
    await page.getByTestId("palette-input").fill("Open this note in a split to the right");
    await page.keyboard.press("Enter");
    await page.getByTestId("palette").waitFor({ state: "detached" });
  };
  await openFromTree(page, "Welcome.md");
  await editable(0);
  await splitWithNote();
  await editable(1);
  assert.equal(await editors.count(), 2, "two editors on one note");
  assert.equal(await page.locator('.cm-editor[data-doc-source="core"]').count(), 2, "both are bound to the core's document");
  const [a, b] = [editors.nth(0), editors.nth(1)];

  // Both type, with real keystrokes, one after the other and then interleaved.
  await a.click();
  await page.keyboard.type("alpha ");
  await until(([x, y]) => x === "alpha " && y === "alpha ", "A's text reaches B");
  await b.click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type("beta");
  await until(([x, y]) => x === "alpha beta" && y === x, "B's text reaches A");
  for (let i = 0; i < 3; i++) {
    await a.click();
    await page.keyboard.press("Control+Home");
    await page.keyboard.type(`a${i} `);
    await b.click();
    await page.keyboard.press("Control+End");
    await page.keyboard.type(` b${i}`);
  }
  const converged = await until(([x, y]) => x === y && x.includes("a2 ") && x.includes(" b2"), "the panes converge");
  assert.equal(converged[0], "a2 a1 a0 alpha beta b0 b1 b2");

  // Undo in A takes back A's typing, never B's, and both panes show it.
  await a.click();
  for (let i = 0; i < 10; i++) await page.keyboard.press("Control+z");
  const afterUndo = await until(([x, y]) => x === y && !x.includes("alpha") && !x.includes("a2"), "undo in A");
  assert.equal(afterUndo[0], "beta b0 b1 b2", "undo in A removed only A's text");
  // Redo puts A's text back.
  for (let i = 0; i < 10; i++) await page.keyboard.press("Control+Shift+Z");
  await until(([x, y]) => x === y && x === converged[0], "redo in A");

  // Undo in B takes back only B's text.
  await b.click();
  for (let i = 0; i < 10; i++) await page.keyboard.press("Control+z");
  const bUndone = await until(([x, y]) => x === y && !x.includes("beta") && !x.includes("b2"), "undo in B");
  assert.equal(bUndone[0], "a2 a1 a0 alpha ", "undo in B removed only B's text");

  // The core holds the text: close B's tab and open the note again from the core.
  await page.getByRole("button", { name: "Close Welcome", includeHidden: true }).nth(1).click();
  await until((t) => t.length === 1, "B's tab closed");
  await a.click();
  await splitWithNote();
  await editable(1);
  await until(([x, y]) => x === "a2 a1 a0 alpha " && y === x, "a reopened pane gets the core's text");

  if (shot) await page.screenshot({ path: shot });
  assert.deepEqual(problems, [], problems.join("\n"));
  console.log("editor sessions e2e: ok");
} finally {
  await browser.close();
  if (server) process.kill(-server.pid);
}

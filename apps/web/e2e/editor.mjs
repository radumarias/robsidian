// Proves "Editor tests pass" end to end: open a note tab, type Markdown, use the shortcuts, paste,
// and check the document text.
// Usage: pnpm --filter web e2e   (builds first)   or   pnpm --filter web build && node e2e/editor.mjs
// Starts `vite preview` itself unless E2E_URL is set. Set E2E_SHOT=/path.png for a screenshot.
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import assert from "node:assert/strict";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4175;
// The in-memory sample vault (`?vault=sample`): these tests need no saved vault.
const url = new URL("?vault=sample", process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`).href;
const shot = process.env.E2E_SHOT;

let server;
if (!process.env.E2E_URL) {
  server = spawn("pnpm", ["exec", "vite", "preview", "--port", String(PORT), "--strictPort", "--host", "127.0.0.1", "--bypass-lock"], {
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
  await ctx.grantPermissions(["clipboard-read", "clipboard-write"], { origin: new URL(url).origin });
  const page = await ctx.newPage();
  const problems = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  await page.goto(url);

  // Open a note from the Files panel; its tab shows the editor.
  const openNote = async (file, tab) => {
    await page.locator(`[role="treeitem"][data-path="${file}"]`).click();
    await page.getByRole("tab", { name: tab }).waitFor();
    await page.locator(".cm-content").waitFor();
  };
  await page.getByRole("button", { name: "Files", exact: true }).click();
  await openNote("Welcome.md", "Welcome");

  const editor = page.getByRole("textbox", { name: "Editing Welcome.md" });
  // The document text. Not the rendered lines: Live Preview hides syntax away from the cursor.
  // CodeMirror keeps its view on the content element (`cmTile` in @codemirror/view 6.44; this
  // is what `EditorView.findFromDOM` reads, which the page does not export).
  const text = () =>
    page.evaluate(() => {
      const tile = document.querySelector(".cm-content").cmTile;
      return tile.root.view.state.doc.toString();
    });
  // What the reader sees, one `.cm-line` per line, without the placeholder widget.
  const rendered = () =>
    page.evaluate(() =>
      [...document.querySelectorAll(".cm-line")].map((l) => {
        const copy = l.cloneNode(true);
        copy.querySelectorAll(".cm-placeholder").forEach((p) => p.remove());
        return copy.textContent;
      }),
    );
  const type = (s) => page.keyboard.type(s);
  const press = (k) => page.keyboard.press(k);
  const expectText = async (expected, what) => assert.equal(await text(), expected, what);
  const copy = (items) =>
    page.evaluate(async (items) => {
      await navigator.clipboard.write([new ClipboardItem(Object.fromEntries(Object.entries(items).map(([t, v]) => [t, new Blob([v], { type: t })])))]);
    }, items);

  await editor.click();
  await expectText("", "a new note is empty");

  // Syntax and formatting shortcuts.
  await type("# Title");
  await press("Enter");
  await press("Enter");
  await type("Some ");
  await press("Control+b");
  await type("bold");
  await press("Control+b");
  await type(" and ");
  await press("Control+i");
  await type("italic");
  await press("Control+i");
  await type(" text.");
  await expectText("# Title\n\nSome **bold** and *italic* text.", "Mod-b and Mod-i wrap, and a second press steps out");

  // Lists: Enter continues, Tab and Shift-Tab indent, Enter on an empty item ends the list.
  await press("Enter");
  await press("Enter");
  await type("- one");
  await press("Enter");
  await type("two");
  await press("Tab");
  await press("Enter");
  await type("deeper");
  await press("Shift+Tab");
  await press("Shift+Tab");
  await press("Enter");
  await type("three");
  await expectText("# Title\n\nSome **bold** and *italic* text.\n\n- one\n\t- two\n- deeper\n- three", "list continues and indents");
  await press("Enter");
  await press("Enter");
  await press("Enter");

  // Tasks: continue as unchecked, Mod-Enter toggles.
  await type("- [ ] ship it");
  await press("Control+Enter");
  await press("Enter");
  await type("next");
  await press("Enter");
  await press("Enter");
  const afterTasks = await text();
  assert.ok(afterTasks.endsWith("- [x] ship it\n- [ ] next\n"), `tasks: ${JSON.stringify(afterTasks)}`);
  await press("Enter");
  await type("later");
  await press("Control+Enter");
  assert.ok((await text()).endsWith("\n- [ ] later"), "Mod-Enter turns a plain line into a task");
  await press("Control+Enter");
  assert.ok((await text()).endsWith("- [x] later"), "and again checks it");

  // Link, comment, wikilink.
  await press("Enter");
  await press("Enter");
  await type("See docs");
  await press("Shift+Control+ArrowLeft");
  await press("Control+k");
  await type("https://example.com");
  assert.ok((await text()).endsWith("\nSee [docs](https://example.com)"), "Mod-k links the selection");
  await press("End");
  await press("Enter");
  await press("Enter");
  await type("secret");
  await press("Control+/");
  assert.ok((await text()).endsWith("\n%% secret %%"), "Mod-/ comments the line");
  await press("Control+/");
  assert.ok((await text()).endsWith("\n\nsecret"), "Mod-/ again removes it");
  await press("Control+/");
  await press("Enter");
  await press("Enter");
  await type("[[Note");
  assert.ok((await text()).endsWith("%% secret %%\n\n[[Note]]"), "[[ closes with ]]");
  await type("]]");
  assert.ok((await text()).endsWith("\n[[Note]]"), "typing ]] steps over the closers");

  // Multiple selections: Mod-d selects the next occurrence, and typing replaces both.
  await press("Enter");
  await press("Enter");
  await type("foo bar foo");
  await press("Home");
  await press("Shift+Control+ArrowRight");
  await press("Control+d");
  await type("baz");
  assert.ok((await text()).endsWith("\nbaz bar baz"), "two cursors edit together");
  await press("End"); // both cursors go to their line end and merge

  // Paste: HTML becomes Markdown, and a URL over a selection becomes a link.
  await press("Enter");
  await press("Enter");
  await copy({ "text/html": "<p>Pasted <b>bold</b> and <a href='https://a.test/page'>a link</a></p><ul><li>x</li></ul>", "text/plain": "Pasted bold and a link\nx" });
  await press("Control+v");
  assert.ok((await text()).endsWith("\nPasted **bold** and [a link](https://a.test/page)\n\n- x"), `html paste: ${JSON.stringify((await text()).slice(-80))}`);
  await press("Enter");
  await press("Enter");
  await type("the site");
  await press("Shift+Control+ArrowLeft");
  await press("Shift+Control+ArrowLeft");
  await copy({ "text/plain": "https://b.test" });
  await press("Control+v");
  assert.ok((await text()).endsWith("\n[the site](https://b.test)"), "URL over a selection makes a link");

  // Undo is the temporary local history of the in-memory source.
  await press("Control+z");
  assert.ok((await text()).endsWith("\nthe site"), "undo reverts the paste");
  await press("Control+Shift+Z");
  assert.ok((await text()).endsWith("\n[the site](https://b.test)"), `redo restores it: ${JSON.stringify((await text()).slice(-60))}`);

  // Search panel.
  await press("Control+f");
  await page.locator(".cm-search").waitFor();
  await press("Escape");
  await page.locator(".cm-search").waitFor({ state: "detached" });

  // The text belongs to the tab's note: another note starts empty and this one keeps its text.
  const finalText = await text();
  await openNote("Ideas.md", "Ideas");
  await page.getByRole("textbox", { name: "Editing Ideas.md" }).click();
  await expectText("", "another note is empty");
  await type("idea");
  await page.getByRole("tab", { name: "Welcome" }).click();
  await page.getByRole("textbox", { name: "Editing Welcome.md" }).waitFor();
  await expectText(finalText, "switching back keeps the text");

  // Live Preview: syntax is hidden away from the cursor and shown on its line; Mod-e is source mode.
  await page.getByRole("textbox", { name: "Editing Welcome.md" }).click();
  await press("Control+End");
  assert.equal((await rendered())[0], "Title", "the heading mark is hidden off the cursor line");
  assert.equal((await rendered())[2], "Some bold and italic text.", "emphasis marks are hidden");
  assert.ok(await page.locator(".cm-line.cm-lp-h1").count(), "the heading line has its class");
  await press("Control+Home");
  assert.equal((await rendered())[0], "# Title", "the cursor line shows its syntax");
  await press("Control+End");
  await press("Control+e");
  await page.locator(".cm-editor.cm-source-mode").waitFor();
  assert.deepEqual(await rendered(), finalText.split("\n"), "source mode shows every character");
  await press("Control+e");
  await page.locator(".cm-editor.cm-live-preview").waitFor();
  await expectText(finalText, "switching modes leaves the text alone");

  // Long lines wrap instead of scrolling sideways.
  const wraps = await page.evaluate(() => {
    const s = document.querySelector(".cm-scroller");
    return s.scrollWidth <= s.clientWidth + 1;
  });
  assert.ok(wraps, "no horizontal scroll");

  // The theme follows the shell's variables.
  const colors = await page.evaluate(() => {
    const c = getComputedStyle(document.querySelector(".cm-content")).color;
    return c;
  });
  assert.equal(colors, "rgb(45, 36, 30)", "text color is --text");

  if (shot) await page.screenshot({ path: shot });
  assert.deepEqual(problems, [], "no page errors");
  console.log("PASS the editor types, formats, lists, pastes and searches Markdown, and Live Preview hides syntax off the cursor");
  console.log(JSON.stringify(finalText));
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

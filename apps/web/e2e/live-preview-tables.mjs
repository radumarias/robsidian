// Checks P1-06f's "Editing a cell keeps the Markdown table valid" in a real browser: a messy
// GFM table renders as an HTML table while the cursor is outside it; clicking a cell reveals
// the raw Markdown; Tab, Shift-Tab and Enter move between cells (Enter in the last row adds a
// row); the add/delete row and column, align and format commands rewrite the table; and the
// document is a valid table with the expected cells after every step. Two screenshots (the
// rendered table, and the raw table with the cursor in it) are compared with the baselines in
// e2e/snapshots/.
//
// Usage: pnpm --filter web build && node e2e/live-preview-tables.mjs
//   E2E_UPDATE_SNAPSHOTS=1 rewrites the baselines. E2E_URL uses a running server.
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
import { baselineDir, launchOptions } from "./lib/snapshot-env.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const here = dirname(fileURLToPath(import.meta.url));
const snapshots = baselineDir(here);
const PORT = 4179;
// The in-memory sample vault (`?vault=sample`): these tests need no saved vault.
const url = new URL("?vault=sample", process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`).href;
const update = !!process.env.E2E_UPDATE_SNAPSHOTS;
/** Share of pixels allowed to differ from a baseline (anti-aliasing, not layout). */
const TOLERANCE = 0.005;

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

const NOTE = [
  "Intro paragraph before the table.",
  "",
  "Name | Qty | 備考",
  ":-- | --: | :-:",
  "**Apple** | 3 | 赤い",
  "[[Pear\\|the pear]] | `a\\|b` | 緑",
  "Plum | 12",
  "",
  "Closing paragraph after the table.",
].join("\n");

/** Rows of cells of the first GFM table in `doc`, read by the same rule as the Markdown parser: unescaped pipes split. */
function tableOf(doc) {
  const lines = doc.split("\n");
  const start = lines.findIndex((l) => l.includes("|"));
  assert.ok(start >= 0, "a table is in the document");
  let end = start;
  while (end < lines.length && lines[end].trim() !== "") end++;
  const rows = lines.slice(start, end).map((line) => {
    const cells = [];
    let cur = "";
    let esc = false;
    let pipes = 0;
    for (const ch of line) {
      if (ch === "|" && !esc) {
        cells.push(cur.trim());
        cur = "";
        pipes++;
      } else cur += ch;
      esc = !esc && ch === "\\";
    }
    cells.push(cur.trim());
    if (line.trimStart().startsWith("|")) cells.shift();
    if (line.trimEnd().endsWith("|") && !line.trimEnd().endsWith("\\|")) cells.pop();
    return cells;
  });
  assert.equal(rows[1].every((c) => /^:?-+:?$/.test(c)), true, `delimiter row is valid: ${rows[1]}`);
  assert.equal(rows[0].length, rows[1].length, "header and delimiter rows have the same number of cells");
  return { start, end, rows: rows.filter((_, i) => i !== 1), delimiter: rows[1], lines: lines.slice(start, end) };
}

/** Compare a PNG buffer with a baseline in the page, where the browser can decode it. */
async function matches(page, name, png) {
  const file = join(snapshots, name);
  if (update || !existsSync(file)) {
    mkdirSync(snapshots, { recursive: true });
    writeFileSync(file, png);
    console.log(`  wrote baseline ${name}`);
    console.log(`TMPPNG ${name} ${png.toString("base64")} ENDPNG`);
    return;
  }
  const diff = await page.evaluate(
    async ([a, b]) => {
      const load = async (b64) => {
        const img = new Image();
        img.src = `data:image/png;base64,${b64}`;
        await img.decode();
        const c = document.createElement("canvas");
        c.width = img.width;
        c.height = img.height;
        const cx = c.getContext("2d");
        cx.drawImage(img, 0, 0);
        return cx.getImageData(0, 0, img.width, img.height);
      };
      const [x, y] = await Promise.all([load(a), load(b)]);
      if (x.width !== y.width || x.height !== y.height) return { size: [x.width, x.height, y.width, y.height] };
      let differing = 0;
      for (let i = 0; i < x.data.length; i += 4) {
        const d = Math.abs(x.data[i] - y.data[i]) + Math.abs(x.data[i + 1] - y.data[i + 1]) + Math.abs(x.data[i + 2] - y.data[i + 2]);
        if (d > 48) differing++;
      }
      return { ratio: differing / (x.width * x.height) };
    },
    [readFileSync(file).toString("base64"), png.toString("base64")],
  );
  assert.ok(!diff.size, `${name}: size changed ${diff.size}`);
  assert.ok(diff.ratio <= TOLERANCE, `${name}: ${(diff.ratio * 100).toFixed(2)}% of pixels differ (limit ${TOLERANCE * 100}%); run with E2E_UPDATE_SNAPSHOTS=1 if the change is intended`);
}

const browser = await chromium.launch(launchOptions);
try {
  const ctx = await browser.newContext({ viewport: { width: 1000, height: 760 }, colorScheme: "light", deviceScaleFactor: 1 });
  const page = await ctx.newPage();
  const problems = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  await page.goto(url);
  await page.getByRole("button", { name: "Files", exact: true }).click();
  await page.locator('[role="treeitem"][data-path="Welcome.md"]').click();
  await page.getByRole("tab", { name: "Welcome" }).waitFor();
  await page.locator(".cm-content").waitFor();
  // Hide the caret and keep scrollbars out of the screenshots.
  await page.addStyleTag({ content: ".cm-cursorLayer { visibility: hidden !important; } .cm-scroller { scrollbar-width: none; }" });

  const view = (fn, arg) => page.evaluate(`(() => { const view = document.querySelector(".cm-content").cmTile.root.view; return (${fn})(view, ${JSON.stringify(arg ?? null)}); })()`);
  const text = () => view((v) => v.state.doc.toString());
  const selected = () => view((v) => v.state.sliceDoc(v.state.selection.main.from, v.state.selection.main.to));
  const setDoc = (doc, anchor) =>
    view((v, [d, a]) => v.dispatch({ changes: { from: 0, to: v.state.doc.length, insert: d }, selection: { anchor: a } }), [doc, anchor]);
  const press = (k) => page.keyboard.press(k);
  const editor = page.locator(".cm-editor");

  await setDoc(NOTE, 0);
  // Unrendered syntax must not leak: the table is a widget, not text, while the cursor is in line 1.
  await page.locator(".cm-lp-table").waitFor();
  assert.equal(await page.locator(".cm-lp-table-src").count(), 0, "no raw table lines while the cursor is outside");
  const rendered = await page.evaluate(() =>
    [...document.querySelectorAll(".cm-lp-table tr")].map((tr) => [...tr.children].map((c) => c.textContent)),
  );
  assert.deepEqual(rendered, [
    ["Name", "Qty", "備考"],
    ["Apple", "3", "赤い"],
    ["the pear", "a|b", "緑"],
    ["Plum", "12", ""],
  ]);
  assert.deepEqual(await page.evaluate(() => [...document.querySelectorAll(".cm-lp-table th")].map((c) => getComputedStyle(c).textAlign)), ["left", "right", "center"]);
  await page.mouse.move(0, 0);
  await matches(page, "live-preview-table-rendered.png", await editor.screenshot({ animations: "disabled" }));

  // Clicking a cell shows the raw table with the cursor in that cell.
  await page.locator(".cm-lp-table td", { hasText: "Plum" }).click();
  assert.equal(await page.locator(".cm-lp-table").count(), 0, "the widget is gone while the cursor is in the table");
  assert.ok((await page.locator(".cm-lp-table-src").count()) >= 5, "raw lines are shown");
  assert.equal(await view((v) => v.state.doc.lineAt(v.state.selection.main.head).text.startsWith("Plum")), true, "the cursor is on the Plum row");
  await page.mouse.move(0, 0);
  await matches(page, "live-preview-table-raw.png", await editor.screenshot({ animations: "disabled" }));

  // Format: pad the cells; the content is the same, CJK counted as two columns.
  const before = tableOf(await text()).rows;
  await press("Control+Alt+f");
  let t = tableOf(await text());
  assert.deepEqual(t.rows, before.map((r) => [...r, ...Array(3 - r.length).fill("")]), "format changes no content and fills short rows");
  const widths = await page.evaluate((lines) => lines.map((l) => [...l].reduce((n, ch) => n + (/[　-鿿＀-￯]/.test(ch) ? 2 : 1), 0)), t.lines);
  assert.equal(new Set(widths).size, 1, `pipes line up by display width: ${widths}`);

  // Tab / Shift-Tab: next and previous cell, selecting its content.
  await view((v) => v.dispatch({ selection: { anchor: v.state.doc.line(5).from + 3 } })); // inside "Apple"
  await press("Tab");
  assert.equal(await selected(), "3");
  await press("Tab");
  assert.equal(await selected(), "赤い");
  await press("Tab");
  assert.equal(await selected(), "[[Pear\\|the pear]]", "Tab wraps to the next row");
  await press("Shift+Tab");
  assert.equal(await selected(), "赤い", "Shift-Tab goes back across the row");

  // Typing in a cell, then Tab: the table stays valid and padded.
  await press("Shift+Tab");
  await press("Shift+Tab");
  assert.equal(await selected(), "**Apple**");
  await page.keyboard.type("Apple pie, \\| two");
  await press("Tab");
  t = tableOf(await text());
  assert.deepEqual(t.rows[1], ["Apple pie, \\| two", "3", "赤い"]);

  // Enter moves down a column; in the last row it adds a row, and never breaks a row.
  const rowsBefore = t.rows.length;
  await view((v) => v.dispatch({ selection: { anchor: v.state.doc.line(5).from + 3 } }));
  await press("Enter");
  await press("Enter");
  await press("Enter");
  t = tableOf(await text());
  assert.equal(t.rows.length, rowsBefore + 1, "Enter in the last row adds a row");
  assert.deepEqual(t.rows.at(-1), ["", "", ""]);
  await page.keyboard.type("new");
  await press("Tab");
  await page.keyboard.type("7");
  t = tableOf(await text());
  assert.deepEqual(t.rows.at(-1), ["new", "7", ""]);

  // Rows and columns, alignment.
  await press("Control+Alt+ArrowRight"); // column to the right of Qty
  t = tableOf(await text());
  assert.equal(t.rows[0].length, 4);
  assert.equal(t.rows[0][2], "", "the new column is empty");
  await press("Control+Alt+r");
  t = tableOf(await text());
  assert.equal(t.delimiter[2].endsWith(":") && !t.delimiter[2].startsWith(":"), true, "the new column is right-aligned");
  await press("Control+Alt+Shift+Backspace");
  t = tableOf(await text());
  assert.equal(t.rows[0].length, 3, "delete column");
  await press("Control+Alt+Backspace");
  t = tableOf(await text());
  assert.equal(t.rows.at(-1)[0], "Plum", "delete row removed the new row");
  await press("Control+Alt+ArrowUp");
  t = tableOf(await text());
  assert.equal(t.rows.length, rowsBefore + 1, "add row above");
  assert.deepEqual(t.rows.at(-2), ["", "", ""], "the empty row is above the cursor's row");

  // The text outside the table is untouched.
  const doc = await text();
  assert.ok(doc.startsWith("Intro paragraph before the table.\n\n"), "text before the table");
  assert.ok(doc.endsWith("\n\nClosing paragraph after the table."), "text after the table");

  // Leaving the table renders it again, with the edits.
  await view((v) => v.dispatch({ selection: { anchor: 3 } }));
  await page.locator(".cm-lp-table").waitFor();
  const after = await page.evaluate(() => [...document.querySelectorAll(".cm-lp-table tr")].map((tr) => tr.children[0].textContent));
  assert.ok(after.includes("Apple pie, | two"), `the edited cell is rendered: ${after}`);
  // ArrowDown from the paragraph above enters the table (reveals its raw lines).
  await view((v) => v.dispatch({ selection: { anchor: v.state.doc.line(1).to } }));
  await press("ArrowDown");
  await press("ArrowDown");
  assert.equal(await page.locator(".cm-lp-table").count(), 0, "arrowing into the table reveals it");

  assert.deepEqual(problems, [], "no page errors");
  console.log("live-preview tables e2e: ok");
} finally {
  await browser.close();
  if (server) {
    try {
      process.kill(-server.pid);
    } catch {
      /* already gone */
    }
  }
}

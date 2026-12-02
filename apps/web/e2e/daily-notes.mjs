// Proves P1-13's "Done when": a daily note is created from a template with the date filled in.
// Creates a vault, writes a template note, sets the daily notes and templates settings in the
// Settings dialog (they land in .obsidian/daily-notes.json and templates.json and survive a
// reload), runs "Open today's daily note" from the palette, and checks the note's path and text
// with today's date (computed here, in the browser's time zone). Also: running it again opens
// the same note, and "Insert template" puts a template at the cursor.
// Usage: pnpm --filter web build && node e2e/daily-notes.mjs   (starts `vite preview` unless E2E_URL is set)
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { row, rowPaths } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4431;
const url = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;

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

  const editorText = async (path) => {
    const box = page.getByRole("textbox", { name: `Editing ${path}` });
    await box.waitFor();
    await page.locator(".cm-editor[data-doc-sync='synced']").waitFor();
    return box.evaluate((el) => [...el.querySelectorAll(".cm-line")].map((l) => l.textContent).join("\n"));
  };
  const runFromPalette = async (query) => {
    await page.keyboard.press("Control+p");
    const palette = page.getByTestId("palette");
    await palette.waitFor();
    await page.getByTestId("palette-input").fill(query);
    await page.keyboard.press("Enter");
    await palette.waitFor({ state: "detached" });
  };

  await page.goto(url);
  await page.getByTestId("vault-picker").waitFor();
  await page.getByRole("button", { name: "Create vault" }).click();
  await page.getByRole("tree", { name: "Files" }).waitFor();

  // The template, made with the quick switcher (which makes its folder too).
  await page.keyboard.press("Control+o");
  await page.getByTestId("switcher").waitFor();
  await page.keyboard.type("Templates/Daily");
  await page.keyboard.press("Shift+Enter");
  await editorText("Templates/Daily.md");
  await page.getByRole("textbox", { name: "Editing Templates/Daily.md" }).click();
  await page.keyboard.type("Title: {{title}}");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Date: {{date}} / {{date:dddd, MMMM Do YYYY}}");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Written at {{time:HH}}h");
  await page.locator(".cm-editor[data-doc-sync='synced']").waitFor();
  const template = await editorText("Templates/Daily.md");
  assert.equal(template, "Title: {{title}}\nDate: {{date}} / {{date:dddd, MMMM Do YYYY}}\nWritten at {{time:HH}}h");

  // The settings dialog writes .obsidian/daily-notes.json and templates.json.
  const setSettings = async () => {
    await page.keyboard.press("Control+,");
    const box = page.getByTestId("daily-settings");
    await box.waitFor();
    await page.getByLabel("Daily note folder").fill("Journal/Daily");
    await page.getByLabel("Daily note date format").fill("YYYY-MM-DD");
    await page.getByLabel("Daily note template").fill("Templates/Daily");
    await page.getByLabel("Template folder").fill("Templates");
    await page.getByLabel("Template folder").blur();
    await page.getByRole("button", { name: "Close", exact: true }).click();
  };
  await setSettings();

  // The core keeps writes for a moment before they reach OPFS (writeDebounceMs); let them land.
  await page.waitForTimeout(1500);

  // Reload: the settings come back from the vault's files.
  await page.reload();
  await page.getByRole("tree", { name: "Files" }).waitFor();
  await page.keyboard.press("Control+,");
  await page.getByTestId("daily-settings").waitFor();
  await page.waitForFunction(() => document.querySelector('[aria-label="Daily note folder"]')?.value === "Journal/Daily");
  assert.equal(await page.getByLabel("Daily note template").inputValue(), "Templates/Daily");
  assert.equal(await page.getByLabel("Template folder").inputValue(), "Templates");
  assert.equal(await page.getByLabel("Template date format").inputValue(), "YYYY-MM-DD");
  await page.getByRole("button", { name: "Close", exact: true }).click();
  await page.locator("dialog.settings").waitFor({ state: "detached" });

  // Today, in the browser's time zone.
  const d = await page.evaluate(() => {
    const n = new Date();
    return {
      y: n.getFullYear(),
      m: n.getMonth(),
      day: n.getDate(),
      weekday: n.toLocaleDateString("en-US", { weekday: "long" }),
      month: n.toLocaleDateString("en-US", { month: "long" }),
    };
  });
  const pad = (n) => String(n).padStart(2, "0");
  const iso = `${d.y}-${pad(d.m + 1)}-${pad(d.day)}`;
  const ord = (n) => `${n}${n % 100 >= 11 && n % 100 <= 13 ? "th" : ["th", "st", "nd", "rd"][n % 10 > 3 ? 0 : n % 10]}`;
  const long = `${d.weekday}, ${d.month} ${ord(d.day)} ${d.y}`;

  await runFromPalette("Open today's daily note");
  const path = `Journal/Daily/${iso}.md`;
  const text = await editorText(path);
  const m = /^Title: (.+)\nDate: (.+) \/ (.+)\nWritten at (\d\d)h$/.exec(text);
  assert.ok(m, `the note has the template's shape: ${JSON.stringify(text)}`);
  assert.equal(m[1], iso, "{{title}} is the note's name");
  assert.equal(m[2], iso, "{{date}}");
  assert.equal(m[3], long, "{{date:FORMAT}}");
  assert.ok(Number(m[4]) < 24, "{{time:HH}}");
  assert.ok(!text.includes("{{"), "no variable is left");
  assert.ok((await rowPaths(page)).includes(path) || (await row(page, "Journal").count()) > 0, "the folders show in the tree");

  // Again: the same note opens, not a second one (and its text is not reset).
  await page.getByRole("textbox", { name: `Editing ${path}` }).click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type(" and more");
  await page.locator(".cm-editor[data-doc-sync='synced']").waitFor();
  await runFromPalette("Open today's daily note");
  assert.equal(await editorText(path), `${text} and more`);
  assert.equal(await page.getByRole("tablist").getByRole("tab", { name: new RegExp(iso) }).count(), 1);

  // Insert template at the cursor.
  await page.getByRole("textbox", { name: `Editing ${path}` }).click();
  await page.keyboard.press("Control+End");
  await page.keyboard.press("Enter");
  await runFromPalette("Insert template");
  await page.getByTestId("template-picker").waitFor();
  await page.locator('[data-testid="template-picker"] .picker-name').first().waitFor();
  assert.deepEqual((await page.locator('[data-testid="template-picker"] .picker-name').allTextContents()).map((t) => t.trim()), ["Daily"]);
  await page.keyboard.press("Enter");
  await page.getByTestId("template-picker").waitFor({ state: "detached" });
  await page.waitForFunction((n) => document.querySelectorAll(".cm-line").length >= n, 6);
  const after = await editorText(path);
  // The hour is the time of insertion, which may be a later hour than the note's.
  const [, head, hour] = /^([\s\S]*\nWritten at )(\d\d)h$/.exec(after) ?? [];
  assert.equal(head, `${text} and more\nTitle: ${iso}\nDate: ${iso} / ${long}\nWritten at `, "the template went in at the cursor");
  assert.ok(Number(hour) < 24);
  assert.ok(!after.includes("{{"));

  assert.deepEqual(problems, []);
  console.log("PASS daily notes: today's note is created from the template with the date filled in, settings persist, templates insert");
} finally {
  await browser.close();
  await server?.close();
}

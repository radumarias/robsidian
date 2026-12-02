// Proves P1-06c's "autocomplete lists notes, headings and aliases", end to end with the real
// core: a vault is made in the browser (OPFS) with notes that have aliases and headings; typing
// `[[` in a note offers them, a heading list follows `Note#`, and picking one writes the shortest
// link form. Also: links the core says are not there are drawn dashed, Ctrl-click opens a note at
// its heading or makes a missing one, and an embedded note is drawn from the core's text, with a
// note that embeds itself caught.
// Usage: pnpm --filter web build && node e2e/live-preview-links.mjs
// Starts `vite preview` itself unless E2E_URL is set.
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { openFromTree, row } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4397;
const base = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;

let server;
if (!process.env.E2E_URL) {
  server = spawn("pnpm", ["exec", "vite", "preview", "--port", String(PORT), "--strictPort", "--host", "127.0.0.1"], { stdio: "ignore", detached: true });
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

const ROADMAP = "---\naliases: [Route map]\n---\n# Roadmap\n\n## Goals\n\nGoal text. ^g1\n\n## Milestones\n\n### Alpha\n\nlast\n";
const ADA = "---\naliases: [Ada, Countess]\n---\nFirst programmer.\n";

const browser = await chromium.launch();
try {
  const ctx = await browser.newContext({ viewport: { width: 1400, height: 900 }, colorScheme: "light" });
  const page = await ctx.newPage();
  const problems = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  await page.goto(base);
  await page.getByTestId("vault-picker").waitFor({ timeout: 15000 });
  await page.getByLabel("Create your first vault").fill("Links");
  await page.getByRole("button", { name: "Create vault" }).click();
  const tree = page.getByRole("tree", { name: "Files" });
  await tree.waitFor({ timeout: 15000 });

  const until = async (check, what, ms = 15000) => {
    const end = Date.now() + ms;
    let last;
    while (Date.now() < end) {
      last = await check();
      if (last) return last;
      await page.waitForTimeout(100);
    }
    assert.fail(`timed out: ${what}`);
  };
  const newNote = async (name) => {
    await tree.click({ button: "right", position: { x: 100, y: 390 } });
    await page.getByRole("menu", { name: "File actions" }).getByRole("menuitem", { name: "New note" }).click();
    const input = page.getByRole("textbox", { name: "Rename Untitled" });
    await input.fill(name);
    await input.press("Enter");
    await row(page, `${name}.md`).waitFor();
  };
  const editor = (path) => page.getByRole("textbox", { name: `Editing ${path}` });
  const view = (path) => editor(path).evaluateHandle((el) => el.cmTile.root.view);
  const text = (path) => editor(path).evaluate((el) => el.cmTile.root.view.state.doc.toString());
  const head = (path) => editor(path).evaluate((el) => el.cmTile.root.view.state.selection.main.head);
  /** Replace the note's text (as a paste would), once its document has arrived from the core. */
  const setText = async (path, content) => {
    await editor(path).waitFor();
    await page.locator(".cm-editor[data-doc-sync='synced']").waitFor();
    await editor(path).evaluate((el, content) => {
      const v = el.cmTile.root.view;
      v.dispatch({ changes: { from: 0, to: v.state.doc.length, insert: content }, selection: { anchor: content.length } });
    }, content);
    await page.locator(".cm-editor[data-doc-sync='synced']").waitFor();
  };

  // The notes: one with an alias and headings, one with two aliases, and the one we write in.
  await newNote("Roadmap");
  await setText("Roadmap.md", ROADMAP);
  await newNote("Ada Lovelace");
  await setText("Ada Lovelace.md", ADA);
  await newNote("Welcome");
  await editor("Welcome.md").waitFor();
  await page.locator(".cm-editor[data-doc-sync='synced']").waitFor();

  const popup = page.locator(".cm-tooltip-autocomplete");
  const options = () => popup.locator("li[role='option']").evaluateAll((els) =>
    els.map((e) => [".cm-completionLabel", ".cm-completionDetail"].map((c) => e.querySelector(c)?.textContent ?? "").join(" ").trim()),
  );
  /** Type `[[` and read the popup, trying again until the core's index has the aliases. */
  const openList = async (prefix, expect) => {
    for (let attempt = 0; attempt < 40; attempt++) {
      await page.keyboard.type(prefix);
      await page.waitForTimeout(250);
      const shown = (await popup.count()) ? await options() : [];
      if (expect(shown)) return shown;
      for (let i = 0; i < prefix.length; i++) await page.keyboard.press("Backspace");
      await page.keyboard.press("Escape");
      await page.waitForTimeout(250);
    }
    assert.fail(`the list after ${prefix} never had what was expected`);
  };

  await editor("Welcome.md").click();
  await page.keyboard.type("See ");

  // `[[`: notes and aliases, and what the closing brackets the editor added.
  const first = await openList("[[", (l) => l.some((o) => o.startsWith("Route map")) && l.some((o) => o.startsWith("Countess")));
  assert.ok(first.some((o) => o.startsWith("Roadmap")), `notes are listed: ${first}`);
  assert.ok(first.some((o) => o.startsWith("Ada Lovelace")), `notes are listed: ${first}`);
  assert.ok(first.some((o) => o.startsWith("Welcome")), `this note is listed: ${first}`);
  assert.ok(first.some((o) => o.includes("alias of Roadmap.md")), `an alias says whose it is: ${first}`);
  assert.equal(await text("Welcome.md"), "See [[]]", "typing [[ makes the pair");

  // Narrowing, and picking an alias: the link shows the alias and names the note.
  await page.keyboard.type("Ad");
  await until(async () => (await options())[0]?.startsWith("Ada Lovelace"), "the note comes before its alias");
  const ad = await options();
  assert.ok(ad[1]?.startsWith("Ada") && ad[1].includes("alias of Ada Lovelace.md"), `the alias follows: ${ad}`);
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  assert.equal(await text("Welcome.md"), "See [[Ada Lovelace|Ada]]");
  assert.equal(await head("Welcome.md"), "See [[Ada Lovelace|Ada]]".length, "the cursor goes past the closing brackets");

  // `#`: the headings of the note, filtered by what follows. Picking one writes it.
  await page.keyboard.type(" and ");
  await openList("[[Roadmap#", (l) => l.length >= 4);
  const headings = await options();
  assert.deepEqual(
    headings.map((h) => h.split(" ")[0]),
    ["Roadmap", "Goals", "Milestones", "Alpha"],
    `every heading of the note, in order: ${headings}`,
  );
  await page.keyboard.type("Go");
  await until(async () => (await options()).length === 1, "the list narrows to Goals");
  await page.keyboard.press("Enter");
  assert.equal(await text("Welcome.md"), "See [[Ada Lovelace|Ada]] and [[Roadmap#Goals]]");

  // `^`: the block ids of the note.
  await page.keyboard.type(" and ");
  await openList("[[Roadmap#^", (l) => l.length === 1);
  assert.ok((await options())[0].startsWith("g1"), "the block id is offered");
  await page.keyboard.press("Enter");
  assert.equal(await text("Welcome.md"), "See [[Ada Lovelace|Ada]] and [[Roadmap#Goals]] and [[Roadmap#^g1]]");

  // `![[` lists the same entries; a missing note is offered nothing and stays as typed.
  await page.keyboard.type(" and [[Nonexistent");
  await page.waitForTimeout(400);
  assert.equal(await popup.count(), 0, "nothing matches a made-up name");
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowRight");
  await page.keyboard.type("\n\n");
  await openList("![[", (l) => l.some((o) => o.startsWith("Roadmap")));
  await page.keyboard.type("Roa");
  await until(async () => {
    const l = await options();
    return l.length === 2 && l[0].startsWith("Roadmap");
  }, "the list narrows to the note and its alias");
  await page.keyboard.press("Enter");
  await page.keyboard.type("\n\nThe end.");
  assert.ok((await text("Welcome.md")).endsWith("\n\n![[Roadmap]]\n\nThe end."), `the embed is written: ${JSON.stringify(await text("Welcome.md"))}`);

  // Drawn: the made-up note is dashed, the others are not; the embed shows Roadmap's own text.
  await until(async () => (await page.locator(".cm-lp-unresolved").count()) === 1, "one unresolved link");
  assert.equal((await page.locator(".cm-lp-unresolved").first().textContent()).trim(), "Nonexistent");
  assert.ok((await page.locator(".cm-lp-wikilink:not(.cm-lp-unresolved)").count()) >= 3, "the others are plain links");
  await until(async () => (await page.locator(".cm-lp-embed-note .cm-lp-embed-body .cm-content").count()) === 1, "the embed is drawn");
  const embedded = await page.locator(".cm-lp-embed-note .cm-lp-embed-body .cm-content").textContent();
  assert.ok(embedded.includes("Milestones") && embedded.includes("Goal text."), `the embed shows the note: ${embedded}`);
  assert.ok(!embedded.includes("aliases"), "without its properties");

  // Ctrl-click: a link with a heading opens the note there; a missing note is made.
  await page.locator(".cm-lp-wikilink", { hasText: "Roadmap > Goals" }).click({ modifiers: ["Control"] });
  await page.getByRole("tab", { name: /Roadmap/ }).waitFor();
  await until(async () => (await head("Roadmap.md")) === ROADMAP.indexOf("## Goals"), "the note opens at the heading");
  await page.getByRole("tab", { name: /Welcome/ }).click();
  await editor("Welcome.md").waitFor();
  await page.locator(".cm-lp-unresolved", { hasText: "Nonexistent" }).click({ modifiers: ["Control"] });
  await row(page, "Nonexistent.md").waitFor();
  await page.getByRole("tab", { name: /Nonexistent/ }).waitFor();
  assert.equal(await text("Nonexistent.md"), "", "an empty note was made");

  // The note that embeds itself: Roadmap embeds Welcome, which embeds Roadmap.
  await page.getByRole("tab", { name: /Roadmap/ }).click();
  await editor("Roadmap.md").waitFor();
  await setText("Roadmap.md", `${ROADMAP}\n![[Welcome]]\n\nend\n`);
  await page.getByRole("tab", { name: /Welcome/ }).click();
  await editor("Welcome.md").waitFor();
  await page.locator(".cm-lp-embed-note").waitFor();
  await until(async () => (await page.locator(".cm-lp-embed-placeholder", { hasText: "Embeds itself" }).count()) === 1, "the cycle is caught");

  assert.deepEqual(problems, [], "no page errors");
  console.log("links and autocomplete end-to-end checks pass");
} finally {
  await browser.close();
  if (server) process.kill(-server.pid);
}

// Proves P1-10's "Done when": the tags, aliases, backlinks, outgoing links and outline panels
// match fixtures/vaults/expected-queries.json (and expected-links.json for outgoing links) on the
// sample vault, refresh when a note changes, and open and scroll notes when clicked.
// Usage: pnpm --filter web build && node e2e/index-panels.mjs   (starts `vite preview` unless E2E_URL is set)
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import { openSampleVault, SAMPLE_DIR } from "./lib/fixture-vault.mjs";
import { openFromTree } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4394;
const url = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;
const expected = JSON.parse(readFileSync(new URL("../../../fixtures/vaults/expected-queries.json", import.meta.url), "utf8"));
const expectedLinks = JSON.parse(readFileSync(new URL("../../../fixtures/vaults/expected-links.json", import.meta.url), "utf8"));

let server;
if (!process.env.E2E_URL) {
  const { preview } = await import("vite");
  server = await preview({ preview: { port: PORT, strictPort: true, host: "127.0.0.1" } });
}

/** Retry `fn` until it stops throwing: a panel refreshes after the core answers. */
async function eventually(fn, what, ms = 15000) {
  const end = Date.now() + ms;
  let last;
  for (;;) {
    try {
      return await fn();
    } catch (e) {
      last = e;
      if (Date.now() > end) throw new Error(`${what}: ${last.message}`);
      await new Promise((r) => setTimeout(r, 100));
    }
  }
}

const browser = await chromium.launch();
try {
  const ctx = await browser.newContext({ viewport: { width: 1400, height: 900 }, colorScheme: "light" });
  const problems = [];
  const page = await openSampleVault(ctx, url);
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));

  const right = page.locator('aside[aria-label="Right sidebar"]');
  const showPanel = async (name) => {
    await page.locator('[role="toolbar"][aria-label="Right sidebar panels"]').getByRole("button", { name, exact: true }).click();
    await page.getByRole("heading", { name, exact: true, level: 2 }).waitFor();
  };
  const openNote = async (path) => {
    await openFromTree(page, path);
    await page.getByRole("textbox", { name: `Editing ${path}` }).waitFor();
  };

  // ---- Outline: every note of the fixture ----
  await showPanel("Outline");
  for (const [path, headings] of Object.entries(expected.outlines)) {
    await openNote(path);
    await eventually(async () => {
      const got = await right.getByTestId("heading").evaluateAll((els) => els.map((e) => [Number(e.dataset.level), e.textContent]));
      assert.deepEqual(got, headings.map((h) => [h.level, h.text]), path);
    }, `outline of ${path}`);
  }

  // Clicking a heading scrolls the editor there (the cursor goes to the heading's line).
  await openNote("Meetings/2026-11-28 Team Sync.md");
  await right.getByTestId("heading").filter({ hasText: "Action items" }).click();
  await eventually(async () => {
    const at = await page.evaluate(() => {
      const sel = getSelection();
      return sel?.anchorNode?.parentElement?.closest(".cm-line")?.textContent ?? "";
    });
    assert.match(at, /Action items/);
  }, "cursor on the clicked heading");

  // ---- Backlinks, linked and unlinked ----
  await showPanel("Backlinks");
  // (Attachments in the fixture also have backlinks; the tree opens them as notes, which is the
  // file tree's to fix, so this loop covers the notes.)
  for (const path of Object.keys(expected.backlinks).filter((p) => p.endsWith(".md"))) {
    await openNote(path);
    const want = expected.backlinks[path];
    await eventually(async () => {
      const got = await right.getByTestId("backlink").evaluateAll((els) => els.map((e) => [e.dataset.from, e.textContent]));
      assert.deepEqual(got.map((g) => g[0]), want.map((w) => w.from), `${path}: sources in order`);
      want.forEach((w, i) => {
        const text = got[i][1];
        if (w.link.endsWith(":")) assert.ok(text.startsWith(w.link), `${path}: property link ${w.link} in "${text}"`);
        else assert.ok(text.includes(w.link), `${path}: "${text}" shows ${w.link}`);
      });
      assert.equal(await right.locator('[aria-label="Backlinks"] > li').count(), new Set(want.map((w) => w.from)).size, `${path}: one group per source`);
    }, `backlinks of ${path}`);
  }
  // A note with none.
  await openNote("Notes/Empty.md");
  await eventually(async () => assert.equal(await right.getByTestId("backlink").count(), 0), "no backlinks");

  for (const [path, want] of Object.entries(expected.mentions)) {
    await openNote(path);
    const toggle = right.getByRole("button", { name: /Unlinked mentions/ });
    if ((await toggle.getAttribute("aria-expanded")) !== "true") await toggle.click();
    await eventually(async () => {
      const got = await right.getByTestId("mention").evaluateAll((els) => els.map((e) => [e.dataset.in, e.dataset.name, e.querySelector("mark")?.textContent]));
      assert.deepEqual(got, want.map((w) => [w.in, w.name, w.text]), `mentions of ${path}`);
    }, `mentions of ${path}`);
  }

  // Clicking a linked mention opens its note and puts the cursor on the link.
  await openNote("Welcome.md");
  await right.getByRole("button", { name: /Unlinked mentions/ }).click(); // collapse again
  const fromEmbeds = right.getByTestId("backlink").filter({ hasText: "![[Welcome#Where to go next]]" });
  await fromEmbeds.click();
  await page.getByRole("textbox", { name: "Editing Reference/Embeds.md" }).waitFor();
  await eventually(async () => {
    const line = await page.evaluate(() => getSelection()?.anchorNode?.parentElement?.closest(".cm-line")?.textContent ?? "");
    assert.ok(line.includes("Welcome#Where to go next"), `cursor line: ${line}`);
  }, "cursor on the backlink");

  // ---- Outgoing links, against expected-links.json and the unresolved list ----
  await showPanel("Outgoing links");
  const notesToCheck = ["Welcome.md", "Daily/2026-11-30.md", "Reference/Links Showcase.md", "Books/Deep Work.md", "Projects/Robsidian Roadmap.md", "People/Ada Lovelace.md"];
  for (const path of notesToCheck) {
    await openNote(path);
    const want = expectedLinks.notes[path];
    const wantResolved = want.filter((l) => l.to !== null).map((l) => l.to).sort();
    const wantUnresolved = want.filter((l) => l.to === null).length;
    await eventually(async () => {
      const got = (await right.getByTestId("outgoing-link").evaluateAll((els) => els.map((e) => e.title))).sort();
      assert.deepEqual(got, wantResolved, `${path}: resolved links`);
      assert.equal(await right.getByTestId("unresolved-link").count(), wantUnresolved, `${path}: unresolved links`);
    }, `outgoing links of ${path}`);
  }
  for (const [from, labels] of Object.entries(Object.groupBy(expected.unresolved, (u) => u.from))) {
    await openNote(from);
    await eventually(async () => {
      const got = await right.getByTestId("unresolved-link").allTextContents();
      for (const l of labels) assert.ok(got.some((g) => decodeURIComponent(l.link).includes(g.split("#")[0])), `${from}: ${l.link} among ${got}`);
      assert.equal(got.length, labels.length, `${from}: unresolved count`);
    }, `unresolved of ${from}`);
  }

  // ---- Aliases ----
  await showPanel("Aliases");
  await openNote("People/Ada Lovelace.md");
  await eventually(async () => {
    const mine = await right.getByTestId("note-alias").allTextContents();
    assert.deepEqual(mine.sort(), expected.aliases.filter((a) => a.note === "People/Ada Lovelace.md").map((a) => a.alias).sort());
    const all = await right.getByTestId("vault-alias").evaluateAll((els) => els.map((e) => `${e.textContent}|${e.title}`));
    assert.deepEqual(all.sort(), expected.aliases.map((a) => `${a.alias}|${a.note}`).sort());
  }, "aliases");

  // ---- Tags ----
  await showPanel("Tags");
  await eventually(async () => {
    const got = await right.locator('[role="treeitem"][data-tag]').evaluateAll((els) => els.map((e) => [e.dataset.tag, Number(e.querySelector(".ix-count").textContent)]));
    const byName = new Map(got);
    for (const t of expected.tags) assert.equal(byName.get(t.name), t.count, `tag ${t.name}`);
    assert.equal(got.length, expected.tags.length, "the tree holds exactly the tags");
  }, "tag tree");
  // The tree nests: `deeply/nested/tag/here` sits four levels down, and collapsing hides its children.
  assert.equal(await right.locator('[data-tag="deeply/nested/tag/here"]').getAttribute("aria-level"), "4");
  await right.getByRole("button", { name: "Collapse deeply", exact: true }).click();
  assert.equal(await right.locator('[data-tag="deeply/nested"]').count(), 0);
  await right.getByRole("button", { name: "Expand deeply", exact: true }).click();
  // Click a tag: the notes that use it (children included).
  for (const tag of ["project", "meeting", "a/b"]) {
    await right.locator(`[data-tag="${tag}"] .ix-tag-name`).click();
    await eventually(async () => {
      const got = await right.getByTestId("tagged-file").allTextContents();
      assert.deepEqual(got, expected.filesWithTag[tag], `notes tagged ${tag}`);
    }, `files with ${tag}`);
  }
  await right.getByTestId("tagged-file").first().click();
  await page.getByRole("textbox", { name: `Editing ${expected.filesWithTag["a/b"][0]}` }).waitFor();

  // ---- Panels refresh when a note changes: no reload, no polling ----
  await showPanel("Outline");
  await openNote("Notes/Empty.md");
  await eventually(async () => assert.equal(await right.getByTestId("heading").count(), 0), "empty outline");
  const box = page.getByRole("textbox", { name: "Editing Notes/Empty.md" });
  await box.click();
  await page.keyboard.type("# Fresh heading\n\n## Second\n");
  await eventually(async () => {
    assert.deepEqual(await right.getByTestId("heading").allTextContents(), ["Fresh heading", "Second"]);
  }, "outline follows typing");
  await showPanel("Tags");
  await box.click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type("\n#brand-new/leaf\n");
  await eventually(async () => assert.equal(await right.locator('[data-tag="brand-new/leaf"]').count(), 1), "new tag appears");

  // ---- Every panel is a command in the palette ----
  for (const [name, heading] of [["Backlinks", "Backlinks"], ["Outgoing links", "Outgoing links"], ["Tags", "Tags"], ["Aliases", "Aliases"], ["Outline", "Outline"]]) {
    await showPanel(heading === "Outline" ? "Backlinks" : "Outline"); // move away first
    await page.keyboard.press("Escape");
    await page.keyboard.press("Control+p");
    await page.getByTestId("palette").waitFor();
    await page.getByTestId("palette-input").fill(`Sidebar: Show ${name}`);
    await page.keyboard.press("Enter");
    await page.getByTestId("palette").waitFor({ state: "detached" });
    await page.getByRole("heading", { name: heading, exact: true, level: 2 }).waitFor();
  }

  assert.deepEqual(problems, [], "no page errors");
  console.log("index-panels e2e ok");
} finally {
  await browser.close();
  await server?.close();
}

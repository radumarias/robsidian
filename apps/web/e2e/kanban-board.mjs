// Proves P5-04b's "Done when": a card dragged between lanes changes only its lines in the note, and
// the file still parses as the same board. The fixture is the core's own project board
// (crates/core/tests/fixtures/kanban/project.md). The test opens it in a real vault, drags with real
// pointer input, and reads the note's text and the board back through the core, which parses it
// with the same reader Obsidian-format boards go through.
//
// It also checks the other ways a board moves (a card into the Complete lane, a lane, the
// checkbox, a new card), that the Markdown source shows the same text (one Yjs document), and that
// card text is drawn as text, never as HTML.
// Usage: pnpm --filter web build && node e2e/kanban-board.mjs   (starts `vite preview` unless E2E_URL is set)
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import { openFromTree } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4398;
const url = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;
const FIXTURE = readFileSync(new URL("../../../crates/core/tests/fixtures/kanban/project.md", import.meta.url), "utf8");
const PATH = "Project board.md";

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
  await page.getByLabel("Create your first vault").fill("Boards");
  await page.getByRole("button", { name: "Create vault" }).click();
  await page.getByRole("tree", { name: "Files" }).waitFor({ timeout: 15000 });

  // The fixture board, and a note with a card that tries to be HTML.
  const hostile = FIXTURE.replace("- [ ] Review PR 98 #review", "- [ ] <img src=x onerror=\"window.__pwned=1\"> **bold** #review");
  await page.evaluate(
    async ({ path, text }) => {
      await window.__robsidianCore.request({ type: "createNote", path, text });
    },
    { path: PATH, text: hostile },
  );

  // The core's view of the note: its text, and the board it parses.
  const read = () =>
    page.evaluate(async (path) => {
      const core = window.__robsidianCore;
      const id = (await core.request({ type: "idForPath", path })).value;
      const text = (await core.request({ type: "readText", id })).value;
      const board = (await core.request({ type: "kanbanBoard", id })).value;
      return { text, board };
    }, PATH);
  const shape = (board) => ({
    lanes: board.lanes.map((l) => l.title),
    cards: board.lanes.map((l) => l.cards.map((c) => c.text)),
  });
  const cardsOf = (board) => board.lanes.flatMap((l) => l.cards.map((c) => c.text)).sort();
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

  await openFromTree(page, PATH);
  const board = page.getByTestId("kanban-board");
  await board.waitFor({ timeout: 15000 });
  const lane = (title) => page.getByRole("region", { name: `Lane ${title}` });
  const card = (laneTitle, text) => lane(laneTitle).getByTestId("kanban-card").filter({ hasText: text });

  // ---- The board: lanes and cards, text drawn as text ----
  const lanes = await page.locator(".kb-lane-title").allTextContents();
  assert.deepEqual(lanes, ["Backlog", "In progress", "Done"]);
  assert.equal(await lane("Backlog").getByTestId("kanban-card").count(), 3);
  assert.equal(await lane("In progress").getByTestId("kanban-card").count(), 2);
  assert.equal(await lane("Done").getByTestId("kanban-card").count(), 2);
  assert.equal(await page.evaluate(() => window.__pwned), undefined, "card text never runs as HTML");
  assert.equal(await card("In progress", "bold").locator("strong").count(), 1, "inline Markdown is drawn");
  assert.equal(await card("In progress", "bold").locator("img").count(), 0, "a raw HTML tag is text, not an element");
  assert.ok((await card("In progress", "<img").textContent()).includes("<img"), "the tag is shown as text");
  const before = await read();
  assert.equal(before.text, hostile, "opening the board changes nothing");

  // ---- Done when: a card dragged between lanes changes only its lines ----
  // "Research CRDT libraries" has a block id, a continuation line and a nested list: five lines.
  const CARD = ["- [ ] Research CRDT libraries ^research1", "    Compare `yrs` and `automerge`.", "    ", "    - [ ] read the Yjs internals paper", "    - [x] list the candidates"];
  const lineList = (t) => t.split("\n");
  const at = (lines, block) => lines.findIndex((_, i) => block.every((b, k) => lines[i + k] === b));
  const old = lineList(before.text);
  assert.notEqual(at(old, CARD), -1, "the fixture has the card's lines");

  const target = card("In progress", "Write the Kanban parser");
  await card("Backlog", "Research CRDT libraries").dragTo(target, { targetPosition: { x: 40, y: 3 } });
  const after = await eventually(async () => {
    const r = await read();
    assert.notEqual(r.text, before.text, "the note has not changed yet");
    return r;
  }, "the drag reaches the note");

  const now = lineList(after.text);
  // Every other line is where it was, in order.
  const without = (lines) => {
    const i = at(lines, CARD);
    assert.notEqual(i, -1, "the card's lines are in the note, unchanged");
    return [...lines.slice(0, i), ...lines.slice(i + CARD.length)];
  };
  assert.deepEqual(without(now), without(old), "only the dragged card's lines moved");
  // The card's lines are now inside "In progress", before its first card.
  const where = at(now, CARD);
  assert.ok(where > now.indexOf("## In progress (2)") && where < now.indexOf("- [ ] Write the Kanban parser [[Kanban format]] #core"));
  // The file is still the same board: same lanes, same cards, the card in its new lane.
  assert.deepEqual(shape(after.board).lanes, shape(before.board).lanes);
  assert.deepEqual(cardsOf(after.board), cardsOf(before.board));
  const moved = shape(after.board).cards;
  assert.equal(moved[0].length, 2);
  assert.equal(moved[1].length, 3);
  assert.ok(moved[1][0].startsWith("Research CRDT libraries"));
  assert.deepEqual(shape(after.board).cards[2], shape(before.board).cards[2], "Done is untouched");
  // The view shows it.
  await eventually(async () => assert.equal(await lane("In progress").getByTestId("kanban-card").count(), 3), "the view follows");
  assert.equal(await lane("Backlog").getByTestId("kanban-card").count(), 2);

  // ---- A card into the Complete lane is checked: one character of the file changes ----
  await card("In progress", "bold").dragTo(lane("Done").getByTestId("kanban-card").first(), { targetPosition: { x: 40, y: 3 } });
  const done = await eventually(async () => {
    const r = await read();
    assert.notEqual(r.text, after.text);
    return r;
  }, "the second drag reaches the note");
  assert.equal(done.board.lanes[2].cards[0].checked, true);
  assert.equal(lineList(done.text).length, lineList(after.text).length, "a move keeps the line count");
  // What differs, as a multiset of lines: the moved card's line, unchecked before and checked now.
  const minus = (xs, ys) => {
    const left = [...ys];
    return xs.filter((x) => {
      const i = left.indexOf(x);
      if (i < 0) return true;
      left.splice(i, 1);
      return false;
    });
  };
  const gone = minus(lineList(after.text), lineList(done.text));
  const fresh = minus(lineList(done.text), lineList(after.text));
  assert.deepEqual(gone, ['- [ ] <img src=x onerror="window.__pwned=1"> **bold** #review']);
  assert.deepEqual(fresh, ['- [x] <img src=x onerror="window.__pwned=1"> **bold** #review']);
  assert.deepEqual(cardsOf(done.board), cardsOf(before.board));

  // ---- A lane drags too ----
  await page.getByTestId("kanban-lane-handle-2").dragTo(page.getByTestId("kanban-lane-handle-0"), { targetPosition: { x: 20, y: 10 } });
  const laned = await eventually(async () => {
    const r = await read();
    assert.deepEqual(shape(r.board).lanes[0], "Done");
    return r;
  }, "the lane moved");
  assert.deepEqual(shape(laned.board).lanes, ["Done", "Backlog", "In progress"]);
  assert.deepEqual(cardsOf(laned.board), cardsOf(before.board));
  assert.ok(laned.text.endsWith(before.text.slice(before.text.indexOf("***"))), "the archive and the settings stay at the end");

  // ---- Checkbox and a new card ----
  await card("Backlog", "Call with").getByRole("checkbox").click();
  await eventually(async () => assert.equal((await read()).board.lanes[1].cards.at(-1).checked, true), "the card is checked");
  await lane("Backlog").getByRole("button", { name: "Add a card" }).click();
  await page.getByLabel("New card in Backlog").fill("Ship the board view #ui");
  await page.getByLabel("New card in Backlog").press("Enter");
  const added = await eventually(async () => {
    const r = await read();
    assert.equal(r.board.lanes[1].cards.at(-1).text, "Ship the board view #ui");
    return r;
  }, "the card is added");
  assert.deepEqual(added.board.lanes[1].cards.at(-1).tags, ["ui"]);

  // ---- One Yjs document: the Markdown source is the same text, and an edit there reaches the board ----
  await page.getByRole("button", { name: "Markdown", exact: true }).click();
  const editor = page.getByRole("textbox", { name: `Editing ${PATH}` });
  await editor.waitFor();
  await page.waitForFunction(() => document.querySelector(".cm-content")?.getAttribute("aria-readonly") !== "true");
  const source = () => page.evaluate(() => document.querySelector(".cm-content").cmTile.root.view.state.doc.toString());
  assert.equal(await source(), added.text);
  await page.getByRole("button", { name: "Board", exact: true }).click();
  await board.waitFor();
  assert.equal(await lane("Backlog").getByTestId("kanban-card").filter({ hasText: "Ship the board view" }).count(), 1);

  assert.deepEqual(problems, []);
  console.log("kanban-board e2e passed");
} finally {
  await browser.close();
  await server?.close();
}

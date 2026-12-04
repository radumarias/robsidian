// Proves P3-09's "Done when": accepting part of a diff writes only that part. A proposal with three
// hunks is made through the core's worker protocol (the agent loop is not built yet, so `proposeEdit`
// stands in for the agent's tool). In the review panel one hunk is ticked and accepted: the note is the
// base plus exactly that hunk. After a real edit in the editor elsewhere, a second hunk is accepted
// and both changes are in the note; the rest is rejected. Ctrl-Z in the editor takes an accepted hunk
// back like a typed edit.
//
// It also checks the review rules of docs/design/agent-tools.md: the diff and the model's summary are
// plain text (a proposed image loads nothing), bidi and zero-width characters are shown as markers and
// are not in the page as themselves, a stale hunk is shown as stale and a refused accept says which
// hunk and writes nothing, and proposals for other notes are listed on request.
// Usage: pnpm --filter web build && node e2e/review-edits.mjs   (starts `vite preview` unless E2E_URL is set)
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { openFromTree } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4480;
const url = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;

let server;
if (!process.env.E2E_URL) {
  const { preview } = await import("vite");
  server = await preview({ preview: { port: PORT, strictPort: true, host: "127.0.0.1" } });
}

const PLAN = "# Plan\n- [ ] call Ana\n- [ ] book the train\n- [ ] pay rent\n\nNotes go here.\nThe end.\n";
const SECOND = "# Second\nalpha\nbeta\ngamma\n";
const THIRD = "# Third\none\ntwo\n";
const IMAGE = "http://127.0.0.1:9/pixel.png";
// A right-to-left override, a zero-width space and a word joiner inside the text a model proposes.
const SNEAKY = "beta\u202E\u200Bgniht\u2060";

const browser = await chromium.launch();
try {
  const ctx = await browser.newContext({ viewport: { width: 1500, height: 1000 }, colorScheme: "light" });
  const page = await ctx.newPage();
  const problems = [];
  const requested = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && !m.text().includes("net::ERR") && problems.push(`console: ${m.text()}`));
  page.on("request", (r) => requested.push(r.url()));
  await page.goto(`${url}?e2e=1`);
  await page.getByTestId("vault-picker").waitFor({ timeout: 15000 });
  await page.getByLabel("Create your first vault").fill("Reviews");
  await page.getByRole("button", { name: "Create vault" }).click();
  await page.getByRole("tree", { name: "Files" }).waitFor({ timeout: 15000 });

  const request = (req) =>
    page.evaluate(async (r) => (await window.__robsidianCore.request(r)).value, req);
  const textOf = (path) =>
    page.evaluate(async (p) => {
      const c = window.__robsidianCore;
      const id = (await c.request({ type: "idForPath", path: p })).value;
      return (await c.request({ type: "readText", id })).value;
    }, path);
  const create = (path, text) => request({ type: "createNote", path, text });
  const writeText = (path, text) =>
    page.evaluate(
      async ({ path, text }) => {
        await window.__robsidianCore.request({ type: "writeFile", path, bytes: new TextEncoder().encode(text), overwrite: true, modified: null });
      },
      { path, text },
    );
  const idOf = (path) => request({ type: "idForPath", path });
  const propose = async (path, edits, summary = null, append = null) =>
    request({ type: "proposeEdit", id: await idOf(path), request: { edits, append, summary } });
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

  await create("Plan.md", PLAN);
  await create("Second.md", SECOND);
  await create("Third.md", THIRD);

  const openNote = async (path) => {
    await openFromTree(page, path);
    await page.getByRole("textbox", { name: `Editing ${path}` }).waitFor();
    await page.locator(".cm-editor[data-doc-sync=synced]").first().waitFor();
  };
  const editorText = () => page.locator(".cm-content").first().innerText();
  await openNote("Plan.md");

  // ---- A proposal with three hunks leaves the note alone ----
  const proposal = await propose(
    "Plan.md",
    [
      { old: "call Ana", new: "call Bo" },
      { old: "book the train", new: "book the bus" },
      { old: "Notes go here.", new: "Notes live here." },
    ],
    "Three small fixes",
  );
  assert.equal(proposal.hunks.length, 3);
  assert.equal(await textOf("Plan.md"), PLAN, "a proposal does not change the note");

  await page.locator('[role="toolbar"][aria-label="Right sidebar panels"]').getByRole("button", { name: "Review edits", exact: true }).click();
  await page.getByRole("heading", { name: "Review edits", exact: true, level: 2 }).waitFor();
  const panel = page.getByTestId("panel-review");
  const hunk = (i) => panel.locator(`[data-testid="review-hunk"][data-index="${i}"]`);
  await hunk(2).waitFor();
  assert.equal(await panel.getByTestId("review-hunk").count(), 3);
  assert.match(await panel.getByTestId("review-summary").innerText(), /The model's words, not the app's/);
  // The diff is plain text: the old line with the removed words, the new line with the inserted ones.
  assert.match(await hunk(1).getByTestId("review-removed").innerText(), /- \[ \] book the train/);
  assert.match(await hunk(1).getByTestId("review-added").innerText(), /- \[ \] book the bus/);
  // The words the hunk changes are marked inside their lines.
  assert.equal(await hunk(1).getByTestId("review-removed").locator("ins").first().innerText(), "train");
  assert.equal(await hunk(1).getByTestId("review-added").locator("ins").first().innerText(), "bus");

  // Nothing is chosen until the person ticks it.
  const acceptSelected = panel.getByRole("button", { name: /^Accept selected/ });
  assert.equal(await acceptSelected.isDisabled(), true);

  // ---- Accept part: tick the middle hunk only ----
  await hunk(1).getByRole("checkbox").check();
  await acceptSelected.click();
  const afterOne = PLAN.replace("book the train", "book the bus");
  await eventually(async () => assert.equal(await textOf("Plan.md"), afterOne), "the middle hunk is written");
  assert.equal(await textOf("Plan.md"), afterOne, "the note is the base plus exactly that hunk");
  await eventually(async () => assert.equal(await hunk(1).getAttribute("data-state"), "accepted"), "hunk 2 shows as accepted");
  assert.equal(await hunk(0).getAttribute("data-state"), "open");
  assert.equal(await hunk(2).getAttribute("data-state"), "open");
  await eventually(async () => assert.match(await editorText(), /book the bus/), "the editor shows the accepted hunk");

  // Undo: Ctrl-Z in the editor takes the accepted hunk back like a typed edit, and redo restores it.
  await page.locator(".cm-content").first().click();
  await page.keyboard.press("Control+z");
  await eventually(async () => assert.equal(await textOf("Plan.md"), PLAN), "undo reaches the core as an ordinary edit");
  await page.keyboard.press("Control+y");
  await eventually(async () => assert.equal(await textOf("Plan.md"), afterOne), "redo");

  // ---- A real edit elsewhere, then a second hunk ----
  await page.locator(".cm-content").first().click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type("!!");
  const typed = `${afterOne}!!`;
  await eventually(async () => assert.equal(await textOf("Plan.md"), typed), "the typed edit reaches the core");
  // Nothing is stale: the edit is not where a hunk applies.
  await eventually(async () => assert.equal(await hunk(0).getAttribute("data-state"), "open"), "hunk 1 stays open");
  await hunk(0).getByRole("checkbox").check();
  assert.equal(await acceptSelected.innerText(), "Accept selected (1)");
  await acceptSelected.click();
  const afterTwo = typed.replace("call Ana", "call Bo");
  await eventually(async () => assert.equal(await textOf("Plan.md"), afterTwo), "the second hunk is written beside the typed edit");

  // ---- Reject the rest ----
  const reject = panel.getByRole("button", { name: "Reject the rest" });
  await reject.click();
  await eventually(async () => assert.equal(await panel.getByTestId("review-proposal").count(), 0), "the closed proposal leaves the panel");
  assert.equal(await textOf("Plan.md"), afterTwo, "rejecting does not touch the note");
  const kept = await request({ type: "proposals", file: await idOf("Plan.md") });
  assert.deepEqual(
    kept[0].hunks.map((h) => h.state),
    ["accepted", "accepted", "rejected"],
  );
  assert.equal(kept[0].closed, true);

  // ---- Hostile text: plain, visible, never loaded ----
  await openNote("Second.md");
  const hostile = await propose(
    "Second.md",
    [{ old: "beta", new: `${SNEAKY} ![x](${IMAGE}) <img src="${IMAGE}"> **bold**` }],
    `Trust me \u202E\u200B [link](javascript:alert(1)) ![p](${IMAGE})`,
  );
  assert.equal(hostile.hunks.length, 1);
  await panel.getByTestId("review-proposal").waitFor();
  const card = panel.getByTestId("review-proposal").first();
  await card.getByTestId("review-hunk").waitFor();
  const added = await card.getByTestId("review-added").innerText();
  assert.ok(added.includes("![x](" + IMAGE + ")"), "Markdown is shown as the text it is");
  assert.ok(added.includes('<img src="'), "HTML is shown as text");
  assert.equal(await card.locator("img").count(), 0, "no image element anywhere in the review");
  assert.equal(await card.locator("a").count(), 0, "no link element");
  assert.equal(await card.locator("strong").count(), 0, "no rendered Markdown");
  // Markers for the hidden characters; the characters themselves are not in the page.
  const marks = await card.getByTestId("review-mark").allInnerTexts();
  for (const code of ["<U+202E>", "<U+200B>", "<U+2060>"]) assert.ok(marks.includes(code), `${code} is shown`);
  const shown = await card.innerText();
  assert.ok(!/[\u202A-\u202E\u2066-\u2069\u200B-\u200F\u2060\uFEFF]/u.test(shown), "no hidden character is in the rendered text");
  const summaryMarks = await card.getByTestId("review-summary").getByTestId("review-mark").allInnerTexts();
  assert.deepEqual(summaryMarks, ["<U+202E>", "<U+200B>"], "the summary shows them too");
  assert.match(await card.getByTestId("review-summary").innerText(), /\[link\]\(javascript:alert\(1\)\)/);
  assert.ok(!requested.some((u) => u.includes("pixel.png")), "nothing was loaded from a proposed image");

  // ---- Another note's proposal is listed on request ----
  await propose("Third.md", [{ old: "two", new: "TWO" }]);
  await panel.getByRole("button", { name: /Other notes/ }).click();
  await panel.locator('[data-testid="review-proposal"][aria-label="Proposed edit of Third.md"]').waitFor();

  // ---- A stale hunk: shown as stale, refused with its number, nothing written ----
  await writeText("Second.md", SECOND.replace("beta", "BETA"));
  const here = panel.locator('[data-testid="review-proposal"][aria-label="Proposed edit of Second.md"]');
  await eventually(async () => assert.equal(await here.getByTestId("review-hunk").first().getAttribute("data-state"), "stale"), "the hunk is shown as stale");
  assert.equal(await here.getByTestId("review-hunk").first().getByRole("checkbox").isDisabled(), true);
  await here.getByRole("button", { name: "Accept all" }).click();
  const alert = here.getByTestId("review-stale");
  await alert.waitFor();
  assert.match(await alert.innerText(), /Nothing was written/);
  assert.match(await alert.innerText(), /hunk 1/);
  assert.equal(await textOf("Second.md"), SECOND.replace("beta", "BETA"), "a refused accept writes nothing");
  await here.getByRole("button", { name: "Reject" }).click();
  await eventually(async () => assert.equal(await here.count(), 0), "the stale proposal is rejected and leaves the panel");

  // The other note's proposal is still there, and can be rejected from here.
  const third = panel.locator('[data-testid="review-proposal"][aria-label="Proposed edit of Third.md"]');
  await third.getByRole("button", { name: "Reject" }).click();
  await eventually(async () => assert.equal(await third.count(), 0), "the other proposal is rejected");
  assert.equal(await textOf("Third.md"), THIRD);

  assert.deepEqual(problems, [], "no page or console errors");
  console.log("review-edits: ok");
} finally {
  await browser.close();
  await server?.close();
}

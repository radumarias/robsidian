// Proves P5-03b's "Done when": the Tasks panel lists the vault's tasks from a fixture vault, filters
// them by status and due date to the exact list, groups them, opens a note at the task's line, and a
// toggled checkbox changes the note's text only in that line (read back through the core).
// Usage: pnpm --filter web build && node e2e/task-views.mjs   (starts `vite preview` unless E2E_URL is set)
import { createRequire } from "node:module";
import assert from "node:assert/strict";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4399;
const url = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;

const NOTES = {
  "Home.md": "# Home\n\n- [ ] Buy milk 📅 2026-12-10\n- [ ] Call Ana 🔁 every week\n",
  "Projects/Alpha.md": "# Alpha\n\n- [ ] Write spec 📅 2026-12-10 ⏫ #work\n- [x] Kickoff meeting 📅 2026-12-01 ✅ 2026-12-01\n- [ ] Plain item\n",
  "Projects/Beta.md": "Intro text\n\n- [ ] Ship beta 📅 2026-12-20 🔼 #work/release\n- [x] Retro 📅 2026-12-05\n- [/] Polish docs 📅 2026-12-15\n",
};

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
  await page.getByLabel("Create your first vault").fill("Planner");
  await page.getByRole("button", { name: "Create vault" }).click();
  await page.getByRole("tree", { name: "Files" }).waitFor({ timeout: 15000 });
  for (const [path, text] of Object.entries(NOTES)) {
    await page.evaluate(({ path, text }) => window.__robsidianCore.request({ type: "createNote", path, text }), { path, text });
  }
  const readNote = (path) =>
    page.evaluate(async (path) => {
      const core = window.__robsidianCore;
      const id = (await core.request({ type: "idForPath", path })).value;
      return (await core.request({ type: "readText", id })).value;
    }, path);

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

  await page.getByRole("button", { name: "Tasks", exact: true }).click();
  const panel = page.getByTestId("tasks-panel");
  await panel.waitFor();
  /** The listed tasks as `path:line text`, in screen order. */
  const list = () =>
    page.getByTestId("task-row").evaluateAll((els) => els.map((e) => `${e.dataset.path}:${e.dataset.line} ${e.querySelector(".task-text").textContent}`));
  const expectList = (want, what) => eventually(async () => assert.deepEqual(await list(), want, what), what);

  // ---- Everything, grouped by note ----
  await expectList(
    [
      "Home.md:3 Buy milk",
      "Home.md:4 Call Ana",
      "Projects/Alpha.md:3 Write spec #work",
      "Projects/Alpha.md:4 Kickoff meeting",
      "Projects/Alpha.md:5 Plain item",
      "Projects/Beta.md:3 Ship beta #work/release",
      "Projects/Beta.md:4 Retro",
      "Projects/Beta.md:5 Polish docs",
    ],
    "all tasks",
  );
  assert.equal((await page.getByTestId("tasks-count").textContent()).trim(), "8 tasks");

  // ---- Status ----
  await page.getByLabel("Task status").selectOption("todo");
  await expectList(
    ["Home.md:3 Buy milk", "Home.md:4 Call Ana", "Projects/Alpha.md:3 Write spec #work", "Projects/Alpha.md:5 Plain item", "Projects/Beta.md:3 Ship beta #work/release", "Projects/Beta.md:5 Polish docs"],
    "to do",
  );
  await page.getByLabel("Task status").selectOption("done");
  await expectList(["Projects/Alpha.md:4 Kickoff meeting", "Projects/Beta.md:4 Retro"], "done");

  // ---- Due date ----
  await page.getByLabel("Task status").selectOption("all");
  await page.getByLabel("Due filter").selectOption("before");
  await page.getByLabel("Due date").fill("2026-12-10");
  await expectList(["Projects/Alpha.md:4 Kickoff meeting", "Projects/Beta.md:4 Retro"], "due before 2026-12-10");
  await page.getByLabel("Due filter").selectOption("on");
  await expectList(["Home.md:3 Buy milk", "Projects/Alpha.md:3 Write spec #work"], "due on 2026-12-10");
  await page.getByLabel("Due filter").selectOption("after");
  await expectList(["Projects/Beta.md:3 Ship beta #work/release", "Projects/Beta.md:5 Polish docs"], "due after 2026-12-10");
  await page.getByLabel("Task status").selectOption("todo");
  await page.getByLabel("Due filter").selectOption("on");
  await expectList(["Home.md:3 Buy milk", "Projects/Alpha.md:3 Write spec #work"], "to do and due on 2026-12-10");

  // ---- Group by due date ----
  await page.getByLabel("Due filter").selectOption("any");
  await page.getByLabel("Group tasks by").selectOption("due");
  await eventually(async () => {
    const titles = await page.locator(".tasks-group-title").allTextContents();
    assert.deepEqual(titles, ["2026-12-10", "2026-12-15", "2026-12-20", "No due date"]);
  }, "groups by due date");
  await page.getByLabel("Group tasks by").selectOption("note");

  // ---- Priority, tag, path, free text ----
  await page.getByLabel("Task status").selectOption("all");
  await page.getByLabel("Task priority").selectOption("high");
  await expectList(["Projects/Alpha.md:3 Write spec #work"], "priority high");
  await page.getByLabel("Task priority").selectOption("any");
  await page.getByLabel("Task tag").fill("#work");
  await expectList(["Projects/Alpha.md:3 Write spec #work", "Projects/Beta.md:3 Ship beta #work/release"], "tag work (and work/release)");
  await page.getByLabel("Task tag").fill("");
  await page.getByLabel("Task path").fill("beta");
  await expectList(["Projects/Beta.md:3 Ship beta #work/release", "Projects/Beta.md:4 Retro", "Projects/Beta.md:5 Polish docs"], "path beta");
  await page.getByLabel("Task path").fill("");
  const text = page.getByLabel("Filter tasks by text or query");
  await text.fill("ship");
  await expectList(["Projects/Beta.md:3 Ship beta #work/release"], "words");
  await text.fill("path:Alpha");
  await expectList(["Projects/Alpha.md:3 Write spec #work", "Projects/Alpha.md:4 Kickoff meeting", "Projects/Alpha.md:5 Plain item"], "a query");
  await text.fill("task-done:retro");
  await expectList(["Projects/Beta.md:3 Ship beta #work/release", "Projects/Beta.md:4 Retro", "Projects/Beta.md:5 Polish docs"], "a query on done tasks keeps the matching notes");
  await text.fill("");
  await expectList(
    [
      "Home.md:3 Buy milk",
      "Home.md:4 Call Ana",
      "Projects/Alpha.md:3 Write spec #work",
      "Projects/Alpha.md:4 Kickoff meeting",
      "Projects/Alpha.md:5 Plain item",
      "Projects/Beta.md:3 Ship beta #work/release",
      "Projects/Beta.md:4 Retro",
      "Projects/Beta.md:5 Polish docs",
    ],
    "filters cleared",
  );

  // ---- Toggle: only the task's line changes ----
  const alpha = "Projects/Alpha.md";
  const before = await readNote(alpha);
  assert.equal(before, NOTES[alpha]);
  const rowOf = (path, line) => page.locator(`[data-testid="task-row"][data-path="${path}"][data-line="${line}"]`);
  await rowOf(alpha, 3).getByRole("checkbox").click();
  const after = await eventually(async () => {
    const t = await readNote(alpha);
    assert.notEqual(t, before);
    return t;
  }, "the note changes");
  const a = before.split("\n");
  const b = after.split("\n");
  assert.equal(a.length, b.length);
  const diff = a.map((l, i) => (l === b[i] ? null : [i + 1, l, b[i]])).filter(Boolean);
  assert.deepEqual(diff, [[3, "- [ ] Write spec 📅 2026-12-10 ⏫ #work", "- [x] Write spec 📅 2026-12-10 ⏫ #work"]]);
  for (const other of ["Home.md", "Projects/Beta.md"]) assert.equal(await readNote(other), NOTES[other], `${other} is untouched`);
  // The panel follows the index: the task is done now.
  await page.getByLabel("Task status").selectOption("done");
  await expectList(["Projects/Alpha.md:3 Write spec #work", "Projects/Alpha.md:4 Kickoff meeting", "Projects/Beta.md:4 Retro"], "the toggled task is done");
  // And back.
  await rowOf(alpha, 3).getByRole("checkbox").click();
  await eventually(async () => assert.equal(await readNote(alpha), before), "unchecked again");
  await page.getByLabel("Task status").selectOption("all");

  // ---- Click opens the note at the task's line ----
  await rowOf(alpha, 5).locator(".task-text").click();
  const editor = page.getByRole("textbox", { name: `Editing ${alpha}` });
  await editor.waitFor({ timeout: 15000 });
  await eventually(async () => {
    const line = await page.evaluate(() => {
      const state = document.querySelector(".cm-content").cmTile.root.view.state;
      return state.doc.lineAt(state.selection.main.head).number;
    });
    assert.equal(line, 5);
  }, "the cursor is on the task's line");

  assert.deepEqual(problems, []);
  console.log("task-views e2e passed");
} finally {
  await browser.close();
  await server?.close();
}

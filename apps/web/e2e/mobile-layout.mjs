// Proves P5-09f's "Done when": the web app at a phone-sized viewport (390x844, touch).
//
// 1. Pictures (the in-memory sample vault, so they are the same on every run): the editor with a
//    note, the files drawer, the outline drawer, settings and the command palette, in light and
//    dark, compared with the baselines in e2e/snapshots/ (e2e/snapshots-ci/ on CI) as the
//    other picture scripts do (see "Stability" in e2e/README.md).
// 2. Behaviour in a real vault with tasks, properties and a Kanban board: no screen is cut off at
//    the right edge, every panel of both drawers opens from the drawer's own buttons, a note opened
//    from the file tree shows in the editor and closes the drawer, a tap outside and Escape close
//    a drawer, settings and the pickers fit the screen, buttons and rows are at least 40px tall,
//    a split made on a wide screen shows one pane at a time with a "Next pane" button, and axe
//    finds no WCAG 2.1 A/AA violation on the phone screens.
//
// Usage: pnpm --filter web build && node e2e/mobile-layout.mjs
//        UPDATE_SNAPSHOTS=1 node e2e/mobile-layout.mjs   writes the baselines (with CI=1: the CI set)
// Starts `vite preview` unless E2E_URL is set.
import { createRequire } from "node:module";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import path from "node:path";
import assert from "node:assert/strict";
import { baselineDir, launchOptions, mayWriteMissing } from "./lib/snapshot-env.mjs";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
const { AxeBuilder } = require("@axe-core/playwright");
const { PNG } = require("pngjs");
const pixelmatch = (await import("pixelmatch")).default;

const PORT = 4491; // not one of the other e2e scripts' ports: other worktrees run them too
const base = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;
const UPDATE = process.env.UPDATE_SNAPSHOTS === "1";
const MAX_DIFF_RATIO = 0.002;
const here = path.dirname(fileURLToPath(import.meta.url));
const failures = path.join(here, "snapshots", "__failures__");
const baselines = baselineDir(here);
const PHONE = { viewport: { width: 390, height: 844 }, deviceScaleFactor: 1, isMobile: true, hasTouch: true, reducedMotion: "reduce" };
const KANBAN = readFileSync(new URL("../../../crates/core/tests/fixtures/kanban/project.md", import.meta.url), "utf8");
const NOTES = {
  "Home.md": "---\nstatus: draft\ntags: [home]\nrating: 4\n---\n# Home\n\nSee [[Projects/Alpha]] and [[Board]].\n\n## Today\n\n- [ ] Buy milk 📅 2026-12-10\n- [ ] Call Ana 🔁 every week\n",
  "Projects/Alpha.md": "# Alpha\n\n- [ ] Write spec 📅 2026-12-10 ⏫ #work\n- [x] Kickoff 📅 2026-12-01 ✅ 2026-12-01\n\nBack to [[Home]].\n",
  "Board.md": KANBAN,
};

let server;
if (!process.env.E2E_URL) {
  const { preview } = await import("vite");
  server = await preview({ preview: { port: PORT, strictPort: true, host: "127.0.0.1" } });
}

rmSync(failures, { recursive: true, force: true });
mkdirSync(baselines, { recursive: true });
const browser = await chromium.launch(launchOptions);
const problems = [];
let failed = 0;

const watch = (page) => {
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
};
const settle = (page) => page.evaluate(() => document.fonts.ready.then(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))));

/** Compare a screenshot of the whole phone screen with its baseline. */
async function snapshot(page, name) {
  await settle(page);
  const actual = await page.screenshot();
  const file = path.join(baselines, `${name}.png`);
  if (UPDATE || mayWriteMissing(file, actual)) {
    if (!UPDATE) {
      console.log(`FAIL ${name}: no baseline; run with UPDATE_SNAPSHOTS=1 to write it`);
      failed++;
      return;
    }
    writeFileSync(file, actual);
    console.log(`wrote ${path.relative(process.cwd(), file)}`);
    return;
  }
  const want = PNG.sync.read(readFileSync(file));
  const got = PNG.sync.read(actual);
  let diffPixels = Infinity;
  const diff = new PNG({ width: got.width, height: got.height });
  if (want.width === got.width && want.height === got.height) diffPixels = pixelmatch(want.data, got.data, diff.data, got.width, got.height, { threshold: 0.1 });
  const ratio = diffPixels / (got.width * got.height);
  if (ratio > MAX_DIFF_RATIO) {
    failed++;
    mkdirSync(failures, { recursive: true });
    writeFileSync(path.join(failures, `${name}.actual.png`), actual);
    if (diffPixels !== Infinity) writeFileSync(path.join(failures, `${name}.diff.png`), PNG.sync.write(diff));
    const why = diffPixels === Infinity ? `size ${got.width}x${got.height}, baseline ${want.width}x${want.height}` : `${diffPixels} pixels differ (${(ratio * 100).toFixed(2)}%)`;
    console.log(`FAIL ${name}: ${why}; see e2e/snapshots/__failures__/`);
  } else {
    console.log(`ok   ${name} (${diffPixels} pixels differ)`);
  }
}

/**
 * Visible elements that are cut off at the right or left edge of the screen: their box leaves the
 * viewport and no ancestor scrolls or clips them sideways (content in a sideways-scrolling strip,
 * such as Kanban lanes or a tab bar, is fine).
 */
const cutOff = (page) =>
  page.evaluate(() => {
    const W = window.innerWidth;
    const clipped = (el) => {
      for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) {
        const o = getComputedStyle(p).overflowX;
        if (o === "auto" || o === "scroll" || o === "hidden" || o === "clip") {
          const r = p.getBoundingClientRect();
          if (r.right <= W + 1 && r.left >= -1) return true;
        }
      }
      return false;
    };
    const out = [];
    for (const el of document.body.querySelectorAll("*")) {
      const r = el.getBoundingClientRect();
      if (r.width === 0 || r.height === 0) continue;
      if (r.right <= W + 1 && r.left >= -1) continue;
      const cs = getComputedStyle(el);
      if (cs.visibility === "hidden" || cs.position === "fixed" && r.right <= W + 1) continue;
      if (el.closest(".sr-only")) continue;
      if (clipped(el)) continue;
      out.push(`${el.tagName.toLowerCase()}.${[...el.classList].join(".")} [${Math.round(r.left)}..${Math.round(r.right)}]`);
    }
    return out.slice(0, 10);
  });

async function noCutOff(page, what) {
  const bad = await cutOff(page);
  assert.deepEqual(bad, [], `${what}: nothing is cut off at the screen's edge`);
}

/** Visible buttons, tree rows and list rows under `scope` that are less than 40px tall. */
const smallTargets = (page, scope) =>
  page.evaluate((scope) => {
    const out = [];
    const sel = "button, [role=treeitem] > .tree-row, .tree-row, .task-row, .search-hit, .picker-item, .bm-row, .proj-row, select";
    for (const root of document.querySelectorAll(scope))
      for (const el of root.querySelectorAll(sel)) {
        if (el.closest(".cm-editor, .sr-only")) continue; // the note's own text: Live Preview widgets size with the text
        const r = el.getBoundingClientRect();
        if (r.width === 0 || r.height === 0 || getComputedStyle(el).visibility === "hidden") continue;
        if (r.height < 39.5) out.push(`${el.tagName.toLowerCase()}.${[...el.classList].join(".")} "${(el.getAttribute("aria-label") ?? el.textContent ?? "").trim().slice(0, 30)}" ${Math.round(r.height)}px`);
      }
    return out.slice(0, 12);
  }, scope);

async function bigTargets(page, scope, what) {
  const bad = await smallTargets(page, scope);
  assert.deepEqual(bad, [], `${what}: touch targets are at least 40px tall`);
}

const TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"];
/** `include`: audit only that part, for an overlay whose backdrop dims the page behind it (axe would measure the dimmed text). */
async function axe(page, what, include) {
  let builder = new AxeBuilder({ page }).withTags(TAGS);
  if (include) builder = builder.include(include);
  const results = await builder.analyze();
  const v = results.violations.map((x) => `${x.id}: ${x.help} (${x.nodes.map((n) => n.target.join(" ") + " " + n.failureSummary).join(", ")})`);
  assert.deepEqual(v, [], `${what}: no accessibility violations`);
}

/** The box of `locator` lies inside the screen. */
async function fits(page, locator, what) {
  const r = await locator.boundingBox();
  assert.ok(r, `${what} is shown`);
  const { width, height } = page.viewportSize();
  assert.ok(r.x >= 0 && r.y >= 0 && r.x + r.width <= width + 0.5 && r.y + r.height <= height + 0.5, `${what} fits the screen: ${JSON.stringify(r)}`);
}

try {
  // ---- 1. Pictures, on the in-memory sample vault -------------------------------------------
  for (const theme of ["light", "dark"]) {
    const ctx = await browser.newContext({ ...PHONE, colorScheme: theme });
    const page = await ctx.newPage();
    watch(page);
    page.setDefaultTimeout(15_000);
    await page.goto(new URL("?vault=sample", base).href);
    await page.getByTestId("drawer-left-toggle").waitFor();
    await page.addStyleTag({
      content: `
        :root { --font-ui: "DejaVu Sans", sans-serif !important; --font-mono: "DejaVu Sans Mono", monospace !important; }
        *, *::before, *::after { animation: none !important; transition: none !important; caret-color: transparent !important; }
        .cm-cursorLayer { display: none !important; }
      `,
    });
    // The phone starts on the editor: no drawer, no ribbon.
    assert.equal(await page.locator(".ribbon").count(), 0, "no ribbons on a phone");
    assert.equal(await page.locator("aside.sidebar").count(), 0, "no sidebar is open at the start");

    await page.getByTestId("drawer-left-toggle").click();
    const left = page.getByTestId("drawer-left");
    await left.waitFor();
    await left.locator('[role="treeitem"][data-path="Welcome.md"]').waitFor();
    await snapshot(page, `mobile-files-drawer-${theme}`);
    await left.locator('[role="treeitem"][data-path="Welcome.md"]').click();
    await left.waitFor({ state: "detached" });
    await page.locator(".cm-content").waitFor();
    await page.locator(".cm-content").evaluate((el) => el.blur());
    await snapshot(page, `mobile-editor-${theme}`);

    await page.getByTestId("drawer-right-toggle").click();
    await page.getByTestId("drawer-right").waitFor();
    await snapshot(page, `mobile-outline-drawer-${theme}`);
    await page.keyboard.press("Escape");
    await page.getByTestId("drawer-right").waitFor({ state: "detached" });

    await page.getByRole("button", { name: "Settings" }).click();
    await page.locator("dialog.settings").waitFor();
    await snapshot(page, `mobile-settings-${theme}`);
    await page.keyboard.press("Escape");
    await page.locator("dialog.settings").waitFor({ state: "detached" });

    await page.getByTestId("palette-button").click();
    await page.getByTestId("palette").waitFor();
    await page.getByTestId("palette-input").fill("theme");
    await snapshot(page, `mobile-palette-${theme}`);
    await page.keyboard.press("Escape");
    await ctx.close();
  }

  // ---- 2. Behaviour, in a real vault ---------------------------------------------------------
  const ctx = await browser.newContext({ ...PHONE, colorScheme: "light" });
  const page = await ctx.newPage();
  watch(page);
  page.setDefaultTimeout(15_000);
  await page.goto(`${base}?e2e=1`);
  await page.getByTestId("vault-picker").waitFor();
  await noCutOff(page, "first run (vault picker)");
  await bigTargets(page, "body", "first run (vault picker)");
  await page.getByLabel("Create your first vault").fill("Phone");
  await page.getByRole("button", { name: "Create vault" }).click();
  await page.getByTestId("drawer-left-toggle").waitFor();
  for (const [p, text] of Object.entries(NOTES)) await page.evaluate(({ p, text }) => window.__robsidianCore.request({ type: "createNote", path: p, text }), { p, text });

  await noCutOff(page, "empty editor");
  await bigTargets(page, ".titlebar, .tabbar", "title bar");
  await axe(page, "empty editor");

  // Open a note from the tree: the drawer closes and the note shows.
  const leftToggle = page.getByTestId("drawer-left-toggle");
  const left = page.getByTestId("drawer-left");
  await leftToggle.click();
  assert.equal(await leftToggle.getAttribute("aria-expanded"), "true");
  await left.getByRole("button", { name: "Files", exact: true }).click();
  await left.locator('[role="treeitem"][data-path="Home.md"]').waitFor();
  await fits(page, left, "the files drawer");
  await noCutOff(page, "files drawer");
  await bigTargets(page, "[data-testid=drawer-left]", "files drawer");
  await axe(page, "files drawer");
  // A new note from the drawer: its name field stays in the drawer, which closes only once a note is opened.
  await left.getByRole("button", { name: "New note", exact: true }).click();
  const name = left.getByRole("textbox", { name: "Rename Untitled" });
  await name.fill("Phone note");
  await name.press("Enter");
  await left.locator('[role="treeitem"][data-path="Phone note.md"]').waitFor();
  await left.locator('[role="treeitem"][data-path="Home.md"]').click();
  await left.waitFor({ state: "detached" });
  assert.equal(await leftToggle.getAttribute("aria-expanded"), "false");
  await page.locator(".cm-content", { hasText: "Buy milk" }).waitFor();
  await noCutOff(page, "a note in the editor");
  await axe(page, "a note in the editor");

  // A tap outside and Escape close a drawer.
  await leftToggle.click();
  await left.waitFor();
  await page.getByTestId("drawer-backdrop").click({ position: { x: 380, y: 400 } });
  await left.waitFor({ state: "detached" });
  await leftToggle.click();
  await left.waitFor();
  await page.keyboard.press("Escape");
  await left.waitFor({ state: "detached" });

  // Every panel of both drawers, from the drawer's own buttons.
  for (const side of ["left", "right"]) {
    await page.getByTestId(`drawer-${side}-toggle`).click();
    const drawer = page.getByTestId(`drawer-${side}`);
    await drawer.waitFor();
    const bar = drawer.getByRole("toolbar", { name: `${side[0].toUpperCase()}${side.slice(1)} sidebar panels` });
    const names = await bar.getByRole("button").evaluateAll((bs) => bs.map((b) => b.getAttribute("aria-label")));
    assert.ok(names.length >= (side === "left" ? 6 : 8), `${side} drawer lists its panels: ${names}`);
    for (const name of names) {
      const btn = bar.getByRole("button", { name, exact: true });
      await btn.click();
      assert.equal(await btn.getAttribute("aria-pressed"), "true", `${side} panel ${name} opens`);
      await drawer.getByRole("heading", { name, exact: true }).waitFor();
      await page.waitForTimeout(150);
      await fits(page, drawer, `the ${side} drawer with ${name}`);
      await noCutOff(page, `${side} drawer: ${name}`);
      await bigTargets(page, `[data-testid=drawer-${side}] .drawer-bar`, `${side} drawer bar`);
    }
    // The panels with rows: tasks, properties, graph and search, with their contents.
    if (side === "left") {
      await bar.getByRole("button", { name: "Tasks", exact: true }).click();
      await drawer.getByTestId("task-row").first().waitFor();
      await noCutOff(page, "tasks panel with tasks");
      await bigTargets(page, "[data-testid=drawer-left] [data-testid=tasks-list]", "tasks panel");
      await axe(page, "tasks panel");
    } else {
      await bar.getByRole("button", { name: "Properties", exact: true }).click();
      await drawer.getByTestId("property").first().waitFor();
      await noCutOff(page, "properties panel with properties");
      await axe(page, "properties panel");
      await bar.getByRole("button", { name: "Graph", exact: true }).click();
      await drawer.getByTestId("graph-canvas").waitFor();
      const canvas = await drawer.getByTestId("graph-canvas").boundingBox();
      assert.ok(canvas.width > 200 && canvas.height > 150, `the graph has room: ${JSON.stringify(canvas)}`);
      await noCutOff(page, "graph panel");
    }
    await drawer.getByRole("button", { name: `Close ${side} sidebar` }).click();
    await drawer.waitFor({ state: "detached" });
  }

  // A Kanban board: lanes scroll sideways inside the board, nothing else is cut off.
  await leftToggle.click();
  await left.getByRole("button", { name: "Files", exact: true }).click();
  await left.locator('[role="treeitem"][data-path="Board.md"]').click();
  await left.waitFor({ state: "detached" });
  const board = page.getByTestId("kanban-board");
  await board.waitFor();
  await fits(page, board, "the board");
  await noCutOff(page, "kanban board");
  const lanes = await board.locator(".kb-lanes").evaluate((el) => ({ scroll: el.scrollWidth, client: el.clientWidth }));
  assert.ok(lanes.scroll > lanes.client, "the lanes scroll sideways");

  // Settings and the pickers fit the screen.
  await page.getByRole("button", { name: "Settings" }).click();
  await fits(page, page.locator("dialog.settings"), "settings");
  await noCutOff(page, "settings");
  await bigTargets(page, "dialog.settings", "settings");
  await axe(page, "settings");
  await page.keyboard.press("Escape");
  await page.locator("dialog.settings").waitFor({ state: "detached" });
  for (const [btn, id, opener] of [["palette-button", "palette", null], [null, "switcher", "Control+o"]]) {
    if (btn) await page.getByTestId(btn).click();
    else await page.keyboard.press(opener);
    const picker = page.getByTestId(id);
    await picker.waitFor();
    await fits(page, picker, id);
    await noCutOff(page, id);
    await bigTargets(page, `[data-testid=${id}]`, id);
    await axe(page, id, `[data-testid=${id}]`);
    await page.keyboard.press("Escape");
    await picker.waitFor({ state: "detached" });
  }

  // A split from a wide window: one pane at a time, "Next pane" moves between them.
  await page.setViewportSize({ width: 1200, height: 800 });
  await page.locator(".ribbon").first().waitFor();
  await page.getByRole("button", { name: "Split right" }).first().click();
  assert.equal(await page.locator("section.pane").count(), 2, "two panes on a wide screen");
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByTestId("drawer-left-toggle").waitFor();
  assert.equal(await page.locator("section.pane").count(), 1, "one pane on a phone");
  assert.equal(await page.getByRole("button", { name: "Split right" }).count(), 0, "no split buttons on a phone");
  const shown = () => page.locator("section.pane").getAttribute("data-pane-id");
  const first = await shown();
  await page.getByRole("button", { name: "Next pane" }).click();
  assert.notEqual(await shown(), first, "Next pane shows the other pane");
  await page.getByRole("button", { name: "Close pane" }).click();
  await page.getByRole("button", { name: "Next pane" }).waitFor({ state: "detached" });
  assert.equal(await page.getByRole("button", { name: "Next pane" }).count(), 0, "one pane left: no Next pane button");

  // The wide layout is back as before when the window grows: ribbons, no drawer toggles.
  await page.setViewportSize({ width: 1200, height: 800 });
  await page.locator(".ribbon").first().waitFor();
  assert.equal(await page.getByTestId("drawer-left-toggle").count(), 0, "no drawer toggle on a wide screen");

  await ctx.close();
  assert.deepEqual(problems, [], "no page errors");
} finally {
  await browser.close();
  await server?.close();
}
if (failed) {
  console.log(`${failed} picture(s) differ`);
  process.exit(1);
}
console.log("mobile-layout e2e passed");

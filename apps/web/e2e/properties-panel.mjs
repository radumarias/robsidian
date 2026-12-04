// Proves P5-05's "Done when": editing a property in the Properties panel keeps the frontmatter
// valid. Each change (a value, a checkbox, a new typed property, a rename, a delete) is made with
// real input in a real vault, and the note's text is read back through the core: only the edited
// property's lines changed, the comment and the other lines are as they were, and the core still
// reads the properties.
// Usage: pnpm --filter web build && node e2e/properties-panel.mjs   (starts `vite preview` unless E2E_URL is set)
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { openFromTree } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4399;
const url = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;
const PATH = "Plan.md";
const NOTE = "---\n# top\ntitle: Plan\nstatus: draft # open\ntags: [a, b]\ndone: false\n---\nBody\n";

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
  await page.getByLabel("Create your first vault").fill("Props");
  await page.getByRole("button", { name: "Create vault" }).click();
  await page.getByRole("tree", { name: "Files" }).waitFor({ timeout: 15000 });
  await page.evaluate(
    async ({ path, text }) => {
      await window.__robsidianCore.request({ type: "createNote", path, text });
    },
    { path: PATH, text: NOTE },
  );

  const read = () =>
    page.evaluate(async (path) => {
      const core = window.__robsidianCore;
      const id = (await core.request({ type: "idForPath", path })).value;
      const text = (await core.request({ type: "readText", id })).value;
      const props = (await core.request({ type: "properties", id })).value;
      return { text, props };
    }, PATH);
  const eventually = async (fn, what, ms = 15000) => {
    const end = Date.now() + ms;
    for (;;) {
      try {
        return await fn();
      } catch (e) {
        if (Date.now() > end) throw new Error(`${what}: ${e.message}`);
        await new Promise((r) => setTimeout(r, 100));
      }
    }
  };

  await openFromTree(page, PATH);
  await page.getByRole("textbox", { name: `Editing ${PATH}` }).waitFor();
  await page.locator('[role="toolbar"][aria-label="Right sidebar panels"]').getByRole("button", { name: "Properties", exact: true }).click();
  const panel = page.getByTestId("panel-properties");
  const rows = panel.getByTestId("property");
  await eventually(async () => assert.equal(await rows.count(), 4), "four properties");
  assert.deepEqual(await rows.evaluateAll((els) => els.map((e) => [e.dataset.name, e.dataset.kind])), [
    ["title", "text"],
    ["status", "text"],
    ["tags", "list"],
    ["done", "checkbox"],
  ]);

  // A value: the comment on its line stays.
  await panel.getByLabel("status", { exact: true }).fill("done");
  await panel.getByLabel("status", { exact: true }).press("Enter");
  await eventually(async () => assert.equal((await read()).text, NOTE.replace("status: draft # open", "status: done # open")), "status changed");

  // A checkbox.
  await panel.getByLabel("done", { exact: true }).check();
  await eventually(async () => assert.match((await read()).text, /\ndone: true\n---\nBody\n$/), "checkbox");

  // A list item: the flow style stays.
  await panel.getByRole("button", { name: "Remove tags item 1" }).click();
  await eventually(async () => assert.match((await read()).text, /\ntags: \[b\]\n/), "list item removed");

  // A new typed property goes at the end.
  await panel.getByLabel("New property name").fill("due");
  await panel.getByLabel("New property type").selectOption("date");
  await panel.getByRole("button", { name: "Add property" }).click();
  await eventually(async () => assert.match((await read()).text, /\ndone: true\ndue: \d{4}-\d{2}-\d{2}\n---\nBody\n$/), "added date");
  await eventually(async () => assert.equal(await panel.getByLabel("due", { exact: true }).getAttribute("type"), "date"), "date input");

  // A rename and a delete.
  await panel.getByLabel("Name of title").fill("name");
  await panel.getByLabel("Name of title").press("Enter");
  await eventually(async () => assert.match((await read()).text, /^---\n# top\nname: Plan\n/), "renamed");
  await panel.getByRole("button", { name: "Delete done" }).click();
  await eventually(async () => assert.doesNotMatch((await read()).text, /\ndone:/), "deleted");

  // A name in use is refused with a message, and the note is not touched.
  const before = (await read()).text;
  await panel.getByLabel("New property name").fill("status");
  await panel.getByRole("button", { name: "Add property" }).click();
  await panel.getByTestId("property-error").waitFor();
  assert.equal((await read()).text, before);

  const { text, props } = await read();
  assert.equal(text, before);
  assert.equal(props.error, null);
  assert.deepEqual(props.properties.map((p) => p.name), ["name", "status", "tags", "due"]);
  assert.equal(text.endsWith("---\nBody\n"), true);
  assert.deepEqual(problems, []);
  console.log("properties-panel: ok");
} finally {
  await browser.close();
  await server?.close();
}

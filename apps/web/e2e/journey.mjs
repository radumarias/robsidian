// Proves P1-16a: one user journey in a real OPFS vault, through the UI: create a vault, create
// a note, edit it, link a second note with [[...]], rename the target from the file tree and see
// the link rewritten in the source note, search for a word and open the hit, then reload and
// check that everything persisted.
// Live Preview hides the brackets of a link, so the note's text is read through the core
// (a `readText` request on the core worker) rather than from the DOM.
// Usage: pnpm build && node e2e/journey.mjs   (starts a vite preview unless E2E_URL is set)
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { tapCore } from "./lib/loadFixtureVault.mjs";
import { openFromTree, row, rowPaths } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4420;
const url = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;

let server;
if (!process.env.E2E_URL) {
  const { preview } = await import("vite");
  server = await preview({ preview: { port: PORT, strictPort: true, host: "127.0.0.1" } });
}

const browser = await chromium.launch();
try {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "light" });
  await tapCore(ctx);
  const page = await ctx.newPage();
  page.setDefaultTimeout(20_000);
  const problems = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));

  const left = page.locator('aside[aria-label="Left sidebar"]');
  let nextId = 0x7100_0000;
  /** One request on the core worker (the page's own client ignores replies to ids it did not send). */
  const core = async (request) => {
    await page.waitForFunction(() => window.__e2eCoreWorker !== undefined);
    const id = nextId++;
    const value = await page.evaluate(
      ({ id, request }) =>
        new Promise((resolve, reject) => {
          const worker = window.__e2eCoreWorker;
          const onMessage = (e) => {
            const m = e.data;
            if (!m || m.type !== "reply" || m.id !== id) return;
            worker.removeEventListener("message", onMessage);
            if (m.outcome.status === "ok") resolve(m.outcome.value.value);
            else reject(new Error(JSON.stringify(m.outcome.error)));
          };
          worker.addEventListener("message", onMessage);
          worker.postMessage({ type: "request", id, request });
        }),
      { id, request },
    );
    return value;
  };
  /** The text of a note in the vault, as the core holds it. */
  const noteText = async (path) => {
    const fileId = await core({ type: "idForPath", path });
    assert.ok(fileId, `${path} exists in the vault`);
    return core({ type: "readText", id: fileId });
  };
  /** Wait until the core's text of a note satisfies `ok` (edits reach the core a moment after typing). */
  const untilText = async (path, ok, what) => {
    const deadline = Date.now() + 15_000;
    let text = "";
    while (Date.now() < deadline) {
      text = await noteText(path);
      if (ok(text)) return text;
      await new Promise((r) => setTimeout(r, 100));
    }
    assert.fail(`${what}: ${path} holds ${JSON.stringify(text)}`);
  };
  const synced = () => page.locator(".cm-editor[data-doc-sync='synced']").waitFor();
  const newNote = async (name) => {
    await left.getByRole("tree", { name: "Files" }).click({ button: "right", position: { x: 100, y: 390 } });
    await page.getByRole("menu", { name: "File actions" }).getByRole("menuitem", { name: "New note" }).click();
    const input = left.getByRole("textbox", { name: "Rename Untitled" });
    await input.fill(name);
    await input.press("Enter");
    await row(page, `${name}.md`).waitFor();
  };
  const editor = (path) => page.getByRole("textbox", { name: `Editing ${path}` });

  // 1. Create a vault.
  await page.goto(url);
  await page.getByTestId("vault-picker").waitFor();
  await page.getByLabel("Create your first vault").fill("Journey");
  await page.getByRole("button", { name: "Create vault" }).click();
  await page.getByRole("tree", { name: "Files" }).waitFor();
  assert.deepEqual(await rowPaths(page), [], "a new vault is empty");

  // 2. Create a note and edit it.
  await newNote("Alpha");
  await synced();
  await editor("Alpha.md").click();
  await page.keyboard.type("Alpha is about the quokka.");
  await untilText("Alpha.md", (t) => t === "Alpha is about the quokka.", "the first edit reached the core");

  // 3. A second note, and a [[link]] to it from the first.
  await newNote("Beta");
  await synced();
  await editor("Beta.md").click();
  await page.keyboard.type("Beta is the target.");
  await untilText("Beta.md", (t) => t === "Beta is the target.", "the second note reached the core");
  await openFromTree(page, "Alpha.md");
  await synced();
  await editor("Alpha.md").click();
  await page.keyboard.press("Control+End");
  // Typing "[[" may close the brackets and offer completions; the core's text says what happened.
  await page.keyboard.type(" See [[Beta");
  await untilText("Alpha.md", (t) => t.includes("[[Beta"), "the link was typed");
  await page.keyboard.press("Escape");
  let alpha = await noteText("Alpha.md");
  if (!alpha.includes("[[Beta]]")) {
    await page.keyboard.type("]]");
    alpha = await untilText("Alpha.md", (t) => t.includes("[[Beta]]"), "the link was closed");
  }
  assert.ok(alpha.startsWith("Alpha is about the quokka. See [[Beta]]"), `Alpha holds ${JSON.stringify(alpha)}`);
  const beta = await core({ type: "idForPath", path: "Beta.md" });
  const backlinks = await core({ type: "backlinks", id: beta });
  assert.equal(backlinks.length, 1, "the core sees Alpha linking to Beta");

  // 4. Rename the link's target from the file tree: the link in Alpha follows.
  await row(page, "Beta.md").focus();
  await page.keyboard.press("F2");
  const rename = left.getByRole("textbox", { name: "Rename Beta" });
  await rename.fill("Gamma");
  await rename.press("Enter");
  await row(page, "Gamma.md").waitFor();
  await row(page, "Beta.md").waitFor({ state: "detached" });
  alpha = await untilText("Alpha.md", (t) => t.includes("[[Gamma]]"), "the link was rewritten");
  assert.ok(!alpha.includes("[[Beta"), `no link to the old name is left: ${JSON.stringify(alpha)}`);
  // The open editor shows the rewrite too (the brackets are hidden, the word is not).
  await openFromTree(page, "Alpha.md");
  await synced();
  await page.getByRole("textbox", { name: "Editing Alpha.md" }).locator(".cm-line", { hasText: "Gamma" }).waitFor();

  // 5. Search for a word and open the hit.
  await openFromTree(page, "Gamma.md");
  await synced();
  await page.keyboard.press("Control+Shift+F");
  const input = page.getByRole("combobox", { name: "Search the vault" });
  await input.fill("quokka");
  await page.waitForFunction(() => document.querySelector("#search-results")?.dataset.answered === "quokka");
  const hits = page.getByRole("listbox", { name: "Search results" }).locator('[role="option"]');
  assert.deepEqual(await hits.evaluateAll((els) => els.map((e) => e.dataset.path)), ["Alpha.md"]);
  await hits.first().click();
  await editor("Alpha.md").waitFor();
  await page.waitForFunction(() => /^quokka/i.test(getSelection()?.toString() ?? ""));

  // 6. Reload: everything persisted.
  await page.reload();
  // The layout persisted too: the Search panel is still the one on the left. Back to Files.
  await page.getByRole("combobox", { name: "Search the vault" }).waitFor();
  await page.getByRole("button", { name: "Files", exact: true }).click();
  await page.getByRole("tree", { name: "Files" }).waitFor();
  assert.equal((await page.getByTestId("switch-vault").textContent()).trim(), "Journey");
  await row(page, "Gamma.md").waitFor();
  assert.deepEqual(await rowPaths(page), ["Alpha.md", "Gamma.md"], "the tree survived the reload");
  await openFromTree(page, "Alpha.md");
  await synced();
  assert.equal(await noteText("Alpha.md"), alpha, "the rewritten link survived the reload");
  assert.equal(await noteText("Gamma.md"), "Beta is the target.", "the renamed note kept its text");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await page.getByRole("combobox", { name: "Search the vault" }).fill("quokka");
  await page.waitForFunction(() => document.querySelector("#search-results")?.dataset.answered === "quokka");
  assert.equal(await page.getByRole("listbox", { name: "Search results" }).locator('[role="option"]').count(), 1, "the index survived the reload");

  assert.deepEqual(problems, [], "no page errors");
  console.log("PASS journey: create, edit, link, rename (link rewritten), search and reload in an OPFS vault");
} catch (e) {
  try { await browser.contexts()[0]?.pages()[0]?.screenshot({ path: process.env.E2E_FAIL_SHOT ?? "e2e/__failures__/journey.png" }); } catch {}
  console.error(`FAIL journey: ${e instanceof Error ? e.message : e}`);
  process.exitCode = 1;
} finally {
  await browser.close();
  await server?.close();
}

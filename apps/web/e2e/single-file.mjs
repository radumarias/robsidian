// Proves "A dropped file opens, edits and saves": drop a CRLF + BOM .md file, edit, Mod-s, and
// check the downloaded bytes keep the BOM and CRLF.
// Usage: pnpm --filter web build && node e2e/single-file.mjs   (starts `vite preview` unless E2E_URL is set)
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import assert from "node:assert/strict";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4176;
// The in-memory sample vault (`?vault=sample`): these tests need no saved vault.
const url = new URL("?vault=sample", process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`).href;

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

const browser = await chromium.launch();
try {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, acceptDownloads: true });
  const page = await ctx.newPage();
  const problems = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  await page.goto(url);
  // Force the download fallback, as in Firefox and Safari.
  await page.evaluate(() => {
    delete window.showSaveFilePicker;
    delete window.showOpenFilePicker;
  });

  const dropFile = (name, bytes) =>
    page.evaluate(
      ([name, bytes]) => {
        const dt = new DataTransfer();
        dt.items.add(new File([new Uint8Array(bytes)], name, { type: "text/markdown" }));
        for (const type of ["dragover", "drop"]) {
          window.dispatchEvent(new DragEvent(type, { dataTransfer: dt, bubbles: true, cancelable: true }));
        }
      },
      [name, [...bytes]],
    );

  const original = Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from("# Dropped\r\nfirst line\r\n", "utf8")]);
  await dropFile("dropped.md", original);
  await page.getByRole("tab", { name: /dropped/ }).waitFor();
  const editor = page.getByRole("textbox", { name: "Editing file:dropped.md" });
  await editor.waitFor();
  assert.equal(await page.getByTestId("dirty-indicator").count(), 0);
  assert.match(await page.locator(".cm-content").innerText(), /first line/);

  // Saving an untouched file writes the original bytes.
  const save = async () => {
    const [dl] = await Promise.all([page.waitForEvent("download"), page.keyboard.press("ControlOrMeta+s")]);
    assert.equal(dl.suggestedFilename(), "dropped.md");
    const stream = await dl.createReadStream();
    const chunks = [];
    for await (const c of stream) chunks.push(c);
    return Buffer.concat(chunks);
  };
  await editor.click();
  assert.deepEqual(await save(), original, "unchanged save keeps the bytes");

  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.type("added");
  await page.getByTestId("dirty-indicator").waitFor();
  const saved = await save();
  assert.equal(saved.toString("utf8"), "﻿# Dropped\r\nfirst line\r\nadded");
  await page.waitForFunction(() => !document.querySelector('[data-testid="dirty-indicator"]'));

  // Closing with unsaved edits asks first; declining keeps the tab.
  await page.keyboard.type("!");
  await page.getByTestId("dirty-indicator").waitFor();
  const dialogs = [];
  page.once("dialog", (d) => {
    dialogs.push(d.message());
    void d.dismiss();
  });
  await page.getByRole("button", { name: "Close dropped", includeHidden: true }).click({ force: true });
  assert.equal(dialogs.length, 1);
  assert.match(dialogs[0], /unsaved/);
  assert.equal(await page.getByRole("tab", { name: /dropped/ }).count(), 1);
  page.once("dialog", (d) => void d.accept());
  await page.getByRole("button", { name: "Close dropped", includeHidden: true }).click({ force: true });
  await page.getByRole("tab", { name: /dropped/ }).waitFor({ state: "detached" });

  // "Open file…" without the picker API uses the file input.
  await page.getByTestId("open-file").click({ trial: true });
  const [chooser] = await Promise.all([page.waitForEvent("filechooser"), page.getByTestId("open-file").click()]);
  await chooser.setFiles({ name: "chosen.md", mimeType: "text/markdown", buffer: Buffer.from("# Chosen\n") });
  await page.getByRole("tab", { name: /chosen/ }).waitFor();

  assert.deepEqual(problems, []);
  console.log("single-file e2e passed");
} finally {
  await browser.close();
  if (server?.pid) process.kill(-server.pid);
}

// Proves P1-15b's "Done when": the exported zip opens as a vault in Obsidian.
//
// Obsidian opens a folder as a vault: Markdown files, attachments and an `.obsidian` config
// folder, nothing else needed. So the check is that the zip, unpacked by a stock unzip, is
// exactly the vault:
//
// 1. The sample vault (fixtures/vaults/sample: notes in many scripts, PDF and PNG attachments,
//    `.obsidian/*.json`) is written into a real OPFS vault through the core, plus an empty
//    folder and a note with a BOM and CRLF line ends.
// 2. A note is typed into with real keystrokes and the zip is exported at once (the typed text
//    is still on its way to the file: the export must carry it).
// 3. The download is saved, tested with `unzip -t`, unpacked with `unzip`, and the unpacked
//    tree is compared with the vault as it was written: same files, same bytes, same folders,
//    and nothing else (no app-private files, no `.rbs-`/state/journal names). `.obsidian/*.json`
//    parses and is unchanged.
// 4. The same export is run again from a reloaded page, and the second zip has the same tree.
//
// Usage: pnpm --filter web build && node e2e/export-zip.mjs
// Starts a vite preview itself unless E2E_URL is set.
import { execFileSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join, relative, sep } from "node:path";
import assert from "node:assert/strict";
import { openFromTree } from "./tree-helpers.mjs";
import { openSampleVault, sampleFiles } from "./lib/fixture-vault.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4440; // not one of the other e2e scripts' ports: other worktrees run them too
const url = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;

let server;
if (!process.env.E2E_URL) {
  const { preview } = await import("vite");
  server = await preview({ preview: { port: PORT, strictPort: true, host: "127.0.0.1" } });
}

const work = mkdtempSync(join(tmpdir(), "robsidian-export-"));
const browser = await chromium.launch();
const problems = [];

/** `{ files: Map<path, Buffer>, dirs: Set<path> }` of an unpacked folder. */
function readTree(root) {
  const files = new Map();
  const dirs = new Set();
  const walk = (dir) => {
    for (const name of readdirSync(dir)) {
      const full = join(dir, name);
      const rel = relative(root, full).split(sep).join("/");
      if (statSync(full).isDirectory()) {
        dirs.add(rel);
        walk(full);
      } else files.set(rel, readFileSync(full));
    }
  };
  walk(root);
  return { files, dirs };
}

/** Click the export button and unpack what downloads. */
async function exportAndUnpack(page, label) {
  const download = page.waitForEvent("download");
  await page.getByRole("button", { name: "Export vault as zip" }).click();
  const d = await download;
  assert.match(d.suggestedFilename(), /^Export vault \d{4}-\d{2}-\d{2}\.zip$/, "the download is named after the vault and the day");
  const zip = join(work, `${label}.zip`);
  await d.saveAs(zip);
  const out = join(work, label);
  console.log(`${label}: ${execFileSync("unzip", ["-tq", zip]).toString().trim()}`);
  execFileSync("unzip", ["-q", zip, "-d", out]);
  return readTree(out);
}

try {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "light", acceptDownloads: true });
  ctx.on("page", (p) => {
    p.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
    p.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  });
  const page = await openSampleVault(ctx, url, "Export vault");

  // What the vault should hold: the sample, an empty folder, an odd note.
  const expected = new Map(sampleFiles().map((f) => [f.path, f.bytes]));
  const oddText = "﻿CRLF line\r\nsecond line\r\n";
  expected.set("Odd/Crlf.md", Buffer.from(oddText, "utf8"));
  await page.evaluate(async (text) => {
    await window.__robsidianCore.request({ type: "createFolder", path: "Empty folder" });
    await window.__robsidianCore.request({ type: "createFolder", path: "Odd" });
    await window.__robsidianCore.request({ type: "createNote", path: "Odd/Crlf.md", text });
  }, oddText);
  const expectedDirs = new Set(["Empty folder", "Odd"]);
  for (const p of expected.keys()) {
    const parts = p.split("/").slice(0, -1);
    for (let i = 1; i <= parts.length; i++) expectedDirs.add(parts.slice(0, i).join("/"));
  }

  // Type into a note and export at once.
  await openFromTree(page, "Welcome.md");
  const box = page.getByRole("textbox", { name: "Editing Welcome.md" });
  await box.waitFor();
  await page.locator(".cm-editor[data-doc-sync='synced']").waitFor();
  await box.click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type("\nTyped just before the export.");
  expected.set("Welcome.md", Buffer.concat([expected.get("Welcome.md"), Buffer.from("\nTyped just before the export.")]));

  const first = await exportAndUnpack(page, "first");
  const same = (tree, what) => {
    assert.deepEqual([...tree.files.keys()].sort(), [...expected.keys()].sort(), `${what}: the same files, and no others`);
    for (const [p, bytes] of expected) assert.ok(tree.files.get(p).equals(bytes), `${what}: ${p} has the vault's bytes`);
    assert.deepEqual([...tree.dirs].sort(), [...expectedDirs].sort(), `${what}: the same folders, empty ones too`);
  };
  same(first, "first export");
  console.log(`first export: ${first.files.size} files and ${first.dirs.size} folders, all bytes equal to the vault`);

  // The vault's own markers: Obsidian config intact, notes are plain .md, nothing private.
  const config = [...first.files.keys()].filter((p) => p.startsWith(".obsidian/"));
  assert.ok(config.length >= 4, `.obsidian/ config files are in the zip (${config.join(", ")})`);
  for (const p of config) JSON.parse(first.files.get(p).toString("utf8"));
  const private_ = [...first.files.keys(), ...first.dirs].filter((p) => /(^|\/)\.(rbs-|robsidian)|sqlite|\.db$|-journal$|-wal$|\.opaque$/i.test(p));
  assert.deepEqual(private_, [], "no app-private files in the zip");
  console.log(`.obsidian config: ${config.length} files, all valid JSON; app-private files: 0`);

  // Again after a reload: the same tree (the typed text is in the file by then).
  await page.reload();
  await page.getByRole("tree", { name: "Files" }).waitFor();
  same(await exportAndUnpack(page, "second"), "export after reload");
  console.log("export after reload: same tree");

  assert.deepEqual(problems, [], "no page errors");
  console.log("PASS: the exported zip unpacks to exactly the vault (Markdown, attachments, .obsidian), the shape Obsidian opens as a vault");
} finally {
  await browser.close();
  await server?.close();
  rmSync(work, { recursive: true, force: true });
}

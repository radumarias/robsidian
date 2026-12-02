// Loads fixtures/vaults/sample into a fresh browser vault (OPFS) for end-to-end scripts.
//
//   const page = await openSampleVault(browser/context, url);
//
// It creates a vault through the picker, then writes every fixture file through the core's
// createFolder / createNote / writeFile requests (the page exposes its core client as
// `window.__robsidianCore` when the URL has `?e2e`), and reloads so the vault opens with its
// first index build over the finished files. Reusable by any script that wants the sample vault.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

export const SAMPLE_DIR = join(dirname(fileURLToPath(import.meta.url)), "../../../../fixtures/vaults/sample");

/** Every file of the sample vault: `{ path, bytes }`, folders first by path. */
export function sampleFiles(dir = SAMPLE_DIR) {
  const out = [];
  const walk = (d) => {
    for (const name of readdirSync(d).sort()) {
      const full = join(d, name);
      if (statSync(full).isDirectory()) walk(full);
      else out.push({ path: relative(dir, full).split(sep).join("/"), bytes: readFileSync(full) });
    }
  };
  walk(dir);
  return out;
}

const isNote = (path) => path.toLowerCase().endsWith(".md");

/** Write the sample vault into the vault the page has open. */
async function writeSample(page) {
  const files = sampleFiles().map((f) => ({ path: f.path, b64: f.bytes.toString("base64"), note: isNote(f.path) }));
  await page.evaluate(async (files) => {
    const core = window.__robsidianCore;
    if (!core) throw new Error("the page has no test hook: load it with ?e2e");
    const folders = new Set();
    for (const f of files) {
      const parts = f.path.split("/").slice(0, -1);
      for (let i = 1; i <= parts.length; i++) folders.add(parts.slice(0, i).join("/"));
    }
    for (const dir of [...folders].sort()) await core.request({ type: "createFolder", path: dir });
    for (const f of files) {
      const bytes = Uint8Array.from(atob(f.b64), (c) => c.charCodeAt(0));
      if (f.note) await core.request({ type: "createNote", path: f.path, text: new TextDecoder().decode(bytes) });
      else await core.request({ type: "writeFile", path: f.path, bytes, overwrite: false, modified: null });
    }
  }, files);
}

/**
 * Open the app on a new page of `context`, create a vault called `name`, fill it with the sample
 * vault, reload, and return the page with the vault open and its files in the tree.
 */
export async function openSampleVault(context, url, name = "Sample") {
  const page = await context.newPage();
  const target = new URL(url);
  target.searchParams.set("e2e", "1");
  await page.goto(target.href);
  await page.getByTestId("vault-picker").waitFor();
  await page.getByLabel("Create your first vault").fill(name);
  await page.getByRole("button", { name: "Create vault" }).click();
  await page.getByRole("tree", { name: "Files" }).waitFor();
  await writeSample(page);
  await page.reload();
  await page.getByRole("tree", { name: "Files" }).waitFor();
  return page;
}

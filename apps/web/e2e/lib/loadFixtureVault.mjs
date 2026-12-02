// Load a fixture vault (fixtures/vaults/sample by default) into the vault the page has open,
// by writing its notes through the core's own worker protocol (`createNote` requests), so the
// index sees them as ordinary edits. Self-contained: it needs no hook in the app.
//
//   const tap = await tapCore(context_or_page);   // before the first page.goto
//   ... open or create a vault in the UI ...
//   await loadFixtureVault(page, { notes });       // or readFixtureNotes()
//
// How it works: `tapCore` wraps `Worker` so the page keeps a reference to the core worker, and
// `loadFixtureVault` posts requests on it with ids far above the client's own, and reads the
// replies from the same worker. The client ignores replies to ids it does not know.
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
export const SAMPLE_VAULT = path.resolve(here, "../../../../fixtures/vaults/sample");

/** Every Markdown note of the vault folder, as `{ path, text }` (vault paths use `/`). Skips dot-folders. */
export async function readFixtureNotes(root = SAMPLE_VAULT) {
  const notes = [];
  const walk = async (dir, prefix) => {
    for (const entry of (await readdir(dir, { withFileTypes: true })).sort((a, b) => a.name.localeCompare(b.name))) {
      if (entry.name.startsWith(".")) continue;
      const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
      if (entry.isDirectory()) await walk(path.join(dir, entry.name), rel);
      else if (entry.name.endsWith(".md")) notes.push({ path: rel, text: await readFile(path.join(dir, entry.name), "utf8") });
    }
  };
  await walk(root, "");
  return notes;
}

/** Call on a page or context before it navigates: keeps the core worker reachable as `window.__e2eCoreWorker`. */
export async function tapCore(target) {
  await target.addInitScript(() => {
    const Original = window.Worker;
    window.Worker = class extends Original {
      constructor(...args) {
        super(...args);
        window.__e2eCoreWorker = this;
      }
    };
  });
}

/** Write `notes` (default: the sample vault's) into the open vault. Resolves with how many were written. */
export async function loadFixtureVault(page, { notes } = {}) {
  const list = notes ?? (await readFixtureNotes());
  await page.waitForFunction(() => window.__e2eCoreWorker !== undefined, null, { timeout: 30_000 });
  const written = await page.evaluate(
    (items) =>
      new Promise((resolve, reject) => {
        const worker = window.__e2eCoreWorker;
        const base = 0x7000_0000;
        const pending = new Map();
        let done = 0;
        const onMessage = (e) => {
          const m = e.data;
          if (!m || m.type !== "reply" || !pending.has(m.id)) return;
          const item = pending.get(m.id);
          pending.delete(m.id);
          if (m.outcome.status !== "ok") {
            worker.removeEventListener("message", onMessage);
            reject(new Error(`createNote ${item.path} failed: ${JSON.stringify(m.outcome.error)}`));
            return;
          }
          if (++done === items.length) {
            worker.removeEventListener("message", onMessage);
            resolve(done);
          }
        };
        worker.addEventListener("message", onMessage);
        items.forEach((item, i) => {
          pending.set(base + i, item);
          worker.postMessage({ type: "request", id: base + i, request: { type: "createNote", path: item.path, text: item.text } });
        });
        if (items.length === 0) resolve(0);
      }),
    list,
  );
  return written;
}

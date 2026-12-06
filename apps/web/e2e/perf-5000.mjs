// The web half of P1-16b's performance pass (docs/design/performance.md): the app on a
// 5,000-note vault in OPFS, in Chromium, release Wasm.
//
// 1. Writes the synthetic vault of the core's budget tests to a folder (once; it is cached):
//    `cargo run --release -p robsidian-core --example synthetic_vault`. PERF_VAULT_DIR names
//    a folder to use instead.
// 2. Creates a browser vault and fills it through the core's own requests (`createFolder`,
//    `createNote`, `writeFile`), plus `Hub.md` with PERF_HUB_LINKS notes linking to it and a
//    20 KB `Long.md`.
// 3. Opens the vault in a new tab PERF_OPENS times (a fresh worker and Wasm instance each
//    time, the vault read back from OPFS) and measures, from navigation start: first paint,
//    the tree's first rows, and `Ready` (the scan and the index build).
// 4. In the last tab: memory (page JS heap, Wasm memory), the file tree with every folder
//    expanded (render and scroll), opening a note, typing in the 20 KB note (keystroke to the
//    next frame and to `data-doc-sync=synced`), the quick switcher, search, the backlinks and
//    outline panels, a rename of `Hub.md` with link rewriting, and an export of the vault as a
//    zip (click to download, P1-15c).
// 5. The size of the Wasm module in dist/.
//
// Usage: pnpm --filter web build && node e2e/perf-5000.mjs   (or `pnpm --filter web perf`)
// Starts `vite preview` unless E2E_URL is set. PERF_JSON=/path.json writes the numbers.
// Filling the vault takes minutes (P1-16b measured about 90 ms per `createNote` at 5,000
// notes): PERF_PROFILE=/some/dir keeps the browser profile there and fills it only once, so a
// later run with the same folder measures at once. PERF_TRACE=1 prints, for the first open,
// the core requests the page made before `Ready` and how long each waited for its reply.
// Fails only on a clear regression: the limits below are several times today's numbers (the Wasm
// ones are the budgets in scripts/wasm-budgets.mjs, set about 10 % above today's), so
// a noisy machine does not fail it. It is not part of `pnpm e2e` (it takes minutes).
import { spawnSync } from "node:child_process";
import { createRequire } from "node:module";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { brotliCompressSync, gzipSync } from "node:zlib";
import { WASM_BUDGETS } from "../../../scripts/wasm-budgets.mjs";
import assert from "node:assert/strict";

const { chromium } = createRequire(import.meta.url)("playwright");
const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "../../..");
const PORT = Number(process.env.PERF_PORT ?? 4450);
const url = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;
const NOTES = Number(process.env.PERF_NOTES ?? 5000);
const OPENS = Number(process.env.PERF_OPENS ?? 3);
const HUB_LINKS = Number(process.env.PERF_HUB_LINKS ?? 200);
const KEYS = 40;

/** Regression limits, several times the measured values (docs/design/performance.md). */
const LIMITS = {
  readyMs: 60_000,
  firstPaintMs: 3_000,
  treeMs: 10_000,
  openNoteMs: 2_000,
  keyFrameP95Ms: 100,
  keySyncedP95Ms: 500,
  switcherOpenMs: 2_000,
  switcherKeyP95Ms: 300,
  searchMs: 2_000,
  backlinksMs: 3_000,
  outlineMs: 3_000,
  renameMs: 30_000,
  treeFrameP95Ms: 50,
  wasmMemoryMb: WASM_BUDGETS.memoryMb, // the budget, scripts/wasm-budgets.mjs
  pageHeapMb: 256,
  wasmBytesMb: WASM_BUDGETS.rawMb,
  wasmGzipMb: WASM_BUDGETS.gzipMb,
  exportMs: 300_000,
};

const stats = (xs) => {
  const s = [...xs].sort((a, b) => a - b);
  const q = (p) => (s.length ? s[Math.min(s.length - 1, Math.floor(p * s.length))] : 0);
  const r = (x) => Math.round(x * 10) / 10;
  return { n: s.length, p50: r(q(0.5)), p95: r(q(0.95)), max: r(s.at(-1) ?? 0) };
};
const ms = (x) => Math.round(x);

// ---- The vault on disk ----------------------------------------------------------------

const vaultDir = process.env.PERF_VAULT_DIR ?? join(tmpdir(), `robsidian-synthetic-${NOTES}-42`);
if (!existsSync(join(vaultDir, "Folder 0"))) {
  console.log(`perf: writing the synthetic vault to ${vaultDir}`);
  const r = spawnSync("cargo", ["run", "--release", "-q", "-p", "robsidian-core", "--example", "synthetic_vault", "--", vaultDir, String(NOTES), "42"], {
    cwd: root,
    stdio: "inherit",
  });
  assert.equal(r.status, 0, "the synthetic vault generator failed");
}

function readVault(dir) {
  const notes = [];
  const files = [];
  const walk = (d) => {
    for (const name of readdirSync(d).sort()) {
      const full = join(d, name);
      const path = relative(dir, full).split(sep).join("/");
      if (statSync(full).isDirectory()) walk(full);
      else if (name.endsWith(".md")) notes.push({ path, text: readFileSync(full, "utf8") });
      else files.push({ path, b64: readFileSync(full).toString("base64") });
    }
  };
  walk(dir);
  return { notes, files };
}

const { notes, files } = readVault(vaultDir);
// `Hub.md`, linked from HUB_LINKS notes spread over the vault: the rename to time.
const step = Math.max(1, Math.floor(notes.length / HUB_LINKS));
let hubLinks = 0;
for (let i = 0; i < notes.length && hubLinks < HUB_LINKS; i += step, hubLinks++) notes[i].text += "\nSee [[Hub]] for the overview.\n";
notes.push({ path: "Hub.md", text: "# Hub\n\nThe overview.\n\n## Links\n\nNothing yet.\n" });
// `Long.md`: about 20 KB of the vault's own text, as the index's edit budget uses.
let long = "";
for (const n of notes) {
  if (long.length >= 20 * 1024) break;
  long += n.text.replace(/^---\n[\s\S]*?\n---\n/, "");
}
notes.push({ path: "Long.md", text: long });
const folders = [...new Set([...notes, ...files].flatMap((f) => f.path.split("/").slice(0, -1).map((_, i, a) => a.slice(0, i + 1).join("/"))))].sort();
const textBytes = notes.reduce((n, x) => n + Buffer.byteLength(x.text), 0);
console.log(`perf: ${notes.length} notes (${ms(textBytes / 1024)} KB), ${files.length} attachments, ${folders.length} folders; ${hubLinks} link to Hub.md`);

// ---- The browser ----------------------------------------------------------------------

let server;
if (!process.env.E2E_URL) {
  const { preview } = await import("vite");
  server = await preview({ preview: { port: PORT, strictPort: true, host: "127.0.0.1" } });
}

/** Keeps the core worker reachable and marks, in the page's clock, when the vault reports its states. */
const instrument = () => {
  window.__perf = { marks: {}, keys: [], requests: new Map(), done: [] };
  // The shell state the script asks for before a load (`perf-shell`): folders to expand, and
  // whether to start without tabs and with the default sidebars.
  // Written here, before the app reads it: the page being left writes its own state as it goes.
  const want = localStorage.getItem("perf-shell");
  if (want !== null) {
    localStorage.removeItem("perf-shell");
    const { expanded, fresh } = JSON.parse(want);
    const raw = JSON.parse(localStorage.getItem("robsidian.shell.v1") ?? "{}");
    const next = { ...raw, v: 1, expandedFolders: expanded };
    // A fresh start: no tabs, the Files panel showing, the right sidebar closed.
    if (fresh) {
      delete next.layout;
      delete next.sidebars;
    }
    localStorage.setItem("robsidian.shell.v1", JSON.stringify(next));
  }
  const Original = window.Worker;
  window.Worker = class extends Original {
    constructor(...args) {
      super(...args);
      // The export's deflate workers are not the core's.
      if (args[1]?.name !== "robsidian-core") return;
      window.__e2eCoreWorker = this;
      this.addEventListener("message", (e) => {
        const m = e.data;
        if (m?.type === "reply") {
          const r = window.__perf.requests.get(m.id);
          if (r) {
            window.__perf.requests.delete(m.id);
            window.__perf.done.push({ type: r.type, at: r.at, ms: performance.now() - r.at });
          }
          return;
        }
        if (!m || m.type !== "event") return;
        const ev = m.event;
        const marks = window.__perf.marks;
        if (ev.type === "vaultState") marks[`state:${ev.state}`] ??= performance.now();
        if (ev.type === "scanProgress" && ev.done === ev.total) marks.scanned ??= performance.now();
      });
    }
    postMessage(message, ...rest) {
      if (message?.type === "request") window.__perf.requests.set(message.id, { type: message.request.type, at: performance.now() });
      return super.postMessage(message, ...rest);
    }
  };
  // Every keystroke: when it happened, the end of the next frame, and when the editor next says `synced`.
  document.addEventListener(
    "keydown",
    (e) => {
      const k = { at: e.timeStamp, frame: null, synced: null };
      window.__perf.keys.push(k);
      requestAnimationFrame(() => {
        const c = new MessageChannel();
        c.port1.onmessage = () => (k.frame = performance.now() - k.at);
        c.port2.postMessage(null);
      });
    },
    true,
  );
  new MutationObserver((records) => {
    for (const r of records) {
      if (r.attributeName !== "data-doc-sync" || r.target.dataset.docSync !== "synced") continue;
      const now = performance.now();
      for (const k of window.__perf.keys) if (k.synced === null) k.synced = now - k.at;
    }
  }).observe(document, { subtree: true, attributes: true, attributeFilter: ["data-doc-sync"] });
};

/** One request on the core worker, beside the page's own client (ids far above the client's). */
let nextId = 0x7200_0000;
const core = (page, request) =>
  page.evaluate(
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
    { id: nextId++, request },
  );

/** Many requests at once on the core worker; resolves when every reply is in. */
const coreAll = (page, requests) =>
  page.evaluate(
    ({ base, requests }) =>
      new Promise((resolve, reject) => {
        const worker = window.__e2eCoreWorker;
        let left = requests.length;
        const onMessage = (e) => {
          const m = e.data;
          if (!m || m.type !== "reply" || m.id < base || m.id >= base + requests.length) return;
          if (m.outcome.status !== "ok") {
            worker.removeEventListener("message", onMessage);
            reject(new Error(`${JSON.stringify(requests[m.id - base]).slice(0, 200)}: ${JSON.stringify(m.outcome.error)}`));
          } else if (--left === 0) {
            worker.removeEventListener("message", onMessage);
            resolve();
          }
        };
        worker.addEventListener("message", onMessage);
        requests.forEach((r, i) => {
          const request = r.b64 ? { type: "writeFile", path: r.path, bytes: Uint8Array.from(atob(r.b64), (c) => c.charCodeAt(0)), overwrite: false, modified: null } : r;
          worker.postMessage({ type: "request", id: base + i, request });
        });
        if (left === 0) resolve();
      }),
    { base: (nextId += 1_000_000) - 1_000_000, requests },
  );

const pageNow = (page) => page.evaluate(() => performance.now());
/** Run `action`, then wait (polling every frame) until `predicate` holds; the time between, in ms. */
async function timed(page, action, predicate, arg, timeout = 60_000) {
  const start = await pageNow(page);
  await action();
  const handle = await page.waitForFunction(
    ({ src, arg }) => {
      const ok = new Function("arg", `return (${src})(arg)`)(arg);
      return ok ? performance.now() : false;
    },
    { src: predicate.toString(), arg },
    { polling: "raf", timeout },
  );
  return (await handle.jsonValue()) - start;
}

const results = { notes: notes.length, opens: [] };
const problems = [];
const profile = process.env.PERF_PROFILE ?? mkdtempSync(join(tmpdir(), "robsidian-perf-"));
const seeded = join(profile, "robsidian-perf-seeded");
const ctx = await chromium.launchPersistentContext(profile, { viewport: { width: 1400, height: 900 }, colorScheme: "light", acceptDownloads: true });
try {
  await ctx.addInitScript(instrument);
  const watch = (page) => {
    page.setDefaultTimeout(60_000);
    page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
    page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  };
  const target = new URL(url);
  target.searchParams.set("e2e", "1");

  // ---- Fill the vault ----
  if (!existsSync(seeded)) {
    const seed = await ctx.newPage();
    watch(seed);
    await seed.goto(target.href);
    await seed.getByTestId("vault-picker").waitFor();
    await seed.getByLabel("Create your first vault").fill("Perf");
    await seed.getByRole("button", { name: "Create vault" }).click();
    await seed.getByRole("tree", { name: "Files" }).waitFor();
    const t = Date.now();
    await coreAll(seed, folders.map((path) => ({ type: "createFolder", path })));
    for (let i = 0; i < notes.length; i += 500) {
      await coreAll(seed, notes.slice(i, i + 500).map((n) => ({ type: "createNote", path: n.path, text: n.text })));
    }
    await coreAll(seed, files);
    results.fillMs = Date.now() - t;
    console.log(`perf: filled through createNote in ${(results.fillMs / 1000).toFixed(1)} s`);
    await seed.waitForTimeout(1_500); // debounced writes settle
    await seed.close();
    writeFileSync(seeded, `${notes.length}\n`);
  }

  // A profile kept from an earlier run may have folders expanded: start collapsed.
  const reset = await ctx.newPage();
  await reset.goto(new URL("?vault=sample", url).href);
  await reset.evaluate(() => localStorage.setItem("perf-shell", JSON.stringify({ expanded: [], fresh: true })));
  await reset.close();

  // ---- Open it again, PERF_OPENS times ----
  let page;
  for (let i = 0; i < OPENS; i++) {
    if (page) await page.close();
    page = await ctx.newPage();
    watch(page);
    await page.goto(target.href);
    const tree = await page.waitForFunction(() => document.querySelectorAll('[role="tree"][aria-label="Files"] [role="treeitem"]').length > 1 && performance.now(), null, {
      polling: "raf",
      timeout: 120_000,
    });
    const treeMs = await tree.jsonValue();
    let readyMs = null;
    for (const deadline = Date.now() + 180_000; Date.now() < deadline; ) {
      const marks = await page.evaluate(() => window.__perf.marks);
      if (marks["state:ready"]) {
        readyMs = marks["state:ready"];
        break;
      }
      const info = await core(page, { type: "vaultInfo" }).catch(() => null);
      if (info?.state === "ready") {
        readyMs = (marks["state:ready"] ?? (await pageNow(page)));
        break;
      }
      await page.waitForTimeout(100);
    }
    assert.ok(readyMs !== null, "the vault did not reach Ready");
    const open = await page.evaluate(() => ({
      firstPaint: performance.getEntriesByName("first-contentful-paint")[0]?.startTime ?? null,
      scanned: window.__perf.marks.scanned ?? null,
    }));
    if (i === 0 && process.env.PERF_TRACE) {
      const trace = await page.evaluate(() => ({ done: window.__perf.done, pending: [...window.__perf.requests.values()] }));
      const byType = {};
      for (const r of trace.done.filter((r) => r.at < readyMs)) {
        const t = (byType[r.type] ??= { n: 0, totalMs: 0, maxMs: 0, firstAt: Infinity, lastEnd: 0 });
        t.n++;
        t.totalMs += Math.round(r.ms);
        t.maxMs = Math.max(t.maxMs, Math.round(r.ms));
        t.firstAt = Math.min(t.firstAt, Math.round(r.at));
        t.lastEnd = Math.max(t.lastEnd, Math.round(r.at + r.ms));
      }
      console.log(`perf: requests before Ready: ${JSON.stringify(byType)}; pending: ${JSON.stringify(trace.pending)}`);
    }
    results.opens.push({ firstPaintMs: ms(open.firstPaint), treeMs: ms(treeMs), scannedMs: open.scanned && ms(open.scanned), readyMs: ms(readyMs) });
    console.log(`perf: open ${i + 1}: first paint ${ms(open.firstPaint)} ms, tree ${ms(treeMs)} ms, scan done ${open.scanned ? ms(open.scanned) : "?"} ms, Ready ${ms(readyMs)} ms`);
  }

  // ---- Memory after open ----
  await page.waitForTimeout(1_000);
  const worker = page.workers().find((w) => w.url().includes("worker"));
  const wasmBytes = worker ? await worker.evaluate(() => self.robsidianWasmMemory?.buffer.byteLength ?? null) : null;
  const workerHeap = worker ? await worker.evaluate(() => performance.memory?.usedJSHeapSize ?? null).catch(() => null) : null;
  const pageHeap = await page.evaluate(() => performance.memory?.usedJSHeapSize ?? null);
  results.memory = { pageHeapMb: pageHeap && +(pageHeap / 1e6).toFixed(1), workerHeapMb: workerHeap && +(workerHeap / 1e6).toFixed(1), wasmMemoryMb: wasmBytes && +(wasmBytes / 1e6).toFixed(1) };
  console.log(`perf: memory ${JSON.stringify(results.memory)}`);

  // ---- The file tree with every folder expanded ----
  const rowCount = () => page.evaluate(() => document.querySelectorAll('[role="tree"][aria-label="Files"] [role="treeitem"]').length);
  /** Reload the app with `paths` expanded. */
  const reloadExpanded = async (paths) => {
    await page.evaluate((expanded) => localStorage.setItem("perf-shell", JSON.stringify({ expanded, fresh: false })), paths);
    await page.reload();
  };
  // One folder: a click to the rows on screen.
  const firstFolder = page.locator('[role="treeitem"][data-path="Folder 0"]');
  results.treeExpandOneMs = ms(
    await timed(
      page,
      () => firstFolder.click(),
      () => document.querySelector('[role="treeitem"][data-path="Folder 0/Note 0.md"]') !== null,
    ),
  );
  await reloadExpanded(folders);
  // The first folder's files on screen (a long tree renders only the rows near the view).
  const all = await page.waitForFunction(
    () => document.querySelector('[role="treeitem"][data-path="Attachments/image-0.png"]') !== null && performance.now(),
    null,
    { polling: "raf", timeout: 120_000 },
  );
  results.treeAllExpanded = { rowsInDom: await rowCount(), firstRowsMs: ms(await all.jsonValue()) };
  // Wait for Ready again before the rest.
  await page.waitForFunction(() => window.__perf.marks["state:ready"] !== undefined, null, { timeout: 180_000 }).catch(() => {});
  const scroll = await page.evaluate(async () => {
    // The tree scrolls inside the sidebar: its nearest scrolling ancestor.
    let tree = document.querySelector('[role="tree"][aria-label="Files"]');
    while (tree && !(tree.scrollHeight > tree.clientHeight && /auto|scroll/.test(getComputedStyle(tree).overflowY))) tree = tree.parentElement;
    const frames = [];
    const steps = Math.min(400, Math.ceil(tree.scrollHeight / 120));
    for (let i = 0; i < steps; i++) {
      const start = performance.now();
      tree.scrollTop += 120;
      await new Promise((r) => requestAnimationFrame(() => {
        const c = new MessageChannel();
        c.port1.onmessage = () => r();
        c.port2.postMessage(null);
      }));
      frames.push(performance.now() - start);
    }
    return { frames, height: tree.scrollHeight };
  });
  results.treeScroll = { ...stats(scroll.frames), scrollHeight: scroll.height };
  // Collapse a folder with everything expanded: a re-render of the whole tree.
  results.treeCollapseOneMs = ms(
    await timed(
      page,
      () => page.evaluate(() => document.querySelector('[role="treeitem"][data-path="Attachments"]')?.click()),
      () => document.querySelector('[role="treeitem"][data-path="Attachments/image-0.png"]') === null,
    ),
  );
  console.log(`perf: tree ${JSON.stringify({ one: results.treeExpandOneMs, all: results.treeAllExpanded, scroll: results.treeScroll, collapse: results.treeCollapseOneMs })}`);
  await reloadExpanded([]);
  await page.locator('[role="treeitem"][data-path="Long.md"]').waitFor({ timeout: 120_000 });
  await page.waitForFunction(() => window.__perf.marks["state:ready"] !== undefined, null, { timeout: 180_000 });

  // ---- Opening a note ----
  const synced = (path) => document.querySelector(`[aria-label="Editing ${path}"]`)?.closest(".cm-editor")?.dataset.docSync === "synced";
  results.openNoteMs = [];
  for (const path of ["Hub.md", "Long.md"]) {
    results.openNoteMs.push(
      ms(await timed(page, () => page.locator(`[role="treeitem"][data-path="${path}"]`).click(), synced, path)),
    );
  }
  console.log(`perf: open a note (Hub.md, Long.md, 20 KB) ${results.openNoteMs.join(", ")} ms`);

  // ---- Typing in the 20 KB note ----
  const editor = page.getByRole("textbox", { name: "Editing Long.md" });
  await editor.click();
  await page.keyboard.press("Control+End");
  await page.waitForTimeout(300);
  await page.evaluate(() => (window.__perf.keys = []));
  for (const ch of "The quick brown fox jumps over the lazy dog".slice(0, KEYS)) {
    await page.keyboard.type(ch);
    await page.waitForTimeout(120);
  }
  await page.waitForFunction(synced, "Long.md");
  const keys = await page.evaluate(() => window.__perf.keys);
  results.typing = { frame: stats(keys.map((k) => k.frame ?? Infinity)), synced: stats(keys.map((k) => k.synced ?? Infinity)) };
  console.log(`perf: typing in Long.md: to the next frame ${JSON.stringify(results.typing.frame)}, to synced ${JSON.stringify(results.typing.synced)}`);

  // ---- Quick switcher ----
  await page.keyboard.press("Escape");
  const switcherOpen = async () =>
    timed(
      page,
      () => page.keyboard.press("Control+o"),
      () => document.querySelectorAll('[data-testid="switcher"] [role="option"]').length > 0,
    );
  results.switcherOpenMs = [ms(await switcherOpen())];
  await page.evaluate(() => (window.__perf.keys = []));
  for (const ch of "note 4321") {
    await page.keyboard.type(ch);
    await page.waitForTimeout(80);
  }
  await page.waitForTimeout(300);
  const sk = await page.evaluate(() => window.__perf.keys);
  results.switcherKey = stats(sk.map((k) => k.frame ?? Infinity));
  results.switcherOptions = await page.evaluate(() => document.querySelectorAll('[data-testid="switcher"] [role="option"]').length);
  await page.keyboard.press("Escape");
  results.switcherOpenMs.push(ms(await switcherOpen()));
  await page.keyboard.press("Escape");
  console.log(`perf: switcher open ${results.switcherOpenMs.join(", ")} ms, a keystroke ${JSON.stringify(results.switcherKey)}, ${results.switcherOptions} rows shown`);

  // ---- Search ----
  await page.keyboard.press("Control+Shift+F");
  const input = page.getByRole("combobox", { name: "Search the vault" });
  await input.waitFor();
  results.searchMs = [];
  for (const q of ["mountain", "kitchen river", "Москва", "会議", "project review"]) {
    await input.fill("");
    await page.waitForTimeout(400);
    await input.fill(q);
    results.searchMs.push(
      ms(
        await timed(
          page,
          () => input.press("Enter"),
          (q) => {
            const list = document.querySelector('[role="listbox"][aria-label="Search results"]');
            return list?.dataset.answered === q && list.querySelector('[role="option"]') !== null;
          },
          q,
        ),
      ),
    );
  }
  console.log(`perf: search (Enter to results) ${results.searchMs.join(", ")} ms`);

  // ---- Backlinks and outline ----
  const showPanel = async (name) => {
    const right = page.locator('aside[aria-label="Right sidebar"]');
    if (await right.getAttribute("data-collapsed").catch(() => null)) await page.keyboard.press("Escape");
    await page.locator('[role="toolbar"][aria-label="Right sidebar panels"]').getByRole("button", { name, exact: true }).click();
    await page.getByRole("heading", { name, exact: true, level: 2 }).waitFor();
  };
  await page.keyboard.press("Escape");
  await page.locator('[role="toolbar"][aria-label="Left sidebar panels"]').getByRole("button", { name: "Files", exact: true }).click();
  await page.locator('[role="treeitem"][data-path="Long.md"]').click();
  await page.waitForFunction(synced, "Long.md");
  await showPanel("Backlinks");
  results.backlinksMs = ms(
    await timed(
      page,
      () => page.locator('[role="treeitem"][data-path="Hub.md"]').click(),
      (n) => document.querySelectorAll('aside[aria-label="Right sidebar"] [data-testid="backlink"]').length >= n,
      hubLinks,
    ),
  );
  console.log(`perf: backlinks of Hub.md (${hubLinks}) shown ${results.backlinksMs} ms after the click`);
  await showPanel("Outline");
  await page.waitForFunction(() => document.querySelectorAll('aside[aria-label="Right sidebar"] [data-testid="heading"]').length >= 2);
  await page.getByRole("textbox", { name: "Editing Hub.md" }).click();
  await page.keyboard.press("Control+End");
  const fresh = `Fresh heading ${Date.now()}`;
  results.outlineMs = ms(
    await timed(
      page,
      () => page.keyboard.type(`\n## ${fresh}\n`),
      (fresh) => [...document.querySelectorAll('aside[aria-label="Right sidebar"] [data-testid="heading"]')].some((e) => e.textContent === fresh),
      fresh,
    ),
  );
  console.log(`perf: outline shows a typed heading ${results.outlineMs} ms after the first key typed`);

  // ---- Rename with link rewriting ----
  await page.waitForFunction(synced, "Hub.md");
  const hubId = await core(page, { type: "idForPath", path: "Hub.md" });
  const t0 = Date.now();
  await core(page, { type: "rename", id: hubId, to: "Hub renamed.md", options: { updateLinks: true } });
  results.renameMs = Date.now() - t0;
  const sample = await core(page, { type: "idForPath", path: notes[0].path });
  const sampleText = await core(page, { type: "readText", id: sample });
  assert.ok(sampleText.includes("[[Hub renamed]]"), `${notes[0].path} links to the new name`);
  results.renameTreeMs = ms(
    await page
      .waitForFunction(() => document.querySelector('[role="treeitem"][data-path="Hub renamed.md"]') !== null && performance.now(), null, { polling: "raf" })
      .then((h) => h.jsonValue()) - (await pageNow(page)) + results.renameMs,
  );
  console.log(`perf: rename of Hub.md with ${hubLinks} links rewritten: ${results.renameMs} ms`);
  // Back, so that a kept profile (PERF_PROFILE) can be measured again.
  await core(page, { type: "rename", id: hubId, to: "Hub.md", options: { updateLinks: true } });

  // ---- Export as zip (storage.md: 30 MB/s, worker to zip) ----
  // The toolbar's export: list, read every file in 2 MB ranges, deflate the notes, build the
  // zip. Timed from the click to the download, and divided into the vault's file bytes.
  const listed = await core(page, { type: "listFiles", dir: null, recursive: true });
  const vaultFiles = listed.entries.filter((e) => e.kind === "file");
  const vaultBytes = vaultFiles.reduce((n, e) => n + e.size, 0);
  // The two renames above rewrote 400 notes, which the core writes after a debounce, and an export
  // writes whatever is waiting before it reads. That flush (up to 0.4 s here) is the core's, not the
  // export's: let it settle, as the fill does, so that the number is the export's own.
  await page.waitForTimeout(3_000);
  // The page's main thread must not be held for more than 50 ms at a time while it runs (P5-09c):
  // the long task entries (tasks over 50 ms) from the click until the download starts.
  await page.evaluate(() => {
    // The page's own clock for "click to download": from the click the app gets to the click it
    // makes on the download link. Playwright's `click()` first scrolls, waits for the button to be
    // stable and hit-tests it, and its download event comes a CDP round trip after the link is
    // clicked: about 35 ms either side that the app has no part in. Both are reported.
    window.__exportMarks = {};
    document.addEventListener(
      "click",
      (e) => {
        if (!(e.target instanceof Element)) return;
        if (e.target.closest("button")) window.__exportMarks.click ??= performance.now();
        else if (e.target instanceof HTMLAnchorElement && e.target.hasAttribute("download")) window.__exportMarks.download ??= performance.now();
      },
      true,
    );
    window.__exportLongTasks = [];
    new PerformanceObserver((list) => {
      for (const e of list.getEntries()) window.__exportLongTasks.push(e.duration);
    }).observe({ type: "longtask" });
  });
  const download = page.waitForEvent("download", { timeout: LIMITS.exportMs });
  const e0 = Date.now();
  await page.getByRole("button", { name: "Export vault as zip" }).click();
  const zip = await download;
  const exportMs = Date.now() - e0;
  // The observer delivers its entries a moment after the tasks end.
  await page.waitForTimeout(200);
  const exportLongTasks = await page.evaluate(() => window.__exportLongTasks);
  const marks = await page.evaluate(() => window.__exportMarks);
  assert.ok(marks.click !== undefined && marks.download !== undefined, `the page saw the click and the download: ${JSON.stringify(marks)}`);
  const pageMs = Math.round(marks.download - marks.click);
  const zipPath = join(profile, "perf-export.zip");
  await zip.saveAs(zipPath);
  const zipBytes = statSync(zipPath).size;
  // The zip must be a valid one for a stock unzip, whatever made it.
  const tested = spawnSync("unzip", ["-tq", zipPath], { encoding: "utf8" });
  assert.equal(tested.status, 0, `unzip -t of the exported zip: ${tested.stdout}${tested.stderr}`);
  rmSync(zipPath, { force: true });
  results.export = {
    files: vaultFiles.length,
    vaultMb: +(vaultBytes / 1e6).toFixed(1),
    zipMb: +(zipBytes / 1e6).toFixed(1),
    ms: exportMs,
    mbPerS: +(vaultBytes / 1e6 / (exportMs / 1e3)).toFixed(1),
    pageMs,
    pageMbPerS: +(vaultBytes / 1e6 / (pageMs / 1e3)).toFixed(1),
    longTasks: { count: exportLongTasks.length, maxMs: Math.round(Math.max(0, ...exportLongTasks)) },
  };
  console.log(`perf: export as zip ${JSON.stringify(results.export)}`);

  // ---- The Wasm module ----
  const assets = join(here, "../dist/assets");
  const wasm = readdirSync(assets).find((f) => f.endsWith(".wasm"));
  if (wasm) {
    const bytes = readFileSync(join(assets, wasm));
    results.wasm = { rawMb: +(bytes.length / 1e6).toFixed(2), gzipMb: +(gzipSync(bytes, { level: 9 }).length / 1e6).toFixed(2), brotliMb: +(brotliCompressSync(bytes).length / 1e6).toFixed(2) };
    console.log(`perf: Wasm module ${JSON.stringify(results.wasm)}`);
  }
  await page.close();
} finally {
  await ctx.close();
  await server?.close();
  if (!process.env.PERF_PROFILE) rmSync(profile, { recursive: true, force: true });
}

if (process.env.PERF_JSON) writeFileSync(process.env.PERF_JSON, JSON.stringify(results, null, 2));

// ---- Clear regressions only ----
const worst = (k) => Math.max(...results.opens.map((o) => o[k]));
const checks = [
  ["Ready after a reopen", worst("readyMs"), LIMITS.readyMs],
  ["first paint", worst("firstPaintMs"), LIMITS.firstPaintMs],
  ["the tree's first rows", worst("treeMs"), LIMITS.treeMs],
  ["opening a note", Math.max(...results.openNoteMs), LIMITS.openNoteMs],
  ["a keystroke to the next frame, p95", results.typing.frame.p95, LIMITS.keyFrameP95Ms],
  ["a keystroke to synced, p95", results.typing.synced.p95, LIMITS.keySyncedP95Ms],
  ["the switcher opening", Math.max(...results.switcherOpenMs), LIMITS.switcherOpenMs],
  ["a switcher keystroke, p95", results.switcherKey.p95, LIMITS.switcherKeyP95Ms],
  ["a search", Math.max(...results.searchMs), LIMITS.searchMs],
  ["the backlinks panel", results.backlinksMs, LIMITS.backlinksMs],
  ["the outline panel", results.outlineMs, LIMITS.outlineMs],
  ["a rename with link rewriting", results.renameMs, LIMITS.renameMs],
  ["a tree scroll frame, p95", results.treeScroll.p95, LIMITS.treeFrameP95Ms],
  ["Wasm memory", results.memory.wasmMemoryMb ?? 0, LIMITS.wasmMemoryMb],
  ["page JS heap", results.memory.pageHeapMb ?? 0, LIMITS.pageHeapMb],
  ["the Wasm module, raw", results.wasm?.rawMb ?? 0, LIMITS.wasmBytesMb],
  ["the Wasm module, gzip", results.wasm?.gzipMb ?? 0, LIMITS.wasmGzipMb],
  ["an export as zip", results.export.ms, LIMITS.exportMs],
];
const failed = checks.filter(([, got, limit]) => !(got <= limit));
for (const [what, got, limit] of failed) console.error(`perf: REGRESSION: ${what} ${got} > ${limit}`);
if (problems.length) console.error(`perf: page errors:\n${problems.join("\n")}`);
if (failed.length || problems.length) process.exit(1);
console.log("perf-5000: OK");

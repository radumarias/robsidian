#!/usr/bin/env node
// Every performance budget the design notes set, measured and printed as one table (row
// P5-09b, docs/design/performance.md). It runs the existing harnesses, keeps their output in a
// folder, and reads each budget's number back out of that output:
//
//   native    cargo test --release -p robsidian-core --lib -- --test-threads=1 five_thousand --nocapture
//   index     scripts/test-wasm-browser.sh --release --test index_browser -- --nocapture
//   storage   scripts/test-wasm-browser.sh --release --test perf_browser -- --nocapture
//   app       node apps/web/e2e/perf-5000.mjs           (PERF_JSON; needs `pnpm --filter web build`)
//   live      node apps/web/e2e/live-preview-perf.mjs   (PERF_JSON; the same build)
//   takeover  node apps/web/e2e/two-tabs.mjs            (the same build)
//
// Usage:
//   node scripts/perf-budgets.mjs --run all [--runs 3] [--logs DIR]
//   node scripts/perf-budgets.mjs --run app,live --logs DIR   (adds to the logs already there)
//   node scripts/perf-budgets.mjs --logs DIR                   (prints the table, runs nothing)
//
// Each budget's cell is the range over every run found in DIR. A budget is "met" when every
// run is within it, "MISS" when one is not, and "not measured" when no harness here can
// measure it (the reason is printed). It exits 0 when the table is printed, misses or not: the
// row's check is that each budget is met or listed. The exception is the Wasm budgets (row
// P5-09e, scripts/wasm-budgets.mjs): the module's raw and gzip size, read from apps/web/dist,
// and the Wasm memory after `Ready`, read from the app harness's output. When one of those
// is exceeded the script exits 1 after printing the table. Lower a limit for one run to see
// that, e.g. `ROBSIDIAN_BUDGET_WASM_RAW_MB=10`. Timings depend on the machine; say which.
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { cpus, loadavg, tmpdir, totalmem } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { brotliCompressSync, gzipSync } from "node:zlib";
import { WASM_BUDGETS } from "./wasm-budgets.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const web = join(root, "apps/web");

const args = process.argv.slice(2);
const opt = (name) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : undefined;
};
const ALL = ["native", "index", "storage", "app", "live", "takeover"];
const runList = opt("--run") === "all" ? ALL : (opt("--run")?.split(",").filter(Boolean) ?? []);
for (const h of runList) if (!ALL.includes(h)) throw new Error(`unknown harness ${h}; one of ${ALL.join(", ")}`);
const runs = Number(opt("--runs") ?? 1);
const logs = resolve(opt("--logs") ?? mkdtempSync(join(tmpdir(), "robsidian-budgets-")));
mkdirSync(logs, { recursive: true });

// ---- Running the harnesses ----------------------------------------------------------------

const HARNESS = {
  native: { cmd: "cargo", argv: ["test", "--release", "-p", "robsidian-core", "--lib", "--", "--test-threads=1", "five_thousand", "--nocapture"], cwd: root },
  index: { cmd: join(root, "scripts/test-wasm-browser.sh"), argv: ["--release", "--test", "index_browser", "--", "--nocapture"], cwd: root },
  storage: { cmd: join(root, "scripts/test-wasm-browser.sh"), argv: ["--release", "--test", "perf_browser", "--", "--nocapture"], cwd: root },
  app: { cmd: "node", argv: ["e2e/perf-5000.mjs"], cwd: web, json: true },
  live: { cmd: "node", argv: ["e2e/live-preview-perf.mjs"], cwd: web, json: true },
  takeover: { cmd: "node", argv: ["e2e/two-tabs.mjs"], cwd: web },
};

const stamp = () => new Date().toISOString().replace(/[:.]/g, "-");
for (const name of runList) {
  for (let i = 0; i < runs; i++) {
    const h = HARNESS[name];
    const base = join(logs, `${name}-${stamp()}`);
    console.error(`perf-budgets: ${name} (${i + 1} of ${runs}): ${h.cmd} ${h.argv.join(" ")}`);
    const env = { ...process.env, ...(h.json ? { PERF_JSON: `${base}.json` } : {}) };
    const r = spawnSync(h.cmd, h.argv, { cwd: h.cwd, env, encoding: "utf8", maxBuffer: 1 << 28 });
    writeFileSync(`${base}.log`, `${r.stdout ?? ""}\n${r.stderr ?? ""}\nexit ${r.status}\n`);
    if (r.status !== 0) console.error(`perf-budgets: ${name} exited ${r.status}; see ${base}.log`);
    // Let the last run's preview server free its port before the next one starts.
    Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 3_000);
  }
}

// ---- Reading the numbers back -------------------------------------------------------------

const files = existsSync(logs) ? readdirSync(logs).sort() : [];
const texts = (name) => files.filter((f) => f.startsWith(`${name}-`) && f.endsWith(".log")).map((f) => readFileSync(join(logs, f), "utf8"));
const jsons = (name) =>
  files
    .filter((f) => f.startsWith(`${name}-`) && f.endsWith(".json"))
    .map((f) => {
      try {
        return JSON.parse(readFileSync(join(logs, f), "utf8"));
      } catch {
        return null;
      }
    })
    .filter(Boolean);
/** Every match of `re` in every log of `name`, as numbers (group 1, or the groups `pick` gives). */
const grab = (name, re, pick = (m) => Number(m[1])) => texts(name).flatMap((t) => [...t.matchAll(new RegExp(re, "g"))].map(pick));

const N = {
  native: {
    build: grab("native", /index: 5,000 notes \(\d+ KB\) built in (\d+) ms/),
    editMs: grab("native", /an edit of a \d+ KB note in (\d+) us/, (m) => Number(m[1]) / 1000),
    reopen: grab("native", /reopened with the index rebuilt in (\d+) ms/),
    createNote: grab("native", /create_note, us per call for each thousand notes: \[([\d, ]+)\]/, (m) => Number(m[1].split(",").at(-1)) / 1000),
  },
  index: {
    build: grab("index", /index \(browser\): 5,000 notes built in (\d+) ms/),
    editMs: grab("index", /index \(browser\): .*?an edit of a \d+ KB note in ([\d.]+) ms/),
    indexPhase: grab("index", /index build (\d+) ms\)/),
  },
  storage: {
    firstOpen: grab("storage", /first open of the stores (\d+) ms/),
    openP95: grab("storage", /reopen p50 [\d.]+ ms p95 ([\d.]+) ms/),
    listP95: grab("storage", /recursive list of \d+ entries p50 [\d.]+ ms p95 ([\d.]+) ms/),
    readP95: grab("storage", /read of a \d+ KB note p50 [\d.]+ ms p95 ([\d.]+) ms/),
    writeP95: grab("storage", /durable write of it p50 [\d.]+ ms p95 ([\d.]+) ms/),
    importMs: grab("storage", /import of 1,000 notes (\d+) ms/),
    renameMs: grab("storage", /rename of a folder of 1,000 notes ([\d.]+) ms/),
    exportReadMbS: grab("storage", /export read of \d+ files \([\d.]+ MB\) in 2 MB ranges in \d+ ms \(([\d.]+) MB\/s\)/),
    writeHeap: grab("storage", /attachment written in \d+ ms \(heap peak \+([\d.]+) MB\)/),
    readHeap: grab("storage", /read in 2 MB ranges in \d+ ms \(heap peak \+([\d.]+) MB\)/),
    ratio: grab("storage", /MB of files \(([\d.]+)x\)/),
    createNoteP50: grab("storage", /create_note in a 5,000-note vault p50 ([\d.]+) ms/),
  },
  app: jsons("app"),
  live: jsons("live"),
  takeover: grab("takeover", /takeover: .*?; (\d+) ms plus the open/),
};

// ---- The budgets --------------------------------------------------------------------------

const fmt = (x) => (Number.isInteger(x) ? String(x) : x >= 100 ? x.toFixed(0) : x >= 10 ? x.toFixed(1) : x.toFixed(2).replace(/0$/, ""));
const range = (xs, unit) => {
  if (!xs.length) return null;
  const lo = Math.min(...xs);
  const hi = Math.max(...xs);
  return `${lo === hi ? fmt(lo) : `${fmt(lo)} to ${fmt(hi)}`}${unit} (${xs.length} run${xs.length > 1 ? "s" : ""})`;
};
/** A budget row: `xs` the measured values, `ok(x)` whether one is within the budget. */
const row = (budget, source, xs, unit, ok, why) => {
  const got = range(xs, unit);
  const missing = why ?? `no output from \`${harnessOf(xs)}\` in the logs`;
  return { budget, source, got: got ?? "", result: got === null ? `not measured: ${missing}` : xs.every(ok) ? "met" : "**MISS**" };
};
/** Which harness an array of numbers came from, for "not measured" rows. */
const harnessOf = (xs) => (Object.entries(N).find(([, v]) => v === xs || (v && typeof v === "object" && Object.values(v).includes(xs)))?.[0] ?? ORIGIN.get(xs) ?? "?");
const ORIGIN = new Map();
const under = (limit) => (x) => x <= limit;
const lp = (f) => {
  const xs = N.live.map(f);
  ORIGIN.set(xs, "live");
  return xs;
};
const app = (f) => {
  const xs = N.app.map(f).filter((x) => x !== null && x !== undefined && Number.isFinite(x));
  ORIGIN.set(xs, "app");
  return xs;
};

/** The Wasm module in apps/web/dist, as served: raw, gzip level 9 and brotli, in decimal MB. */
const wasmModule = (() => {
  const dir = join(web, "dist/assets");
  const f = existsSync(dir) && readdirSync(dir).find((n) => n.endsWith(".wasm"));
  if (!f) return null;
  const bytes = readFileSync(join(dir, f));
  const mb = (n) => +(n / 1e6).toFixed(2);
  return { file: f, raw: mb(bytes.length), gzip: mb(gzipSync(bytes, { level: 9 }).length), brotli: mb(brotliCompressSync(bytes).length) };
})();
const NO_DIST = "no module in apps/web/dist/assets; run `pnpm --filter web build`";

const NOT_BUILT = "native storage is in memory until the real-folder backend (P2-04)";
const rows = [
  ["Index (index.md)"],
  row("Build the index, 5,000 notes: web 3 s", "index.md, Budgets", N.index.build, " ms", under(3000)),
  row("Build the index, 5,000 notes: native 1.5 s", "index.md, Budgets", N.native.build, " ms", under(1500)),
  row("Index phase of a reopen: web 5 s", "index.md, Budgets", N.index.indexPhase, " ms", under(5000)),
  row("Whole reopen to Ready: native 3 s", "index.md, Budgets", N.native.reopen, " ms", under(3000)),
  row("One edit of a 20 KB note: web 8 ms", "index.md, Budgets", N.index.editMs, " ms", under(8)),
  row("One edit of a 20 KB note: native 4 ms", "index.md, Budgets", N.native.editMs, " ms", under(4)),
  ["Storage (storage.md)"],
  row("Open the stores: web 150 ms (first open)", "storage.md, Budgets", N.storage.firstOpen, " ms", under(150)),
  row("Open the stores: web 150 ms (reopen p95)", "storage.md, Budgets", N.storage.openP95, " ms", under(150)),
  row("Open the stores: native 50 ms", "storage.md, Budgets", [], "", null, NOT_BUILT),
  row("Recursive list, p95: web 30 ms", "storage.md, Budgets", N.storage.listP95, " ms", under(30)),
  row("Recursive list: native 150 ms warm", "storage.md, Budgets", [], "", null, NOT_BUILT),
  row("Read of a 20 KB note, p95: 2 ms", "storage.md, Budgets", N.storage.readP95, " ms", under(2)),
  row("Durable write of a 20 KB note with its state, p95: web 50 ms", "storage.md, Budgets", N.storage.writeP95, " ms", under(50)),
  row("Durable write: native 25 ms", "storage.md, Budgets", [], "", null, NOT_BUILT),
  row("Import 1,000 notes: web 1.5 s", "storage.md, Budgets", N.storage.importMs, " ms", under(1500)),
  row("Import 1,000 notes: native 3 s", "storage.md, Budgets", [], "", null, NOT_BUILT),
  row("Rename a folder of 1,000 notes, storage part: 10 ms", "storage.md, Budgets", N.storage.renameMs, " ms", under(10)),
  row("Outside edit to StorageEvent: native 500 ms", "storage.md, Budgets", [], "", null, "needs the file watcher (P2-04)"),
  row("Wasm heap above a warm page cache, writing a 32 MB attachment: 4 MB", "storage.md, Budgets", N.storage.writeHeap, " MB", under(4)),
  row("The same, reading it in 2 MB ranges: 4 MB", "storage.md, Budgets", N.storage.readHeap, " MB", under(4)),
  row("Database size: at most 1.3 times the files", "storage.md, Budgets", N.storage.ratio, "x", under(1.3)),
  row("Export throughput, worker to zip: 30 MB/s (the app's export, click to download, by the page's clock)", "storage.md, Budgets", app((r) => r.export?.pageMbPerS ?? r.export?.mbPerS), " MB/s", (x) => x >= 30),
  row("No main-thread task over 50 ms during the export (long tasks, click to download)", "P5-09c", app((r) => r.export?.longTasks?.count), "", (x) => x === 0),
  row("Leader takeover: 250 ms plus the open", "storage.md, Budgets; worker-protocol.md", N.takeover, " ms", under(250)),
  ["Live preview (live-preview.md), 10,000-line note"],
  row("Frame work while scrolling, p95: under 16.7 ms", "live-preview.md, Performance budget", lp((r) => r.livePreview.frameWorkMs.p95), " ms", (x) => x < 1000 / 60),
  row("Dropped frames while scrolling: none", "live-preview.md, Performance budget", lp((r) => r.livePreview.droppedFrames), "", (x) => x === 0),
  row("One view plugin rebuild, p95: 1 ms", "live-preview.md, Performance budget", lp((r) => r.livePreview.pluginBuildMs.p95), " ms", under(1)),
  row("One view plugin rebuild, max: 6 ms (5 ms parse plus 1 ms)", "live-preview.md, Performance budget", lp((r) => r.livePreview.pluginBuildMs.max), " ms", under(6)),
  row("One view plugin rebuild while typing, max: 2 ms", "live-preview.md, Performance budget", lp((r) => r.typingPluginBuildMs.max), " ms", under(2)),
  row("Long tasks while scrolling: none", "live-preview.md, Performance budget", lp((r) => r.livePreview.longTasks.count), "", (x) => x === 0),
  ["Wasm (performance.md, Wasm budgets; the script exits 1 on a miss in this group)"],
  { ...row(`Wasm memory after Ready, 5,000 notes: ${WASM_BUDGETS.memoryMb} MB`, "performance.md, Wasm budgets", app((r) => r.memory?.wasmMemoryMb), " MB", under(WASM_BUDGETS.memoryMb)), enforced: true },
  { ...row(`Wasm module, raw: ${WASM_BUDGETS.rawMb} MB`, "performance.md, Wasm budgets", wasmModule ? [wasmModule.raw] : [], " MB", under(WASM_BUDGETS.rawMb), NO_DIST), enforced: true },
  { ...row(`Wasm module, gzip: ${WASM_BUDGETS.gzipMb} MB`, "performance.md, Wasm budgets", wasmModule ? [wasmModule.gzip] : [], " MB", under(WASM_BUDGETS.gzipMb), NO_DIST), enforced: true },
  ["Document model"],
  row("create_note at 5,000 notes: native under 5 ms", "document-model-impl-plan.md, P1-02f", N.native.createNote, " ms", (x) => x < 5),
];

// ---- Printing -----------------------------------------------------------------------------

const out = [];
const machine = `${cpus().length} cores (${cpus()[0]?.model ?? "?"}), ${(totalmem() / 2 ** 30).toFixed(0)} GB, load ${loadavg()
  .map((x) => x.toFixed(1))
  .join(" ")} when printed`;
out.push(`Budgets measured on: ${machine}. Logs: ${logs}`, "");
out.push("| Budget | Source | Measured | Result |", "|---|---|---|---|");
for (const r of rows) out.push(Array.isArray(r) ? `| **${r[0]}** | | | |` : `| ${r.budget} | ${r.source} | ${r.got} | ${r.result} |`);
const counted = rows.filter((r) => !Array.isArray(r));
const count = (s) => counted.filter((r) => r.result.startsWith(s)).length;
out.push("", `${count("met")} met, ${count("**MISS")} missed, ${count("not measured")} not measured.`);

if (N.app.length || N.storage.exportReadMbS.length || N.storage.createNoteP50.length || wasmModule) {
  out.push("", "Measurements with no budget:", "", "| Measure | Measured |", "|---|---|");
  const m = (what, xs, unit) => xs.length && out.push(`| ${what} | ${range(xs, unit)} |`);
  const opens = N.app.flatMap((r) => r.opens ?? []);
  m("Reopen: first paint", opens.map((o) => o.firstPaintMs), " ms");
  m("Reopen: the file tree's first rows", opens.map((o) => o.treeMs), " ms");
  m("Reopen: Ready (scan and index)", opens.map((o) => o.readyMs), " ms");
  m("Page JS heap after Ready", app((r) => r.memory?.pageHeapMb), " MB");
  m("Open a note, first (loads the editor)", app((r) => r.openNoteMs?.[0]), " ms");
  m("Open a note, then", app((r) => r.openNoteMs?.[1]), " ms");
  m("Typing in a 20 KB note: key to next frame, p95", app((r) => r.typing?.frame.p95), " ms");
  m("Typing in a 20 KB note: key to synced, p95", app((r) => r.typing?.synced.p95), " ms");
  m("File tree: scroll frame, p95, every folder expanded", app((r) => r.treeScroll?.p95), " ms");
  m("Quick switcher: a keystroke, p95", app((r) => r.switcherKey?.p95), " ms");
  m("Search: Enter to results, slowest of five", app((r) => r.searchMs && Math.max(...r.searchMs)), " ms");
  m("Backlinks of a note with 200 links", app((r) => r.backlinksMs), " ms");
  m("Outline: a typed heading shown", app((r) => r.outlineMs), " ms");
  m("Rename with 200 links rewritten", app((r) => r.renameMs), " ms");
  m("Export as zip, click to download, by the page's clock", app((r) => r.export?.pageMs), " ms");
  m("Export as zip, click to download, as Playwright sees it", app((r) => r.export?.ms), " ms");
  m("Export as zip, Playwright's view, in MB/s", app((r) => r.export?.mbPerS), " MB/s");
  m("Export as zip: the longest main-thread task", app((r) => r.export?.longTasks?.maxMs), " ms");
  m("Export: the worker's reads alone (perf_browser)", N.storage.exportReadMbS, " MB/s");
  m("create_note at 5,000 notes, web p50 (perf_browser)", N.storage.createNoteP50, " ms");
  m("Wasm module, brotli (no budget)", wasmModule ? [wasmModule.brotli] : [], " MB");
}
console.log(out.join("\n"));

const over = counted.filter((r) => r.enforced && r.result.startsWith("**MISS"));
if (over.length) {
  for (const r of over) console.error(`perf-budgets: OVER BUDGET: ${r.budget} (measured ${r.got})`);
  process.exit(1);
}

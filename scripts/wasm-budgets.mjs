// The Wasm budgets (row P5-09e, docs/design/performance.md, "Wasm budgets"): one place for the
// numbers, read by `scripts/perf-budgets.mjs` (which fails when one is exceeded) and by
// `apps/web/e2e/perf-5000.mjs` (the same limits in the app check). All in decimal MB
// (1 MB = 1,000,000 bytes), the unit the harnesses print.
//
// PROPOSAL for the owner: set from P5-09b's numbers with about 10 % headroom. Change a
// number here and in performance.md in the same pull request.
//
// To see the failure path without changing a build, lower one limit for a single run:
//   ROBSIDIAN_BUDGET_WASM_RAW_MB=10 node scripts/perf-budgets.mjs --logs <dir>
const env = (name, fallback) => {
  const v = process.env[name];
  if (v === undefined || v === "") return fallback;
  const n = Number(v);
  if (!Number.isFinite(n)) throw new Error(`${name} must be a number, got ${JSON.stringify(v)}`);
  return n;
};

export const WASM_BUDGETS = {
  /** Wasm linear memory after `Ready` on the 5,000-note vault (measured 72.4 to 73.6 MB). */
  memoryMb: env("ROBSIDIAN_BUDGET_WASM_MEMORY_MB", 80),
  /** The module as built and served, raw (measured 12.77 MB, without `wasm-opt`). */
  rawMb: env("ROBSIDIAN_BUDGET_WASM_RAW_MB", 14),
  /** The same, gzip level 9 (measured 3.28 MB). */
  gzipMb: env("ROBSIDIAN_BUDGET_WASM_GZIP_MB", 3.6),
};

#!/usr/bin/env node
// The browser half of row P3-07's kill test, and the two numbers rig-durable's D-14 asked for
// (docs/design/agent-loop.md, "The kill test" and "Numbers").
//
// The core's agent loop runs in a dedicated worker, its vault and run log in OPFS, on a
// scripted model (`crates/core/examples/agent_browser.rs`). For a scripted run:
//
// 1. The reference: the run unbroken, then a fork before each of its turns and the fork
//    before its last turn resumed ("answer again"). Gives the log's bytes at each turn count.
// 2. For every append of the reference and both sides of its commit, a new vault and a new
//    worker start the run with the log killed there. The script kills the worker as the
//    browser does: by reloading the page or by terminating the worker (alternately). A new
//    worker opens the vault and the log again and resumes the run (or starts it again, when
//    the kill came before its first event or after its last). Checks, as the native test
//    does: the answer equals the reference's, which digests every tool result the model saw;
//    every tool call ran once, except the one call cut off between its intent and its
//    outcome, which ran again under the same key; no call whose outcome was logged ran after
//    the kill; every proposal was made once; no note changed. Times the resume: from the
//    `resume` call to the commit of the first append after `RunResumed`, the first live step.
//
// Usage:
//   node scripts/agent-browser/run.mjs [--script longest] [--rounds 1] [--points all|turns]
//     [--settle 1.5] [--skip-build] [--debug] [--json out.json]
//   node scripts/agent-browser/run.mjs --two-tabs [--mutation old-pool]   (see 1b below)
// `--rounds 3` repeats the kill sweep three times and reports the median time of each point;
// `--points turns` kills only right after each turn's last commit; `--settle 1.5` waits for
// the one-minute load to fall under 1.5 before each point. The times in agent-loop.md are
// `--rounds 3 --points turns --settle 1.5`.
// Needs the wasm32 target, `wasm-bindgen-cli` at the `wasm-bindgen` crate's version, and the
// `playwright` package with Chromium (through NODE_PATH or a local install). Honours
// CARGO_TARGET_DIR and CARGO_BUILD_JOBS.
import { execFileSync, spawnSync } from "node:child_process";
import { createReadStream, existsSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { cpus, loadavg } from "node:os";
import { dirname, extname, join, normalize, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "../..");
const args = process.argv.slice(2);
const flag = (name) => args.includes(name);
const option = (name, fallback) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : fallback;
};
const SCRIPT = option("--script", "longest");
const ROUNDS = Number(option("--rounds", "1"));
const PROFILE = flag("--debug") ? "debug" : "release";
const STEP_MS = 120_000;

// --- Build -------------------------------------------------------------------------------

const metadata = JSON.parse(
  execFileSync("cargo", ["metadata", "--format-version", "1", "--no-deps"], { cwd: root, encoding: "utf8" }),
);
const outDir = join(metadata.target_directory, "agent-browser");
if (!flag("--skip-build")) {
  const cargo = [
    "build", "-p", "robsidian-core", "--example", "agent_browser",
    "--target", "wasm32-unknown-unknown", "--features", "agent,test-util",
  ];
  if (PROFILE === "release") cargo.push("--release");
  console.log(`agent-browser: cargo ${cargo.join(" ")}`);
  if (spawnSync("cargo", cargo, { cwd: root, stdio: "inherit" }).status !== 0) process.exit(1);
  const wasm = join(metadata.target_directory, "wasm32-unknown-unknown", PROFILE, "examples", "agent_browser.wasm");
  const bindgen = ["--target", "web", "--out-dir", join(outDir, "pkg"), "--no-typescript", wasm];
  console.log(`agent-browser: wasm-bindgen ${bindgen.join(" ")}`);
  if (spawnSync("wasm-bindgen", bindgen, { cwd: root, stdio: "inherit" }).status !== 0) process.exit(1);
}
if (!existsSync(join(outDir, "pkg", "agent_browser.js"))) {
  console.error("agent-browser: no module built; run without --skip-build");
  process.exit(1);
}

// --- Serve -------------------------------------------------------------------------------

const types = { ".html": "text/html", ".js": "text/javascript", ".wasm": "application/wasm" };
const server = createServer((req, res) => {
  const path = normalize(decodeURIComponent(new URL(req.url, "http://x").pathname)).replace(/^\/+/, "");
  const file = path.startsWith("pkg/") ? join(outDir, path) : join(here, path || "index.html");
  if (!file.startsWith(outDir) && !file.startsWith(here)) return res.writeHead(403).end();
  if (!existsSync(file)) return res.writeHead(404).end();
  res.writeHead(200, { "content-type": types[extname(file)] ?? "application/octet-stream", "cache-control": "no-cache" });
  createReadStream(file).pipe(res);
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
// http://127.0.0.1 is a secure context, which OPFS needs.
const url = `http://127.0.0.1:${server.address().port}/`;

// --- Drive -------------------------------------------------------------------------------

const { chromium } = createRequire(import.meta.url)("playwright");
const browser = await chromium.launch();
// One context: its pages are tabs of one origin, which share OPFS.
const context = await browser.newContext();

const deadline = (ms, what) =>
  new Promise((_, reject) => setTimeout(() => reject(new Error(`${what}: no answer in ${ms} ms`)), ms));

/** One tab of the origin, with a dedicated worker of its own (`spawn`) at a time. */
async function openTab(name) {
  const page = await context.newPage();
  page.on("pageerror", (e) => console.error(`[pageerror ${name}]`, e.message));
  page.on("console", (m) => m.type() === "error" && console.error(`[console ${name}]`, m.text()));
  // What the worker says. `on` is the current listener.
  let on = () => {};
  await page.exposeFunction("report", (text) => on(JSON.parse(text)));
  const tab = {
    name,
    page,
    async load() {
      await page.goto(url);
      await page.waitForFunction(() => window.loaded === true);
    },
    /** Starts a worker; returns its module's init time. `log` picks where its run log is. */
    spawn: (log = "vault") => page.evaluate((l) => window.spawn(l), log),
    terminate: () => page.evaluate(() => window.terminate()),
    clearOpfs: () => page.evaluate(() => window.clearOpfs()),
    /** Calls `cmd` in the worker and collects its tool reports until `until` says stop. */
    async call(cmd, callArgs, { untilKilled = false } = {}) {
      const tools = [];
      const done = new Promise((resolveDone, rejectDone) => {
        on = (m) => {
          if (m.type === "tool") tools.push({ tool: m.tool, key: m.key });
          else if (m.type === "killed" && untilKilled) resolveDone({ killed: m });
          else if (m.type === "result") (m.error ? rejectDone(new Error(`${cmd}: ${m.error}`)) : resolveDone({ value: m.value }));
          else if (m.type === "error") rejectDone(new Error(`${cmd}: worker error ${m.message}`));
        };
      });
      await page.evaluate(([c, a]) => window.call(c, a), [cmd, callArgs]);
      const out = await Promise.race([done, deadline(STEP_MS, cmd)]);
      on = () => {};
      return { ...out, tools };
    },
  };
  await tab.load();
  return tab;
}

const main = await openTab("main");
const { load, spawn, call } = main;
const terminate = () => main.terminate();
const clearOpfs = () => main.clearOpfs();

const callOf = (key) => key.split("/").slice(-2).map(Number);
// Each kill point has its own new vault, so a note's modification time, which `vault_read`'s
// metadata view shows, differs from the reference's, and with it the digest of the tool
// results that ends the scripted answer. The script compares the results themselves, with
// that time masked, and the answer without its digest. (The native test, on a fixed clock,
// compares the digest.)
const masked = (results) => JSON.stringify(results).replace(/Modified: \d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z/g, "Modified: *");
const undigested = (answer) => answer.replace(/, digest [0-9a-f]{8}\]$/, "]");
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

/** The native test's checks (crates/core/src/vault/tests/agent_loop.rs), for one point. */
function check(ref, at, before, after, res) {
  const problems = [];
  const committed = at.after ? at.append : at.append - 1;
  const expectOpen = committed > 0 && committed < ref.appends.length;
  if (res.open !== expectOpen) problems.push(`open runs: ${res.open}, expected ${expectOpen}`);
  if (undigested(res.output) !== undigested(ref.output)) problems.push(`answer ${JSON.stringify(res.output)}`);
  const mine = masked(res.results);
  const theirs = masked(ref.results);
  if (mine !== theirs) {
    let at = 0;
    while (mine[at] === theirs[at]) at++;
    problems.push(`tool results differ at ${JSON.stringify(mine.slice(Math.max(0, at - 80), at + 80))}`);
  }
  const prefix = ref.appends.slice(0, committed);
  const only = (k) => prefix.filter((a) => same(a.kinds, [k])).length;
  const startedBefore = only("tool_call_started");
  const finishedBefore = only("tool_call_finished");
  const cut = startedBefore > finishedBefore ? ref.calls[startedBefore - 1] : null;
  for (const [turn, index, tool] of ref.calls) {
    const mine = (r) => same(callOf(r.key), [turn, index]);
    const keys = [...before, ...after].filter(mine).map((r) => r.key);
    const ranBefore = before.filter(mine).length;
    if (cut && cut[0] === turn && cut[1] === index) {
      if (!(keys.length === ranBefore + 1 && keys.every((k) => k === keys[0])))
        problems.push(`the cut-off ${tool} (${turn}/${index}) ran ${JSON.stringify(keys)}`);
    } else if (keys.length !== 1) {
      problems.push(`${tool} (${turn}/${index}) ran ${JSON.stringify(keys)}`);
    }
  }
  for (const r of after) {
    const position = ref.calls.findIndex(([t, i]) => same([t, i], callOf(r.key)));
    if (position < finishedBefore) problems.push(`${r.key} ran again after its outcome was logged`);
  }
  if (!same(res.proposals, ref.proposals)) problems.push(`proposals ${JSON.stringify(res.proposals)}`);
  if (res.changed.length) problems.push(`notes changed: ${res.changed.join(", ")}`);
  if (res.interruptedWithAnswer) problems.push("a call was answered as interrupted");
  // The turn the kill cut: how many model calls the log held.
  const turn = prefix.filter((a) => a.kinds.includes("model_call_started")).length;
  return { problems, turn, committed };
}

const median = (xs) => {
  const s = [...xs].sort((a, b) => a - b);
  return s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2;
};
const ms = (x) => (x == null ? "-" : x.toFixed(1));

console.log(`agent-browser: ${PROFILE} build, script ${SCRIPT}, ${ROUNDS} round(s), ${cpus().length} CPUs, load ${loadavg().map((l) => l.toFixed(2)).join(" ")}`);

// 1. The reference, and the log's bytes.
await clearOpfs();
await spawn();
const refCall = await call("reference", [crypto.randomUUID(), SCRIPT]);
const ref = refCall.value;
await terminate();
if (ref.changed.length || ref.proposals.length !== ref.keyed || refCall.tools.length !== ref.calls.length) {
  console.error("agent-browser: the reference run is wrong", JSON.stringify(ref, null, 1));
  process.exit(1);
}
console.log(`reference: ${ref.appends.length} appends, ${ref.events} events, ${ref.bytes} bytes, ${ref.calls.length} tool calls, ${ref.proposals.length} proposals, ${ms(ref.runMs)} ms`);

const turns = [];
let total = 0;
let modelCalls = 0;
for (const a of ref.appends) {
  if (a.kinds.includes("model_call_started")) {
    if (modelCalls > 0) turns.push(total);
    modelCalls += 1;
  }
  total += a.bytes;
}
turns.push(total);
console.log("\nThe log's bytes (each event's JSON body and kind) at each turn count, and a fork before each turn:");
console.log("| Turns | Run log, bytes | Growth, bytes | Fork before the turn, bytes |");
console.log("|---:|---:|---:|---:|");
turns.forEach((b, i) => {
  const fork = ref.forks[i];
  const forkText = fork.error ? `refused: ${fork.error}` : `${fork.bytes} (${fork.events} events)`;
  console.log(`| ${i + 1} | ${b} | ${i ? b - turns[i - 1] : b} | ${forkText} |`);
});
const again = ref.answerAgain;
if (again.error) console.log(`answer again: refused: ${again.error}`);
else {
  console.log(`answer again (the fork before turn ${turns.length}, resumed): ${again.bytes} bytes, ${again.events} events; the run and it: ${ref.bytes + again.bytes} bytes`);
  if (again.output !== ref.output) console.log(`answer again gave another answer: ${again.output}`);
}

// 1b. `--two-tabs`: two vaults in two tabs of one origin run the agent at the same time. Each
// tab's worker opens its own vault and its own run log (a file in the vault's pool) and starts
// the run, killed part-way (at `append`, before or after its commit; the worker stays parked,
// holding its pool and log, as a worker in the middle of a run does). So both agents are
// inside a run at once, each with its log open. Then: a third tab tries to open each of the
// two vaults and must be refused (`busy`: the vault's lock keeps a second tab of the same
// vault out of its log); both workers are killed (one by a reload, one by `terminate`, then
// swapped); and a new worker in each tab resumes its run at the same time, with the same
// checks as the sweep. `--mutation old-pool` keeps the run logs in rig-durable's own pool
// for the origin, the way P3-07 did, and must make this fail.
if (flag("--two-tabs")) {
  const legacy = option("--mutation", "") === "old-pool";
  const log = legacy ? "origin" : "vault";
  const L = ref.appends.length;
  const pairs = [
    [{ append: Math.round(L * 0.25), after: false }, { append: Math.round(L * 0.75), after: true }],
    [{ append: Math.round(L * 0.5), after: true }, { append: Math.round(L * 0.5), after: false }],
    [{ append: 2, after: false }, { append: L - 1, after: true }],
  ];
  const tabs = [main, await openTab("second"), await openTab("third")];
  let failures = 0;
  const fail = (what, problems) => {
    failures += 1;
    console.error(`FAIL ${what}: ${problems.join("; ")}`);
  };
  for (const [n, [pa, pb]] of pairs.entries()) {
    await clearOpfs();
    const vaults = [crypto.randomUUID(), crypto.randomUUID()];
    const points = [pa, pb];
    const modes = n % 2 ? ["terminate", "reload"] : ["reload", "terminate"];
    const label = `pair ${n + 1}: vault A killed at append ${pa.append} ${pa.after ? "after" : "before"}, vault B at ${pb.append} ${pb.after ? "after" : "before"}`;
    try {
      await Promise.all(tabs.slice(0, 2).map((t) => t.spawn(log)));
      // Both runs start at once and stop at their kill points, parked with the log open.
      const killed = await Promise.all(
        [0, 1].map((i) => tabs[i].call("first", [vaults[i], SCRIPT, points[i].append, points[i].after], { untilKilled: true })),
      );
      if (killed.some((k) => !k.killed)) throw new Error("a run ended before its kill");
      // A third tab of the origin tries each vault: refused while its worker holds it.
      await tabs[2].spawn(log);
      for (const [i, v] of vaults.entries()) {
        const out = (await tabs[2].call("contend", [v])).value;
        if (out.opened || out.kind !== "busy") fail(`${label}`, [`a third tab on vault ${"AB"[i]}: ${JSON.stringify(out)}`]);
      }
      await tabs[2].terminate();
      for (const [i, mode] of modes.entries()) {
        if (mode === "reload") await tabs[i].load();
        else await tabs[i].terminate();
      }
      await Promise.all(tabs.slice(0, 2).map((t) => t.spawn(log)));
      const resumed = await Promise.all([0, 1].map((i) => tabs[i].call("second", [vaults[i], SCRIPT])));
      for (const [i, r] of resumed.entries()) {
        const { problems } = check(ref, points[i], killed[i].tools, r.tools, r.value);
        if (problems.length) fail(`${label}, vault ${"AB"[i]} (${modes[i]})`, problems);
      }
      console.log(`${label}: both resumed (${modes.join(", ")})`);
    } catch (e) {
      fail(label, [String(e.message ?? e)]);
    }
    await Promise.all(tabs.map((t) => t.terminate().catch(() => {})));
  }
  console.log(`\ntwo tabs, two vaults, ${pairs.length} pair(s)${legacy ? " (old pool: expected to fail)" : ""}: ${failures ? `${failures} FAILED` : "both agents ran at the same time and both resumed, and no tool ran twice"}`);
  await browser.close();
  server.close();
  process.exit(failures ? 1 : 0);
}

// 2. The kill sweep: every append, both sides of its commit; or, with `--points turns`, the
// kill right after each turn's last commit, one point per turn count, for the times.
const points = [];
if (option("--points", "all") === "turns") {
  for (let append = 1; append < ref.appends.length; append++)
    if (ref.appends[append].kinds.includes("model_call_started") || append === ref.appends.length - 1)
      points.push({ append, after: true });
} else {
  for (let append = 1; append <= ref.appends.length; append++)
    for (const after of [false, true]) points.push({ append, after });
}
// `--settle 1.5`: before each point, wait until the one-minute load is under 1.5.
const SETTLE = Number(option("--settle", "0"));
const settle = async () => {
  for (let i = 0; SETTLE && loadavg()[0] >= SETTLE && i < 600; i++) await new Promise((r) => setTimeout(r, 1000));
  return loadavg()[0];
};
const results = points.map((at) => ({ at, times: [], problems: [] }));
let failures = 0;
for (let round = 1; round <= ROUNDS; round++) {
  const t0 = performance.now();
  for (const [n, r] of results.entries()) {
    const { at } = r;
    // Alternate the kill: each `when` gets both, and each point both over two rounds.
    const mode = (at.append + (at.after ? 1 : 0) + round - 1) % 2 ? "reload" : "terminate";
    await clearOpfs();
    const load1 = await settle();
    const vault = crypto.randomUUID();
    await spawn();
    const killed = await call("first", [vault, SCRIPT, at.append, at.after], { untilKilled: true });
    if (!killed.killed) throw new Error(`point ${n}: the run ended before the kill`);
    if (mode === "reload") await load();
    else await terminate();
    const startedAt = performance.now();
    const initMs = await spawn();
    const resumed = await call("second", [vault, SCRIPT]);
    const wall = performance.now() - startedAt;
    await terminate();
    const { problems, turn, committed } = check(ref, at, killed.tools, resumed.tools, resumed.value);
    r.modes = [...(r.modes ?? []), mode];
    r.turn = turn;
    r.committed = committed;
    r.open = resumed.value.open;
    r.times.push({ initMs, wall, load1, ...resumed.value.ms });
    if (problems.length) {
      failures += 1;
      r.problems.push(...problems);
      console.error(`FAIL append ${at.append} ${at.after ? "after" : "before"} its commit (${mode}): ${problems.join("; ")}`);
    }
  }
  console.log(`round ${round}: ${results.length} kill points in ${((performance.now() - t0) / 1000).toFixed(0)} s, load ${loadavg().map((l) => l.toFixed(2)).join(" ")}`);
}

// 3. The times.
const resumedPoints = results.filter((r) => r.open);
const live = (r) => median(r.times.map((t) => t.resumeToLive));
console.log(`\nResume to the first live step (median of ${ROUNDS} round(s) per point), by the turn the kill cut:`);
console.log("| Turn | Points | Median, ms | Max, ms | Open the log, ms (median) | Open the vault, ms (median) |");
console.log("|---:|---:|---:|---:|---:|---:|");
const byTurn = new Map();
for (const r of resumedPoints) byTurn.set(r.turn, [...(byTurn.get(r.turn) ?? []), r]);
for (const [turn, rs] of [...byTurn].sort((a, b) => a[0] - b[0])) {
  const xs = rs.map(live);
  console.log(`| ${turn} | ${rs.length} | ${ms(median(xs))} | ${ms(Math.max(...xs))} | ${ms(median(rs.map((r) => median(r.times.map((t) => t.openLog)))))} | ${ms(median(rs.map((r) => median(r.times.map((t) => t.openVault)))))} |`);
}
const all = resumedPoints.map(live);
const worst = resumedPoints.reduce((a, b) => (live(a) >= live(b) ? a : b));
console.log(`all ${all.length} resumed points: median ${ms(median(all))} ms, max ${ms(Math.max(...all))} ms (append ${worst.at.append} ${worst.at.after ? "after" : "before"} its commit, turn ${worst.turn})`);
const last = resumedPoints[resumedPoints.length - 1];
console.log(`the last resumed point (most to replay, ${last.committed} appends): ${last.times.map((t) => ms(t.resumeToLive)).join(", ")} ms; from the new worker's start: ${last.times.map((t) => ms(t.initMs + t.openVault + t.openLog + t.resumeToLive)).join(", ")} ms`);
const loads = results.flatMap((r) => r.times.map((t) => t.load1));
console.log(`one-minute load before each point: ${Math.min(...loads).toFixed(2)} to ${Math.max(...loads).toFixed(2)}`);
if (option("--points", "all") === "turns") {
  console.log("\n| Turns in the log | Appends replayed | Resume to first live step, ms (each round) | From the new worker's start, ms (median) |");
  console.log("|---:|---:|---:|---:|");
  for (const r of resumedPoints)
    console.log(`| ${r.turn} | ${r.committed} | ${r.times.map((t, i) => `${ms(t.resumeToLive)} (${r.modes[i]})`).join(", ")} | ${ms(median(r.times.map((t) => t.initMs + t.openVault + t.openLog + t.resumeToLive)))} |`);
}
console.log(`\n${points.length} kill points × ${ROUNDS} round(s): ${failures ? `${failures} FAILED` : "every one resumed, and no tool ran twice"}`);

const json = option("--json");
if (json) writeFileSync(json, JSON.stringify({ script: SCRIPT, profile: PROFILE, rounds: ROUNDS, reference: ref, turns, results }, null, 1));
await browser.close();
server.close();
process.exit(failures ? 1 : 0);

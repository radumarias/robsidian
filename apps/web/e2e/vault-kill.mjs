// Proves P1-15a's "Done when": killing the tab mid-write loses at most the last keystrokes.
//
// A note in a real vault in OPFS is typed into with real keystrokes, and the tab is killed at
// a random moment while typing goes on:
//
// 1. Renderer kills (`Page.crash` over CDP): the page and its core worker die at once, with
//    no `pagehide`, wherever the worker is, a commit in flight included. The vault is opened
//    again in a new tab of the same profile.
// 2. Kills inside a commit: 128 KB insertions, and the worker's OPFS writes are watched; after
//    the n-th write (n random) the worker is held inside that write, between two writes of one
//    SQLite transaction (journal or database pages), and the tab is killed there. SQLite must
//    roll the transaction back from its journal, or find it committed, at the next open.
// 3. Browser kills: SIGKILL of the whole Chromium process tree, then a new browser on the same
//    profile directory, as P0-S1 did.
// 4. A browser without OPFS sync access handles: the picker says that vaults cannot be stored
//    here, and nothing falls back to a vault kept in memory.
//
// After every kill the vault must open, and the note's text must be what it was before the
// burst plus a prefix of the burst: nothing reordered, nothing invented, no gap. Every key that
// was typed (acknowledged by the page) more than LOSS_WINDOW_MS before the kill must be there.
// The loss window measured (the age of the oldest lost key at the kill) is printed.
//
// Usage: pnpm --filter web build && node e2e/vault-kill.mjs
// Environment: E2E_URL (else `vite preview` starts here), E2E_SEED (the random seed, printed),
// E2E_KILLS (renderer kills, default 12), E2E_BIG_KILLS (default 3), E2E_BROWSER_KILLS
// (default 2), E2E_LOSS_WINDOW_MS (the bound asserted, default 500), E2E_DEBUG (log slow OPFS
// flushes and `applyUpdate`s in the worker).
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { performance } from "node:perf_hooks";
import assert from "node:assert/strict";
import { openFromTree, row } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4415; // not one of the other e2e scripts' ports: other worktrees run them too
const url = process.env.E2E_URL ?? `http://127.0.0.1:${PORT}/`;
const KILLS = Number(process.env.E2E_KILLS ?? 12);
const BIG_KILLS = Number(process.env.E2E_BIG_KILLS ?? 3);
const BROWSER_KILLS = Number(process.env.E2E_BROWSER_KILLS ?? 2);
// The bound storage.md promised before P1-15a measured it: `write_debounce_ms`. Typing loses far
// less (see storage.md, "Crash safety in the browser"), but an edit is durable only when its
// commit is, and on a busy disk one commit's OPFS writes have stalled for over 200 ms.
const LOSS_WINDOW_MS = Number(process.env.E2E_LOSS_WINDOW_MS ?? 500);
const seed = Number(process.env.E2E_SEED ?? Date.now() % 1_000_000);

// SplitMix32-like generator, so a failing run replays with its seed.
let state = seed >>> 0;
const random = () => {
  state = (state + 0x9e3779b9) >>> 0;
  let z = state;
  z = Math.imul(z ^ (z >>> 16), 0x85ebca6b) >>> 0;
  z = Math.imul(z ^ (z >>> 13), 0xc2b2ae35) >>> 0;
  return ((z ^ (z >>> 16)) >>> 0) / 2 ** 32;
};
const between = (lo, hi) => lo + Math.floor(random() * (hi - lo));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

let server;
if (!process.env.E2E_URL) {
  const { preview } = await import("vite");
  server = await preview({ preview: { port: PORT, strictPort: true, host: "127.0.0.1" } });
}

const profile = mkdtempSync(join(tmpdir(), "robsidian-kill-"));
const launch = () => chromium.launchPersistentContext(profile, { viewport: { width: 1280, height: 800 }, colorScheme: "light" });
const problems = [];
const watch = (p) => {
  p.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  // A killed tab logs nothing; the reopened one must not log errors.
  p.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
};

/** The text of the note's editor, from its CodeMirror state. */
const docText = (page) => page.evaluate(() => document.querySelector(".cm-content").cmTile.root.view.state.doc.toString());

/** The editor of `path` is loaded from the core and every edit in it is answered. */
async function editable(page, path) {
  await page.getByRole("textbox", { name: `Editing ${path}` }).waitFor({ timeout: 30_000 });
  await page.locator(".cm-editor[data-doc-sync='synced']").waitFor({ timeout: 30_000 });
  await page.waitForFunction(() => document.querySelector(".cm-content")?.getAttribute("aria-readonly") !== "true");
}

/**
 * With E2E_DEBUG set: logs every OPFS flush (`fsync`) and `applyUpdate` in the worker that
 * takes longer than 30 ms, with its end time, to tell storage stalls from the core's own.
 */
async function watchStalls(page) {
  if (!process.env.E2E_DEBUG) return;
  const worker = page.workers().find((w) => w.url().includes("worker"));
  worker?.on("console", (m) => m.text().startsWith("stall") && console.log(`    ${m.text()}`));
  await worker?.evaluate(() => {
    const now = () => performance.timeOrigin + performance.now();
    const proto = globalThis.FileSystemSyncAccessHandle.prototype;
    const flush = proto.flush;
    proto.flush = function (...args) {
      const start = now();
      const out = flush.apply(this, args);
      if (now() - start > 30) console.log(`stall: OPFS flush ${(now() - start).toFixed(0)} ms, ended at ${now().toFixed(0)}`);
      return out;
    };
    const started = new Map();
    self.addEventListener("message", (e) => e.data?.request?.type === "applyUpdate" && started.set(e.data.id, now()));
    const post = self.postMessage;
    self.postMessage = function (message, transfer) {
      const start = started.get(message?.id);
      if (message?.type === "reply" && start !== undefined) {
        started.delete(message.id);
        if (now() - start > 30) console.log(`stall: applyUpdate ${(now() - start).toFixed(0)} ms, ended at ${now().toFixed(0)}`);
      }
      return post.call(self, message, transfer);
    };
  });
}

/** Opens the vault in a new tab of `ctx` and the note `path` in it. */
async function reopen(ctx, path) {
  const page = await ctx.newPage();
  watch(page);
  await page.goto(url);
  const tree = page.getByRole("tree", { name: "Files" });
  const listed = page.locator(".vault-open", { hasText: "Kill test" });
  const elsewhere = page.getByTestId("vault-elsewhere");
  const failed = page.getByTestId("vault-failed");
  for (let i = 0; ; i++) {
    await tree.or(listed).or(elsewhere).or(failed).first().waitFor({ timeout: 30_000 });
    if (await tree.isVisible()) break;
    assert.ok(!(await failed.isVisible()), `the vault did not open: ${await failed.textContent().catch(() => "")}`);
    assert.ok(i < 20, "the vault never opened again");
    if (await elsewhere.isVisible()) {
      // The killed tab's lock is not released yet.
      await sleep(250);
      await page.getByRole("button", { name: "Try again" }).click();
    } else {
      // A browser kill can lose `localStorage`'s last writes, the last vault among them.
      await listed.click();
    }
    await sleep(100);
  }
  if ((await page.getByRole("textbox", { name: `Editing ${path}` }).count()) === 0) await openFromTree(page, path);
  await editable(page, path);
  await watchStalls(page);
  return page;
}

/**
 * Types `keys` into the note, one key at a time with `pause()` ms between keys, and runs `kill`
 * `killAfter` ms after the first key, or once the promise `killWhen` resolves. Returns when the kill has happened: the time it was sent and, for each key
 * the page acknowledged, when it did.
 */
async function typeUntilKilled(page, keys, { killAfter, killWhen, kill, pause, insert = false }) {
  const acked = [];
  let killedAt = null;
  let armed;
  const killed = new Promise((resolve) => {
    armed = (ms) =>
      setTimeout(() => {
        killedAt = performance.now();
        Promise.resolve(kill()).catch(() => {}).finally(resolve);
      }, ms);
  });
  if (killWhen) void killWhen.then(() => armed(0));
  else armed(killAfter);
  let sent = 0;
  try {
    for (const key of keys) {
      if (killedAt !== null) break;
      sent++;
      if (insert) await page.keyboard.insertText(key);
      else if (key === "\n") await page.keyboard.press("Enter");
      else await page.keyboard.type(key);
      acked.push(performance.now());
      const ms = pause();
      if (ms > 0) await sleep(ms);
    }
  } catch {
    // The page died under the key.
  }
  await killed;
  return { acked, sent, killedAt };
}

/**
 * Checks the text after a kill against what was there before and the keys typed, and returns
 * how many keys were lost and how long before the kill the oldest of them was acknowledged.
 */
function judge(before, keys, run, after, what) {
  assert.ok(after.startsWith(before), `${what}: the text before the burst changed\n  before: ${JSON.stringify(before.slice(-80))}\n  after:  ${JSON.stringify(after.slice(0, before.length).slice(-80))}`);
  const added = after.slice(before.length);
  const typed = keys.slice(0, run.sent).join("");
  if (!typed.startsWith(added)) {
    let at = 0;
    while (added[at] === typed[at]) at++;
    assert.fail(
      `${what}: the text kept is not a prefix of what was typed; from character ${at} of ${added.length}:\n` +
        `  kept:  ${JSON.stringify(added.slice(Math.max(0, at - 40), at + 40))}\n  typed: ${JSON.stringify(typed.slice(Math.max(0, at - 40), at + 40))}`,
    );
  }
  // Keys are whole units (one character, or one insertion): find how many survived.
  let kept = 0;
  let length = 0;
  while (kept < run.sent && length + keys[kept].length <= added.length) length += keys[kept++].length;
  assert.equal(length, added.length, `${what}: a key was kept in part`);
  const lost = run.sent - kept;
  // How long before the kill the oldest lost key was acknowledged by the page; below zero when
  // even that key was acknowledged after the kill was sent. A lost key never acknowledged
  // (the page died under it) counts as typed at the kill.
  const age = lost === 0 ? null : kept < run.acked.length ? run.killedAt - run.acked[kept] : 0;
  return { kept, lost, age };
}

/**
 * Resolves when the worker has made `n` more OPFS writes and is held inside the last one: the
 * worker's `FileSystemSyncAccessHandle.write` (what the sahpool VFS calls for every page of
 * the journal and the database) is wrapped to count, and after the n-th write it says so on
 * the console and spins, so the transaction cannot go on before the kill.
 */
async function insideAWrite(page, n) {
  const worker = page.workers().find((w) => w.url().includes("worker"));
  assert.ok(worker, "the core worker is running");
  const held = new Promise((resolve) => {
    const hear = (m) => {
      if (m.text() !== "vault-kill: inside a write") return;
      worker.off("console", hear);
      resolve();
    };
    worker.on("console", hear);
  });
  await worker.evaluate((n) => {
    const proto = globalThis.FileSystemSyncAccessHandle.prototype;
    const write = proto.__vaultKillWrite ?? proto.write;
    proto.__vaultKillWrite = write;
    let left = n;
    proto.write = function (...args) {
      const written = write.apply(this, args);
      if (--left === 0) {
        console.log("vault-kill: inside a write");
        const until = Date.now() + 20_000;
        while (Date.now() < until) {
          // Held here until the tab is killed.
        }
      }
      return written;
    };
  }, n);
  return held;
}

/** Random words, as keys; now and then a new line. */
function words(count) {
  const keys = [];
  for (let i = 0; i < count; i++) {
    const word = Array.from({ length: between(2, 9) }, () => String.fromCharCode(97 + between(0, 26))).join("");
    keys.push(...word, random() < 0.1 ? "\n" : " ");
  }
  return keys;
}

const results = [];
let ctx = await launch();
try {
  // A new vault with two notes: one typed into, one for large edits.
  let page = ctx.pages()[0] ?? (await ctx.newPage());
  watch(page);
  await page.goto(url);
  await page.getByTestId("vault-picker").waitFor({ timeout: 30_000 });
  await page.getByLabel("Create your first vault").fill("Kill test");
  await page.getByRole("button", { name: "Create vault" }).click();
  const tree = page.getByRole("tree", { name: "Files" });
  await tree.waitFor({ timeout: 30_000 });
  for (const name of ["Big", "Log"]) {
    await tree.click({ button: "right", position: { x: 100, y: 390 } });
    await page.getByRole("menu", { name: "File actions" }).getByRole("menuitem", { name: "New note" }).click();
    const input = page.getByRole("textbox", { name: "Rename Untitled" });
    await input.fill(name);
    await input.press("Enter");
    await row(page, `${name}.md`).waitFor();
  }
  await editable(page, "Log.md");

  /** One burst and one kill of any kind; returns the page to go on with. */
  const round = async ({ what, path, keys, kill, after, pause, insert, killAfter, killWhen, held = false }) => {
    const before = await docText(page);
    await page.getByRole("textbox", { name: `Editing ${path}` }).click();
    await page.keyboard.press("Control+End");
    const run = await typeUntilKilled(page, keys, { killAfter, killWhen: killWhen?.(page), kill: () => kill(page), pause, insert });
    page = await after();
    const text = await docText(page);
    const verdict = judge(before, keys, run, text, what);
    // A round that held the worker inside a write counts for consistency, not for the window:
    // its lost keys waited behind the hold.
    results.push({ what, ...verdict, held, sent: run.sent, acked: run.acked.length });
    if (process.env.E2E_DEBUG) console.log(`    killed at ${(performance.timeOrigin + run.killedAt).toFixed(0)}`);
    console.log(
      `  ${what}: killed after ${run.acked.length} acknowledged keys (${run.sent} sent); ${verdict.lost} lost` +
        (verdict.lost ? `, the oldest acknowledged ${verdict.age.toFixed(1)} ms before the kill` : ""),
    );
  };

  // `Page.crash` never answers: the renderer dies under it. Wait for the page to hear it.
  const crash = async (p) => {
    const crashed = new Promise((resolve) => p.once("crash", resolve));
    const cdp = await p.context().newCDPSession(p);
    void cdp.send("Page.crash").catch(() => {});
    await Promise.race([crashed, sleep(10_000)]);
    await p.close().catch(() => {});
  };

  console.log(`vault-kill: seed ${seed}`);
  // 1. Renderer kills while typing, at human and at machine speed.
  for (let i = 0; i < KILLS; i++) {
    const fast = i % 2 === 0;
    await round({
      what: `renderer kill ${i + 1} (${fast ? "no pause" : "25 ms a key"})`,
      path: "Log.md",
      keys: words(60),
      pause: () => (fast ? 0 : between(15, 35)),
      killAfter: between(30, fast ? 900 : 2_500),
      kill: crash,
      after: () => reopen(ctx, "Log.md"),
    });
  }

  // 2. Large insertions: most kills land inside a commit.
  await openFromTree(page, "Big.md");
  await editable(page, "Big.md");
  for (let i = 0; i < BIG_KILLS; i++) {
    const keys = Array.from({ length: 12 }, (_, n) => `[${i}.${n}] ` + "lorem ipsum dolor sit amet ".repeat(4_800));
    await round({
      what: `renderer kill inside a commit of 128 KB insertions ${i + 1}`,
      path: "Big.md",
      keys,
      insert: true,
      pause: () => 0,
      killWhen: (p) => insideAWrite(p, between(1, 200)),
      held: true,
      kill: crash,
      after: () => reopen(ctx, "Big.md"),
    });
  }

  // 3. The whole browser killed while typing.
  await openFromTree(page, "Log.md");
  await editable(page, "Log.md");
  for (let i = 0; i < BROWSER_KILLS; i++) {
    await round({
      what: `browser SIGKILL ${i + 1}`,
      path: "Log.md",
      keys: words(60),
      pause: () => between(0, 25),
      killAfter: between(100, 1_500),
      kill: () => {
        // The browser of this profile and every process under it (zygotes, the renderer
        // with the core's worker, GPU, utilities), all at once.
        const ps = execFileSync("ps", ["-eo", "pid=,ppid=,args="], { encoding: "utf8" })
          .split("\n")
          .filter(Boolean)
          .map((l) => {
            const [pid, ppid, ...args] = l.trim().split(/\s+/);
            return { pid: Number(pid), ppid: Number(ppid), args: args.join(" ") };
          });
        const doomed = new Set(ps.filter((p) => p.args.includes(`--user-data-dir=${profile}`)).map((p) => p.pid));
        for (let grew = true; grew; ) {
          grew = false;
          for (const p of ps)
            if (doomed.has(p.ppid) && !doomed.has(p.pid)) {
              doomed.add(p.pid);
              grew = true;
            }
        }
        assert.ok(doomed.size > 1, "found the browser's processes");
        for (const pid of doomed) {
          try {
            process.kill(pid, "SIGKILL");
          } catch {
            // Gone already.
          }
        }
      },
      after: async () => {
        await ctx.close().catch(() => {});
        ctx = await launch();
        for (const p of ctx.pages()) await p.close();
        return reopen(ctx, "Log.md");
      },
    });
  }

  // 4. A browser without OPFS sync access handles (some private windows): the vault does not
  // open, the picker says why, and nothing falls back to a vault kept in memory.
  await page.close();
  const bare = await ctx.newPage();
  watch(bare);
  await bare.route("**/assets/worker-*.js", async (route) => {
    const response = await route.fetch();
    const body = `delete self.FileSystemSyncAccessHandle;\n${await response.text()}`;
    await route.fulfill({ response, body });
  });
  await bare.goto(url);
  const failed = bare.getByTestId("vault-failed");
  if (!(await failed.isVisible())) await bare.locator(".vault-open", { hasText: "Kill test" }).or(failed).first().click();
  await failed.waitFor({ timeout: 30_000 });
  assert.equal((await failed.getByRole("heading").textContent()).trim(), "Vaults cannot be stored in this browser");
  assert.match(await failed.getByRole("alert").textContent(), /private file storage/);
  assert.equal(await bare.getByRole("link", { name: "Look around the sample vault (nothing is saved)" }).getAttribute("href"), "?vault=sample");
  await bare.getByRole("button", { name: "Back to vaults" }).click();
  await bare.getByRole("button", { name: "Create vault" }).click();
  await bare.getByText("This browser cannot keep a vault here.").waitFor();
  assert.equal(await bare.getByRole("tree", { name: "Files" }).count(), 0, "no vault in memory instead");
  console.log("  without sync access handles: the picker says the browser cannot store vaults");

  const timed = results.filter((r) => !r.held);
  const lost = timed.filter((r) => r.lost > 0);
  const ages = timed.filter((r) => r.age !== null).map((r) => r.age);
  const worst = ages.length ? Math.max(...ages) : null;
  const shown = worst === null ? "none was lost" : `${worst.toFixed(1)} ms`;
  const keys = timed.reduce((n, r) => n + r.sent, 0);
  console.log(
    `vault-kill: ${results.length - timed.length} kills inside a commit; ${timed.length} kills while typing, ${keys} keys sent, ${lost.length} kills lost keys ` +
      `(${lost.reduce((n, r) => n + r.lost, 0)} keys in all); the oldest lost key, acknowledged before its kill by: ${shown}`,
  );
  for (const r of timed)
    assert.ok(r.age === null || r.age <= LOSS_WINDOW_MS, `${r.what}: a key acknowledged ${r.age} ms before the kill was lost (bound ${LOSS_WINDOW_MS} ms)`);
  assert.deepEqual(problems, []);
  console.log(`PASS vault-kill: after ${results.length} kills mid-write the vault opens, and only keys typed in the last ${LOSS_WINDOW_MS} ms before a kill were lost (worst: ${shown})`);
} finally {
  await ctx.close().catch(() => {});
  await server?.close();
  rmSync(profile, { recursive: true, force: true });
}

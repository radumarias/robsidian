// P0-S1 measurements. Run: node bench.mjs [chromium|firefox|webkit]
// Uses a persistent profile so OPFS survives a browser restart and a SIGKILL.
import { createRequire } from 'node:module';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { serve } from './serve.mjs';

const require = createRequire(import.meta.url);
const pw = require('playwright');
const browserName = process.argv[2] ?? 'chromium';
const engine = pw[browserName];
const N = Number(process.env.N ?? 10000);
const WORDS = 80;

const server = await serve(0);
const base = `http://localhost:${server.address().port}/`;
const profile = mkdtempSync(join(process.env.SPIKE_TMP ?? tmpdir(), 'p0s1-'));
const out = {};
const r1 = (x) => Math.round(x * 10) / 10;

const launch = () => engine.launchPersistentContext(profile, {});
async function open(ctx, mode = 'leader', page) {
  page ??= await ctx.newPage();
  page.on('console', (m) => process.env.DEBUG && console.log('[page]', m.text()));
  page.on('pageerror', (e) => console.log('[pageerror]', e.message));
  await page.goto(`${base}?mode=${mode}`);
  const role = await page.evaluate(() => window.role);
  return { page, role };
}
const call = (page, method, ...args) =>
  page.evaluate(([m, a]) => window.dbCall(m, ...a), [method, args]);
const stats = async (page, batch) => {
  const [notes, fts, batches, badBatches, uncommitted] = await call(page, 'stats', batch);
  return { notes, fts, batches, badBatches, uncommitted };
};
const timing = (r) => ({ initMs: r1(r.initMs), installMs: r1(r.installMs), openMs: r1(r.openMs), totalMs: r1(r.totalMs), attempts: r.attempts });

function killBrowser() {
  // SIGKILL every process of this profile: no unload, no flush, no clean shutdown.
  const pids = spawnSync('pgrep', ['-f', profile], { encoding: 'utf8' }).stdout.split(/\s+/).filter(Boolean);
  for (const pid of pids) try { process.kill(Number(pid), 'SIGKILL'); } catch {}
  return pids.length;
}

// ---- A. create, insert, FTS, reload, restart ----------------------------------------
{
  let ctx = await launch();
  let { page, role } = await open(ctx);
  out.coldOpen = timing(role);
  const ms = await call(page, 'insert', N, 1000, WORDS);
  out.bulkInsert = { rows: N, batch: 1000, ms: r1(ms), rowsPerSec: Math.round((N / ms) * 1000) };
  const small = 300;
  const ms1 = await call(page, 'insert', small, 1, WORDS);
  out.singleRowTx = { tx: small, ms: r1(ms1), txPerSec: Math.round((small / ms1) * 1000) };
  const [hits, searchMs] = await call(page, 'search', 'sqlite AND worker');
  out.ftsQuery = { hits, ms: r1(searchMs) };
  out.info = JSON.parse(await call(page, 'info'));
  const before = await stats(page, 1000);

  await page.reload();
  const reRole = await page.evaluate(() => window.role);
  out.reloadOpen = timing(reRole);
  const afterReload = await stats(page, 1000);
  out.reloadKeepsData = afterReload.notes === before.notes && afterReload.fts === before.fts;

  await ctx.close();
  ctx = await launch();
  ({ page, role } = await open(ctx));
  out.restartOpen = timing(role);
  const afterRestart = await stats(page, 1000);
  out.restartKeepsData = afterRestart.notes === before.notes && afterRestart.fts === before.fts;
  out.rowsAfterRestart = afterRestart.notes;
  out.integrityAfterRestart = await call(page, 'integrity');
  await ctx.close();
}

// ---- B. second tab ---------------------------------------------------------------
{
  const ctx = await launch();
  // B1: naive, both tabs open the sahpool directly.
  const a = await open(ctx, 'naive');
  const b = await open(ctx, 'naive');
  out.naiveSecondTab = { first: a.role.role, second: b.role.role, error: b.role.error };
  await a.page.close();
  await b.page.close();

  // B2: Web Locks leader + BroadcastChannel forwarding.
  const l = await open(ctx, 'leader');
  const f = await open(ctx, 'leader');
  out.leaderElection = { first: l.role.role, second: f.role.role };
  const k = 200;
  let t = Date.now();
  for (let i = 0; i < k; i++) await call(l.page, 'info');
  const localMs = (Date.now() - t) / k;
  t = Date.now();
  for (let i = 0; i < k; i++) await call(f.page, 'info');
  const fwdMs = (Date.now() - t) / k;
  out.callLatency = { localMs: r1(localMs), forwardedMs: r1(fwdMs) };
  const before = await stats(f.page, 1000);
  await call(f.page, 'insert', 1000, 1000, WORDS); // a write from the follower tab
  const after = await stats(l.page, 1000);
  out.followerWrite = after.notes - before.notes;

  // Leader tab closes: the follower must take over; a call made during the gap waits.
  const t0 = Date.now();
  const closing = l.page.close();
  const inGap = call(f.page, 'stats', 1000);
  await closing;
  await f.page.waitForFunction(() => window.events.some((e) => e.type === 'role' && e.role === 'leader'));
  const takeoverMs = Date.now() - t0;
  const gapResult = await inGap;
  const ev = await f.page.evaluate(() => window.events.find((e) => e.role === 'leader'));
  out.takeover = { ms: takeoverMs, openAttempts: ev.attempts, gapCallNotes: gapResult[0], notes: (await stats(f.page, 1000)).notes };

  // B3: the leader tab's renderer crashes (no unload). Chromium only, via CDP.
  if (browserName === 'chromium') {
    const g = await open(ctx, 'leader');
    const cdp = await ctx.newCDPSession(f.page);
    const t1 = Date.now();
    cdp.send('Page.crash').catch(() => {});
    const crashed = await f.page.waitForEvent('crash', { timeout: 5000 }).then(() => true, () => false);
    let gRole = null;
    if (!crashed || g.page.isClosed() === false) {
      gRole = await g.page
        .waitForFunction(() => window.events.some((e) => e.type === 'role' && e.role === 'leader'), null, { timeout: 10000 })
        .then(() => g.page.evaluate(() => window.events.find((e) => e.role === 'leader')), () => null);
    }
    out.crashTakeover = {
      leaderCrashed: crashed,
      ms: gRole ? Date.now() - t1 : null,
      openAttempts: gRole?.attempts ?? null,
      notes: gRole ? (await stats(g.page, 1000)).notes : null,
    };
  }
  await ctx.close();
}

// ---- C. durability: SIGKILL the browser mid-write ---------------------------------
{
  const runs = [];
  const B = 500;
  // C1: kill during a loop of committed batches.
  for (let i = 0; i < 5; i++) {
    let ctx = await launch();
    let { page } = await open(ctx);
    const base0 = await stats(page, B);
    await call(page, 'writeLoop', B, WORDS);
    await page.waitForFunction(() => window.events.some((e) => e.kind === 'committed'));
    await page.waitForTimeout(200 + Math.floor(Math.random() * 1500));
    const reported = await page.evaluate(() => window.events.filter((e) => e.kind === 'committed').length);
    killBrowser();
    await ctx.close().catch(() => {});
    ctx = await launch();
    ({ page } = await open(ctx));
    const s = await stats(page, B);
    const integrity = await call(page, 'integrity');
    runs.push({
      kind: 'loop', reportedBatches: reported, newRows: s.notes - base0.notes,
      wholeBatches: (s.notes - base0.notes) % B === 0, fts: s.fts === s.notes, integrity,
    });
    await ctx.close();
  }
  // C2: kill with a large transaction open whose pages have spilled to the db file.
  for (let i = 0; i < 2; i++) {
    let ctx = await launch();
    let { page } = await open(ctx);
    const base0 = await stats(page, B);
    await call(page, 'begin_and_hold', 20000, WORDS);
    killBrowser();
    await ctx.close().catch(() => {});
    ctx = await launch();
    ({ page } = await open(ctx));
    const s = await stats(page, B);
    runs.push({ kind: 'open-tx', newRows: s.notes - base0.notes, uncommitted: s.uncommitted, integrity: await call(page, 'integrity') });
    await ctx.close();
  }
  out.kill = runs;
}

out.browser = `${browserName} ${engine.executablePath().split('/').slice(-3, -2)[0] ?? ''}`;
console.log(JSON.stringify(out, null, 2));
server.close();
rmSync(profile, { recursive: true, force: true });

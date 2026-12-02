// P0-S4 end-to-end check. Needs `wrangler dev` running (see docs/spikes/P0-S4.md).
//
// Two headless Chromium contexts (two "browsers") edit one note through the relay:
// concurrent online edits, then one goes offline while both edit, then reconnects.
// Then: the stored log holds no plaintext marker, a plaintext control room proves the
// detector works, and yrs (native and Wasm) replays the stored log to the same text.

import { execFileSync } from 'node:child_process'
import { readdirSync, readFileSync, statSync, writeFileSync, mkdirSync } from 'node:fs'
import { join, dirname } from 'node:path'
import { fileURLToPath } from 'node:url'
import { createRequire } from 'node:module'
import { randomBytes } from 'node:crypto'
import * as Y from 'yjs'

// Playwright is preinstalled globally; resolve it through NODE_PATH.
const require = createRequire(import.meta.url)
const { chromium } = require('playwright')

const here = dirname(fileURLToPath(import.meta.url))
const root = join(here, '..')
const BASE = process.env.BASE ?? 'http://127.0.0.1:8787'
const STATE_DIR = join(root, 'relay/.wrangler/state')
const KEY = randomBytes(32)
const KEY_HEX = KEY.toString('hex')
const ROOM = `s4-${Date.now()}`
const AAD = `robsidian-spike/${ROOM}`
const EDITS = Number(process.env.EDITS ?? 300)

const results = { room: ROOM, edits: EDITS, batchReplay: process.env.BATCH !== '0' }
const log = (...a) => console.log('[e2e]', ...a)
const assert = (cond, msg) => { if (!cond) { throw new Error(`ASSERT: ${msg}`) } log('ok -', msg) }
const pct = (xs, p) => { const s = [...xs].sort((a, b) => a - b); return s[Math.min(s.length - 1, Math.floor(p * s.length))] }
const summary = (xs) => ({ n: xs.length, min: Math.min(...xs), p50: pct(xs, 0.5), p95: pct(xs, 0.95), max: Math.max(...xs), mean: xs.reduce((a, b) => a + b, 0) / xs.length })
const round = (o) => Object.fromEntries(Object.entries(o).map(([k, v]) => [k, typeof v === 'number' ? Math.round(v * 100) / 100 : v]))

async function openPage(browser, opts) {
  const ctx = await browser.newContext() // separate context = separate "browser"
  const page = await ctx.newPage()
  page.on('pageerror', (e) => log('pageerror', e.message))
  await page.goto(BASE)
  await page.waitForFunction(() => window.spike)
  const o = { batchReplay: process.env.BATCH !== '0', ...opts }
  page.initMs = await page.evaluate(async (o) => { const t = performance.now(); await window.spike.init(o); return performance.now() - t }, o)
  return page
}

const snap = (p) => p.evaluate(() => window.spike.session.snapshot())
const idle = (p) => p.evaluate(() => window.spike.session.idle())

async function waitConverged(pages, timeoutMs = 20000) {
  const t0 = Date.now()
  while (Date.now() - t0 < timeoutMs) {
    const done = await Promise.all(pages.map(idle))
    const snaps = await Promise.all(pages.map(snap))
    if (done.every(Boolean) && snaps.every((s) => s.text === snaps[0].text)) return { ms: Date.now() - t0, snaps }
    await new Promise((r) => setTimeout(r, 20))
  }
  const snaps = await Promise.all(pages.map(snap))
  throw new Error(`no convergence after ${timeoutMs} ms: ${snaps.map((s) => JSON.stringify(s.text.slice(0, 80))).join(' vs ')}`)
}

// Random edits inside the page through CodeMirror transactions (the y-codemirror.next path).
function randomEdits(page, { seed, n, tag, marker }) {
  return page.evaluate(async ({ seed, n, tag, marker }) => {
    let s = seed >>> 0
    const rnd = () => { s = (s * 1664525 + 1013904223) >>> 0; return s / 2 ** 32 }
    const sess = window.spike.session
    // Edits never cut into a marker this page can see, so markers survive to be searched for.
    // (A peer's concurrent edit cannot split an item it has not seen yet.)
    const guarded = () => [...sess.view.state.doc.toString().matchAll(/\S*(SECRET|typedsecret)\S*/g)].map((m) => [m.index, m.index + m[0].length])
    const touches = (from, to) => guarded().some(([a, b]) => from < b && to > a)
    for (let i = 0; i < n; i++) {
      const len = sess.view.state.doc.length
      if (len > 40 && rnd() < 0.3 && i !== Math.floor(n / 2)) {
        const from = Math.floor(rnd() * (len - 5))
        const to = from + 1 + Math.floor(rnd() * 4)
        if (!touches(from, to)) sess.deleteRange(from, to)
      } else {
        const word = i === Math.floor(n / 2) ? ` ${marker} ` : `${tag}${i} `
        let at = Math.floor(rnd() * (len + 1))
        for (const [a, b] of guarded()) if (at > a && at < b) at = b
        sess.insert(at, word)
      }
      if (rnd() < 0.5) await new Promise((r) => setTimeout(r, Math.floor(rnd() * 4)))
    }
  }, { seed, n, tag, marker })
}

async function typeInEditor(page, text) {
  await page.click('.cm-content')
  await page.keyboard.press('Control+End')
  await page.keyboard.type(text, { delay: 2 })
}

async function fetchDump(room) {
  const r = await fetch(`${BASE}/room/${encodeURIComponent(room)}/dump`)
  return { bytes: Buffer.from(await r.arrayBuffer()), dbSize: Number(r.headers.get('x-db-size')) }
}

function parseDump(b) {
  const out = []
  let at = 0
  while (at < b.length) {
    const seq = Number(b.readBigUInt64LE(at))
    const len = b.readUInt32LE(at + 8)
    out.push({ seq, env: b.subarray(at + 12, at + 12 + len) })
    at += 12 + len
  }
  return out
}

function walk(dir) {
  const files = []
  for (const name of readdirSync(dir)) {
    const p = join(dir, name)
    const st = statSync(p)
    if (st.isDirectory()) files.push(...walk(p))
    else files.push(p)
  }
  return files
}

// Byte search for each marker in every file of the local Durable Object state
// (SQLite files, WAL, and wrangler's local trace and log store).
function scanState(markers) {
  const hits = []
  for (const f of walk(STATE_DIR)) {
    const b = readFileSync(f)
    for (const m of markers) {
      for (const enc of ['utf8', 'utf16le']) {
        if (b.includes(Buffer.from(m, enc))) hits.push({ file: f.slice(STATE_DIR.length), marker: m, enc })
      }
    }
  }
  return hits
}

const browser = await chromium.launch()
try {
  // ---------------------------------------------------------------- online
  const A = await openPage(browser, { room: ROOM, keyHex: KEY_HEX })
  const B = await openPage(browser, { room: ROOM, keyHex: KEY_HEX })
  const markers = {
    aOnline: 'ALPHA-ONLINE-SECRET-7f3a',
    bOnline: 'BRAVO-ONLINE-SECRET-91c2',
    aOffline: 'ALPHA-OFFLINE-SECRET-44de',
    bOffline: 'BRAVO-OFFLINE-SECRET-0b17',
    aTyped: 'alphatypedsecret',
    bTyped: 'bravotypedsecret',
  }

  let t = Date.now()
  // Real keystrokes in both pages at once, then random transactions in both at once.
  await Promise.all([typeInEditor(A, ` ${markers.aTyped} `), typeInEditor(B, ` ${markers.bTyped} `)])
  // Let each page see the other's whole typed word first, so the edit guard below can protect it.
  await waitConverged([A, B])
  await Promise.all([
    randomEdits(A, { seed: 1, n: EDITS, tag: 'a', marker: markers.aOnline }),
    randomEdits(B, { seed: 2, n: EDITS, tag: 'b', marker: markers.bOnline }),
  ])
  const online = await waitConverged([A, B])
  results.online = { editMs: Date.now() - t - online.ms, settleMs: online.ms, textLength: online.snaps[0].text.length }
  assert(online.snaps.every((s) => s.text === s.cm), 'online: CodeMirror doc equals Y.Text in both pages')
  assert([markers.aOnline, markers.bOnline, markers.aTyped, markers.bTyped].every((m) => online.snaps[0].text.includes(m)), 'online: all four markers (typed and transaction) present after concurrent edits')
  assert(online.snaps.every((s) => s.text === online.snaps[0].text), `online: both browsers converge (${online.snaps[0].text.length} chars)`)

  // ---------------------------------------------------------------- latency
  const lat = []
  for (let i = 0; i < 60; i++) {
    const [from, to] = i % 2 ? [B, A] : [A, B]
    const marker = `L${i}x${Math.random().toString(36).slice(2, 8)}`
    await to.evaluate((m) => { window.__w = window.spike.session.watch(m) }, marker)
    const t0 = await from.evaluate((m) => { const t = window.spike.now(); window.spike.session.insert(-1, m); return t }, marker)
    const t1 = await to.evaluate(() => window.__w)
    lat.push(t1 - t0)
  }
  results.latencyMs = round(summary(lat))
  log('edit-to-peer latency ms', results.latencyMs)

  // ---------------------------------------------------------------- offline
  await B.evaluate(() => window.spike.session.disconnect())
  t = Date.now()
  await Promise.all([
    randomEdits(A, { seed: 3, n: EDITS, tag: 'A', marker: markers.aOffline }),
    randomEdits(B, { seed: 4, n: EDITS, tag: 'B', marker: markers.bOffline }),
  ])
  await idle(A)
  const [sa, sb] = [await snap(A), await snap(B)]
  assert(sa.text !== sb.text, 'offline: texts diverge while B is offline')
  assert(!sa.text.includes(markers.bOffline), 'offline: A has not seen B\'s offline edit')
  results.offline = { bPendingUpdates: sb.pending, bLocalUpdatesTotal: sb.stats.localUpdates.length }

  const reconnectT0 = Date.now()
  await B.evaluate(() => window.spike.session.connect())
  const recon = await waitConverged([A, B])
  results.offline.reconnectToConvergedMs = Date.now() - reconnectT0
  const sb2 = await snap(B)
  const mergedOffline = sb2.stats.sentEnvelopes.at(-1)
  results.offline.mergedOutboxEnvelope = mergedOffline
  assert(recon.snaps.every((s) => s.text === s.cm), 'reconnect: CodeMirror doc equals Y.Text in both pages')
  assert([markers.aOffline, markers.bOffline].every((m) => recon.snaps[0].text.includes(m)), 'reconnect: both offline markers present')
  assert(recon.snaps[0].text === recon.snaps[1].text, `reconnect: both browsers converge (${recon.snaps[0].text.length} chars)`)

  // Both offline at once, then both reconnect.
  await Promise.all([A, B].map((p) => p.evaluate(() => window.spike.session.disconnect())))
  await Promise.all([
    randomEdits(A, { seed: 5, n: 50, tag: 'x', marker: 'ALPHA-BOTHOFF-SECRET-aa' }),
    randomEdits(B, { seed: 6, n: 50, tag: 'y', marker: 'BRAVO-BOTHOFF-SECRET-bb' }),
  ])
  await Promise.all([A, B].map((p) => p.evaluate(() => window.spike.session.connect())))
  const both = await waitConverged([A, B])
  markers.aBoth = 'ALPHA-BOTHOFF-SECRET-aa'
  markers.bBoth = 'BRAVO-BOTHOFF-SECRET-bb'
  assert(both.snaps[0].text === both.snaps[1].text && both.snaps[0].text.includes(markers.aBoth) && both.snaps[0].text.includes(markers.bBoth), 'both offline then reconnect: converge with both edits')

  // ---------------------------------------------------------------- undo is scoped to the local user
  await A.evaluate(() => { window.spike.session.undo.stopCapturing(); window.spike.session.insert(0, 'UNDO-ALPHA ') })
  await waitConverged([A, B])
  await B.evaluate(() => { window.spike.session.undo.stopCapturing(); window.spike.session.insert(0, 'UNDO-BRAVO ') })
  await waitConverged([A, B])
  await A.click('.cm-content')
  await A.keyboard.press('Control+z')
  const undone = await waitConverged([A, B])
  assert(await A.evaluate(() => window.spike.session.undo.redoStack.length === 1), 'Ctrl+Z went through the Yjs UndoManager (its redo stack holds the step)')
  assert(!undone.snaps[0].text.includes('UNDO-ALPHA') && undone.snaps[0].text.includes('UNDO-BRAVO'), 'undo (Ctrl+Z in A) removes A\'s last edit and keeps B\'s later edit, in both pages')
  const finalText = undone.snaps[0].text

  // ---------------------------------------------------------------- late joiner (cold replay of the whole log)
  const tj = Date.now()
  const C = await openPage(browser, { room: ROOM, keyHex: KEY_HEX })
  const joined = await waitConverged([C])
  results.lateJoiner = { pageLoadToConvergedMs: Date.now() - tj, connectReplayApplyMs: Math.round(C.initMs) }
  assert(joined.snaps[0].text === finalText, 'late joiner: replaying the stored log gives the same text')

  // ---------------------------------------------------------------- sizes
  const sA = await snap(A)
  const sB = await snap(B)
  const local = [...sA.stats.localUpdates, ...sB.stats.localUpdates]
  const sent = [...sA.stats.sentEnvelopes, ...sB.stats.sentEnvelopes]
  results.sizes = {
    localUpdateBytes: round(summary(local)),
    envelopeOverheadBytes: round(summary(sent.map((s) => s.env - s.plain))),
    envelopesSent: sent.length,
    localUpdates: local.length,
    decryptFailures: sA.stats.decryptFailures + sB.stats.decryptFailures,
  }
  assert(results.sizes.decryptFailures === 0, 'no decrypt failures')

  // ---------------------------------------------------------------- what the object stores
  const dump = await fetchDump(ROOM)
  const rows = parseDump(dump.bytes)
  const yFinal = new Y.Doc()
  yFinal.getText('note').insert(0, '')
  results.storage = {
    rows: rows.length,
    blobBytes: rows.reduce((n, r) => n + r.env.length, 0),
    dbSizeBytes: dump.dbSize,
    finalTextBytes: Buffer.byteLength(finalText),
    seqContiguous: rows.every((r, i) => r.seq === i + 1),
  }
  const markerList = Object.values(markers)
  assert(markerList.every((m) => !dump.bytes.includes(Buffer.from(m))), 'stored blobs contain none of the plaintext markers')
  assert(!dump.bytes.includes(KEY) && !dump.bytes.includes(Buffer.from(KEY_HEX)), 'stored blobs do not contain the key')
  const words = finalText.split(/\s+/).filter((w) => w.length >= 6)
  const leakedWords = words.filter((w) => dump.bytes.includes(Buffer.from(w)))
  assert(leakedWords.length === 0, `none of the ${words.length} words (6+ chars) of the final text occur in the stored blobs`)

  // Negative control: a room that sends raw Yjs updates. The same detector must find the marker.
  const CONTROL_ROOM = `${ROOM}-control-plain`
  const P = await openPage(browser, { room: CONTROL_ROOM, keyHex: KEY_HEX, plain: true })
  await P.evaluate(() => window.spike.session.insert(0, 'CONTROL-PLAINTEXT-MARKER'))
  await waitConverged([P])
  const ctrl = await fetchDump(CONTROL_ROOM)
  assert(ctrl.bytes.includes(Buffer.from('CONTROL-PLAINTEXT-MARKER')), 'control: the detector finds plaintext when the client does not encrypt')

  // Give SQLite a moment to write its WAL, then scan every file of the local DO state.
  await new Promise((r) => setTimeout(r, 500))
  const hits = scanState([...markerList, KEY_HEX])
  const ctrlHits = scanState(['CONTROL-PLAINTEXT-MARKER'])
  results.stateScan = { files: walk(STATE_DIR).length, hits, controlHits: ctrlHits.map((h) => h.file) }
  assert(ctrlHits.length > 0, 'control: the file scan finds the plaintext control marker on disk')
  assert(hits.length === 0, `no plaintext marker or key in any of ${results.stateScan.files} files under .wrangler/state`)

  // ---------------------------------------------------------------- yrs
  const dumpPath = join(root, 'results/dump.bin')
  mkdirSync(join(root, 'results'), { recursive: true })
  writeFileSync(dumpPath, dump.bytes)
  const bin = join(root, 'yrs-check/target/release/yrs-check')
  let tr = performance.now()
  const native = JSON.parse(execFileSync(bin, [KEY_HEX, AAD, dumpPath]).toString())
  results.yrsNative = { ms: Math.round(performance.now() - tr), updates: native.updates, plaintextBytes: native.plaintextBytes, fullUpdateBytes: native.fullUpdateHex.length / 2 }
  assert(native.text === finalText, `yrs (native) replays ${native.updates} decrypted updates to the same text`)
  const back = new Y.Doc()
  Y.applyUpdate(back, Buffer.from(native.fullUpdateHex, 'hex'))
  assert(back.getText('note').toString() === finalText, 'yjs applies the yrs-encoded full state and gets the same text')

  const wasm = require(join(root, 'yrs-check/pkg/p0_s4_yrs_check.js'))
  tr = performance.now()
  const wasmText = wasm.replay_dump(KEY, AAD, dump.bytes)
  results.yrsWasmMs = Math.round(performance.now() - tr)
  assert(wasmText === finalText, 'yrs (Wasm, in Node) replays the stored log to the same text')
  let wrongKeyFailed = false
  try { wasm.replay_dump(randomBytes(32), AAD, dump.bytes) } catch { wrongKeyFailed = true }
  assert(wrongKeyFailed, 'yrs replay with a wrong key fails authentication')

  writeFileSync(join(root, 'results/e2e.json'), JSON.stringify(results, null, 2))
  writeFileSync(join(root, 'results/final-text.txt'), finalText)
  log('results', JSON.stringify(results, null, 2))
  log('PASS')
} finally {
  await browser.close()
}

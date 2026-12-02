// P0-S4 hibernation check. Needs `wrangler dev` running.
// Two pages stay connected while the relay is idle. If the object was evicted and rebuilt
// (its random instance id changes) while both sockets stayed open, and a later edit still
// reaches the other page, the hibernation path works: no state lived only in memory.

import { createRequire } from 'node:module'
import { randomBytes } from 'node:crypto'

const require = createRequire(import.meta.url)
const { chromium } = require('playwright')
const BASE = process.env.BASE ?? 'http://127.0.0.1:8787'
const IDLE_S = Number(process.env.IDLE_S ?? 20)
const ROOM = `s4-hib-${Date.now()}`
const KEY_HEX = randomBytes(32).toString('hex')
const log = (...a) => console.log('[hibernate]', ...a)

const info = async () => {
  const r = await fetch(`${BASE}/room/${ROOM}/dump`)
  await r.arrayBuffer()
  return { instance: r.headers.get('x-instance'), sockets: Number(r.headers.get('x-sockets')) }
}

const browser = await chromium.launch()
try {
  const pages = []
  for (let i = 0; i < 2; i++) {
    const page = await (await browser.newContext()).newPage()
    await page.goto(BASE)
    await page.waitForFunction(() => window.spike)
    await page.evaluate((o) => window.spike.init(o), { room: ROOM, keyHex: KEY_HEX })
    pages.push(page)
  }
  const [A, B] = pages
  await A.evaluate(() => window.spike.session.insert(0, 'before idle '))
  await B.evaluate(() => window.spike.session.watch('before idle'))
  const before = await info()
  log('before idle', before)

  const t0 = Date.now()
  await new Promise((r) => setTimeout(r, IDLE_S * 1000))
  const open = await Promise.all(pages.map((p) => p.evaluate(() => window.spike.session.ws?.readyState === 1)))

  await B.evaluate(() => { window.__w = window.spike.session.watch('after idle') })
  const ts = await A.evaluate(() => { const t = window.spike.now(); window.spike.session.insert(-1, 'after idle'); return t })
  const tr = await B.evaluate(() => window.__w)
  const after = await info()
  const text = await Promise.all(pages.map((p) => p.evaluate(() => window.spike.session.text.toString())))
  const res = {
    idleSeconds: (Date.now() - t0) / 1000,
    socketsStayedOpen: open.every(Boolean),
    before,
    after,
    evictedAndRebuilt: before.instance !== after.instance,
    firstEditAfterIdleMs: Math.round((tr - ts) * 10) / 10,
    converged: text[0] === text[1] && text[0].includes('after idle'),
  }
  log(JSON.stringify(res, null, 2))
  if (!res.converged || !res.socketsStayedOpen) throw new Error('FAIL')
  log(res.evictedAndRebuilt ? 'PASS (object was evicted while sockets stayed open)' : 'PASS (relay kept working; the runtime did not evict the object in this idle window)')
} finally {
  await browser.close()
}

// P0-S4 spike client: CodeMirror 6 + y-codemirror.next bound to a Y.Text, with every
// Yjs update sealed with AES-256-GCM (WebCrypto) before it reaches the relay.
// The page exposes `window.spike` so the Playwright test can drive it.

import * as Y from 'yjs'
import { EditorView, basicSetup } from 'codemirror'
import { keymap } from '@codemirror/view'
import { Prec } from '@codemirror/state'
import { yCollab, yUndoManagerKeymap } from 'y-codemirror.next'

const HELLO = 0x01
const PUSH = 0x02
const UPDATE = 0x10
const ACK = 0x11
const SYNCED = 0x12
const REMOTE = Symbol('remote')

const enc = new TextEncoder()

const hexToBytes = (hex) => Uint8Array.from(hex.match(/../g).map((h) => parseInt(h, 16)))
const now = () => performance.timeOrigin + performance.now()

function frame(kind, ...parts) {
  const len = 1 + parts.reduce((n, p) => n + p.byteLength, 0)
  const out = new Uint8Array(len)
  out[0] = kind
  let at = 1
  for (const p of parts) { out.set(new Uint8Array(p.buffer ?? p, p.byteOffset ?? 0, p.byteLength), at); at += p.byteLength }
  return out
}
const u64 = (n) => { const b = new DataView(new ArrayBuffer(8)); b.setBigUint64(0, BigInt(n), true); return new Uint8Array(b.buffer) }
const u32 = (n) => { const b = new DataView(new ArrayBuffer(4)); b.setUint32(0, n, true); return new Uint8Array(b.buffer) }

class Session {
  constructor({ room, keyHex, plain = false, batchReplay = true, parent }) {
    this.batchReplay = batchReplay
    this.replayBuf = []
    this.room = room
    this.plain = plain // negative control only: sends raw Yjs updates
    this.aad = enc.encode(`robsidian-spike/${room}`)
    this.keyReady = crypto.subtle.importKey('raw', hexToBytes(keyHex), 'AES-GCM', false, ['encrypt', 'decrypt'])
    this.doc = new Y.Doc()
    this.text = this.doc.getText('note')
    this.undo = new Y.UndoManager(this.text)
    this.view = new EditorView({ parent, extensions: [
      basicSetup,
      // basicSetup carries CodeMirror's own history keymap; Mod-z must reach the Yjs
      // UndoManager instead, which only tracks this page's own edits.
      Prec.high(keymap.of(yUndoManagerKeymap)),
      yCollab(this.text, null, { undoManager: this.undo }),
    ] })
    this.ws = null
    this.synced = false
    this.lastSeq = 0
    this.nextMsgId = 1
    this.pending = [] // plaintext updates not yet sent
    this.inflight = new Map() // msgId -> plaintext update, sent but not acked
    this.recvChain = Promise.resolve()
    this.sendChain = Promise.resolve()
    this.stats = { localUpdates: [], sentEnvelopes: [], recvEnvelopes: 0, acks: 0, decryptFailures: 0, replays: [] }
    this.watchers = []
    this.doc.on('update', (update, origin) => {
      if (origin !== REMOTE) {
        this.stats.localUpdates.push(update.byteLength)
        this.pending.push(update)
        this.flush()
      }
    })
    this.text.observe(() => this.checkWatchers())
  }

  async seal(update) {
    if (this.plain) return update
    const iv = crypto.getRandomValues(new Uint8Array(12))
    const ct = new Uint8Array(await crypto.subtle.encrypt({ name: 'AES-GCM', iv, additionalData: this.aad }, await this.keyReady, update))
    const env = new Uint8Array(12 + ct.byteLength)
    env.set(iv, 0)
    env.set(ct, 12)
    return env
  }

  async open(env) {
    if (this.plain) return env
    const pt = await crypto.subtle.decrypt({ name: 'AES-GCM', iv: env.subarray(0, 12), additionalData: this.aad }, await this.keyReady, env.subarray(12))
    return new Uint8Array(pt)
  }

  // Send everything pending as one merged update, once the socket has caught up.
  flush() {
    this.sendChain = this.sendChain.then(async () => {
      if (!this.ws || this.ws.readyState !== WebSocket.OPEN || !this.synced || this.pending.length === 0) return
      const update = this.pending.length === 1 ? this.pending[0] : Y.mergeUpdates(this.pending)
      this.pending = []
      const id = this.nextMsgId++
      this.inflight.set(id, update)
      const env = await this.seal(update)
      this.stats.sentEnvelopes.push({ plain: update.byteLength, env: env.byteLength })
      if (this.ws && this.ws.readyState === WebSocket.OPEN) this.ws.send(frame(PUSH, u32(id), env))
    })
    return this.sendChain
  }

  connect() {
    return new Promise((resolve, reject) => {
      const url = `${location.origin.replace(/^http/, 'ws')}/room/${encodeURIComponent(this.room)}`
      const ws = new WebSocket(url)
      ws.binaryType = 'arraybuffer'
      this.ws = ws
      this.synced = false
      ws.onopen = () => ws.send(frame(HELLO, u64(this.lastSeq)))
      ws.onerror = (e) => reject(e)
      ws.onclose = () => {
        if (this.ws === ws) this.goneOffline()
      }
      ws.onmessage = (ev) => {
        const b = new Uint8Array(ev.data)
        const dv = new DataView(ev.data)
        if (b[0] === UPDATE) {
          const seq = Number(dv.getBigUint64(1, true))
          const env = b.slice(9)
          this.stats.recvEnvelopes++
          if (!this.synced && this.batchReplay) {
            // Catch-up: collect the replay and apply it once at SYNCED.
            this.replayBuf.push(env)
            return
          }
          this.recvChain = this.recvChain.then(async () => {
            try {
              Y.applyUpdate(this.doc, await this.open(env), REMOTE)
            } catch (err) {
              this.stats.decryptFailures++
            }
            this.lastSeq = Math.max(this.lastSeq, seq)
          })
        } else if (b[0] === ACK) {
          const id = dv.getUint32(1, true)
          const seq = Number(dv.getBigUint64(5, true))
          this.inflight.delete(id)
          this.stats.acks++
          this.recvChain = this.recvChain.then(() => { this.lastSeq = Math.max(this.lastSeq, seq) })
        } else if (b[0] === SYNCED) {
          const head = Number(dv.getBigUint64(1, true))
          const buf = this.replayBuf
          this.replayBuf = []
          this.recvChain = this.recvChain.then(async () => {
            if (buf.length > 0) {
              const t = performance.now()
              const plain = await Promise.all(buf.map((e) => this.open(e).catch(() => { this.stats.decryptFailures++; return null })))
              const ok = plain.filter(Boolean)
              Y.applyUpdate(this.doc, ok.length === 1 ? ok[0] : Y.mergeUpdates(ok), REMOTE)
              this.stats.replays.push({ updates: buf.length, ms: performance.now() - t })
            }
            this.lastSeq = Math.max(this.lastSeq, head)
            this.synced = true
            this.flush()
            resolve()
          })
        }
      }
    })
  }

  goneOffline() {
    // Anything sent but not acknowledged may or may not be stored; resend it.
    // Yjs ignores updates it already has, so a duplicate costs bytes, not correctness.
    for (const u of this.inflight.values()) this.pending.push(u)
    this.inflight.clear()
    this.replayBuf = [] // an unfinished replay is asked for again on the next HELLO
    this.synced = false
    this.ws = null
  }

  disconnect() {
    const ws = this.ws
    if (!ws) return
    this.goneOffline()
    ws.close(1000, 'offline')
  }

  insert(pos, str) {
    const at = pos < 0 ? this.view.state.doc.length : Math.min(pos, this.view.state.doc.length)
    this.view.dispatch({ changes: { from: at, insert: str } })
  }

  deleteRange(from, to) {
    const len = this.view.state.doc.length
    this.view.dispatch({ changes: { from: Math.min(from, len), to: Math.min(to, len) } })
  }

  watch(marker) {
    return new Promise((resolve) => {
      this.watchers.push({ marker, resolve })
      this.checkWatchers()
    })
  }

  checkWatchers() {
    if (this.watchers.length === 0) return
    const s = this.text.toString()
    const t = now()
    this.watchers = this.watchers.filter((w) => {
      if (s.includes(w.marker)) { w.resolve(t); return false }
      return true
    })
  }

  async idle() {
    await this.sendChain
    await this.recvChain
    return this.inflight.size === 0 && this.pending.length === 0
  }

  snapshot() {
    return {
      text: this.text.toString(),
      cm: this.view.state.doc.toString(),
      stateVector: Array.from(Y.encodeStateVector(this.doc)),
      lastSeq: this.lastSeq,
      pending: this.pending.length,
      inflight: this.inflight.size,
      stats: this.stats,
    }
  }
}

window.spike = {
  Y,
  session: null,
  init(opts) {
    this.session = new Session({ ...opts, parent: document.getElementById('editor') })
    return this.session.connect()
  },
  now,
}

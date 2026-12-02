// Dedicated worker. mode=naive opens the sahpool directly (shows the one-tab lock).
// mode=leader: Web Locks leader election; the leader owns SQLite, followers forward
// requests over a BroadcastChannel and resend them when a new leader announces.
import init, * as db from './pkg/p0_s1_opfs.js';

const mode = new URL(self.location.href).searchParams.get('mode') || 'leader';
const LOCK = 'robsidian-db-leader';
const me = crypto.randomUUID();
const bc = new BroadcastChannel('robsidian-db');
let leader = false;
const pending = new Map(); // rid -> { method, args, reply }
const seen = new Set(); // leader-side dedup of (from, rid)
let rid = 0;

const post = (m) => self.postMessage(m);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

let loop = null;
async function runLocal(method, args) {
  switch (method) {
    case 'writeLoop': { // insert batches of args[0] rows until killed; reports progress
      const [batch, words] = args;
      loop = { committed: 0 };
      (async () => {
        for (;;) {
          db.insert(batch, batch, words);
          loop.committed += 1;
          post({ type: 'event', kind: 'committed', batches: loop.committed });
          await sleep(0);
        }
      })();
      return 'started';
    }
    case 'close':
      db.close();
      return 'closed';
    default:
      return db[method](...args);
  }
}

function reply(id, p) {
  Promise.resolve()
    .then(p)
    .then((value) => post({ type: 'reply', id, ok: true, value }))
    .catch((e) => post({ type: 'reply', id, ok: false, error: String(e?.message ?? e) }));
}

async function openWithRetry(maxAttempts = 100) {
  const t0 = performance.now();
  await init();
  const initMs = performance.now() - t0;
  let attempts = 0;
  for (;;) {
    attempts++;
    try {
      const [installMs, openMs] = await db.open();
      return { initMs, installMs, openMs, attempts, totalMs: performance.now() - t0 };
    } catch (e) {
      // The previous leader's handles can outlive its lock by a moment.
      if (attempts >= maxAttempts) throw e;
      await sleep(50);
    }
  }
}

if (mode === 'naive') {
  (async () => {
    try {
      const t = await openWithRetry(1);
      leader = true;
      post({ type: 'role', role: 'leader', ...t });
    } catch (e) {
      post({ type: 'role', role: 'error', error: String(e?.message ?? e) });
    }
  })();
} else {
  const becomeLeader = async () => {
    const tLock = performance.now();
    const t = await openWithRetry();
    leader = true;
    post({ type: 'role', role: 'leader', lockAt: tLock, ...t });
    bc.postMessage({ type: 'leader', id: me });
    // Requests this tab forwarded while it was a follower now run here.
    for (const [r, p] of pending) {
      pending.delete(r);
      reply(p.id, () => runLocal(p.method, p.args));
    }
    await new Promise(() => {}); // hold the lock for the worker's lifetime
  };
  navigator.locks.request(LOCK, { ifAvailable: true }, async (lock) => {
    if (lock) return becomeLeader();
    post({ type: 'role', role: 'follower' });
    navigator.locks.request(LOCK, becomeLeader); // queue for takeover
  });

  bc.onmessage = ({ data }) => {
    if (data.type === 'req' && leader) {
      const key = `${data.from}:${data.rid}`;
      if (seen.has(key)) return;
      seen.add(key);
      Promise.resolve()
        .then(() => runLocal(data.method, data.args))
        .then((value) => bc.postMessage({ type: 'res', to: data.from, rid: data.rid, ok: true, value }))
        .catch((e) => bc.postMessage({ type: 'res', to: data.from, rid: data.rid, ok: false, error: String(e?.message ?? e) }));
    } else if (data.type === 'res' && data.to === me) {
      const p = pending.get(data.rid);
      if (!p) return;
      pending.delete(data.rid);
      post({ type: 'reply', id: p.id, ok: data.ok, value: data.value, error: data.error });
    } else if (data.type === 'leader' && !leader) {
      post({ type: 'event', kind: 'new-leader', at: performance.now() });
      for (const [r, p] of pending) bc.postMessage({ type: 'req', from: me, rid: r, method: p.method, args: p.args });
    }
  };
}

self.onmessage = ({ data: { id, method, args } }) => {
  if (method === 'role') return reply(id, () => (leader ? 'leader' : 'follower'));
  if (leader || mode === 'naive') return reply(id, () => runLocal(method, args));
  const r = ++rid;
  pending.set(r, { id, method, args });
  bc.postMessage({ type: 'req', from: me, rid: r, method, args });
};

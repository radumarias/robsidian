/**
 * The worker's side of the glue: loads the Wasm core, feeds it the UI's messages, and runs the
 * relay between tabs (docs/design/worker-protocol.md, "The follower relay" and "Leader change";
 * docs/design/core-api.md, "Several tabs on the web" and "Epochs"). Kept apart from `worker.ts`
 * so a test can drive it with fake locks, channels and cores.
 *
 * - A **home** core answers the requests that need no vault (`local`), and every request while
 *   no vault is open.
 * - When the UI opens vault V, the relay asks for the Web Lock `robsidian-vault-<V>` if it is
 *   free. With it, this worker **leads** V: it makes a core for V, opens the tab channel
 *   `robsidian-v<PROTOCOL_VERSION>-vault-<V>` and the control channel `robsidian-control-<V>`,
 *   and announces itself. Without it, the worker **follows** V: it says `hello` on the tab
 *   channel, forwards its UI's requests to the leader, and queues for the lock.
 * - When the leader goes, the lock passes to the next tab in the queue, which leads with a new
 *   core and a new epoch. Every tab's relay then applies the Epochs rule to its UI's pending
 *   requests, and holds the UI's vault requests until the UI has opened the vault again.
 * - A worker can lead a vault its UI no longer shows, while other tabs use it. The vault closes
 *   when its last client leaves, and the lock goes with it.
 */
import {
  PROTOCOL_VERSION,
  REQUESTS,
  type ClientMessage,
  type ControlMessage,
  type CoreError,
  type Epoch,
  type RequestClass,
  type RequestId,
  type ServerMessage,
  type TabMessage,
} from "./protocol.gen.ts";
import { vaultLockName, type LockManagerLike, type VaultHost } from "./vaultHost.ts";

/** The `CoreWorker` class `wasm-bindgen` generates, as far as the relay uses it. */
export interface WasmCore {
  receive(client: string, message: unknown): void;
  client_gone(client: string): void;
  epoch(): string;
  core_version(): string;
  free(): void;
}

export type Post = (to: string, message: ServerMessage, transfer: Transferable[]) => void;

/** Makes one core: `post` delivers what it says, `host` is its registry and lock object. */
export type MakeCore = (post: Post, host: VaultHost) => WasmCore;

/** The part of a `BroadcastChannel` the relay uses. */
export interface ChannelLike {
  postMessage(message: unknown): void;
  addEventListener(type: "message", listener: (event: MessageEvent<unknown>) => void): void;
  close(): void;
}

export interface HostOptions {
  /** This worker's `ClientId`. */
  clientId: string;
  /** Delivers a message to the UI (`self.postMessage`). */
  toUi: (message: ServerMessage, transfer: Transferable[]) => void;
  /** Loads the module once; resolves with the function that makes a core. */
  load: () => Promise<MakeCore>;
  /** The registry and the vault locks (vaultHost.ts). */
  vaultHost: VaultHost;
  /** `navigator.locks`. */
  locks: LockManagerLike;
  /** `new BroadcastChannel(name)`. */
  channel: (name: string) => ChannelLike;
  /** Wall-clock milliseconds, for the takeover timings. */
  now?: () => number;
}

/** One leader change as this worker saw it, for the end-to-end test (`e2e/two-tabs.mjs`). */
export interface Takeover {
  vaultId: string;
  /** `leader`: this worker got the lock. `follower`: another tab announced a new epoch. */
  role: "leader" | "follower";
  epoch: Epoch;
  /** When the lock was granted, or the announcement arrived. */
  at: number;
  /** When the UI's `openVault` of the new epoch went to the new core. */
  openSentAt: number | null;
  /** How long that `openVault` took. */
  openMs: number | null;
  /** When the UI got its first reply to another request of the new epoch. */
  servedAt: number | null;
}

export interface RelayStats {
  /** This worker's role for each vault it leads or follows now. */
  roles: Record<string, "leader" | "follower">;
  /** For each vault this worker leads: the clients attached or attaching, this tab's included. */
  clients: Record<string, number>;
  takeovers: Takeover[];
}

export interface Host {
  /** One message from the UI. Messages that arrive while the module loads are kept in order. */
  onMessage(message: unknown): void;
  /** The worker is going away: tell the cores, close the channels, let the locks go. */
  close(): void;
  readonly stats: RelayStats;
}

export function randomClientId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

export const tabChannelName = (vaultId: string): string => `robsidian-v${PROTOCOL_VERSION}-vault-${vaultId}`;
export const controlChannelName = (vaultId: string): string => `robsidian-control-${vaultId}`;
export const clientLockName = (clientId: string): string => `robsidian-client-${clientId}`;

type RequestMessage = Extract<ClientMessage, { type: "request" }>;

/** A UI request sent towards the vault's core and not answered yet. */
interface Sent {
  message: RequestMessage;
  type: string;
  cls: RequestClass;
}

/** This worker leads a vault. */
interface Leading {
  kind: "lead";
  vaultId: string;
  core: WasmCore;
  epoch: Epoch;
  coreVersion: string;
  tab: ChannelLike;
  control: ChannelLike;
  /** Releases the vault's Web Lock. */
  release: () => void;
  /** The core has the vault's storage open (it asked for the lock through its host). */
  coreOpen: boolean;
  /** Clients attached or attaching, as the relay sees them: `opening` until the reply. */
  clients: Map<string, "opening" | "open">;
  /** `openVault` requests of followers in flight, by `client/id`. */
  opens: Set<string>;
  /** The last client left: the core is closing the vault, so new forwards are dropped. */
  closing: boolean;
  ended: boolean;
  /** The tab channel is closed: nothing more is delivered. */
  quiet: boolean;
  /** The wait on each follower's client lock. */
  watching: Map<string, AbortController>;
}

/** This worker follows a vault another tab leads. */
interface Following {
  kind: "follow";
  vaultId: string;
  tab: ChannelLike;
  control: ChannelLike;
  leader: { epoch: Epoch; coreVersion: string } | null;
  /** UI messages that wait for the first `leader`. */
  queue: ClientMessage[];
  /** Ends the wait for the vault's lock. */
  abort: AbortController;
  stopped: boolean;
}

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null;

function error(kind: CoreError["kind"], code: CoreError["code"], message: string, retryable: boolean): CoreError {
  return { kind, code, message, retryable, fileId: null, path: null, detail: null } as CoreError;
}

const leaderChanged = (): CoreError =>
  error("interrupted", "leaderChanged", "the tab that ran the vault went away; the request may or may not have happened", true);
const vaultClosed = (): CoreError => error("closed", "vaultClosed", "the vault is closed", false);

/**
 * Whether a failed `openVault` leaves the UI attached: `leaderChanged` (it opens again) and
 * `vaultMismatch` (it asked for another vault while this one is open).
 */
const keepsAttached = (m: ServerMessage): boolean =>
  m.type === "reply" && m.outcome.status === "err" && (m.outcome.error.code === "leaderChanged" || m.outcome.error.code === "vaultMismatch");

export function createHost(options: HostOptions): Host {
  const { clientId, toUi, vaultHost, locks, channel } = options;
  const now = options.now ?? (() => Date.now());
  const stats: RelayStats = { roles: {}, clients: {}, takeovers: [] };
  const count = (lead: Leading) => {
    if (!lead.ended) stats.clients[lead.vaultId] = lead.clients.size;
  };

  let make: MakeCore | null = null;
  let home: WasmCore | null = null;
  let failed = false;
  let closed = false;
  /** UI messages in order; handled one at a time, since opening a vault waits for a lock. */
  const inbox: unknown[] = [];
  let draining = false;

  const leading = new Map<string, Leading>();
  let following: Following | null = null;

  /** What the UI is attached to: the vault it opened, and the core or leader that serves it. */
  const ui = {
    attached: null as string | null,
    via: null as Leading | Following | null,
    /** Requests sent towards the vault and not answered, by id. */
    pending: new Map<RequestId, Sent>(),
    /** After a leader change: vault requests held until the UI has opened the vault again. */
    hold: null as ClientMessage[] | null,
    /** The `openVault` whose reply ends the hold. */
    holdOpen: null as RequestId | null,
  };

  /** This worker's client lock, held for its lifetime; a leader waits on it to see it die. */
  const clientLocked = new Promise<void>((granted) => {
    locks
      .request(clientLockName(clientId), {}, () => {
        granted();
        return new Promise<void>(() => {});
      })
      .catch(() => granted());
  });

  const takeover = (vaultId: string): Takeover | undefined => {
    for (let i = stats.takeovers.length - 1; i >= 0; i--) if (stats.takeovers[i]!.vaultId === vaultId) return stats.takeovers[i];
    return undefined;
  };

  // The UI side.

  const reply = (id: RequestId, e: CoreError) => toUi({ type: "reply", id, outcome: { status: "err", error: e } }, []);

  /** A message for the UI from the core or leader that serves its vault. */
  function fromVault(message: ServerMessage, transfer: Transferable[]): void {
    let opened: { ok: boolean } | null = null;
    let closedVault = false;
    if (message.type === "reply") {
      const sent = ui.pending.get(message.id);
      if (sent) {
        ui.pending.delete(message.id);
        const t = ui.attached !== null ? takeover(ui.attached) : undefined;
        if (sent.type === "openVault") {
          opened = { ok: message.outcome.status === "ok" };
          if (t && t.openSentAt !== null && t.openMs === null) t.openMs = now() - t.openSentAt;
        } else if (sent.type === "closeVault") {
          closedVault = true;
        } else if (t && t.openMs !== null && t.servedAt === null) {
          t.servedAt = now();
        }
      }
    }
    toUi(message, transfer);
    if (opened && message.type === "reply") {
      if (ui.holdOpen === message.id) {
        if (opened.ok) releaseHold();
        else failHold();
      }
      if (!opened.ok && !keepsAttached(message)) detach();
    }
    if (closedVault) detach();
  }

  function releaseHold(): void {
    const held = ui.hold ?? [];
    ui.hold = null;
    ui.holdOpen = null;
    for (const m of held) toVault(m);
  }

  /** The vault did not open again: what was held gets an answer, not a send. */
  function failHold(): void {
    const held = ui.hold ?? [];
    ui.hold = null;
    ui.holdOpen = null;
    for (const m of held) {
      if (m.type !== "request") continue;
      ui.pending.delete(m.id);
      reply(m.id, vaultClosed());
    }
  }

  /** The UI left the vault (closed it, or the open failed). */
  function detach(): void {
    const via = ui.via;
    const vaultId = ui.attached;
    ui.attached = null;
    ui.via = null;
    ui.hold = null;
    ui.holdOpen = null;
    for (const [id] of ui.pending) {
      ui.pending.delete(id);
      reply(id, vaultClosed());
    }
    if (via?.kind === "follow") stopFollowing(via, true);
    if (vaultId !== null && !leading.has(vaultId)) delete stats.roles[vaultId];
  }

  /** Sends one UI message to the core or leader that serves the UI's vault. */
  function toVault(m: ClientMessage): void {
    const via = ui.via;
    if (!via) {
      home?.receive(clientId, m);
      return;
    }
    if (via.kind === "lead") {
      if (m.type === "request") {
        if (m.request.type === "openVault") {
          via.clients.set(clientId, "opening");
          count(via);
          const t = takeover(via.vaultId);
          if (t && t.openSentAt === null) t.openSentAt = now();
        } else if (m.request.type === "closeVault") {
          dropClient(via, clientId);
        }
      }
      via.core.receive(clientId, m);
      return;
    }
    if (via.leader === null) {
      via.queue.push(m);
      return;
    }
    if (m.type === "request" && m.request.type === "openVault") {
      const t = takeover(via.vaultId);
      if (t && t.openSentAt === null) t.openSentAt = now();
    }
    via.tab.postMessage({ type: "forward", client: clientId, message: m } satisfies TabMessage);
  }

  const readyFrom = (leader: { epoch: Epoch; coreVersion: string }): ServerMessage => ({
    type: "ready",
    protocolVersion: PROTOCOL_VERSION,
    coreVersion: leader.coreVersion,
    epoch: leader.epoch,
    role: "follower",
  });

  /** A follower answers its UI's `hello` itself, from the last `leader`. */
  function helloForFollower(f: Following, m: Extract<ClientMessage, { type: "hello" }>): void {
    if (m.protocolVersion !== PROTOCOL_VERSION) {
      toUi({ type: "reloadRequired", protocolVersion: Math.max(m.protocolVersion, PROTOCOL_VERSION) }, []);
      return;
    }
    if (f.leader) toUi(readyFrom(f.leader), []);
    else f.queue.push(m);
  }

  async function onUi(raw: unknown): Promise<void> {
    if (!home) return;
    if (!isObject(raw) || typeof raw["type"] !== "string") {
      home.receive(clientId, raw);
      return;
    }
    const m = raw as unknown as ClientMessage;
    if (m.type === "hello") {
      const via = ui.via;
      if (!via) home.receive(clientId, m);
      else if (via.kind === "lead") via.core.receive(clientId, m);
      else helloForFollower(via, m);
      return;
    }
    if (m.type === "cancel") {
      if (!ui.pending.has(m.id)) home.receive(clientId, m);
      else if (ui.hold) ui.hold.push(m);
      else toVault(m);
      return;
    }
    if (m.type !== "request" || !isObject(m.request)) {
      home.receive(clientId, m);
      return;
    }
    const type = String(m.request.type);
    const spec = (REQUESTS as Record<string, { class: RequestClass } | undefined>)[type];
    // Unknown types and `local` requests: the home core answers them.
    if (!spec || spec.class === "local") {
      home.receive(clientId, m);
      return;
    }
    if (type === "openVault") {
      const target = (m.request as { spec?: { type?: string; vaultId?: string } }).spec;
      if (ui.attached === null) {
        // The in-memory vault is served by the home core; it has no lock and no other tab.
        if (target?.type !== "browser" || typeof target.vaultId !== "string") {
          home.receive(clientId, m);
          return;
        }
        await attach(target.vaultId);
      }
      ui.pending.set(m.id, { message: m, type, cls: spec.class });
      if (ui.hold !== null) ui.holdOpen = m.id;
      toVault(m);
      return;
    }
    if (ui.attached === null) {
      // No vault, or the in-memory one: the home core answers.
      home.receive(clientId, m);
      return;
    }
    ui.pending.set(m.id, { message: m, type, cls: spec.class });
    if (ui.hold !== null) {
      if (type === "closeVault") {
        releaseHold();
        toVault(m);
      } else {
        ui.hold.push(m);
      }
      return;
    }
    toVault(m);
  }

  async function drain(): Promise<void> {
    if (draining || !home) return;
    draining = true;
    try {
      while (inbox.length) {
        try {
          await onUi(inbox.shift());
        } catch (e) {
          console.error("robsidian relay: a UI message failed", e);
        }
      }
    } finally {
      draining = false;
    }
  }

  // Leading.

  /** Asks for the vault's lock only if it is free. Resolves with its release, or null. */
  function lockIfFree(vaultId: string): Promise<(() => void) | null> {
    return new Promise((resolve) => {
      locks
        .request(vaultLockName(vaultId), { ifAvailable: true }, (lock) => {
          if (!lock) {
            resolve(null);
            return undefined;
          }
          return new Promise<void>((release) => resolve(release));
        })
        .catch(() => resolve(null));
    });
  }

  async function attach(vaultId: string): Promise<void> {
    ui.attached = vaultId;
    const lead = leading.get(vaultId);
    if (lead && !lead.closing && !lead.ended) {
      ui.via = lead;
      return;
    }
    const release = lead ? null : await lockIfFree(vaultId);
    if (release) {
      ui.via = startLeading(vaultId, release);
      return;
    }
    ui.via = await startFollowing(vaultId);
  }

  function startLeading(vaultId: string, release: () => void): Leading {
    if (!make) throw new Error("the core is not loaded");
    const lead = {
      kind: "lead",
      vaultId,
      release,
      coreOpen: false,
      clients: new Map(),
      opens: new Set(),
      closing: false,
      ended: false,
      quiet: false,
      watching: new Map(),
    } as unknown as Leading;
    const post: Post = (to, message, transfer) => {
      if (to === clientId) {
        if (ui.via === lead) fromVault(message, transfer);
        return;
      }
      if (message.type === "reply") {
        const key = `${to}/${message.id}`;
        if (lead.opens.delete(key)) {
          if (message.outcome.status === "ok") {
            if (lead.clients.get(to) === "opening") lead.clients.set(to, "open");
          } else {
            dropClient(lead, to);
          }
        }
      }
      if (!lead.quiet) lead.tab.postMessage({ type: "deliver", to, message } satisfies TabMessage);
    };
    // The core's host: the registry as usual; for this vault, the lock the relay already holds.
    const host: VaultHost = {
      registryList: () => vaultHost.registryList(),
      registryPut: (row) => vaultHost.registryPut(row),
      registryRemove: (id) => vaultHost.registryRemove(id),
      lockVault: (id, waitMs) => {
        if (id !== vaultId) return vaultHost.lockVault(id, waitMs);
        if (lead.ended || lead.coreOpen) return Promise.resolve(false);
        lead.coreOpen = true;
        return Promise.resolve(true);
      },
      unlockVault: (id) => {
        if (id !== vaultId) return vaultHost.unlockVault(id);
        lead.coreOpen = false;
        endLeading(lead);
      },
    };
    lead.core = make(post, host);
    lead.epoch = lead.core.epoch();
    lead.coreVersion = lead.core.core_version();
    lead.tab = channel(tabChannelName(vaultId));
    lead.control = channel(controlChannelName(vaultId));
    lead.tab.addEventListener("message", (e) => onLeaderTab(lead, e.data));
    lead.control.addEventListener("message", (e) => onLeaderControl(lead, e.data));
    leading.set(vaultId, lead);
    stats.roles[vaultId] = "leader";
    announce(lead);
    return lead;
  }

  function announce(lead: Leading): void {
    lead.tab.postMessage({ type: "leader", epoch: lead.epoch, protocolVersion: PROTOCOL_VERSION, coreVersion: lead.coreVersion } satisfies TabMessage);
    lead.control.postMessage({ type: "leader", protocolVersion: PROTOCOL_VERSION, epoch: lead.epoch } satisfies ControlMessage);
  }

  /** The core closed the vault (its last client left, or the open failed): let the lock go. */
  function endLeading(lead: Leading): void {
    if (lead.ended) return;
    lead.ended = true;
    if (leading.get(lead.vaultId) === lead) leading.delete(lead.vaultId);
    delete stats.clients[lead.vaultId];
    if (ui.via !== lead && !(following && following.vaultId === lead.vaultId)) delete stats.roles[lead.vaultId];
    for (const abort of lead.watching.values()) abort.abort();
    lead.watching.clear();
    // The core posts the reply that closed the vault after it let go: deliver it, and only
    // then let the lock go, so the next leader starts after the followers have their replies.
    setTimeout(() => {
      lead.quiet = true;
      lead.tab.close();
      lead.control.close();
      lead.release();
      lead.core.free();
    }, 0);
  }

  function dropClient(lead: Leading, client: string): void {
    if (!lead.clients.delete(client)) return;
    count(lead);
    if (lead.clients.size === 0) lead.closing = true;
  }

  function clientGone(lead: Leading, client: string): void {
    lead.watching.get(client)?.abort();
    lead.watching.delete(client);
    dropClient(lead, client);
    lead.core.client_gone(client);
  }

  /** Waits on a follower's client lock: when it is granted, that tab is gone. */
  function watch(lead: Leading, client: string): void {
    if (client === clientId || lead.watching.has(client)) return;
    const abort = new AbortController();
    lead.watching.set(client, abort);
    locks
      .request(clientLockName(client), { signal: abort.signal }, () => {
        if (!lead.ended && lead.watching.get(client) === abort) clientGone(lead, client);
        return undefined;
      })
      .catch(() => {});
  }

  function onLeaderTab(lead: Leading, data: unknown): void {
    if (lead.ended || !isObject(data)) return;
    const m = data as unknown as TabMessage;
    switch (m.type) {
      case "hello":
        if (m.protocolVersion !== PROTOCOL_VERSION) return;
        watch(lead, m.client);
        // To all; a follower that knows this epoch ignores it.
        lead.tab.postMessage({ type: "leader", epoch: lead.epoch, protocolVersion: PROTOCOL_VERSION, coreVersion: lead.coreVersion } satisfies TabMessage);
        return;
      case "forward": {
        if (lead.closing || m.client === clientId) return;
        watch(lead, m.client);
        const inner = m.message;
        if (inner.type === "request") {
          if (inner.request.type === "openVault") {
            if (!lead.clients.has(m.client)) lead.clients.set(m.client, "opening");
            count(lead);
            lead.opens.add(`${m.client}/${inner.id}`);
          } else if (inner.request.type === "closeVault") {
            dropClient(lead, m.client);
          }
        }
        lead.core.receive(m.client, inner);
        return;
      }
      case "bye":
        if (m.client !== clientId) clientGone(lead, m.client);
        return;
      default:
        return;
    }
  }

  function onLeaderControl(lead: Leading, data: unknown): void {
    if (lead.ended || !isObject(data)) return;
    const m = data as unknown as ControlMessage;
    if (m.type !== "newer" || typeof m.protocolVersion !== "number") return;
    // A newer tab waits for this one: its UI reloads, which lets the lock go.
    if (m.protocolVersion > PROTOCOL_VERSION) toUi({ type: "reloadRequired", protocolVersion: m.protocolVersion }, []);
    // An older tab learns that it is the older one.
    else if (m.protocolVersion < PROTOCOL_VERSION) lead.control.postMessage({ type: "leader", protocolVersion: PROTOCOL_VERSION, epoch: lead.epoch } satisfies ControlMessage);
  }

  // Following.

  async function startFollowing(vaultId: string): Promise<Following> {
    await clientLocked;
    const f: Following = {
      kind: "follow",
      vaultId,
      tab: channel(tabChannelName(vaultId)),
      control: channel(controlChannelName(vaultId)),
      leader: null,
      queue: [],
      abort: new AbortController(),
      stopped: false,
    };
    following = f;
    stats.roles[vaultId] = "follower";
    f.tab.addEventListener("message", (e) => onFollowerTab(f, e.data));
    f.control.addEventListener("message", (e) => onFollowerControl(f, e.data));
    f.tab.postMessage({ type: "hello", client: clientId, protocolVersion: PROTOCOL_VERSION } satisfies TabMessage);
    // Says its version on the control channel: an older leader reloads, a newer one answers.
    f.control.postMessage({ type: "newer", protocolVersion: PROTOCOL_VERSION } satisfies ControlMessage);
    // Queues for the lock: when the leader goes, this tab may be next.
    locks
      .request(vaultLockName(vaultId), { signal: f.abort.signal }, () => new Promise<void>((release) => becomeLeader(f, release)))
      .catch(() => {});
    return f;
  }

  function stopFollowing(f: Following, bye: boolean): void {
    if (f.stopped) return;
    f.stopped = true;
    if (bye && f.leader) f.tab.postMessage({ type: "bye", client: clientId } satisfies TabMessage);
    f.abort.abort();
    f.tab.close();
    f.control.close();
    if (following === f) following = null;
  }

  /** The vault's lock was granted to this follower: the leader is gone. */
  function becomeLeader(f: Following, release: () => void): void {
    if (f.stopped || following !== f || closed) {
      release();
      return;
    }
    const previous = f.leader;
    const waiting = f.queue;
    stopFollowing(f, false);
    const lead = startLeading(f.vaultId, release);
    ui.via = lead;
    if (previous === null) {
      // No leader ever answered (the holder was a reloaded tab's old worker, or a short
      // registry step): what waited goes to this core, as if this tab had led from the start.
      for (const m of waiting) {
        if (m.type === "hello") lead.core.receive(clientId, m);
        else toVault(m);
      }
      return;
    }
    stats.takeovers.push({ vaultId: f.vaultId, role: "leader", epoch: lead.epoch, at: now(), openSentAt: null, openMs: null, servedAt: null });
    newEpoch(lead.epoch);
    // The UI was leaving the vault: nobody needs this core.
    if (ui.via !== lead) endLeading(lead);
  }

  function onFollowerTab(f: Following, data: unknown): void {
    if (f.stopped || !isObject(data)) return;
    const m = data as unknown as TabMessage;
    if (m.type === "leader") {
      if (m.protocolVersion !== PROTOCOL_VERSION) return;
      const known = f.leader;
      f.leader = { epoch: m.epoch, coreVersion: m.coreVersion };
      if (known === null) {
        const waiting = f.queue;
        f.queue = [];
        for (const w of waiting) {
          if (w.type === "hello") helloForFollower(f, w);
          else toVault(w);
        }
      } else if (known.epoch !== m.epoch) {
        // A new leader: it learns of this follower, and the UI hears of the new epoch.
        f.tab.postMessage({ type: "hello", client: clientId, protocolVersion: PROTOCOL_VERSION } satisfies TabMessage);
        stats.takeovers.push({ vaultId: f.vaultId, role: "follower", epoch: m.epoch, at: now(), openSentAt: null, openMs: null, servedAt: null });
        newEpoch(m.epoch);
      }
      return;
    }
    if (m.type === "deliver" && m.to === clientId && ui.via === f) fromVault(m.message, []);
  }

  function onFollowerControl(f: Following, data: unknown): void {
    if (f.stopped || !isObject(data)) return;
    const m = data as unknown as ControlMessage;
    if (m.type !== "leader" || typeof m.protocolVersion !== "number") return;
    if (m.protocolVersion > PROTOCOL_VERSION) toUi({ type: "reloadRequired", protocolVersion: m.protocolVersion }, []);
    else if (m.protocolVersion < PROTOCOL_VERSION) f.control.postMessage({ type: "newer", protocolVersion: PROTOCOL_VERSION } satisfies ControlMessage);
  }

  /**
   * The Epochs rule for this tab's UI (core-api.md, "Epochs"): pending writes and session
   * requests fail with `interrupted`/`leaderChanged`; pending reads are sent again, unchanged;
   * the UI hears `epoch`. Vault requests are held until the UI has opened the vault again, as
   * the new core has no vault open before that.
   */
  function newEpoch(epoch: Epoch): void {
    const held = ui.hold ?? [];
    const heldIds = new Set(held.flatMap((m) => (m.type === "request" ? [m.id] : [])));
    const resend: ClientMessage[] = [];
    let leaving = false;
    for (const [id, sent] of [...ui.pending]) {
      if (heldIds.has(id)) continue;
      if (sent.type === "closeVault") {
        // The core that held this client's attachment is gone: the vault is closed for it.
        ui.pending.delete(id);
        toUi({ type: "reply", id, outcome: { status: "ok", value: { type: "unit" } } }, []);
        leaving = true;
      } else if (sent.cls === "read") {
        resend.push(sent.message);
      } else {
        ui.pending.delete(id);
        reply(id, leaderChanged());
      }
    }
    ui.hold = [...resend, ...held];
    ui.holdOpen = null;
    toUi({ type: "epoch", epoch }, []);
    if (leaving) detach();
  }

  // Loading.

  const loading = options.load().then(
    (factory) => {
      if (closed) return;
      make = factory;
      home = factory((to, message, transfer) => {
        if (to === clientId) toUi(message, transfer);
      }, vaultHost);
      void drain();
    },
    (e: unknown) => {
      failed = true;
      inbox.length = 0;
      toUi({ type: "fatal", message: e instanceof Error ? e.message : String(e) }, []);
    },
  );
  void loading;

  return {
    stats,
    onMessage(message) {
      if (failed || closed) return;
      inbox.push(message);
      void drain();
    },
    close() {
      if (closed) return;
      closed = true;
      if (following) stopFollowing(following, true);
      for (const lead of [...leading.values()]) {
        lead.core.client_gone(clientId);
        endLeading(lead);
      }
      home?.client_gone(clientId);
      home?.free();
      home = null;
    },
  };
}

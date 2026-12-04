import { describe, expect, it } from "vitest";
import { createHost, type ChannelLike, type Host, type MakeCore, type Post, type WasmCore } from "./host.ts";
import { PROTOCOL_VERSION, type ClientMessage, type ServerMessage } from "./protocol.gen.ts";
import type { LockManagerLike, VaultHost } from "./vaultHost.ts";

const tick = async (n = 10) => {
  for (let i = 0; i < n; i++) await new Promise((r) => setTimeout(r, 0));
};

/** Web Locks for several agents (tabs' workers): a lock is granted in request order. */
class Locks {
  private held = new Map<string, { agent: number; release: () => void }>();
  private queues = new Map<string, Array<{ agent: number; grant: () => void; drop: () => void }>>();
  private dead = new Set<number>();
  private next = 1;

  agent(): LockManagerLike & { kill(): void } {
    const id = this.next++;
    return {
      request: <T>(name: string, options: { ifAvailable?: boolean; signal?: AbortSignal }, callback: (lock: unknown) => Promise<T> | T) =>
        new Promise<T>((resolve, reject) => {
          const run = () => {
            let released = false;
            const release = () => {
              if (released) return;
              released = true;
              if (this.held.get(name)?.release === release) this.held.delete(name);
              this.grantNext(name);
            };
            this.held.set(name, { agent: id, release });
            Promise.resolve(callback({ name })).then(
              (v) => {
                release();
                resolve(v);
              },
              (e: unknown) => {
                release();
                reject(e as Error);
              },
            );
          };
          if (!this.held.has(name)) return run();
          if (options.ifAvailable) return void Promise.resolve(callback(null)).then(resolve, reject);
          const waiter = { agent: id, grant: run, drop: () => reject(new DOMException("aborted", "AbortError")) };
          const queue = this.queues.get(name) ?? [];
          queue.push(waiter);
          this.queues.set(name, queue);
          options.signal?.addEventListener("abort", () => {
            const q = this.queues.get(name) ?? [];
            const i = q.indexOf(waiter);
            if (i >= 0) {
              q.splice(i, 1);
              waiter.drop();
            }
          });
        }),
      kill: () => {
        this.dead.add(id);
        for (const [name, q] of this.queues) this.queues.set(name, q.filter((w) => w.agent !== id));
        for (const [, h] of [...this.held]) if (h.agent === id) h.release();
      },
    };
  }

  isHeld(name: string): boolean {
    return this.held.has(name);
  }

  private grantNext(name: string): void {
    const q = this.queues.get(name) ?? [];
    const next = q.shift();
    if (next && !this.dead.has(next.agent)) next.grant();
  }
}

/** BroadcastChannels: a message reaches every other open channel of the same name. */
class Bus {
  private open = new Set<{ name: string; listeners: Array<(e: MessageEvent<unknown>) => void>; owner: number }>();
  channel(owner: number) {
    return (name: string): ChannelLike => {
      const self = { name, listeners: [] as Array<(e: MessageEvent<unknown>) => void>, owner };
      this.open.add(self);
      return {
        postMessage: (message) => {
          const copy = structuredClone(message);
          for (const other of this.open)
            if (other !== self && other.name === name) setTimeout(() => this.open.has(other) && other.listeners.forEach((l) => l({ data: copy } as MessageEvent<unknown>)), 0);
        },
        addEventListener: (_type, listener) => void self.listeners.push(listener),
        close: () => void this.open.delete(self),
      };
    };
  }
  kill(owner: number): void {
    for (const c of [...this.open]) if (c.owner === owner) this.open.delete(c);
  }
}

/** Lets the relay send what it was given (microtasks only: the bus delivers in a later task). */
const flush = async () => {
  for (let i = 0; i < 5; i++) await Promise.resolve();
};

let epochs = 0;

/** A core that serves one vault: it takes the lock through its host on the first open. */
class FakeCore implements WasmCore {
  readonly id = (++epochs).toString(16).padStart(16, "0");
  readonly received: Array<[string, ClientMessage]> = [];
  readonly gone: string[] = [];
  clients = new Set<string>();
  vault: string | null = null;
  freed = false;
  constructor(
    private readonly post: Post,
    private readonly host: VaultHost,
  ) {}
  epoch() {
    return this.id;
  }
  core_version() {
    return "0.0.0";
  }
  free() {
    this.freed = true;
  }
  client_gone(client: string) {
    this.gone.push(client);
    this.leave(client);
  }
  private leave(client: string) {
    if (!this.clients.delete(client) || this.clients.size || !this.vault) return;
    const v = this.vault;
    this.vault = null;
    this.host.unlockVault(v);
  }
  receive(client: string, message: unknown) {
    const m = message as ClientMessage;
    this.received.push([client, m]);
    void this.handle(client, m);
  }
  private async handle(client: string, m: ClientMessage) {
    await Promise.resolve();
    if (m.type === "hello") return this.post(client, { type: "ready", protocolVersion: PROTOCOL_VERSION, coreVersion: "0.0.0", epoch: this.id, role: "leader" }, []);
    if (m.type !== "request") return;
    const ok = (value: unknown) => this.post(client, { type: "reply", id: m.id, outcome: { status: "ok", value } } as ServerMessage, []);
    const r = m.request;
    if (r.type === "openVault" && r.spec.type === "browser") {
      if (!this.vault) {
        if (!(await this.host.lockVault(r.spec.vaultId, 2000))) return this.post(client, { type: "reply", id: m.id, outcome: { status: "err", error: { kind: "busy", code: "vaultInUse", message: "", retryable: true, fileId: null, path: null, detail: null } } } as ServerMessage, []);
        this.vault = r.spec.vaultId;
      }
      this.clients.add(client);
      return ok({ type: "vaultInfo", value: { vaultId: this.vault, epoch: this.id } });
    }
    if (r.type === "closeVault") {
      this.leave(client);
      return ok({ type: "unit" });
    }
    return ok({ type: "text", value: `${this.id}:${r.type}` });
  }
}

const noRegistry: VaultHost = {
  registryList: async () => [],
  registryPut: async () => {},
  registryRemove: async () => {},
  lockVault: async () => false,
  unlockVault: () => {},
};

interface Tab {
  host: Host;
  ui: ServerMessage[];
  cores: FakeCore[];
  send(m: ClientMessage): void;
  kill(): void;
  replies(): Array<Extract<ServerMessage, { type: "reply" }>>;
}

function world() {
  const locks = new Locks();
  const bus = new Bus();
  let n = 0;
  const tab = (load?: () => Promise<MakeCore>): Tab => {
    const owner = ++n;
    const agent = locks.agent();
    const ui: ServerMessage[] = [];
    const cores: FakeCore[] = [];
    const host = createHost({
      clientId: `client-${owner}`,
      toUi: (m) => ui.push(m),
      load:
        load ??
        (async () => (post, h) => {
          const core = new FakeCore(post, h);
          cores.push(core);
          return core;
        }),
      vaultHost: noRegistry,
      locks: agent,
      channel: bus.channel(owner),
    });
    return {
      host,
      ui,
      cores,
      send: (m) => host.onMessage(m),
      kill: () => {
        bus.kill(owner);
        agent.kill();
      },
      replies: () => ui.filter((m): m is Extract<ServerMessage, { type: "reply" }> => m.type === "reply"),
    };
  };
  /** A channel of no tab, to post what another version would. */
  const raw = (name: string) => bus.channel(1000 + ++n)(name);
  return { locks, tab, raw };
}

const open = (id: number, vaultId = "v1"): ClientMessage => ({ type: "request", id, request: { type: "openVault", spec: { type: "browser", vaultId }, options: { readOnly: false, writeDebounceMs: 500 } } });
const read = (id: number): ClientMessage => ({ type: "request", id, request: { type: "vaultInfo" } });
const write = (id: number): ClientMessage => ({ type: "request", id, request: { type: "createFolder", path: "a" } });
const close = (id: number): ClientMessage => ({ type: "request", id, request: { type: "closeVault" } });
const hello: ClientMessage = { type: "hello", protocolVersion: PROTOCOL_VERSION };
const reply = (t: Tab, id: number) => t.replies().find((r) => r.id === id);

describe("worker host", () => {
  it("answers hello and local requests with the home core, before and after the module loads", async () => {
    const w = world();
    const a = w.tab();
    a.send(hello);
    a.send({ type: "request", id: 1, request: { type: "listVaults" } });
    await tick();
    expect(a.cores).toHaveLength(1);
    expect(a.ui[0]).toMatchObject({ type: "ready", role: "leader" });
    expect(reply(a, 1)?.outcome).toMatchObject({ status: "ok" });
  });

  it("posts fatal when the module fails to load", async () => {
    const w = world();
    const a = w.tab(() => Promise.reject(new Error("no wasm")));
    a.send(hello);
    await tick();
    expect(a.ui).toEqual([{ type: "fatal", message: "no wasm" }]);
  });

  it("leads the first tab's vault and forwards a second tab's requests to it", async () => {
    const w = world();
    const a = w.tab();
    const b = w.tab();
    a.send(open(1));
    await tick();
    expect(a.host.stats.roles).toEqual({ v1: "leader" });
    expect(w.locks.isHeld("robsidian-vault-v1")).toBe(true);
    const leader = a.cores[1]!;
    b.send(open(1));
    b.send(read(2));
    b.send(hello);
    await tick();
    expect(b.host.stats.roles).toEqual({ v1: "follower" });
    // Served by the leader's core, under b's own client id.
    expect(reply(b, 1)?.outcome).toMatchObject({ status: "ok", value: { value: { epoch: leader.id } } });
    expect(reply(b, 2)?.outcome).toMatchObject({ status: "ok", value: { value: `${leader.id}:vaultInfo` } });
    expect(leader.received.map(([c]) => c)).toContain("client-2");
    // A follower answers its UI's hello itself, from the leader's announcement.
    expect(b.ui.find((m) => m.type === "ready")).toMatchObject({ role: "follower", epoch: leader.id });
    // b's own core never saw the vault requests.
    expect(b.cores).toHaveLength(1);
  });

  it("hands the vault to the follower when the leader tab goes: writes fail, reads wait for the reopen", async () => {
    const w = world();
    const a = w.tab();
    const b = w.tab();
    a.send(open(1));
    await tick();
    b.send(open(1));
    await tick();
    // Requests in flight when the leader dies: never answered by it.
    b.send(read(2));
    b.send(write(3));
    await flush();
    a.kill();
    await tick();
    expect(b.host.stats.roles).toEqual({ v1: "leader" });
    expect(w.locks.isHeld("robsidian-vault-v1")).toBe(true);
    const next = b.cores[1]!;
    expect(reply(b, 3)?.outcome).toMatchObject({ status: "err", error: { kind: "interrupted", code: "leaderChanged", retryable: true } });
    expect(b.ui.find((m) => m.type === "epoch")).toEqual({ type: "epoch", epoch: next.id });
    // The read waits: the new core has no vault open until the UI opens it again.
    expect(reply(b, 2)).toBeUndefined();
    b.send(hello);
    b.send(read(4));
    b.send(open(5));
    await tick();
    expect(b.ui.filter((m) => m.type === "ready").at(-1)).toMatchObject({ role: "leader", epoch: next.id });
    expect(reply(b, 5)?.outcome).toMatchObject({ status: "ok" });
    expect(reply(b, 2)?.outcome).toMatchObject({ status: "ok", value: { value: `${next.id}:vaultInfo` } });
    expect(reply(b, 4)?.outcome).toMatchObject({ status: "ok" });
    // The open went first, then the read sent again, then the later one.
    expect(next.received.filter(([, m]) => m.type === "request").map(([, m]) => (m as { id: number }).id)).toEqual([5, 2, 4]);
    const t = b.host.stats.takeovers[0]!;
    expect(t).toMatchObject({ vaultId: "v1", role: "leader", epoch: next.id });
    expect(t.openMs).not.toBeNull();
    expect(t.servedAt).not.toBeNull();
  });

  it("tells a third tab of the new leader, which serves it", async () => {
    const w = world();
    const a = w.tab();
    const b = w.tab();
    const c = w.tab();
    a.send(open(1));
    await tick();
    b.send(open(1));
    await tick();
    c.send(open(1));
    await tick();
    c.send(write(2));
    c.send(read(3));
    await flush();
    a.kill();
    await tick();
    const next = b.cores[1]!;
    expect(c.host.stats.roles).toEqual({ v1: "follower" });
    expect(c.ui.find((m) => m.type === "epoch")).toEqual({ type: "epoch", epoch: next.id });
    expect(reply(c, 2)?.outcome).toMatchObject({ status: "err", error: { code: "leaderChanged" } });
    c.send(open(4));
    await tick();
    expect(reply(c, 4)?.outcome).toMatchObject({ status: "ok", value: { value: { epoch: next.id } } });
    expect(reply(c, 3)?.outcome).toMatchObject({ status: "ok", value: { value: `${next.id}:vaultInfo` } });
    expect(c.host.stats.takeovers[0]).toMatchObject({ role: "follower", epoch: next.id });
  });

  it("keeps leading for other tabs after its own UI closes the vault, and lets go after the last", async () => {
    const w = world();
    const a = w.tab();
    const b = w.tab();
    a.send(open(1));
    await tick();
    b.send(open(1));
    await tick();
    a.send(close(2));
    await tick();
    expect(reply(a, 2)?.outcome).toMatchObject({ status: "ok" });
    expect(w.locks.isHeld("robsidian-vault-v1")).toBe(true);
    b.send(read(2));
    await tick();
    expect(reply(b, 2)?.outcome).toMatchObject({ status: "ok" });
    // a's UI is back on its home core.
    a.send({ type: "request", id: 3, request: { type: "vaultInfo" } });
    await tick();
    expect(a.cores[0]!.received.some(([, m]) => m.type === "request" && m.id === 3)).toBe(true);
    b.send(close(3));
    await tick();
    expect(reply(b, 3)?.outcome).toMatchObject({ status: "ok" });
    expect(w.locks.isHeld("robsidian-vault-v1")).toBe(false);
    expect(a.host.stats.roles).toEqual({});
    expect(b.host.stats.roles).toEqual({});
  });

  it("answers a close pending when the leader goes, and does not keep the vault", async () => {
    const w = world();
    const a = w.tab();
    const b = w.tab();
    a.send(open(1));
    await tick();
    b.send(open(1));
    await tick();
    b.send(close(2));
    a.kill();
    await tick();
    expect(reply(b, 2)?.outcome).toMatchObject({ status: "ok" });
    expect(w.locks.isHeld("robsidian-vault-v1")).toBe(false);
    expect(b.host.stats.roles).toEqual({});
  });

  it("drops a follower's client when its tab dies", async () => {
    const w = world();
    const a = w.tab();
    const b = w.tab();
    a.send(open(1));
    await tick();
    b.send(open(1));
    await tick();
    expect(a.host.stats.clients).toEqual({ v1: 2 });
    b.kill();
    await tick();
    expect(a.cores[1]!.gone).toContain("client-2");
    expect(a.host.stats.clients).toEqual({ v1: 1 });
    expect(w.locks.isHeld("robsidian-vault-v1")).toBe(true);
  });

  it("asks the UI to reload when a tab of a newer version waits, and tells an older one", async () => {
    const w = world();
    const a = w.tab();
    a.send(open(1));
    await tick();
    const control = w.raw("robsidian-control-v1");
    const heard: unknown[] = [];
    control.addEventListener("message", (e) => heard.push(e.data));
    // A same-version follower joining says `newer` with its own version: ignored.
    const b = w.tab();
    b.send(open(1));
    await tick();
    expect(a.ui.some((m) => m.type === "reloadRequired")).toBe(false);
    // An older tab says it: the leader announces itself again so the older tab reloads.
    control.postMessage({ type: "newer", protocolVersion: PROTOCOL_VERSION - 1 });
    await tick();
    expect(heard).toContainEqual({ type: "leader", protocolVersion: PROTOCOL_VERSION, epoch: a.cores[1]!.id });
    // A newer one: this leader's UI must reload, which lets the lock go.
    control.postMessage({ type: "newer", protocolVersion: PROTOCOL_VERSION + 1 });
    await tick();
    expect(a.ui).toContainEqual({ type: "reloadRequired", protocolVersion: PROTOCOL_VERSION + 1 });
    // A follower that hears of a newer leader reloads too.
    control.postMessage({ type: "leader", protocolVersion: PROTOCOL_VERSION + 1, epoch: "ffffffffffffffff" });
    await tick();
    expect(b.ui).toContainEqual({ type: "reloadRequired", protocolVersion: PROTOCOL_VERSION + 1 });
  });

  it("serves a tab whose lock holder never answers, once the lock comes", async () => {
    const w = world();
    // A reloaded tab's old worker holds the lock for a moment, and leads nothing.
    const old = w.locks.agent();
    let letGo!: () => void;
    void old.request("robsidian-vault-v1", {}, () => new Promise<void>((r) => (letGo = r)));
    const b = w.tab();
    b.send(hello);
    await tick();
    b.send(open(1));
    b.send(read(2));
    await tick();
    expect(b.host.stats.roles).toEqual({ v1: "follower" });
    expect(reply(b, 1)).toBeUndefined();
    letGo();
    await tick();
    expect(b.host.stats.roles).toEqual({ v1: "leader" });
    expect(reply(b, 1)?.outcome).toMatchObject({ status: "ok" });
    expect(reply(b, 2)?.outcome).toMatchObject({ status: "ok" });
    // Nothing had been served before, so this is not a new epoch to the UI.
    expect(b.ui.some((m) => m.type === "epoch")).toBe(false);
    expect(b.host.stats.takeovers).toEqual([]);
  });
});

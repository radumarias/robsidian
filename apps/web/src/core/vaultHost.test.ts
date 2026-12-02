import { describe, expect, it } from "vitest";
import { createVaultHost, vaultLockName, type LockManagerLike } from "./vaultHost.ts";

/** A Web Locks stand-in: exclusive locks with a FIFO queue, `ifAvailable` and `signal`. */
function fakeLocks() {
  const held = new Set<string>();
  const queues = new Map<string, Array<() => void>>();
  const locks: LockManagerLike = {
    request(name, options, callback) {
      const run = async () => {
        held.add(name);
        try {
          return await callback({ name });
        } finally {
          held.delete(name);
          queues.get(name)?.shift()?.();
        }
      };
      if (!held.has(name)) return run();
      if (options.ifAvailable) return Promise.resolve(callback(null));
      return new Promise((resolve, reject) => {
        const go = () => void run().then(resolve, reject);
        const queue = queues.get(name) ?? [];
        queues.set(name, queue);
        queue.push(go);
        options.signal?.addEventListener("abort", () => {
          const i = queue.indexOf(go);
          if (i >= 0) queue.splice(i, 1);
          reject(new DOMException("aborted", "AbortError"));
        });
      });
    },
  };
  return { locks, held };
}

describe("the vault host's locks", () => {
  it("holds a vault lock until it is released, and refuses a second holder", async () => {
    const { locks, held } = fakeLocks();
    const tabA = createVaultHost({ idb: {} as IDBFactory, locks });
    const tabB = createVaultHost({ idb: {} as IDBFactory, locks });
    expect(await tabA.lockVault("v1", 0)).toBe(true);
    expect(held.has(vaultLockName("v1"))).toBe(true);
    expect(await tabA.lockVault("v1", 0)).toBe(false);
    expect(await tabB.lockVault("v1", 0)).toBe(false);
    // Waiting gives up after the time it was given.
    expect(await tabB.lockVault("v1", 20)).toBe(false);
    tabA.unlockVault("v1");
    await Promise.resolve();
    expect(held.has(vaultLockName("v1"))).toBe(false);
    expect(await tabB.lockVault("v1", 0)).toBe(true);
  });

  it("gets a lock that is let go while it waits", async () => {
    const { locks } = fakeLocks();
    const old = createVaultHost({ idb: {} as IDBFactory, locks });
    const reloaded = createVaultHost({ idb: {} as IDBFactory, locks });
    expect(await old.lockVault("v1", 0)).toBe(true);
    const waiting = reloaded.lockVault("v1", 1_000);
    setTimeout(() => old.unlockVault("v1"), 10);
    expect(await waiting).toBe(true);
  });
});

/**
 * The worker glue's half of the vault registry and the vault locks (docs/design/storage.md,
 * "The vault registry" and "Opening a vault in a tab"). The core runs the steps; this object
 * does the parts that are browser APIs, and `CoreWorker` calls it (crates/core-wasm/src/host.rs):
 *
 * - the registry: the IndexedDB database `robsidian-registry`, object store `vaults`, keyed by
 *   `vaultId`. Any tab reads it without a lock; changes are made under the short Web Lock
 *   `robsidian-registry`.
 * - the vault lock: the Web Lock `robsidian-vault-<VaultId>`, held from `lockVault` until
 *   `unlockVault` (or until the worker ends, when the browser releases it).
 */

/** One registry row, as the core writes it. */
export interface RegistryRow {
  vaultId: string;
  name: string;
  createdAt: number;
  lastOpenedAt: number | null;
  status: "creating" | "ready" | "deleting";
}

/** What `CoreWorker` calls. */
export interface VaultHost {
  registryList(): Promise<RegistryRow[]>;
  registryPut(row: RegistryRow): Promise<void>;
  registryRemove(vaultId: string): Promise<void>;
  /** `waitMs` 0: only if free now. Otherwise waits up to that long. False when someone else keeps it. */
  lockVault(vaultId: string, waitMs: number): Promise<boolean>;
  unlockVault(vaultId: string): void;
}

/** The parts of `navigator.locks` the host uses, so a test can pass a fake. */
export interface LockManagerLike {
  request<T>(name: string, options: { ifAvailable?: boolean; signal?: AbortSignal }, callback: (lock: unknown) => Promise<T> | T): Promise<T>;
}

export const REGISTRY_DB = "robsidian-registry";
export const REGISTRY_STORE = "vaults";
export const REGISTRY_LOCK = "robsidian-registry";
export const vaultLockName = (vaultId: string): string => `robsidian-vault-${vaultId}`;

function promised<T>(request: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error ?? new Error("IndexedDB request failed"));
  });
}

function openRegistry(idb: IDBFactory): Promise<IDBDatabase> {
  const open = idb.open(REGISTRY_DB, 1);
  open.onupgradeneeded = () => {
    if (!open.result.objectStoreNames.contains(REGISTRY_STORE)) open.result.createObjectStore(REGISTRY_STORE, { keyPath: "vaultId" });
  };
  return promised(open);
}

function done(tx: IDBTransaction): Promise<void> {
  return new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error ?? new Error("IndexedDB transaction failed"));
    tx.onabort = () => reject(tx.error ?? new Error("IndexedDB transaction aborted"));
  });
}

export interface VaultHostOptions {
  idb?: IDBFactory;
  locks?: LockManagerLike;
}

export function createVaultHost({ idb = indexedDB, locks = navigator.locks as unknown as LockManagerLike }: VaultHostOptions = {}): VaultHost {
  let db: Promise<IDBDatabase> | null = null;
  const registry = () => (db ??= openRegistry(idb));
  /** The release function of each vault lock this worker holds. */
  const held = new Map<string, () => void>();

  const write = (change: (store: IDBObjectStore) => void) =>
    locks.request(REGISTRY_LOCK, {}, async () => {
      const tx = (await registry()).transaction(REGISTRY_STORE, "readwrite");
      change(tx.objectStore(REGISTRY_STORE));
      await done(tx);
    });

  return {
    async registryList() {
      const tx = (await registry()).transaction(REGISTRY_STORE, "readonly");
      return (await promised(tx.objectStore(REGISTRY_STORE).getAll())) as RegistryRow[];
    },
    registryPut: (row) => write((store) => void store.put(row)),
    registryRemove: (vaultId) => write((store) => void store.delete(vaultId)),

    lockVault(vaultId, waitMs) {
      const name = vaultLockName(vaultId);
      if (held.has(name)) return Promise.resolve(false);
      return new Promise<boolean>((resolve, reject) => {
        const abort = waitMs > 0 ? new AbortController() : null;
        const timer = abort ? setTimeout(() => abort.abort(), waitMs) : null;
        const options = abort ? { signal: abort.signal } : { ifAvailable: true };
        locks
          .request(name, options, (lock) => {
            if (timer) clearTimeout(timer);
            if (!lock) {
              resolve(false);
              return undefined;
            }
            // Held until `unlockVault` resolves this promise.
            return new Promise<void>((release) => {
              held.set(name, release);
              resolve(true);
            });
          })
          .catch((e: unknown) => {
            if (timer) clearTimeout(timer);
            if (e instanceof DOMException && e.name === "AbortError") resolve(false);
            else reject(e instanceof Error ? e : new Error(String(e)));
          });
      });
    },
    unlockVault(vaultId) {
      const name = vaultLockName(vaultId);
      const release = held.get(name);
      held.delete(name);
      release?.();
    },
  };
}

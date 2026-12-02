// Where the lock record lives: `localStorage`, under `robsidian.lock.<vaultId>`. Not through the
// shell's `KeyValueStorage`, which swallows errors: a read that fails must keep the vault locked
// ("lock data unreadable"), not look like "no lock", and a write must be known to have landed.
import { LockDataError, parseRecord, serializeRecord, type LockRecord } from "./format.ts";

/** Like `localStorage`, and allowed to throw. */
export interface RawStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
  /** Every key in the storage. */
  keys(): string[];
}

/** The record did not land in storage (quota, blocked site data, or it read back different). */
export class LockWriteError extends Error {
  override name = "LockWriteError";
}

const PREFIX = "robsidian.lock.";
export const lockStorageKey = (vaultId: string): string => `${PREFIX}${vaultId}`;

const browserStorage: RawStorage = {
  getItem: (k) => globalThis.localStorage.getItem(k),
  setItem: (k, v) => globalThis.localStorage.setItem(k, v),
  removeItem: (k) => globalThis.localStorage.removeItem(k),
  keys: () => {
    const ls = globalThis.localStorage;
    return Array.from({ length: ls.length }, (_, i) => ls.key(i)).filter((k): k is string => k !== null);
  },
};

export interface LockStore {
  /** The vault's record, `null` when it has none. Throws `LockDataError` when unreadable or damaged. */
  read(vaultId: string): LockRecord | null;
  /** Writes, reads back and compares. Throws `LockWriteError`. */
  write(vaultId: string, record: LockRecord): void;
  /** Best effort, for a deleted vault. */
  remove(vaultId: string): void;
  /** The ids of every vault with a lock record (damaged ones too). Throws when storage cannot be read. */
  ids(): string[];
}

export function createLockStore(storage: () => RawStorage = () => browserStorage): LockStore {
  return {
    read(vaultId) {
      let text: string | null;
      try {
        text = storage().getItem(lockStorageKey(vaultId));
      } catch (e) {
        throw new LockDataError(`the lock data cannot be read: ${e instanceof Error ? e.message : String(e)}`);
      }
      return text === null ? null : parseRecord(text);
    },
    write(vaultId, record) {
      const text = serializeRecord(record);
      const key = lockStorageKey(vaultId);
      try {
        storage().setItem(key, text);
      } catch (e) {
        throw new LockWriteError(`The lock could not be saved in this browser: ${e instanceof Error ? e.message : String(e)}`);
      }
      let back: string | null;
      try {
        back = storage().getItem(key);
      } catch {
        back = null;
      }
      if (back !== text) {
        // Leave no half-written record behind: it would lock the vault as unreadable.
        try {
          storage().removeItem(key);
        } catch {
          /* nothing more to do */
        }
        throw new LockWriteError("The lock could not be saved in this browser: it did not read back the same.");
      }
    },
    ids() {
      return storage()
        .keys()
        .filter((k) => k.startsWith(PREFIX))
        .map((k) => k.slice(PREFIX.length));
    },
    remove(vaultId) {
      try {
        storage().removeItem(lockStorageKey(vaultId));
      } catch {
        /* the vault is gone; a stale record locks nothing */
      }
    },
  };
}

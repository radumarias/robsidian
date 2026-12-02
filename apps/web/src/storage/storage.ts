/** Small key-value storage the shell persists into. Later rows may back it with the core. */
export interface KeyValueStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

/** localStorage behind try/catch: private windows, blocked site data and quota errors never throw. */
export function createBrowserStorage(): KeyValueStorage {
  return {
    getItem(key) {
      try {
        return globalThis.localStorage.getItem(key);
      } catch {
        return null;
      }
    },
    setItem(key, value) {
      try {
        globalThis.localStorage.setItem(key, value);
      } catch {
        /* storage unavailable or full: the shell keeps working unpersisted */
      }
    },
    removeItem(key) {
      try {
        globalThis.localStorage.removeItem(key);
      } catch {
        /* ignore */
      }
    },
  };
}

export function createMemoryStorage(initial: Record<string, string> = {}): KeyValueStorage {
  const map = new Map(Object.entries(initial));
  return {
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => void map.set(key, value),
    removeItem: (key) => void map.delete(key),
  };
}

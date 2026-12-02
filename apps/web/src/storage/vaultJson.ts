import type { KeyValueStorage } from "./storage.ts";

/**
 * One JSON file inside a vault, such as `.obsidian/bookmarks.json`, as text. Until the core
 * serves vault file reads and writes, the implementations here keep the text in memory or in
 * `localStorage`. A later row implements this over the core's `ReadFile` and `WriteFile`
 * requests, and nothing above the interface changes.
 */
export interface VaultJsonFile {
  /** Vault-relative path, such as `.obsidian/bookmarks.json`. */
  readonly path: string;
  /** The file's text, or `null` when it does not exist. */
  read(): string | null;
  write(text: string): void;
}

export function createMemoryJsonFile(path: string, initial: string | null = null): VaultJsonFile {
  let text = initial;
  return {
    path,
    read: () => text,
    write: (t) => {
      text = t;
    },
  };
}

/** Keeps the file's text under `key` in a key-value storage, such as `localStorage`. */
export function createStorageJsonFile(storage: KeyValueStorage, path: string, key: string): VaultJsonFile {
  return {
    path,
    read: () => storage.getItem(key),
    write: (t) => storage.setItem(key, t),
  };
}

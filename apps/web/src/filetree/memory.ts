import type { DeleteMode } from "../core/protocol.gen.ts";
import { applyChange, isWithin, parentOf, type EntryType, type TreeChange, type TreeEntry } from "./model.ts";
import { TreeSourceError, type VaultTreeSource } from "./source.ts";

/** The vault the app shows until the core serves a real one. */
export const SAMPLE_ENTRIES: TreeEntry[] = [
  { path: "Daily", type: "folder" },
  { path: "Projects", type: "folder" },
  { path: "Welcome.md", type: "file" },
  { path: "Daily/2026-12-02.md", type: "file" },
  { path: "Projects/Robsidian.md", type: "file" },
  { path: "Ideas.md", type: "file" },
];

/** An in-memory vault. Names collide case-insensitively, as on most desktop file systems. */
export class MemoryTreeSource implements VaultTreeSource {
  private entries: TreeEntry[];
  private readonly listeners = new Set<(change: TreeChange) => void>();
  /** What `trash` removed, newest last. */
  readonly trashed: TreeEntry[] = [];

  constructor(seed: readonly TreeEntry[] = SAMPLE_ENTRIES) {
    this.entries = [...seed];
  }

  load(): Promise<TreeEntry[]> {
    return Promise.resolve([...this.entries]);
  }

  subscribe(listener: (change: TreeChange) => void): () => void {
    this.listeners.add(listener);
    return () => void this.listeners.delete(listener);
  }

  private emit(change: TreeChange): void {
    this.entries = applyChange(this.entries, change);
    for (const l of [...this.listeners]) l(change);
  }

  private has(path: string): TreeEntry | undefined {
    return this.entries.find((e) => e.path === path);
  }

  private checkFree(path: string, ignore?: string): void {
    const lower = path.toLowerCase();
    if (this.entries.some((e) => e.path !== ignore && e.path.toLowerCase() === lower))
      throw new TreeSourceError("nameCollision", `"${path}" already exists.`);
    const parent = parentOf(path);
    if (parent && this.has(parent)?.type !== "folder") throw new TreeSourceError("notFound", `The folder "${parent}" does not exist.`);
  }

  createNote(path: string): Promise<void> {
    return this.run(() => {
      this.checkFree(path);
      this.emit({ type: "created", entry: { path, type: "file" } });
    });
  }

  createFolder(path: string): Promise<void> {
    return this.run(() => {
      this.checkFree(path);
      this.emit({ type: "created", entry: { path, type: "folder" } });
    });
  }

  rename(path: string, to: string, type: EntryType): Promise<void> {
    return this.run(() => {
      const have = this.has(path);
      if (!have || have.type !== type) throw new TreeSourceError("notFound", `"${path}" does not exist.`);
      if (type === "folder" && isWithin(to, path) && to !== path) throw new TreeSourceError("invalid", "A folder cannot be moved into itself.");
      this.checkFree(to, path);
      this.emit({ type: "renamed", from: path, to, entryType: type });
    });
  }

  remove(path: string, type: EntryType, mode: DeleteMode): Promise<void> {
    return this.run(() => {
      const have = this.has(path);
      if (!have || have.type !== type) throw new TreeSourceError("notFound", `"${path}" does not exist.`);
      if (mode === "trash") this.trashed.push(...this.entries.filter((e) => (type === "folder" ? isWithin(e.path, path) : e.path === path)));
      this.emit({ type: "deleted", path, entryType: type });
    });
  }

  /** Like a real request: async, and a refusal is a rejection. */
  private run(fn: () => void): Promise<void> {
    try {
      fn();
      return Promise.resolve();
    } catch (e) {
      return Promise.reject(e instanceof Error ? e : new Error(String(e)));
    }
  }
}

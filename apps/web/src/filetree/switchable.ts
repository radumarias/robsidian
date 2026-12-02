import type { DeleteMode } from "../core/protocol.gen.ts";
import type { EntryType, TreeChange, TreeEntry } from "./model.ts";
import type { VaultTreeSource } from "./source.ts";

/**
 * The tree's one source, which forwards to whichever vault the app has open: the in-memory
 * sample vault, or the core's (`CoreTreeSource`) once a vault is open. Switching reloads the
 * entries and reports them as one `reset` change, so the tree, the quick switcher and open tabs
 * follow without being rebuilt.
 */
export class SwitchableTreeSource implements VaultTreeSource {
  private target: VaultTreeSource;
  private stopTarget: (() => void) | null = null;
  private readonly listeners = new Set<(change: TreeChange) => void>();

  constructor(initial: VaultTreeSource) {
    this.target = initial;
  }

  /** The source changes now go to. */
  get current(): VaultTreeSource {
    return this.target;
  }

  /** Forward to `next` from now on. Resolves with its entries, once listeners have them as a `reset`. */
  async setTarget(next: VaultTreeSource): Promise<TreeEntry[]> {
    this.stopTarget?.();
    this.stopTarget = null;
    this.target = next;
    if (this.listeners.size > 0) this.attach();
    const entries = await next.load();
    if (this.target === next) this.emit({ type: "reset", entries });
    return entries;
  }

  load(): Promise<TreeEntry[]> {
    return this.target.load();
  }

  subscribe(listener: (change: TreeChange) => void): () => void {
    this.listeners.add(listener);
    this.attach();
    return () => {
      this.listeners.delete(listener);
      if (this.listeners.size === 0) {
        this.stopTarget?.();
        this.stopTarget = null;
      }
    };
  }

  createNote(path: string): Promise<void> {
    return this.target.createNote(path);
  }

  createFolder(path: string): Promise<void> {
    return this.target.createFolder(path);
  }

  rename(path: string, to: string, type: EntryType): Promise<void> {
    return this.target.rename(path, to, type);
  }

  remove(path: string, type: EntryType, mode: DeleteMode): Promise<void> {
    return this.target.remove(path, type, mode);
  }

  private attach(): void {
    this.stopTarget ??= this.target.subscribe((change) => this.emit(change));
  }

  private emit(change: TreeChange): void {
    for (const l of [...this.listeners]) l(change);
  }
}

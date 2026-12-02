import type { DeleteMode } from "../core/protocol.gen.ts";
import type { EntryType, TreeChange, TreeEntry } from "./model.ts";

/** A request the vault refused. `code` is stable; `message` is for the person. */
export class TreeSourceError extends Error {
  readonly code: "notFound" | "nameCollision" | "invalid" | "failed";
  constructor(code: TreeSourceError["code"], message: string) {
    super(message);
    this.name = "TreeSourceError";
    this.code = code;
  }
}

/**
 * What the file tree needs from a vault. `CoreTreeSource` speaks the core's worker protocol;
 * `MemoryTreeSource` keeps a vault in memory for the app until the core serves one, and for tests.
 *
 * Every successful operation also reports itself through `subscribe` (so does a change made by
 * someone else): callers learn what happened from the changes, not from return values.
 */
export interface VaultTreeSource {
  /** Every file and folder of the vault. */
  load(): Promise<TreeEntry[]>;
  subscribe(listener: (change: TreeChange) => void): () => void;
  /** Create an empty note at `path` (with its `.md`). */
  createNote(path: string): Promise<void>;
  createFolder(path: string): Promise<void>;
  /** Rename or move a file or a whole folder. */
  rename(path: string, to: string, type: EntryType): Promise<void>;
  /** `trash` keeps the files recoverable; `permanent` removes them. */
  remove(path: string, type: EntryType, mode: DeleteMode): Promise<void>;
}

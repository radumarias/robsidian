import type { CoreClient } from "../core/client.ts";
import { CoreRequestError } from "../core/client.ts";
import type { DeleteMode, Event as CoreEvent, FileId, FileEntry } from "../core/protocol.gen.ts";
import { isWithin, reroot, type EntryType, type TreeChange, type TreeEntry } from "./model.ts";
import { TreeSourceError, type VaultTreeSource } from "./source.ts";

type Client = Pick<CoreClient, "request" | "onEvent">;

/** `.trash/` and other dot-folders are kept out of the tree, as Obsidian does. */
export const isHidden = (path: string): boolean => path.split("/").some((segment) => segment.startsWith("."));

/**
 * The file tree over the core's worker protocol (docs/design/worker-protocol.md): `list` to
 * walk the vault, `createNote`, `createFolder`, `rename`, `renameFolder`, `delete` and
 * `deleteFolder` to change it, and the `entry*` / `folder*` events to hear about changes,
 * including the ones this tree did not make. The vault must already be open.
 */
export class CoreTreeSource implements VaultTreeSource {
  private readonly client: Client;
  private readonly listeners = new Set<(change: TreeChange) => void>();
  /** Files are renamed and deleted by id; the core hands the id out in listings and events. */
  private readonly ids = new Map<string, FileId>();
  private stop: (() => void) | null = null;

  constructor(client: Client) {
    this.client = client;
  }

  /**
   * Walk the vault with `list`, one request per folder, sibling folders at once. Also starts
   * listening for events. Each request waits for the vault's lock, which the scan at open
   * holds a batch at a time: asked one after another, 50 folders waited for about 50 batches
   * (P1-16b, docs/design/performance.md).
   */
  async load(): Promise<TreeEntry[]> {
    this.listen();
    const ids = new Map<string, FileId>();
    const walk = async (dir: string | null): Promise<TreeEntry[]> => {
      const { folders, files } = (await this.client.request<"list">({ type: "list", dir })).value;
      const out: TreeEntry[] = [];
      for (const f of files) {
        if (isHidden(f.path)) continue;
        ids.set(f.path, f.id);
        out.push({ path: f.path, type: "file", modified: f.modified });
      }
      const shown = folders.filter((folder) => !isHidden(folder));
      const inside = await Promise.all(shown.map((folder) => walk(folder)));
      shown.forEach((folder, i) => out.push({ path: folder, type: "folder" }, ...(inside[i] ?? [])));
      return out;
    };
    const out = await walk(null);
    // Swapped in at the end, so a rename while the walk runs still finds its id.
    this.ids.clear();
    for (const [p, id] of ids) this.ids.set(p, id);
    return out;
  }

  subscribe(listener: (change: TreeChange) => void): () => void {
    this.listeners.add(listener);
    this.listen();
    return () => {
      this.listeners.delete(listener);
      if (this.listeners.size === 0) {
        this.stop?.();
        this.stop = null;
      }
    };
  }

  async createNote(path: string): Promise<void> {
    const entry = await this.call(() => this.client.request<"createNote">({ type: "createNote", path, text: "" }));
    this.fileSeen(entry.value);
    this.emit({ type: "created", entry: { path: entry.value.path, type: "file", modified: entry.value.modified } });
  }

  async createFolder(path: string): Promise<void> {
    await this.call(() => this.client.request<"createFolder">({ type: "createFolder", path }));
    this.emit({ type: "created", entry: { path, type: "folder" } });
  }

  async rename(path: string, to: string, type: EntryType): Promise<void> {
    // Links that named the file (or files under the folder) are rewritten by the core (P1-08a).
    const options = { updateLinks: true };
    if (type === "folder") {
      await this.call(() => this.client.request<"renameFolder">({ type: "renameFolder", from: path, to, options }));
      this.moveIds(path, to);
    } else {
      const id = this.idOf(path);
      const entry = await this.call(() => this.client.request<"rename">({ type: "rename", id, to, options }));
      this.ids.delete(path);
      this.fileSeen(entry.value);
      to = entry.value.path;
    }
    this.emit({ type: "renamed", from: path, to, entryType: type });
  }

  async remove(path: string, type: EntryType, mode: DeleteMode): Promise<void> {
    if (type === "folder") {
      await this.call(() => this.client.request<"deleteFolder">({ type: "deleteFolder", path, mode }));
      for (const p of [...this.ids.keys()]) if (isWithin(p, path)) this.ids.delete(p);
    } else {
      const id = this.idOf(path);
      await this.call(() => this.client.request<"delete">({ type: "delete", id, mode }));
      this.ids.delete(path);
    }
    this.emit({ type: "deleted", path, entryType: type });
  }

  private idOf(path: string): FileId {
    const id = this.ids.get(path);
    if (id === undefined) throw new TreeSourceError("notFound", `"${path}" is not a file the vault knows.`);
    return id;
  }

  private fileSeen(entry: FileEntry): void {
    this.ids.set(entry.path, entry.id);
  }

  private moveIds(from: string, to: string): void {
    for (const [p, id] of [...this.ids]) {
      if (!isWithin(p, from)) continue;
      this.ids.delete(p);
      this.ids.set(reroot(p, from, to), id);
    }
  }

  private emit(change: TreeChange): void {
    for (const l of [...this.listeners]) l(change);
  }

  private listen(): void {
    this.stop ??= this.client.onEvent((_sub, event) => this.onEvent(event));
  }

  /** Map a core event to a tree change. Events of kinds the tree does not show are ignored. */
  private onEvent(event: CoreEvent): void {
    switch (event.type) {
      case "entryCreated":
      case "entryRenamed":
        if (isHidden(event.entry.path)) {
          // Moved into `.trash/`, say: gone from the tree.
          if (event.type === "entryRenamed" && !isHidden(event.from)) {
            this.ids.delete(event.from);
            return this.emit({ type: "deleted", path: event.from, entryType: "file" });
          }
          return;
        }
        break;
      case "entryDeleted":
      case "folderCreated":
      case "folderDeleted":
        if (isHidden(event.path)) return;
        break;
      case "folderRenamed":
        if (isHidden(event.to)) {
          if (!isHidden(event.from)) return this.emit({ type: "deleted", path: event.from, entryType: "folder" });
          return;
        }
        break;
      default:
        break;
    }
    switch (event.type) {
      case "entryCreated":
        this.fileSeen(event.entry);
        return this.emit({ type: "created", entry: { path: event.entry.path, type: "file", modified: event.entry.modified } });
      case "entryRenamed":
        this.ids.delete(event.from);
        this.fileSeen(event.entry);
        return this.emit({ type: "renamed", from: event.from, to: event.entry.path, entryType: "file" });
      case "entryDeleted":
        this.ids.delete(event.path);
        return this.emit({ type: "deleted", path: event.path, entryType: "file" });
      case "folderCreated":
        return this.emit({ type: "created", entry: { path: event.path, type: "folder" } });
      case "folderRenamed":
        this.moveIds(event.from, event.to);
        return this.emit({ type: "renamed", from: event.from, to: event.to, entryType: "folder" });
      case "folderDeleted":
        for (const p of [...this.ids.keys()]) if (isWithin(p, event.path)) this.ids.delete(p);
        return this.emit({ type: "deleted", path: event.path, entryType: "folder" });
      default:
        return;
    }
  }

  /** Turn a core refusal into the error the tree shows. */
  private async call<T>(fn: () => Promise<T>): Promise<T> {
    try {
      return await fn();
    } catch (e) {
      if (!(e instanceof CoreRequestError)) throw e;
      const code = e.code === "nameCollision" || e.kind === "alreadyExists" ? "nameCollision" : e.kind === "notFound" ? "notFound" : e.kind === "invalid" ? "invalid" : "failed";
      throw new TreeSourceError(code, e.error.message);
    }
  }
}

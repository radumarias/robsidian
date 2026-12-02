import { create } from "zustand";
import { dropMemoryDocuments, moveMemoryDocuments } from "../editor/source.ts";
import type { LayoutAction } from "../layout/model.ts";
import type { ShellState } from "../state/shell.ts";
import {
  ancestors,
  applyChange,
  baseName,
  isNote,
  joinPath,
  parentOf,
  titleOf,
  uniqueName,
  type EntryType,
  type TreeEntry,
} from "./model.ts";
import type { VaultTreeSource } from "./source.ts";
import { checkMove, checkName } from "./validate.ts";

/** The slice of the shell store the tree reads and drives. */
export interface ShellLike {
  getState(): Pick<ShellState, "dispatch" | "setFolderExpanded" | "expandFolders" | "renameExpanded">;
}

export interface TreeState {
  entries: TreeEntry[];
  ready: boolean;
  /** The last thing that went wrong, for the panel to show. */
  notice: string | null;
  /** The row with keyboard focus (roving tabindex). */
  focusPath: string | null;
  /** A row in inline rename. `fresh` is set for an entry just created, which Escape keeps as it is. */
  renaming: { path: string; type: EntryType } | null;
  /** An entry waiting for the delete confirmation. */
  deleting: { path: string; type: EntryType } | null;
  /** Bumped by `reveal` so the view scrolls the focused row into view. */
  revealTick: number;
}

export interface TreeStore {
  use: ReturnType<typeof createStoreHook>;
  /** Load the vault and follow its changes. Returns the unsubscribe function. */
  start(): () => void;
  createNote(dir: string): Promise<void>;
  createFolder(dir: string): Promise<void>;
  startRename(path: string): void;
  cancelRename(): void;
  /** Rename the entry at `path` to `name` (the name as typed, no folder). Resolves true when it took. */
  commitRename(path: string, name: string): Promise<boolean>;
  move(path: string, destDir: string): Promise<boolean>;
  requestDelete(path: string): void;
  cancelDelete(): void;
  confirmDelete(): Promise<void>;
  reveal(path: string): void;
  focus(path: string | null): void;
  open(path: string): void;
  dismissNotice(): void;
  typeOf(path: string): EntryType | undefined;
}

const createStoreHook = () =>
  create<TreeState>()(() => ({
    entries: [],
    ready: false,
    notice: null,
    focusPath: null,
    renaming: null,
    deleting: null,
    revealTick: 0,
  }));

const message = (e: unknown): string => (e instanceof Error ? e.message : String(e));

/** The tree's state and operations over `source`; open tabs, editor text and folder state follow changes. */
export function createTreeStore(source: VaultTreeSource, shell: ShellLike): TreeStore {
  const use = createStoreHook();
  const get = use.getState;
  const set = use.setState;
  const dispatch = (a: LayoutAction) => shell.getState().dispatch(a);
  const typeOf = (path: string) => get().entries.find((e) => e.path === path)?.type;
  const fail = (e: unknown) => set({ notice: message(e) });

  const api: TreeStore = {
    use,
    typeOf,
    start() {
      const stop = source.subscribe((change) => {
        set((s) => ({ entries: applyChange(s.entries, change) }));
        if (change.type === "renamed") {
          moveMemoryDocuments(change.from, change.to);
          dispatch({ type: "renamePath", from: change.from, to: change.to });
          if (change.entryType === "folder") shell.getState().renameExpanded(change.from, change.to);
          set((s) => ({
            focusPath: s.focusPath === change.from ? change.to : s.focusPath,
            renaming: s.renaming?.path === change.from ? { ...s.renaming, path: change.to } : s.renaming,
          }));
        } else if (change.type === "deleted") {
          dropMemoryDocuments(change.path);
          dispatch({ type: "closePath", path: change.path });
        }
      });
      source.load().then(
        (entries) => set({ entries, ready: true }),
        (e) => {
          set({ ready: true });
          fail(e);
        },
      );
      return stop;
    },

    async createNote(dir) {
      const name = uniqueName(get().entries, dir, "Untitled", ".md");
      const path = joinPath(dir, name);
      try {
        await source.createNote(path);
      } catch (e) {
        return fail(e);
      }
      if (dir) shell.getState().expandFolders([dir, ...ancestors(dir)]);
      api.open(path);
      set({ focusPath: path, renaming: { path, type: "file" }, notice: null, revealTick: get().revealTick + 1 });
    },

    async createFolder(dir) {
      const name = uniqueName(get().entries, dir, "New folder", "");
      const path = joinPath(dir, name);
      try {
        await source.createFolder(path);
      } catch (e) {
        return fail(e);
      }
      if (dir) shell.getState().expandFolders([dir, ...ancestors(dir)]);
      set({ focusPath: path, renaming: { path, type: "folder" }, notice: null, revealTick: get().revealTick + 1 });
    },

    startRename(path) {
      const type = typeOf(path);
      if (type) set({ renaming: { path, type }, focusPath: path });
    },
    cancelRename: () => set({ renaming: null }),

    async commitRename(path, typed) {
      const type = typeOf(path);
      if (!type) return false;
      const name = typed.trim();
      const note = type === "file" && isNote(path);
      // A note's name is shown without `.md`; the extension stays unless the user types one.
      const finalName = note && !/\.md$/i.test(name) ? `${name}.md` : name;
      const check = checkName(finalName, { dir: parentOf(path), entries: get().entries, selfPath: path, isNote: note });
      if (check.error) {
        set({ notice: check.error });
        return false;
      }
      set({ renaming: null, notice: null });
      if (finalName === baseName(path)) return true;
      try {
        await source.rename(path, joinPath(parentOf(path), finalName), type);
      } catch (e) {
        fail(e);
        return false;
      }
      return true;
    },

    async move(path, destDir) {
      const type = typeOf(path);
      if (!type) return false;
      const why = checkMove(path, type, destDir, get().entries);
      if (why) {
        set({ notice: why });
        return false;
      }
      try {
        await source.rename(path, joinPath(destDir, baseName(path)), type);
      } catch (e) {
        fail(e);
        return false;
      }
      if (destDir) shell.getState().expandFolders([destDir, ...ancestors(destDir)]);
      set({ notice: null });
      return true;
    },

    requestDelete(path) {
      const type = typeOf(path);
      if (type) set({ deleting: { path, type } });
    },
    cancelDelete: () => set({ deleting: null }),
    async confirmDelete() {
      const target = get().deleting;
      set({ deleting: null });
      if (!target) return;
      try {
        await source.remove(target.path, target.type, "trash");
      } catch (e) {
        fail(e);
      }
    },

    reveal(path) {
      shell.getState().expandFolders(ancestors(path));
      set((s) => ({ focusPath: path, revealTick: s.revealTick + 1 }));
    },
    focus: (path) => set({ focusPath: path }),
    open(path) {
      if (typeOf(path) === "file") dispatch({ type: "openTab", path, title: titleOf(path) });
    },
    dismissNotice: () => set({ notice: null }),
  };
  return api;
}

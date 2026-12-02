import { create } from "zustand";
import type { VaultJsonFile } from "../storage/vaultJson.ts";
import * as m from "./model.ts";

export const BOOKMARKS_FILE_PATH = ".obsidian/bookmarks.json";
export const BOOKMARKS_STORAGE_KEY = "robsidian.vault.bookmarks.json";

export interface BookmarksState {
  doc: m.BookmarksDoc;
  /** Set when the file exists but cannot be read as bookmarks. Nothing is written until fixed. */
  error: string | null;
  toggleFavourite: (notePath: string) => void;
  addGroup: (title: string, parent?: m.ItemPath) => void;
  rename: (path: m.ItemPath, title: string) => void;
  remove: (path: m.ItemPath) => void;
  move: (from: m.ItemPath, toParent: m.ItemPath, toIndex?: number) => void;
  /** Re-read the file, for when something else wrote it. */
  reload: () => void;
}

function load(file: VaultJsonFile): Pick<BookmarksState, "doc" | "error"> {
  try {
    return { doc: m.parseBookmarks(file.read()), error: null };
  } catch (e) {
    if (e instanceof m.BookmarksParseError) return { doc: m.emptyBookmarks(), error: e.message };
    throw e;
  }
}

/** A bookmarks store over a vault JSON file. Every change is written straight back. */
export function createBookmarksStore(file: VaultJsonFile) {
  return create<BookmarksState>()((set, get) => {
    const apply = (fn: (d: m.BookmarksDoc) => m.BookmarksDoc) => {
      // A file we could not read is never overwritten.
      if (get().error) return;
      const next = fn(get().doc);
      if (next === get().doc) return;
      file.write(m.serializeBookmarks(next));
      set({ doc: next });
    };
    return {
      ...load(file),
      toggleFavourite: (p) => apply((d) => m.toggleFavourite(d, p)),
      addGroup: (title, parent) => apply((d) => m.addGroup(d, title, parent)),
      rename: (p, title) => apply((d) => m.renameItem(d, p, title)),
      remove: (p) => apply((d) => m.removeItem(d, p)),
      move: (from, toParent, toIndex) => apply((d) => m.moveItem(d, from, toParent, toIndex)),
      reload: () => set(load(file)),
    };
  });
}

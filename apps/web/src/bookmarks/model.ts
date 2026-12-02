/**
 * Bookmarks model for Obsidian's `.obsidian/bookmarks.json`.
 *
 * Items are kept as the parsed JSON objects, so fields this app does not know about survive,
 * and key order and array order are untouched. When nothing changed, `serializeBookmarks`
 * returns the original text byte for byte; after a change it re-serializes with the file's own
 * indent (Obsidian writes tabs) and trailing newline.
 */

export type BookmarkItem = { type: string } & Record<string, unknown>;
/** Index path from the root list: `[1, 0]` is the first item of the second top-level item. */
export type ItemPath = readonly number[];

export interface BookmarksDoc {
  /** The whole file as an object, so unknown top-level keys survive too. */
  readonly root: Readonly<Record<string, unknown>>;
  readonly indent: string;
  readonly trailingNewline: boolean;
  /** Original text and the compact form of `root` it parsed to; both only serve byte stability. */
  readonly raw: string;
  readonly baseline: string;
}

export class BookmarksParseError extends Error {}

const isObj = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const isItem = (v: unknown): v is BookmarkItem => isObj(v) && typeof v["type"] === "string";

export function emptyBookmarks(): BookmarksDoc {
  const root = { items: [] };
  return { root, indent: "\t", trailingNewline: false, raw: "", baseline: JSON.stringify(root) };
}

export function parseBookmarks(text: string | null): BookmarksDoc {
  if (text === null || text.trim() === "") return emptyBookmarks();
  let root: unknown;
  try {
    root = JSON.parse(text);
  } catch (e) {
    throw new BookmarksParseError(`bookmarks.json is not valid JSON: ${(e as Error).message}`);
  }
  if (!isObj(root)) throw new BookmarksParseError("bookmarks.json must hold an object");
  if (!Array.isArray(root["items"]) || !root["items"].every(isItem)) {
    throw new BookmarksParseError('bookmarks.json needs an "items" array of typed items');
  }
  const m = /^[ \t]*\{\s*\n([ \t]+)"/.exec(text);
  return {
    root,
    indent: m?.[1] ?? "\t",
    trailingNewline: text.endsWith("\n"),
    raw: text,
    baseline: JSON.stringify(root),
  };
}

export function serializeBookmarks(doc: BookmarksDoc): string {
  if (JSON.stringify(doc.root) === doc.baseline) return doc.raw === "" ? emptyText(doc) : doc.raw;
  return JSON.stringify(doc.root, null, doc.indent) + (doc.trailingNewline ? "\n" : "");
}

function emptyText(doc: BookmarksDoc): string {
  return JSON.stringify(doc.root, null, doc.indent) + (doc.trailingNewline ? "\n" : "");
}

export function rootItems(doc: BookmarksDoc): readonly BookmarkItem[] {
  return doc.root["items"] as BookmarkItem[];
}

const withItems = (doc: BookmarksDoc, items: BookmarkItem[]): BookmarksDoc => ({ ...doc, root: { ...doc.root, items } });

const childrenOf = (item: BookmarkItem): BookmarkItem[] => (Array.isArray(item["items"]) ? (item["items"] as BookmarkItem[]) : []);

export function getItem(doc: BookmarksDoc, path: ItemPath): BookmarkItem | undefined {
  let list: readonly BookmarkItem[] = rootItems(doc);
  let item: BookmarkItem | undefined;
  for (const i of path) {
    item = list[i];
    if (!item) return undefined;
    list = childrenOf(item);
  }
  return item;
}

/** The list a path points into: the root list for `[]`, a group's `items` otherwise. */
export function listAt(doc: BookmarksDoc, parent: ItemPath): readonly BookmarkItem[] | undefined {
  if (parent.length === 0) return rootItems(doc);
  const g = getItem(doc, parent);
  return g?.type === "group" ? childrenOf(g) : undefined;
}

function editList(list: BookmarkItem[], parent: ItemPath, fn: (l: BookmarkItem[]) => BookmarkItem[]): BookmarkItem[] {
  const [head, ...rest] = parent;
  if (head === undefined) return fn(list);
  return list.map((it, i) => (i === head ? { ...it, items: editList(childrenOf(it), rest, fn) } : it));
}

function edit(doc: BookmarksDoc, parent: ItemPath, fn: (l: BookmarkItem[]) => BookmarkItem[]): BookmarksDoc {
  if (!listAt(doc, parent)) return doc;
  return withItems(doc, editList([...rootItems(doc)], parent, fn));
}

const sameParent = (a: ItemPath, b: ItemPath) => a.length === b.length && a.every((v, i) => v === b[i]);

/** Insert `item` into the group at `parent` (`[]` is the top level) before `index`, default the end. */
export function addItem(doc: BookmarksDoc, item: BookmarkItem, parent: ItemPath = [], index?: number): BookmarksDoc {
  return edit(doc, parent, (l) => {
    const at = index === undefined ? l.length : Math.max(0, Math.min(index, l.length));
    return [...l.slice(0, at), item, ...l.slice(at)];
  });
}

export function removeItem(doc: BookmarksDoc, path: ItemPath): BookmarksDoc {
  const idx = path[path.length - 1];
  if (idx === undefined || !getItem(doc, path)) return doc;
  return edit(doc, path.slice(0, -1), (l) => l.filter((_, i) => i !== idx));
}

/**
 * Move the item at `from` to the group `toParent`, before `toIndex` (an index into the
 * destination list as it is now, before the item is lifted out; default the end).
 * A group cannot move into itself or its own descendants.
 */
export function moveItem(doc: BookmarksDoc, from: ItemPath, toParent: ItemPath = [], toIndex?: number): BookmarksDoc {
  const item = getItem(doc, from);
  const fromIdx = from[from.length - 1];
  if (!item || fromIdx === undefined) return doc;
  if (toParent.length >= from.length && from.every((v, i) => toParent[i] === v)) return doc;
  const fromParent = from.slice(0, -1);
  const dest = listAt(doc, toParent);
  if (!dest) return doc;
  let index = toIndex === undefined ? dest.length : Math.max(0, Math.min(toIndex, dest.length));
  if (sameParent(fromParent, toParent) && fromIdx < index) index -= 1;
  // Lifting the item out shifts later siblings on the way to a destination under the same parent.
  const adjusted = [...toParent];
  if (adjusted.length > fromParent.length && fromParent.every((v, i) => adjusted[i] === v)) {
    const at = adjusted[fromParent.length];
    if (at !== undefined && at > fromIdx) adjusted[fromParent.length] = at - 1;
  }
  return addItem(removeItem(doc, from), item, adjusted, index);
}

export function addGroup(doc: BookmarksDoc, title: string, parent: ItemPath = []): BookmarksDoc {
  return addItem(doc, { type: "group", title, items: [] }, parent);
}

/** Set the title; an empty title on a non-group removes the field (Obsidian then shows the path). */
export function renameItem(doc: BookmarksDoc, path: ItemPath, title: string): BookmarksDoc {
  const item = getItem(doc, path);
  const idx = path[path.length - 1];
  if (!item || idx === undefined) return doc;
  const next: BookmarkItem = { ...item };
  if (title === "" && item.type !== "group") delete next["title"];
  else next["title"] = title;
  return edit(doc, path.slice(0, -1), (l) => l.map((it, i) => (i === idx ? next : it)));
}

export function newFileBookmark(path: string, now: number = Date.now()): BookmarkItem {
  return { type: "file", ctime: now, path };
}

/** Paths of every file bookmark for `notePath`, in document order. */
export function findFileBookmarks(doc: BookmarksDoc, notePath: string): ItemPath[] {
  const out: ItemPath[] = [];
  const walk = (list: readonly BookmarkItem[], prefix: number[]) =>
    list.forEach((it, i) => {
      if (it.type === "file" && it["path"] === notePath) out.push([...prefix, i]);
      if (it.type === "group") walk(childrenOf(it), [...prefix, i]);
    });
  walk(rootItems(doc), []);
  return out;
}

export const isBookmarked = (doc: BookmarksDoc, notePath: string): boolean => findFileBookmarks(doc, notePath).length > 0;

/**
 * Star a note: a favourite is a file bookmark at the top level of the list. Unstarring removes
 * every file bookmark for the note, wherever it sits.
 */
export function toggleFavourite(doc: BookmarksDoc, notePath: string, now?: number): BookmarksDoc {
  const hits = findFileBookmarks(doc, notePath);
  if (hits.length === 0) return addItem(doc, newFileBookmark(notePath, now));
  // Remove last first so earlier paths stay valid.
  return [...hits].reverse().reduce((d, p) => removeItem(d, p), doc);
}

/** Top-level file bookmarks: what the star toggle makes. */
export function favourites(doc: BookmarksDoc): BookmarkItem[] {
  return rootItems(doc).filter((it) => it.type === "file");
}

/** Text shown for an item in the tree. */
export function itemLabel(item: BookmarkItem): string {
  const title = typeof item["title"] === "string" && item["title"] !== "" ? item["title"] : undefined;
  if (title) return title;
  const str = (k: string) => (typeof item[k] === "string" ? (item[k] as string) : "");
  switch (item.type) {
    case "file":
    case "folder":
      return str("path");
    case "heading":
    case "block":
      return str("path") + str("subpath");
    case "search":
      return str("query");
    default:
      return item.type;
  }
}

/** The note a bookmark opens, if it points at one. */
export function openablePath(item: BookmarkItem): string | undefined {
  if (item.type === "file" || item.type === "heading" || item.type === "block") {
    return typeof item["path"] === "string" ? item["path"] : undefined;
  }
  return undefined;
}

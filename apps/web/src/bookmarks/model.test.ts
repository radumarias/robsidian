import { describe, expect, it } from "vitest";
import {
  addGroup,
  addItem,
  favourites,
  findFileBookmarks,
  getItem,
  isBookmarked,
  itemLabel,
  moveItem,
  newFileBookmark,
  openablePath,
  parseBookmarks,
  removeItem,
  renameItem,
  rootItems,
  serializeBookmarks,
  toggleFavourite,
  BookmarksParseError,
} from "./model.ts";

/** Shaped like a file Obsidian writes: tab indent, no trailing newline, fields this app ignores. */
const REALISTIC = JSON.stringify(
  {
    items: [
      { type: "file", ctime: 1733100000000, path: "Welcome.md", title: "Start here", color: "red" },
      {
        type: "group",
        ctime: 1733100100000,
        title: "Projects",
        items: [
          { type: "file", ctime: 1733100200000, path: "Projects/Robsidian.md" },
          { type: "heading", ctime: 1733100300000, path: "Ideas.md", subpath: "#Someday", future: { nested: [1, 2, 3] } },
          { type: "group", title: "Inner", items: [{ type: "folder", ctime: 1733100400000, path: "Daily" }] },
        ],
      },
      { type: "search", ctime: 1733100500000, query: "tag:#meta" },
      { type: "block", ctime: 1733100600000, path: "Ideas.md", subpath: "#^abc123", title: "A block" },
      { type: "graph", options: { depth: 2 } },
    ],
    pluginSetting: { keep: true },
  },
  null,
  "\t",
);

describe("parse and serialize", () => {
  it("is byte-stable for a realistic file when unchanged", () => {
    expect(serializeBookmarks(parseBookmarks(REALISTIC))).toBe(REALISTIC);
  });

  it("is byte-stable for odd formatting, spaces and a trailing newline", () => {
    const odd = '{\n    "items": [\n        {"type": "file", "path": "a.md"}\n    ]\n}\n';
    expect(serializeBookmarks(parseBookmarks(odd))).toBe(odd);
  });

  it("keeps the file's indent and trailing newline after a change", () => {
    const spaced = JSON.stringify({ items: [{ type: "file", path: "a.md" }] }, null, 2) + "\n";
    const out = serializeBookmarks(addItem(parseBookmarks(spaced), newFileBookmark("b.md", 5)));
    expect(out).toBe(JSON.stringify({ items: [{ type: "file", path: "a.md" }, { type: "file", ctime: 5, path: "b.md" }] }, null, 2) + "\n");
  });

  it("preserves unknown fields, key order and unknown top-level keys through edits", () => {
    let doc = parseBookmarks(REALISTIC);
    doc = renameItem(doc, [0], "Renamed");
    doc = addGroup(doc, "New");
    const out = JSON.parse(serializeBookmarks(doc));
    expect(out.pluginSetting).toEqual({ keep: true });
    expect(out.items[0]).toEqual({ type: "file", ctime: 1733100000000, path: "Welcome.md", title: "Renamed", color: "red" });
    expect(Object.keys(out.items[0])).toEqual(["type", "ctime", "path", "title", "color"]);
    expect(out.items[1].items[1].future).toEqual({ nested: [1, 2, 3] });
    expect(out.items[4]).toEqual({ type: "graph", options: { depth: 2 } });
    expect(out.items[5]).toEqual({ type: "group", title: "New", items: [] });
  });

  it("does not modify the document it was given", () => {
    const doc = parseBookmarks(REALISTIC);
    moveItem(doc, [0], [1], 0);
    removeItem(doc, [1, 0]);
    expect(serializeBookmarks(doc)).toBe(REALISTIC);
  });

  it("starts empty for a missing or blank file and writes Obsidian's shape", () => {
    expect(rootItems(parseBookmarks(null))).toEqual([]);
    expect(serializeBookmarks(addGroup(parseBookmarks(""), "G"))).toBe('{\n\t"items": [\n\t\t{\n\t\t\t"type": "group",\n\t\t\t"title": "G",\n\t\t\t"items": []\n\t\t}\n\t]\n}');
  });

  it("rejects what is not a bookmarks file", () => {
    for (const bad of ["{", "[]", '{"items": 3}', '{"items": [{"path": "a"}]}']) {
      expect(() => parseBookmarks(bad)).toThrow(BookmarksParseError);
    }
  });
});

describe("editing", () => {
  const paths = (doc: ReturnType<typeof parseBookmarks>) => rootItems(doc).map((i) => itemLabel(i));

  it("adds into a group and removes by path", () => {
    let doc = addGroup(parseBookmarks(null), "G");
    doc = addItem(doc, newFileBookmark("a.md", 1), [0]);
    expect(getItem(doc, [0, 0])?.["path"]).toBe("a.md");
    doc = removeItem(doc, [0, 0]);
    expect(getItem(doc, [0])?.["items"]).toEqual([]);
    expect(removeItem(doc, [9])).toBe(doc);
  });

  it("moves within a list, with the target index read before the item is lifted", () => {
    let doc = parseBookmarks(null);
    for (const p of ["a.md", "b.md", "c.md"]) doc = addItem(doc, newFileBookmark(p, 1));
    expect(paths(moveItem(doc, [0], [], 3))).toEqual(["b.md", "c.md", "a.md"]);
    expect(paths(moveItem(doc, [2], [], 0))).toEqual(["c.md", "a.md", "b.md"]);
    expect(paths(moveItem(doc, [0], [], 1))).toEqual(["a.md", "b.md", "c.md"]);
    expect(paths(moveItem(doc, [0]))).toEqual(["b.md", "c.md", "a.md"]);
  });

  it("moves into and out of groups, fixing the destination path when siblings shift", () => {
    let doc = parseBookmarks(null);
    doc = addItem(doc, newFileBookmark("a.md", 1));
    doc = addGroup(doc, "G"); // [1]
    // Move a.md into G: G shifts from [1] to [0] once a.md is lifted out.
    doc = moveItem(doc, [0], [1]);
    expect(rootItems(doc).map((i) => i.type)).toEqual(["group"]);
    expect(getItem(doc, [0, 0])?.["path"]).toBe("a.md");
    doc = moveItem(doc, [0, 0], [], 0);
    expect(rootItems(doc).map((i) => i.type)).toEqual(["file", "group"]);
  });

  it("refuses to move a group into itself or a descendant", () => {
    let doc = addGroup(parseBookmarks(null), "G");
    doc = addGroup(doc, "H", [0]);
    expect(moveItem(doc, [0], [0])).toBe(doc);
    expect(moveItem(doc, [0], [0, 0])).toBe(doc);
  });

  it("renames, and drops the title of a non-group when emptied", () => {
    const doc = parseBookmarks(REALISTIC);
    expect(getItem(renameItem(doc, [0], ""), [0])).toEqual({ type: "file", ctime: 1733100000000, path: "Welcome.md", color: "red" });
    expect(getItem(renameItem(doc, [1], "Work"), [1])?.["title"]).toBe("Work");
  });

  it("toggles favourites as top-level file bookmarks and unstars from any depth", () => {
    let doc = parseBookmarks(REALISTIC);
    expect(isBookmarked(doc, "Projects/Robsidian.md")).toBe(true);
    expect(favourites(doc).map((i) => i["path"])).toEqual(["Welcome.md"]);
    doc = toggleFavourite(doc, "Ideas.md", 9);
    expect(rootItems(doc).at(-1)).toEqual({ type: "file", ctime: 9, path: "Ideas.md" });
    doc = toggleFavourite(doc, "Projects/Robsidian.md");
    expect(findFileBookmarks(doc, "Projects/Robsidian.md")).toEqual([]);
    doc = toggleFavourite(doc, "Ideas.md");
    expect(isBookmarked(doc, "Ideas.md")).toBe(false);
  });

  it("labels and opens items by type", () => {
    const doc = parseBookmarks(REALISTIC);
    expect(rootItems(doc).map(itemLabel)).toEqual(["Start here", "Projects", "tag:#meta", "A block", "graph"]);
    expect(itemLabel(getItem(doc, [1, 1])!)).toBe("Ideas.md#Someday");
    expect(openablePath(getItem(doc, [1, 1])!)).toBe("Ideas.md");
    expect(openablePath(getItem(doc, [2])!)).toBeUndefined();
  });
});

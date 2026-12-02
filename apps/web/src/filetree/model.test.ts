import { describe, expect, it } from "vitest";
import { applyChange, buildTree, compareNames, fileIconKind, titleOf, uniqueName, visibleRows, type TreeEntry } from "./model.ts";

const f = (path: string): TreeEntry => ({ path, type: "file" });
const d = (path: string): TreeEntry => ({ path, type: "folder" });

describe("sorting", () => {
  it("is natural and case-insensitive", () => {
    const names = ["note 10", "Note 2", "banana", "Apple", "note 1", "apple2"];
    expect([...names].sort(compareNames)).toEqual(["Apple", "apple2", "banana", "note 1", "Note 2", "note 10"]);
  });

  it("is total: names that differ only in case keep a fixed order", () => {
    expect(["b", "B", "a"].sort(compareNames)).toEqual(["a", "B", "b"]);
    expect(["B", "b"].sort(compareNames)).toEqual(["B", "b"]);
  });

  it("puts folders before files at every level", () => {
    const tree = buildTree([f("a.md"), d("Zeta"), f("Zeta/b.md"), d("Zeta/inner"), f("Zeta/a.md"), d("alpha"), f("B.md")]);
    expect(tree.children.map((c) => c.name)).toEqual(["alpha", "Zeta", "a.md", "B.md"]);
    expect(tree.children[1]?.children.map((c) => c.name)).toEqual(["inner", "a.md", "b.md"]);
  });

  it("orders by name descending, or by modified time with a folder as new as its newest note", () => {
    const entries: TreeEntry[] = [
      { path: "a.md", type: "file", modified: 5 },
      { path: "b.md", type: "file", modified: 9 },
      { path: "c.md", type: "file", modified: 1 },
      d("old"),
      { path: "old/x.md", type: "file", modified: 2 },
      d("new"),
      { path: "new/y.md", type: "file", modified: 8 },
    ];
    const names = (order: Parameters<typeof buildTree>[1]) => buildTree(entries, order).children.map((c) => c.name);
    expect(names("name-desc")).toEqual(["old", "new", "c.md", "b.md", "a.md"]);
    expect(names("modified-new")).toEqual(["new", "old", "b.md", "a.md", "c.md"]);
    expect(names("modified-old")).toEqual(["old", "new", "c.md", "a.md", "b.md"]);
  });

  it("makes up missing parent folders", () => {
    const tree = buildTree([f("x/y/z.md")]);
    expect(tree.children[0]?.children[0]?.children[0]?.path).toBe("x/y/z.md");
  });
});

describe("visibleRows", () => {
  const tree = buildTree([d("A"), f("A/one.md"), d("A/B"), f("A/B/two.md"), f("top.md")]);
  it("shows children of expanded folders only", () => {
    expect(visibleRows(tree, new Set()).map((r) => r.node.path)).toEqual(["A", "top.md"]);
    expect(visibleRows(tree, new Set(["A"])).map((r) => [r.node.path, r.depth])).toEqual([["A", 0], ["A/B", 1], ["A/one.md", 1], ["top.md", 0]]);
  });
  it("hides what a project filter leaves out, and folders that hold nothing in scope", () => {
    const inScope = (p: string) => p === "A/B/two.md";
    expect(visibleRows(tree, new Set(["A", "A/B"]), inScope).map((r) => r.node.path)).toEqual(["A", "A/B", "A/B/two.md"]);
    expect(visibleRows(tree, new Set(), (p) => p === "top.md").map((r) => r.node.path)).toEqual(["top.md"]);
  });
});

describe("applyChange", () => {
  const start = [d("A"), f("A/x.md"), d("A/B"), f("A/B/y.md"), f("z.md")];
  it("renames a folder and everything in it", () => {
    const next = applyChange(start, { type: "renamed", from: "A", to: "C/A", entryType: "folder" });
    expect(next.map((e) => e.path)).toEqual(["C/A", "C/A/x.md", "C/A/B", "C/A/B/y.md", "z.md"]);
  });
  it("does not mistake a sibling with the same prefix for a child", () => {
    const next = applyChange([d("A"), d("AB"), f("AB/q.md")], { type: "renamed", from: "A", to: "Z", entryType: "folder" });
    expect(next.map((e) => e.path)).toEqual(["Z", "AB", "AB/q.md"]);
  });
  it("is idempotent", () => {
    const c = { type: "renamed", from: "z.md", to: "w.md", entryType: "file" } as const;
    const once = applyChange(start, c);
    expect(applyChange(once, c)).toEqual(once);
    const made = { type: "created", entry: f("n.md") } as const;
    expect(applyChange(applyChange(start, made), made)).toHaveLength(start.length + 1);
    const gone = { type: "deleted", path: "A", entryType: "folder" } as const;
    expect(applyChange(start, gone).map((e) => e.path)).toEqual(["z.md"]);
    expect(applyChange(applyChange(start, gone), gone)).toHaveLength(1);
  });
});

describe("names", () => {
  it("picks icons by extension", () => {
    expect(fileIconKind("a.MD")).toBe("note");
    expect(fileIconKind("p.png")).toBe("image");
    expect(fileIconKind("p.pdf")).toBe("pdf");
    expect(fileIconKind("s.mp3")).toBe("audio");
    expect(fileIconKind("v.webm")).toBe("video");
    expect(fileIconKind("c.canvas")).toBe("canvas");
    expect(fileIconKind("README")).toBe("other");
  });
  it("titles tabs without .md", () => {
    expect(titleOf("a/b/Note.md")).toBe("Note");
    expect(titleOf("a/pic.png")).toBe("pic.png");
  });
  it("finds a free name case-insensitively", () => {
    expect(uniqueName([f("untitled.md"), f("Untitled 1.md")], "", "Untitled", ".md")).toBe("Untitled 2.md");
    expect(uniqueName([f("Dir/Untitled.md")], "", "Untitled", ".md")).toBe("Untitled.md");
  });
});

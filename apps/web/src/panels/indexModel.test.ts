import { describe, expect, it } from "vitest";
import type { Heading, LinkRef, Mention, TagCount } from "../core/protocol.gen.ts";
import { buildTagTree, markSegments, contextLine, groupBacklinks, groupMentions, linkLabel, noteName, outlineRows, sortAliases, splitOutgoing, visibleTags } from "./indexModel.ts";

const span = { start: 0, end: 1, line: 1 };
const link = (from: string, fromPath: string, over: Partial<LinkRef> = {}): LinkRef =>
  ({ from, fromPath, origin: "link", syntax: "wiki", target: { path: "X", heading: null, block: null }, alias: null, property: null, to: 1, toPath: "X.md", span, ...over }) as LinkRef;
const tag = (name: string, count = 1, notes = 1): TagCount => ({ name, count, notes });

describe("grouping", () => {
  it("groups backlinks by source in order of first appearance", () => {
    const g = groupBacklinks([link("2", "b.md"), link("1", "a.md"), link("2", "b.md", { origin: "property" })]);
    expect(g.map((x) => [x.path, x.items.length])).toEqual([["b.md", 2], ["a.md", 1]]);
  });
  it("groups mentions by note", () => {
    const m = (id: string, path: string) => ({ id, path, name: "n", span, context: { text: "", marks: [] } }) as Mention;
    expect(groupMentions([m("1", "a.md"), m("1", "a.md"), m("2", "b.md")]).map((x) => x.items.length)).toEqual([2, 1]);
  });
  it("splits outgoing links on whether they resolve", () => {
    const s = splitOutgoing([link("1", "a.md"), link("1", "a.md", { to: null, toPath: null })]);
    expect([s.resolved.length, s.unresolved.length]).toEqual([1, 1]);
  });
});

describe("labels", () => {
  it("names notes and links", () => {
    expect(noteName("Projects/Plan.md")).toBe("Plan");
    expect(linkLabel({ target: { path: "Welcome", heading: "Where to go next", block: null } })).toBe("Welcome#Where to go next");
    expect(linkLabel({ target: { path: "Welcome", heading: null, block: "b1" } })).toBe("Welcome#^b1");
    expect(linkLabel({ target: { path: "", heading: "H", block: null } })).toBe("#H");
  });
  it("cuts the line around a position", () => {
    const text = "first\nsee [[Welcome]] here\nlast";
    expect(contextLine(text, text.indexOf("[[")).text).toBe("see [[Welcome]] here");
    const long = `${"x".repeat(300)} [[Y]] ${"z".repeat(300)}`;
    const c = contextLine(long, long.indexOf("[["), 60);
    expect(c.text.length).toBeLessThanOrEqual(62);
    expect(c.text).toContain("[[Y]]");
  });
});

describe("tag tree", () => {
  it("nests tags and copies the core's counts", () => {
    const tree = buildTagTree([tag("project", 5, 5), tag("project/design", 2, 1), tag("daily", 3, 3), tag("Zed")]);
    expect(tree.map((n) => n.segment)).toEqual(["daily", "project", "Zed"]);
    const project = tree[1];
    expect(project?.count).toBe(5);
    expect(project?.children.map((c) => [c.segment, c.name, c.count])).toEqual([["design", "project/design", 2]]);
  });
  it("makes a node for a parent the list lacks, with no count", () => {
    const tree = buildTagTree([tag("a/b/c")]);
    expect(tree[0]?.children[0]?.children[0]?.name).toBe("a/b/c");
    expect(tree[0]?.count).toBe(0);
  });
  it("hides the children of collapsed nodes", () => {
    const tree = buildTagTree([tag("a"), tag("a/b"), tag("a/b/c"), tag("z")]);
    expect(visibleTags(tree, new Set()).map((r) => [r.node.name, r.depth])).toEqual([["a", 0], ["a/b", 1], ["a/b/c", 2], ["z", 0]]);
    expect(visibleTags(tree, new Set(["a"])).map((r) => r.node.name)).toEqual(["a", "z"]);
  });
});

describe("aliases and outline", () => {
  it("sorts aliases without regard to case", () => {
    const a = (alias: string, path: string) => ({ alias, id: "1", path });
    expect(sortAliases([a("b", "x.md"), a("A", "y.md"), a("a", "x.md")]).map((x) => x.alias + x.path)).toEqual(["ax.md", "Ay.md", "bx.md"]);
  });
  it("indents headings relative to the shallowest", () => {
    const h = (level: number, text: string): Heading => ({ level, text, span });
    expect(outlineRows([h(2, "A"), h(3, "B"), h(2, "C")]).map((r) => r.depth)).toEqual([0, 1, 0]);
    expect(outlineRows([])).toEqual([]);
  });
});

describe("snippets", () => {
  it("cuts a snippet into marked and plain runs", () => {
    expect(markSegments({ text: "a Plan b", marks: [{ start: 2, end: 6 }] })).toEqual([
      { text: "a ", marked: false },
      { text: "Plan", marked: true },
      { text: " b", marked: false },
    ]);
    expect(markSegments({ text: "x", marks: [] })).toEqual([{ text: "x", marked: false }]);
  });
});

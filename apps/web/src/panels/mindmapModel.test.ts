import { describe, expect, it } from "vitest";
import type { Heading } from "../core/protocol.gen.ts";
import { escapeNodeText, mindmapSource } from "./mindmapModel.ts";

const span = { start: 0, end: 1, line: 1 };
const h = (level: number, text: string): Heading => ({ level, text, span });

describe("mindmapSource", () => {
  it("is null for a note with no headings", () => {
    expect(mindmapSource("Empty", [])).toBeNull();
  });

  it("nests headings under the root by level", () => {
    expect(mindmapSource("Plan", [h(1, "A"), h(2, "A1"), h(2, "A2"), h(1, "B")])).toBe(
      ['mindmap', '  root(("Plan"))', '    n0["A"]', '      n1["A1"]', '      n2["A2"]', '    n3["B"]', ""].join("\n"),
    );
  });

  it("nests one step for a skipped level", () => {
    const src = mindmapSource("N", [h(1, "A"), h(3, "C"), h(2, "B")]) ?? "";
    expect(src.split("\n").slice(2)).toEqual(['    n0["A"]', '      n1["C"]', '      n2["B"]', ""]);
  });

  it("puts a note that starts below H1 at the top and handles a shallower heading later", () => {
    const src = mindmapSource("N", [h(3, "x"), h(2, "y"), h(4, "z")]) ?? "";
    expect(src.split("\n").slice(2)).toEqual(['    n0["x"]', '    n1["y"]', '      n2["z"]', ""]);
  });

  it("names empty headings and an empty note name", () => {
    const src = mindmapSource("", [h(1, "  ")]) ?? "";
    expect(src).toContain('root(("Note"))');
    expect(src).toContain('n0["(untitled)"]');
  });

  it("follows edits to the outline", () => {
    const before = [h(1, "Intro"), h(2, "Goals")];
    const a = mindmapSource("N", before);
    expect(mindmapSource("N", [...before])).toBe(a); // same outline, same text: nothing to redraw
    const renamed = mindmapSource("N", [h(1, "Intro"), h(2, "Aims")]);
    expect(renamed).not.toBe(a);
    expect(renamed).toContain('n1["Aims"]');
    const added = mindmapSource("N", [...before, h(2, "Risks")]);
    expect(added).toContain('      n2["Risks"]');
    const promoted = mindmapSource("N", [h(1, "Intro"), h(1, "Goals")]);
    expect(promoted).toContain('    n1["Goals"]');
    expect(mindmapSource("N", [])).toBeNull(); // every heading deleted
  });
});

describe("escapeNodeText", () => {
  it("writes characters that would end or alter a node as entity codes", () => {
    expect(escapeNodeText('say "hi" & <b>#1</b>')).toBe("say #quot;hi#quot; #amp; #lt;b#gt;#35;1#lt;/b#gt;");
  });
  it("keeps brackets, parentheses and emoji, which are text inside quotes", () => {
    expect(escapeNodeText("a (b) [c] {d} ]] )) 😀 ✓")).toBe("a (b) [c] {d} ]] )) 😀 ✓");
  });
  it("turns line breaks into spaces", () => {
    expect(escapeNodeText("a\nb\r\nc")).toBe("a b c");
  });
  it("cannot break out of the node", () => {
    const src = mindmapSource("N", [h(1, '"] ))\n    evil["x')]) ?? "";
    expect(src.split("\n").filter((l) => l.trim() !== "")).toHaveLength(3);
  });
});

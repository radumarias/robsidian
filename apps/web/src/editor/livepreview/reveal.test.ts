import { EditorSelection } from "@codemirror/state";
import { describe, expect, it } from "vitest";
import { stateFrom } from "../testing.ts";
import { isRevealed, selectionTouches, selectionTouchesLines } from "./reveal.ts";

// `stateFrom` markers: `¦` is a cursor, `«…»` a selection.
const span = (doc: string, part: string): [number, number] => {
  const from = doc.indexOf(part);
  if (from < 0) throw new Error(`${part} not in ${doc}`);
  return [from, from + part.length];
};

/** Whether the rule reveals `part` (the first occurrence, markers removed) in the marked document. */
function revealed(rule: "node" | "lines" | "never", marked: string, part: string): boolean {
  const state = stateFrom(marked);
  const [from, to] = span(state.doc.toString(), part);
  return isRevealed(rule, state, from, to);
}

describe("selectionTouches", () => {
  const sel = (...ranges: [number, number][]) => EditorSelection.create(ranges.map(([a, h]) => EditorSelection.range(a, h)));

  it("counts both ends of the range", () => {
    expect(selectionTouches(sel([5, 5]), 5, 10)).toBe(true);
    expect(selectionTouches(sel([10, 10]), 5, 10)).toBe(true);
    expect(selectionTouches(sel([4, 4]), 5, 10)).toBe(false);
    expect(selectionTouches(sel([11, 11]), 5, 10)).toBe(false);
  });

  it("counts a selection that overlaps or contains the range", () => {
    expect(selectionTouches(sel([0, 6]), 5, 10)).toBe(true);
    expect(selectionTouches(sel([0, 20]), 5, 10)).toBe(true);
    expect(selectionTouches(sel([20, 8]), 5, 10)).toBe(true);
    expect(selectionTouches(sel([0, 4]), 5, 10)).toBe(false);
  });

  it("checks every range of a multiple selection", () => {
    expect(selectionTouches(sel([0, 0], [30, 30]), 5, 10)).toBe(false);
    expect(selectionTouches(sel([0, 0], [7, 7], [30, 30]), 5, 10)).toBe(true);
  });
});

describe("reveal rule: node (inline elements)", () => {
  it("reveals the element under the cursor only", () => {
    expect(revealed("node", "a **b¦old** and *it*", "**bold**")).toBe(true);
    expect(revealed("node", "a **b¦old** and *it*", "*it*")).toBe(false);
  });

  it("reveals when the cursor is right before or right after the element", () => {
    expect(revealed("node", "a ¦**bold** b", "**bold**")).toBe(true);
    expect(revealed("node", "a **bold**¦ b", "**bold**")).toBe(true);
    expect(revealed("node", "a¦ **bold** b", "**bold**")).toBe(false);
    expect(revealed("node", "a **bold** ¦b", "**bold**")).toBe(false);
  });

  it("does not reveal for a cursor elsewhere on the same line", () => {
    expect(revealed("node", "¦start **bold** end", "**bold**")).toBe(false);
  });

  it("reveals for a selection that crosses the element", () => {
    expect(revealed("node", "«a **bo»ld** b", "**bold**")).toBe(true);
    expect(revealed("node", "«a» **bold** b", "**bold**")).toBe(false);
  });

  it("reveals under any of several cursors", () => {
    expect(revealed("node", "¦x *a* y *b¦* z", "*b*")).toBe(true);
    expect(revealed("node", "¦x *a* y *b¦* z", "*a*")).toBe(false);
  });
});

describe("reveal rule: lines (headings, blocks)", () => {
  it("reveals when the cursor is anywhere on the node's line", () => {
    expect(revealed("lines", "# Title is long¦\n\ntext", "# Title")).toBe(true);
    expect(revealed("lines", "¦# Title is long\n\ntext", "is long")).toBe(true);
    expect(revealed("lines", "# Title\n\ntext¦", "# Title")).toBe(false);
  });

  it("reveals a multi-line block from any of its lines, not from the next line", () => {
    const doc = "intro\n```\ncode¦ here\nmore\n```\nafter";
    expect(revealed("lines", doc, "```\ncode here\nmore\n```")).toBe(true);
    expect(revealed("lines", "intro\n```\ncode\nmore\n```¦\nafter", "```\ncode\nmore\n```")).toBe(true);
    expect(revealed("lines", "intro\n```\ncode\nmore\n```\n¦after", "```\ncode\nmore\n```")).toBe(false);
    expect(revealed("lines", "intro¦\n```\ncode\nmore\n```\nafter", "```\ncode\nmore\n```")).toBe(false);
  });

  it("handles an empty node at the end of a line", () => {
    const state = stateFrom("one\ntwo¦");
    expect(selectionTouchesLines(state, 7, 7)).toBe(true);
    expect(selectionTouchesLines(state, 0, 0)).toBe(false);
  });
});

describe("reveal rule: never", () => {
  it("never reveals", () => {
    expect(revealed("never", "**b¦old**", "**bold**")).toBe(false);
  });
});

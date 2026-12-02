import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { ensureSyntaxTree } from "@codemirror/language";
import { EditorState } from "@codemirror/state";
import { describe, expect, it } from "vitest";
import { findInlineClose, mathSyntax } from "./syntax.ts";

/** The math nodes of `doc` as `Name[text]`, children marks included as `Mark`. */
function nodes(doc: string): string[] {
  const state = EditorState.create({ doc, extensions: [markdown({ base: markdownLanguage, extensions: [mathSyntax] })] });
  const tree = ensureSyntaxTree(state, doc.length, 5000)!;
  const out: string[] = [];
  tree.iterate({
    enter(n) {
      if (n.name === "InlineMath" || n.name === "BlockMath") out.push(`${n.name}[${doc.slice(n.from, n.to)}]`);
    },
  });
  return out;
}

describe("inline math", () => {
  it("parses $x$ and $$x$$ in text", () => {
    expect(nodes("a $x^2$ b")).toEqual(["InlineMath[$x^2$]"]);
    expect(nodes("a $$x^2$$ b")).toEqual(["InlineMath[$$x^2$$]"]);
    expect(nodes("$a$ and $b$")).toEqual(["InlineMath[$a$]", "InlineMath[$b$]"]);
  });
  it("leaves currency alone", () => {
    expect(nodes("costs $5 and $10")).toEqual([]);
    expect(nodes("$5 and $10 and $x$")).toEqual(["InlineMath[$x$]"]);
    expect(nodes("it is $5.")).toEqual([]);
  });
  it("needs no space inside the delimiters", () => {
    expect(nodes("$ x$ and $x $")).toEqual([]);
    expect(nodes("$x$5")).toEqual([]);
  });
  it("honours escaped dollars", () => {
    expect(nodes("\\$x$ and \\$y\\$")).toEqual([]);
    expect(nodes("$a\\$b$")).toEqual(["InlineMath[$a\\$b$]"]);
  });
  it("is not found in code", () => {
    expect(nodes("`$x$` and `a $b$ c`")).toEqual([]);
    expect(nodes("```\n$x$\n$$\ny\n$$\n```")).toEqual([]);
  });
  it("stays on one line", () => {
    expect(nodes("a $x\ny$ b")).toEqual([]);
  });
  it("closes with the first $", () => {
    expect(findInlineClose("$a$ b $c$", 1)).toBe(2);
    expect(findInlineClose("$a b", 1)).toBe(-1);
  });
});

describe("block math", () => {
  it("parses a multi-line block", () => {
    expect(nodes("before\n\n$$\n\\int_0^1 x\\,dx\n$$\n\nafter")).toEqual(["BlockMath[$$\n\\int_0^1 x\\,dx\n$$]"]);
  });
  it("parses one line and a closing on the last text line", () => {
    expect(nodes("$$ x = 1 $$")).toEqual(["BlockMath[$$ x = 1 $$]"]);
    expect(nodes("$$ a\nb $$\ntext")).toEqual(["BlockMath[$$ a\nb $$]"]);
  });
  it("breaks a paragraph", () => {
    expect(nodes("text\n$$\nx\n$$")).toEqual(["BlockMath[$$\nx\n$$]"]);
  });
  it("is inline math when text follows the closing", () => {
    expect(nodes("$$x$$ is the formula")).toEqual(["InlineMath[$$x$$]"]);
  });
  it("ends an unclosed block at a blank line", () => {
    const state = EditorState.create({ doc: "$$\nx\n\n# Heading", extensions: [markdown({ base: markdownLanguage, extensions: [mathSyntax] })] });
    const names: string[] = [];
    ensureSyntaxTree(state, state.doc.length, 5000)!.iterate({ enter: (n) => void names.push(n.name) });
    expect(names).toContain("ATXHeading1");
    expect(nodes("$$\nx\n\n# Heading")).toEqual(["BlockMath[$$\nx]"]);
  });
});

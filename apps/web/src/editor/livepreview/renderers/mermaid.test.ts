import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { ensureSyntaxTree } from "@codemirror/language";
import { EditorSelection, EditorState } from "@codemirror/state";
import { describe, expect, it } from "vitest";
import { mathSyntax } from "../../math/syntax.ts";
import { collectBlocks, buildBlocks } from "../build.ts";
import { createRegistry } from "../registry.ts";
import { blockMathRenderer, inlineMathRenderer, mathHtml } from "./math.ts";
import { mermaidRenderer, sanitizeSvg } from "./mermaid.ts";

function blocks(doc: string, cursor?: number): number {
  const state = EditorState.create({
    doc,
    selection: cursor === undefined ? undefined : EditorSelection.single(cursor),
    extensions: [markdown({ base: markdownLanguage, extensions: [mathSyntax] })],
  });
  const registry = createRegistry([inlineMathRenderer, blockMathRenderer, mermaidRenderer]);
  const tree = ensureSyntaxTree(state, doc.length, 5000)!;
  const set = buildBlocks(state, collectBlocks(tree, registry));
  let n = 0;
  set.between(0, doc.length, () => void n++);
  return n;
}

describe("sanitizeSvg", () => {
  const wrap = (inner: string, attrs = "") => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10" ${attrs}>${inner}</svg>`;
  it("keeps drawing elements and CSS variables", () => {
    const out = sanitizeSvg(wrap('<g class="n"><rect x="1" fill="var(--c)"/><text>hi</text></g>', 'style="--a:var(--b)"')).outerHTML;
    expect(out).toContain("<rect");
    expect(out).toContain("hi");
    expect(out).toContain("--a:var(--b)");
  });
  it("drops scripts, handlers, foreign content, links and external urls", () => {
    const out = sanitizeSvg(
      wrap(
        '<script>alert(1)</script><foreignObject><div/></foreignObject><a href="javascript:x"><text>t</text></a><use href="#a"/><image href="https://e/x.png"/><rect onclick="x()" fill="url(https://e/x)" stroke="url(#ok)"/>',
        'onload="x()"',
      ),
    ).outerHTML;
    for (const bad of ["script", "foreignObject", "<a", "<use", "<image", "onclick", "onload", "https://", "javascript"]) expect(out).not.toContain(bad);
    expect(out).toContain('stroke="url(#ok)"');
  });
  it("rejects what is not an svg", () => {
    expect(() => sanitizeSvg("<div/>")).toThrow();
    expect(() => sanitizeSvg("<svg")).toThrow();
  });
});

describe("mathHtml", () => {
  it("shows KaTeX's error markup for bad LaTeX and does not throw", async () => {
    const katex = (await import("katex")).default;
    expect(mathHtml(katex, "\\frac{1", false)).toContain("katex-error");
    expect(mathHtml(katex, "x^2", false)).toContain("katex");
  });
});

describe("block renderers", () => {
  it("replaces closed math and mermaid blocks, but not source under the cursor", () => {
    const doc = "a\n\n$$\nx\n$$\n\n```mermaid\nflowchart LR\n A-->B\n```\n\n```js\nlet x\n```\n";
    expect(blocks(doc)).toBe(2);
    expect(blocks(doc, doc.indexOf("x\n$$"))).toBe(1);
    expect(blocks(doc, doc.indexOf("flowchart"))).toBe(1);
  });
  it("leaves unclosed math as source", () => {
    expect(blocks("$$\nx\n\nend")).toBe(0);
  });
});

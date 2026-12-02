import { ensureSyntaxTree } from "@codemirror/language";
import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { EditorSelection, EditorState } from "@codemirror/state";
import { describe, expect, it } from "vitest";
import { buildBlocks, collectBlocks } from "../build.ts";
import { createRegistry } from "../registry.ts";
import { calloutRenderer, calloutType, parseCalloutHead } from "./callouts.ts";
import { codeBlockRenderer, fenceInfo, fencedCodeText } from "./codeblocks.ts";

const registry = createRegistry([codeBlockRenderer, calloutRenderer]);

function build(doc: string, cursor = doc.length) {
  const state = EditorState.create({
    doc,
    selection: EditorSelection.cursor(cursor),
    extensions: [markdown({ base: markdownLanguage })],
  });
  const tree = ensureSyntaxTree(state, doc.length, 1000)!;
  const items = collectBlocks(tree, registry);
  const set = buildBlocks(state, items);
  const lines = new Map<number, string>();
  const widgets: { from: number; to: number; key: string }[] = [];
  const hidden: [number, number][] = [];
  set.between(0, doc.length, (from, to, d) => {
    const spec = d.spec as { class?: string; widget?: { key?: string } };
    if (from === to && spec.class) lines.set(from, spec.class);
    else if (spec.widget) widgets.push({ from, to, key: spec.widget.key ?? "" });
    else if (!spec.class) hidden.push([from, to]);
  });
  return { state, tree, lines, widgets, hidden };
}

describe("code blocks", () => {
  const doc = "intro\n\n```ts title=x\nconst a = 1;\nlet b;\n```\n\nafter";
  it("reads the fence", () => {
    const { state, tree } = build(doc, 0);
    let info;
    tree.iterate({ enter: (n) => { if (n.name === "FencedCode") { info = fenceInfo(state, n.node); expect(fencedCodeText(state, n.node)).toBe("const a = 1;\nlet b;"); } } });
    expect(info).toMatchObject({ language: "ts", openLine: 3, closeLine: 6 });
  });
  it("styles every line, replaces the opening fence and hides the closing one away from the cursor", () => {
    const r = build(doc, 0);
    expect([...r.lines.values()]).toEqual(["cm-lp-code cm-lp-code-start", "cm-lp-code", "cm-lp-code", "cm-lp-code cm-lp-code-end cm-lp-code-shut"]);
    expect(r.widgets.map((w) => w.key)).toEqual(["hidden:ts"]);
    expect(r.hidden).toHaveLength(1);
  });
  it("shows the fences when the cursor is inside", () => {
    const r = build(doc, doc.indexOf("const"));
    expect(r.widgets.map((w) => w.key)).toEqual(["raw:ts"]);
    expect(r.hidden).toHaveLength(0);
    expect([...r.lines.values()].some((c) => c.includes("shut"))).toBe(false);
  });
  it("leaves mermaid and math fences to their own renderers", () => {
    expect(build("```mermaid\ngraph TD\n```", 0).lines.size).toBe(0);
  });
  it("handles an unclosed fence", () => {
    const r = build("```js\nx", 0);
    expect(r.lines.size).toBe(2);
    expect(r.hidden).toHaveLength(0);
  });
});

describe("callouts", () => {
  it("maps aliases", () => {
    expect(calloutType("TLDR")).toBe("abstract");
    expect(calloutType("hint")).toBe("tip");
    expect(calloutType("cite")).toBe("quote");
    expect(calloutType("missing")).toBe("failure");
    expect(calloutType("whatever")).toBe("note");
  });
  it("parses the head", () => {
    expect(parseCalloutHead("> [!warning]- Careful now", 10)).toMatchObject({ type: "warning", fold: "-", title: "Careful now", foldAt: 22 });
    expect(parseCalloutHead(">[!tip]", 0)).toMatchObject({ type: "tip", fold: "", title: "Tip" });
    expect(parseCalloutHead("> just a quote", 0)).toBeNull();
  });
  const doc = "> [!info] Heads up\n> body one\n> body two\n\nplain";
  it("renders the title and hides quote marks", () => {
    const r = build(doc, doc.length);
    expect(r.widgets.map((w) => w.key)).toEqual(["info||Heads up"]);
    expect(r.hidden).toHaveLength(2);
    expect([...r.lines.values()].map((c) => c.split(" ").at(-1))).toEqual(["cm-lp-callout-first", "cm-lp-callout-info", "cm-lp-callout-last"]);
  });
  it("reveals the raw text when the cursor is inside", () => {
    const r = build(doc, 22);
    expect(r.widgets).toHaveLength(0);
    expect(r.hidden).toHaveLength(0);
  });
  it("collapses the body of a - callout", () => {
    const r = build("> [!note]- T\n> hidden\n\nz", 24);
    expect(r.widgets).toHaveLength(2);
    expect(r.lines.size).toBe(1);
  });
  it("ignores plain quotes", () => {
    expect(build("> quote", 0).lines.size).toBe(0);
  });
});

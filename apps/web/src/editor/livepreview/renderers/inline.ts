import type { SyntaxNode } from "@lezer/common";
import type { RenderContext, SyntaxRenderer } from "../registry.ts";
import { childrenNamed } from "./util.ts";

function hideMarks(node: SyntaxNode, markName: string, cx: RenderContext): void {
  for (const mark of childrenNamed(node, markName)) cx.hide(mark.from, mark.to);
}

/** `~~struck~~`: the `~~` marks are hidden unless the cursor touches the element; the line-through comes from the highlighter. */
export const strikethroughRenderer: SyntaxRenderer = {
  name: "strikethrough",
  nodes: ["Strikethrough"],
  reveal: "node",
  render(ref, cx) {
    if (!cx.revealed) hideMarks(ref.node, "StrikethroughMark", cx);
  },
};

/** `==highlighted==`: a background behind the text, the `==` marks hidden unless the cursor touches the element. */
export const highlightRenderer: SyntaxRenderer = {
  name: "highlight",
  nodes: ["Highlight"],
  reveal: "node",
  render(ref, cx) {
    cx.mark(ref.from, ref.to, "cm-lp-highlight");
    if (!cx.revealed) hideMarks(ref.node, "HighlightMark", cx);
  },
};

/** `` `code` ``: monospace on a tinted background, the backticks hidden unless the cursor touches the element. */
export const inlineCodeRenderer: SyntaxRenderer = {
  name: "inline-code",
  nodes: ["InlineCode"],
  reveal: "node",
  render(ref, cx) {
    cx.mark(ref.from, ref.to, "cm-lp-code");
    if (!cx.revealed) hideMarks(ref.node, "CodeMark", cx);
    // Nothing inside code is Markdown.
    return false;
  },
};

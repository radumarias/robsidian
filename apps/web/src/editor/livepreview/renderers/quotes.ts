import type { EditorState } from "@codemirror/state";
import type { SyntaxNode } from "@lezer/common";
import type { SyntaxRenderer } from "../registry.ts";
import { depthOf, skipSpaces } from "./util.ts";

/** A quote whose first line is `[!type]` is a callout, which has its own renderer. */
function isCallout(state: EditorState, quote: SyntaxNode): boolean {
  return /^>\s*\[!/.test(state.sliceDoc(quote.from, state.doc.lineAt(quote.from).to));
}

/**
 * Block quotes: every line of the quote gets a left bar; one more bar and indent for each
 * level of nesting. The quote text keeps its Markdown rendering.
 */
export const blockquoteRenderer: SyntaxRenderer = {
  name: "blockquote",
  nodes: ["Blockquote"],
  reveal: "never",
  render(ref, cx) {
    if (isCallout(cx.state, ref.node)) return;
    const level = Math.min(depthOf(ref.node, "Blockquote") + 1, 4);
    const doc = cx.state.doc;
    const last = doc.lineAt(ref.to).number;
    for (let n = doc.lineAt(ref.from).number; n <= last; n++) cx.line(doc.line(n).from, `cm-lp-q${level}`);
  },
};

/** The `>` that starts a quote line, and the space after it, hidden unless the cursor is on that line. */
export const quoteMarkRenderer: SyntaxRenderer = {
  name: "quote-mark",
  nodes: ["QuoteMark"],
  reveal: "lines",
  render(ref, cx) {
    // A mark on a continuation line of a paragraph is a child of the paragraph, not of the quote.
    let quote = ref.node.parent;
    while (quote && quote.name !== "Blockquote") quote = quote.parent;
    if (quote && isCallout(cx.state, quote)) return;
    if (cx.revealed) {
      cx.mark(ref.from, ref.to, "cm-lp-quote-mark");
      return;
    }
    cx.hide(ref.from, skipSpaces(cx.state.doc, ref.to, ref.to + 1));
  },
};

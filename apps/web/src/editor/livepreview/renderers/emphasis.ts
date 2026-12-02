import type { SyntaxRenderer } from "../registry.ts";

/**
 * Italic and bold: the `*`, `_`, `**` and `__` marks are hidden unless the cursor touches
 * that element. The text style comes from the syntax highlighter already.
 *
 * An example renderer that proves the framework. P1-06b owns the full inline set.
 */
export const emphasisRenderer: SyntaxRenderer = {
  name: "emphasis",
  nodes: ["Emphasis", "StrongEmphasis"],
  reveal: "node",
  render(ref, cx) {
    if (cx.revealed) return;
    for (let mark = ref.node.firstChild; mark; mark = mark.nextSibling) if (mark.name === "EmphasisMark") cx.hide(mark.from, mark.to);
  },
};

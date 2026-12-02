import type { SyntaxRenderer } from "../registry.ts";

/**
 * ATX headings (`# Title`): the line always carries `cm-lp-heading cm-lp-hN`; the `#` marks
 * and the space after them (and a closing `##` with the space before it) are hidden unless
 * the cursor is on the line. The heading font comes from the syntax highlighter.
 */
export const headingRenderer: SyntaxRenderer = {
  name: "heading",
  nodes: ["ATXHeading1", "ATXHeading2", "ATXHeading3", "ATXHeading4", "ATXHeading5", "ATXHeading6"],
  reveal: "lines",
  render(ref, cx) {
    const level = ref.name.charCodeAt(ref.name.length - 1) - 48;
    cx.line(ref.from, `cm-lp-heading cm-lp-h${level}`);
    if (cx.revealed) return;
    const doc = cx.state.doc;
    let first = true;
    for (let mark = ref.node.firstChild; mark; mark = mark.nextSibling) {
      if (mark.name !== "HeaderMark") continue;
      if (first) {
        let end = mark.to;
        while (end < ref.to && isSpace(doc.sliceString(end, end + 1))) end++;
        cx.hide(mark.from, end);
        first = false;
      } else {
        let start = mark.from;
        while (start > ref.from && isSpace(doc.sliceString(start - 1, start))) start--;
        cx.hide(start, mark.to);
      }
    }
  },
};

/**
 * Setext headings (a line of text underlined with `===` or `---`). The text lines are styled
 * as a heading; the underline cannot be hidden (it is a line of its own), so it is shrunk
 * and dimmed until the cursor is on the heading.
 */
export const setextHeadingRenderer: SyntaxRenderer = {
  name: "setext-heading",
  nodes: ["SetextHeading1", "SetextHeading2"],
  reveal: "lines",
  render(ref, cx) {
    const level = ref.name.charCodeAt(ref.name.length - 1) - 48;
    const doc = cx.state.doc;
    const last = doc.lineAt(ref.to).number;
    for (let n = doc.lineAt(ref.from).number; n < last; n++) cx.line(doc.line(n).from, `cm-lp-heading cm-lp-h${level}`);
    if (!cx.revealed) cx.line(doc.line(last).from, "cm-lp-setext-underline");
  },
};

function isSpace(ch: string): boolean {
  return ch === " " || ch === "\t";
}

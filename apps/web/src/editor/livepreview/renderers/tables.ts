import type { SyntaxRenderer } from "../registry.ts";
import { TableWidget } from "../tables/widget.ts";

/**
 * GFM tables. With the cursor outside, the table's lines are replaced by a rendered HTML
 * table (a block widget). With the cursor on any of its lines the raw Markdown shows, in a
 * monospace face, and the table commands in `../tables/commands.ts` apply. Only tables at the
 * top level of the document are rendered; one inside a quote or list item stays raw, since
 * its lines carry the container's markers.
 */
export const tableRenderer: SyntaxRenderer = {
  name: "table",
  nodes: ["Table"],
  kind: "block",
  reveal: "lines",
  render(ref, cx) {
    if (ref.node.parent?.name !== "Document") return;
    const doc = cx.state.doc;
    const first = doc.lineAt(ref.from);
    const last = doc.lineAt(ref.to);
    if (cx.revealed) {
      for (let n = first.number; n <= last.number; n++) cx.line(doc.line(n).from, "cm-lp-table-src");
      return;
    }
    // Rows = lines, less the delimiter row.
    cx.replaceBlock(first.from, last.to, new TableWidget(doc.sliceString(first.from, last.to), last.number - first.number));
  },
};

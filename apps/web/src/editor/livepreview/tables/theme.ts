import { EditorView } from "@codemirror/view";

/** Styles for rendered tables and for a table's raw lines while the cursor is in it. */
export const tableTheme = EditorView.theme({
  ".cm-lp-table-wrap": { overflowX: "auto", margin: "4px 0", cursor: "text" },
  ".cm-lp-table": { borderCollapse: "collapse", fontSize: "inherit", minWidth: "40%" },
  ".cm-lp-table th, .cm-lp-table td": {
    border: "1px solid var(--border)",
    padding: "4px 10px",
    verticalAlign: "top",
    lineHeight: "1.5",
  },
  ".cm-lp-table th": { backgroundColor: "var(--bg-secondary)", fontWeight: "700", textAlign: "left" },
  ".cm-lp-table .cm-lp-align-left": { textAlign: "left" },
  ".cm-lp-table .cm-lp-align-center": { textAlign: "center" },
  ".cm-lp-table .cm-lp-align-right": { textAlign: "right" },
  ".cm-lp-table code": { fontFamily: "var(--font-mono)", fontSize: "0.92em" },
  ".cm-lp-table .cm-lp-wikilink, .cm-lp-table .cm-lp-link": { color: "var(--accent)" },
  // The raw lines: monospace so that the padded pipes line up.
  ".cm-line.cm-lp-table-src": { fontFamily: "var(--font-mono)", fontSize: "0.92em", whiteSpace: "pre", overflowX: "auto" },
});

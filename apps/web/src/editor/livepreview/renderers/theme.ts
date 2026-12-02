import { EditorView } from "@codemirror/view";

/**
 * Styles for the inline renderers. Colors come from the shell's CSS variables, so light, dark
 * and user themes reach them. These are base styles: the editor's own theme can override them.
 */
export const inlineSyntaxTheme = EditorView.baseTheme({
  // Headings. The size and weight come from the syntax highlighter.
  ".cm-line.cm-lp-h1, .cm-line.cm-lp-h2": { paddingTop: "0.4em" },
  ".cm-line.cm-lp-h3": { paddingTop: "0.25em" },
  ".cm-content > .cm-line:first-child.cm-lp-heading": { paddingTop: "0" },
  ".cm-line.cm-lp-setext-underline": { color: "var(--text-muted)", fontSize: "0.6em", lineHeight: "1" },

  // Inline elements.
  ".cm-lp-code": {
    backgroundColor: "var(--bg-tertiary)",
    borderRadius: "3px",
    padding: "0.05em 0.3em",
  },
  ".cm-lp-highlight": {
    backgroundColor: "var(--highlight, rgba(255, 208, 0, 0.4))",
    borderRadius: "2px",
  },
  ".cm-lp-link": {
    color: "var(--accent)",
    textDecoration: "underline",
    textDecorationColor: "color-mix(in srgb, var(--accent) 50%, transparent)",
    textUnderlineOffset: "2px",
  },

  // Lists.
  ".cm-lp-bullet": {
    display: "inline-block",
    width: "1em",
    textAlign: "center",
    color: "var(--text-muted)",
    fontWeight: "700",
  },
  ".cm-lp-ordered, .cm-lp-list-mark": { color: "var(--text-muted)" },
  ".cm-lp-checkbox": {
    display: "inline-block",
    boxSizing: "border-box",
    position: "relative",
    width: "1.05em",
    height: "1.05em",
    marginRight: "0.35em",
    verticalAlign: "-0.17em",
    border: "1.5px solid var(--text-muted)",
    borderRadius: "50%",
    cursor: "pointer",
  },
  ".cm-lp-checkbox:hover": { borderColor: "var(--accent)" },
  ".cm-lp-checkbox.cm-lp-checked": { backgroundColor: "var(--accent)", borderColor: "var(--accent)" },
  ".cm-lp-checkbox.cm-lp-checked::after": {
    content: '""',
    position: "absolute",
    left: "0.3em",
    top: "0.12em",
    width: "0.22em",
    height: "0.45em",
    border: "solid var(--bg-primary)",
    borderWidth: "0 2px 2px 0",
    transform: "rotate(45deg)",
  },
  ".cm-lp-task-done": { color: "var(--text-muted)", textDecoration: "line-through" },
  ".cm-lp-task-source, .cm-lp-task-status": { color: "var(--accent)", fontFamily: "var(--font-mono)", fontSize: "0.92em" },
  ".cm-lp-task-status": { backgroundColor: "var(--accent-soft)", borderRadius: "3px" },

  // Quotes: one bar per nesting level.
  ".cm-line.cm-lp-q1": { borderLeft: "3px solid var(--accent)", paddingLeft: "12px" },
  ".cm-line.cm-lp-q1.cm-lp-q2": { paddingLeft: "27px", background: "linear-gradient(var(--accent), var(--accent)) 15px 0 / 3px 100% no-repeat" },
  ".cm-line.cm-lp-q1.cm-lp-q2.cm-lp-q3": {
    paddingLeft: "42px",
    background: "linear-gradient(var(--accent), var(--accent)) 15px 0 / 3px 100% no-repeat, linear-gradient(var(--accent), var(--accent)) 30px 0 / 3px 100% no-repeat",
  },
  ".cm-lp-quote-mark": { color: "var(--text-muted)" },

  // Horizontal rules.
  ".cm-lp-hr": {
    display: "inline-block",
    width: "100%",
    height: "0",
    verticalAlign: "middle",
    borderTop: "2px solid var(--border)",
  },
  ".cm-lp-hr-source": { color: "var(--text-muted)" },
});

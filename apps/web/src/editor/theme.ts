import { HighlightStyle, syntaxHighlighting } from "@codemirror/language";
import { EditorView } from "@codemirror/view";
import { tags } from "@lezer/highlight";

/**
 * Colors, fonts and sizes come from the shell's CSS variables (styles/theme.css), so light,
 * dark and later user themes reach the editor without a second palette. The same CSS works in
 * a webview.
 */
export const editorTheme = EditorView.theme({
  "&": {
    height: "100%",
    color: "var(--text)",
    backgroundColor: "var(--bg-primary)",
    fontSize: "var(--font-size)",
  },
  "&.cm-focused": { outline: "none" },
  ".cm-scroller": { fontFamily: "var(--font-ui)", lineHeight: "1.6", overflow: "auto" },
  ".cm-content": {
    maxWidth: "720px",
    margin: "0 auto",
    padding: "8px 24px 40vh",
    caretColor: "var(--text)",
  },
  ".cm-line": { padding: "0" },
  ".cm-cursor, .cm-dropCursor": { borderLeftColor: "var(--text)" },
  ".cm-selectionBackground, &.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground": {
    background: "var(--accent-soft)",
  },
  ".cm-placeholder": { color: "var(--text-muted)" },
  ".cm-searchMatch": { backgroundColor: "var(--accent-soft)", outline: "1px solid var(--accent)" },
  ".cm-searchMatch.cm-searchMatch-selected": { backgroundColor: "var(--accent-soft)", outline: "2px solid var(--accent)" },
  ".cm-panels": {
    backgroundColor: "var(--bg-secondary)",
    color: "var(--text)",
    borderColor: "var(--border)",
  },
  ".cm-panels.cm-panels-top": { borderBottom: "1px solid var(--border)" },
  ".cm-panel.cm-search": { padding: "6px 10px" },
  ".cm-textfield": {
    backgroundColor: "var(--bg-primary)",
    color: "var(--text)",
    border: "1px solid var(--border)",
    borderRadius: "4px",
  },
  ".cm-textfield:focus": { outline: "2px solid var(--focus)" },
  ".cm-button": {
    backgroundImage: "none",
    backgroundColor: "var(--bg-tertiary)",
    color: "var(--text)",
    border: "1px solid var(--border)",
    borderRadius: "4px",
  },
  ".cm-tooltip": {
    backgroundColor: "var(--bg-secondary)",
    color: "var(--text)",
    border: "1px solid var(--border)",
  },
});

/** Markdown syntax colors. The markup characters (`**`, `#`, `[`) are dimmed, not hidden: Live Preview (P1-06) decides when to hide them. */
export const markdownHighlight = HighlightStyle.define([
  { tag: tags.heading1, fontWeight: "700", fontSize: "1.6em" },
  { tag: tags.heading2, fontWeight: "700", fontSize: "1.4em" },
  { tag: tags.heading3, fontWeight: "700", fontSize: "1.25em" },
  { tag: tags.heading4, fontWeight: "700", fontSize: "1.1em" },
  { tag: [tags.heading5, tags.heading6], fontWeight: "700" },
  { tag: tags.strong, fontWeight: "700" },
  { tag: tags.emphasis, fontStyle: "italic" },
  { tag: tags.strikethrough, textDecoration: "line-through" },
  { tag: [tags.link, tags.url], color: "var(--accent)" },
  { tag: tags.monospace, fontFamily: "var(--font-mono)", fontSize: "0.92em" },
  { tag: tags.quote, color: "var(--text-muted)" },
  { tag: [tags.processingInstruction, tags.contentSeparator, tags.comment], color: "var(--text-muted)" },
]);

export const editorThemeExtensions = [editorTheme, syntaxHighlighting(markdownHighlight)];

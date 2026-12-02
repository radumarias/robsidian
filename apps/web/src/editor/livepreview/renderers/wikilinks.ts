import { EditorView, WidgetType } from "@codemirror/view";
import type { SyntaxNode } from "@lezer/common";
import { linkNode } from "../../links/nodes.ts";
import { isUnresolved, resolutionOf, resolutions } from "../../links/state.ts";
import type { SyntaxRenderer } from "../registry.ts";
import { embedWidget } from "./embed-widgets.ts";
import { embedBlockRenderer, isBlockEmbed } from "./embeds.ts";

/** The `>` shown in place of the `#` of `[[Note#Heading]]`. */
class SeparatorWidget extends WidgetType {
  eq(other: WidgetType): boolean {
    return other instanceof SeparatorWidget;
  }
  toDOM(): HTMLElement {
    const el = document.createElement("span");
    el.className = "cm-lp-wikilink-sep";
    el.textContent = " > ";
    return el;
  }
}
const separator = new SeparatorWidget();

/**
 * `[[Note]]`, `[[Note|shown]]`, `[[Note#Heading]]`, `[[#Heading]]`: the brackets are hidden and
 * the shown text is the alias, or the target (`Note > Heading`). A link the core says names no
 * file is drawn dimmed and dashed. The whole text shows while the cursor touches the link.
 */
export const wikilinkRenderer: SyntaxRenderer = {
  name: "wikilink",
  nodes: ["WikiLink"],
  reveal: "node",
  render(ref, cx) {
    const link = linkNode(cx.state, ref.node);
    const open = ref.node.firstChild;
    const close = ref.node.lastChild;
    if (!link?.wiki || !open || !close) return false;
    const { wiki, innerFrom, innerTo } = link;
    const cls = isUnresolved(cx.state, link.target) ? "cm-lp-wikilink cm-lp-unresolved" : "cm-lp-wikilink";
    if (cx.revealed) {
      cx.mark(open.from, open.to, "cm-lp-wikilink-mark");
      cx.mark(innerFrom, innerTo, cls);
      cx.mark(close.from, close.to, "cm-lp-wikilink-mark");
      return false;
    }
    cx.hide(open.from, open.to);
    if (wiki.alias) {
      const aliasFrom = innerFrom + wiki.pipe + 1;
      cx.hide(innerFrom, aliasFrom);
      cx.mark(aliasFrom, innerTo, cls);
    } else {
      if (wiki.hash >= 0) {
        const at = innerFrom + wiki.hash;
        if (link.target.path) cx.replace(at, at + 1, separator);
        else cx.hide(innerFrom, at + 1);
      }
      cx.mark(innerFrom, innerTo, cls);
    }
    cx.hide(close.from, close.to);
    return false;
  },
};

/**
 * A Markdown link to a note, `[text](Note.md)`: drawn like any link by the link renderer, and
 * dimmed and dashed when the core says the note is not there.
 */
export const noteLinkRenderer: SyntaxRenderer = {
  name: "note-link",
  nodes: ["Link"],
  reveal: "never",
  render(ref, cx) {
    const link = linkNode(cx.state, ref.node);
    if (!link || !isUnresolved(cx.state, link.target)) return;
    const marks = ref.node.getChildren("LinkMark");
    const open = marks[0];
    const close = marks[1];
    if (open && close) cx.mark(open.to, close.from, "cm-lp-unresolved");
  },
};

/**
 * `![[Note]]`, `![[image.png|300]]`, `![[file.pdf]]` inside a line of text: an image is drawn in
 * place, anything else as a small box. An embed alone on its line is the block renderer's.
 */
export const embedRenderer: SyntaxRenderer = {
  name: "embed",
  nodes: ["WikiEmbed"],
  reveal: "node",
  render(ref, cx) {
    const link = linkNode(cx.state, ref.node);
    if (!link?.wiki) return false;
    const node: SyntaxNode = ref.node;
    const blockLevel = isBlockEmbed(cx.state.doc, node);
    const revealed = blockLevel ? cx.touchesLines(node.parent!.from, node.parent!.to) : cx.revealed;
    if (revealed) {
      const open = node.firstChild;
      const close = node.lastChild;
      if (open && close) {
        cx.mark(open.from, open.to, "cm-lp-wikilink-mark");
        cx.mark(link.innerFrom, link.innerTo, isUnresolved(cx.state, link.target) ? "cm-lp-wikilink cm-lp-unresolved" : "cm-lp-wikilink");
        cx.mark(close.from, close.to, "cm-lp-wikilink-mark");
      }
      return false;
    }
    if (blockLevel) return false;
    const revision = cx.state.field(resolutions, false)?.revision ?? 0;
    cx.replace(link.from, link.to, embedWidget(cx.state, link.target, link.wiki, resolutionOf(cx.state, link.target), revision, false));
    return false;
  },
};

export { embedBlockRenderer };

/** Styles of the link and embed renderers. */
export const wikilinkTheme = EditorView.baseTheme({
  ".cm-lp-wikilink": {
    color: "var(--accent)",
    textDecoration: "underline",
    textDecorationColor: "color-mix(in srgb, var(--accent) 50%, transparent)",
    textUnderlineOffset: "2px",
  },
  ".cm-lp-wikilink-mark": { color: "var(--text-muted)" },
  ".cm-lp-wikilink-sep": { color: "var(--text-muted)" },
  ".cm-lp-unresolved": {
    color: "var(--text-muted)",
    textDecoration: "underline dashed",
    textDecorationColor: "var(--text-muted)",
    textUnderlineOffset: "2px",
  },
  ".cm-lp-embed-chip": {
    display: "inline-block",
    padding: "0 0.4em",
    border: "1px solid var(--border)",
    borderRadius: "4px",
    backgroundColor: "var(--bg-secondary)",
    color: "var(--accent)",
    fontSize: "0.9em",
    cursor: "pointer",
  },
  ".cm-lp-embed-chip.cm-lp-unresolved, .cm-lp-embed-chip.cm-lp-embed-pending": { color: "var(--text-muted)" },
  ".cm-lp-embed-block": { display: "block" },
  ".cm-lp-embed-image img": { maxWidth: "100%", height: "auto", verticalAlign: "middle" },
  ".cm-lp-embed-image.cm-lp-embed-block": { padding: "4px 0" },
  ".cm-lp-embed-placeholder": {
    display: "flex",
    gap: "0.75em",
    alignItems: "baseline",
    margin: "4px 0",
    padding: "0.5em 0.75em",
    border: "1px solid var(--border)",
    borderRadius: "6px",
    backgroundColor: "var(--bg-secondary)",
    cursor: "pointer",
  },
  ".cm-lp-embed-placeholder .cm-lp-embed-kind": { fontWeight: "600", color: "var(--text-muted)" },
  ".cm-lp-embed-placeholder .cm-lp-embed-detail": { overflowWrap: "anywhere" },
  ".cm-lp-embed-placeholder.cm-lp-unresolved": { borderStyle: "dashed", color: "var(--text-muted)", textDecoration: "none" },
  ".cm-lp-embed-note": {
    margin: "4px 0",
    padding: "0.25em 0.9em 0.4em",
    borderLeft: "3px solid var(--accent)",
    borderRadius: "0 4px 4px 0",
    backgroundColor: "var(--bg-secondary)",
    cursor: "pointer",
  },
  ".cm-lp-embed-title": {
    display: "block",
    fontSize: "0.8em",
    fontWeight: "600",
    color: "var(--text-muted)",
    textDecoration: "none",
  },
  ".cm-lp-embed-title:hover": { color: "var(--accent)" },
  ".cm-lp-embed-body .cm-editor": { height: "auto", backgroundColor: "transparent" },
  ".cm-lp-embed-body .cm-content": { maxWidth: "none", margin: "0", padding: "2px 0" },
  ".cm-lp-embed-body .cm-scroller": { overflow: "visible" },
  ".cm-lp-embed-body pre": { margin: "0", whiteSpace: "pre-wrap" },
});

import { syntaxTree } from "@codemirror/language";
import type { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import type { SyntaxNode } from "@lezer/common";
import type { SyntaxRenderer } from "../registry.ts";
import { childrenNamed } from "./util.ts";

/**
 * `[text](url "title")`: the text is shown styled as a link; `[`, and `](url "title")` are
 * hidden unless the cursor touches the link. Reference links (`[text][ref]`) and shortcut
 * references (`[text]`) are left as written: they have no URL of their own to hide.
 */
export const linkRenderer: SyntaxRenderer = {
  name: "link",
  nodes: ["Link"],
  reveal: "node",
  render(ref, cx) {
    const marks = childrenNamed(ref.node, "LinkMark");
    const open = marks[0];
    const close = marks[1];
    if (marks.length < 4 || !open || !close) return;
    cx.mark(open.to, close.from, "cm-lp-link");
    if (cx.revealed) return;
    cx.hide(open.from, open.to);
    cx.hide(close.from, ref.to);
  },
};

/** `<https://example.com>`: the angle brackets are hidden unless the cursor touches the link. */
export const autolinkRenderer: SyntaxRenderer = {
  name: "autolink",
  nodes: ["Autolink"],
  reveal: "node",
  render(ref, cx) {
    const url = ref.node.getChild("URL");
    if (!url) return;
    cx.mark(url.from, url.to, "cm-lp-link");
    if (cx.revealed) return;
    for (const mark of childrenNamed(ref.node, "LinkMark")) cx.hide(mark.from, mark.to);
    return false;
  },
};

/** A bare `https://example.com` or `www.example.com` in text. */
export const bareUrlRenderer: SyntaxRenderer = {
  name: "bare-url",
  nodes: ["URL"],
  reveal: "never",
  render(ref, cx) {
    const parent = ref.node.parent?.name;
    // The URL of a link or an image is part of that element's syntax, not a link of its own.
    if (parent === "Link" || parent === "Image" || parent === "Autolink") return;
    cx.mark(ref.from, ref.to, "cm-lp-link");
  },
};

// ---- Opening a link ---------------------------------------------------------------------------

/** URL schemes a click may open. Anything else (`javascript:`, `data:`, a note path) is left alone. */
const OPENABLE = /^(https?:|mailto:|tel:)/i;

/**
 * The URL of the Markdown link at `pos`: an inline link's text or URL, an autolink or a bare
 * URL. `null` when `pos` is not on one, or the URL is not one a click may open.
 */
export function linkAt(state: EditorState, pos: number): string | null {
  const tree = syntaxTree(state);
  for (const side of [-1, 1] as const) {
    for (let node: SyntaxNode | null = tree.resolveInner(pos, side); node; node = node.parent) {
      const url = urlOf(state, node);
      if (url !== undefined) return url && OPENABLE.test(url) ? url : null;
      if (node.name === "Paragraph" || node.name === "Document") break;
    }
  }
  return null;
}

/** The URL if `node` is a link-like node: `undefined` when it is not one. */
function urlOf(state: EditorState, node: SyntaxNode): string | null | undefined {
  switch (node.name) {
    case "Link": {
      if (childrenNamed(node, "LinkMark").length < 4) return undefined;
      const url = node.getChild("URL");
      return url ? clean(state.sliceDoc(url.from, url.to)) : null;
    }
    case "Autolink":
    case "URL": {
      const url = node.name === "URL" ? node : node.getChild("URL");
      return url ? clean(state.sliceDoc(url.from, url.to)) : null;
    }
    default:
      return undefined;
  }
}

function clean(raw: string): string {
  const url = raw.startsWith("<") && raw.endsWith(">") ? raw.slice(1, -1) : raw;
  return /^www\./i.test(url) ? `https://${url}` : url;
}

/** What opens a URL. Replaceable in tests. */
export const linkOpener = {
  open(url: string): void {
    window.open(url, "_blank", "noopener,noreferrer");
  },
};

/** Mod-click (Ctrl, or Cmd on a Mac) on a link opens it; a plain click only moves the cursor, which reveals the syntax. */
export const linkClick = EditorView.domEventHandlers({
  mousedown(event, view) {
    if (event.button !== 0 || !(event.ctrlKey || event.metaKey)) return false;
    const pos = view.posAtCoords({ x: event.clientX, y: event.clientY });
    if (pos === null) return false;
    const url = linkAt(view.state, pos);
    if (!url) return false;
    event.preventDefault();
    linkOpener.open(url);
    return true;
  },
});

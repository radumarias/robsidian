import { HighlightStyle, syntaxHighlighting, syntaxTree } from "@codemirror/language";
import type { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import type { SyntaxNode } from "@lezer/common";
import { tags } from "@lezer/highlight";
import type { SyntaxRenderer } from "../registry.ts";
import { LivePreviewWidget } from "../widget.ts";
import { queryBlockSource } from "./query.ts";

/** Fence languages another renderer turns into a diagram or a formula; this one leaves them alone. */
const OTHER_RENDERERS = new Set(["mermaid", "math", "latex", "tex"]);

/** What a fenced code block is made of, read from the Lezer tree. */
export interface FenceInfo {
  /** The info string's first word, lower-cased: `js` for "```JS title=x". Empty when none. */
  language: string;
  /** Line number of the opening fence. */
  openLine: number;
  /** Line number of the closing fence, or null when the block is not closed. */
  closeLine: number | null;
  /** Offset where the opening fence starts, after any quote or list prefix. */
  fenceFrom: number;
  /** Offset where the closing fence starts, or null when not closed. */
  closeFrom: number | null;
}

export function fenceInfo(state: EditorState, node: SyntaxNode): FenceInfo {
  const doc = state.doc;
  let language = "";
  let closeFrom: number | null = null;
  let marks = 0;
  for (let c = node.firstChild; c; c = c.nextSibling) {
    if (c.name === "CodeInfo") language = doc.sliceString(c.from, c.to).trim().split(/\s+/)[0]?.toLowerCase() ?? "";
    else if (c.name === "CodeMark" && ++marks === 2) closeFrom = c.from;
  }
  return {
    language,
    openLine: doc.lineAt(node.from).number,
    closeLine: closeFrom === null ? null : doc.lineAt(closeFrom).number,
    fenceFrom: node.from,
    closeFrom,
  };
}

/** The code between the fences, as the copy button copies it. A quote or list prefix on the lines is removed. */
export function fencedCodeText(state: EditorState, node: SyntaxNode): string {
  const doc = state.doc;
  const info = fenceInfo(state, node);
  const last = info.closeLine === null ? doc.lineAt(node.to).number : info.closeLine - 1;
  const prefix = info.fenceFrom - doc.line(info.openLine).from;
  const out: string[] = [];
  for (let n = info.openLine + 1; n <= last; n++) {
    const line = doc.line(n);
    out.push(doc.sliceString(Math.min(line.from + prefix, line.to), line.to));
  }
  return out.join("\n");
}

const SVG = (inner: string) =>
  `<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${inner}</svg>`;
const COPY_ICON = SVG('<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h9"/>');
const CHECK_ICON = SVG('<path d="M5 13l4 4L19 7"/>');

/**
 * The opening fence's stand-in: the language label and a copy button. With the fence shown
 * (cursor in the block) only the button is drawn, after the raw fence text.
 */
export class CodeHeaderWidget extends LivePreviewWidget {
  constructor(
    readonly language: string,
    readonly raw: boolean,
  ) {
    super();
  }

  get key(): string {
    return `${this.raw ? "raw" : "hidden"}:${this.language}`;
  }

  toDOM(view: EditorView): HTMLElement {
    const root = document.createElement("span");
    root.className = this.raw ? "cm-lp-code-header cm-lp-code-header-raw" : "cm-lp-code-header";
    const name = document.createElement("span");
    name.className = "cm-lp-code-lang";
    if (!this.raw) name.textContent = this.language;
    root.append(name);
    const button = document.createElement("button");
    button.type = "button";
    button.className = "cm-lp-code-copy";
    button.title = "Copy code";
    button.setAttribute("aria-label", "Copy code");
    button.innerHTML = COPY_ICON;
    button.addEventListener("click", (e) => {
      e.preventDefault();
      const node = findFenced(view.state, view.posAtDOM(root));
      if (!node || !navigator.clipboard) return;
      void navigator.clipboard.writeText(fencedCodeText(view.state, node)).then(() => {
        button.innerHTML = CHECK_ICON;
        button.classList.add("cm-lp-copied");
        setTimeout(() => {
          button.innerHTML = COPY_ICON;
          button.classList.remove("cm-lp-copied");
        }, 1200);
      });
    });
    root.append(button);
    return root;
  }

  /** Clicks on the button are the widget's; clicks elsewhere on the header put the cursor in the block. */
  ignoreEvent(event: Event): boolean {
    return (event.target as Element | null)?.closest?.("button") != null;
  }
}

function findFenced(state: EditorState, pos: number): SyntaxNode | null {
  for (let n: SyntaxNode | null = syntaxTree(state).resolveInner(pos, 1); n; n = n.parent) if (n.name === "FencedCode") return n;
  return null;
}

/**
 * Fenced code. Every line gets the block background; the opening fence becomes a header with
 * the language and a copy button and the closing fence collapses, until the cursor is on any
 * line of the block, which shows both fences dimmed. Highlighting by language comes from the
 * Markdown parser's nested languages (`markdown({ codeLanguages })`), loaded on demand.
 */
export const codeBlockRenderer: SyntaxRenderer = {
  name: "code-block",
  nodes: ["FencedCode"],
  kind: "block",
  reveal: "lines",
  render(ref, cx) {
    const info = fenceInfo(cx.state, ref.node);
    if (OTHER_RENDERERS.has(info.language)) return;
    // A `query` block drawn as results (not while its source is shown) is the query renderer's.
    if (info.language === "query" && !cx.revealed && queryBlockSource(cx.state, ref.node) !== null) return;
    const doc = cx.state.doc;
    const first = info.openLine;
    const last = doc.lineAt(ref.to).number;
    for (let n = first; n <= last; n++) {
      let cls = n === first ? "cm-lp-code cm-lp-code-start" : n === last ? "cm-lp-code cm-lp-code-end" : "cm-lp-code";
      if (n === info.closeLine && !cx.revealed) cls += " cm-lp-code-shut";
      cx.line(doc.line(n).from, cls);
    }
    const open = doc.line(first);
    if (cx.revealed) {
      cx.mark(info.fenceFrom, open.to, "cm-lp-code-fence");
      if (info.closeFrom !== null) cx.mark(info.closeFrom, doc.lineAt(info.closeFrom).to, "cm-lp-code-fence");
      cx.widget(open.to, new CodeHeaderWidget(info.language, true), 1);
      return;
    }
    cx.replace(info.fenceFrom, open.to, new CodeHeaderWidget(info.language, false));
    if (info.closeFrom !== null) cx.hide(info.closeFrom, doc.lineAt(info.closeFrom).to);
  },
};

/** Syntax colours for code in fences. `light-dark()` follows the shell's `color-scheme`. */
export const codeHighlight = HighlightStyle.define([
  { tag: [tags.keyword, tags.modifier, tags.operatorKeyword, tags.controlKeyword], color: "light-dark(#a626a4, #c678dd)" },
  { tag: [tags.string, tags.special(tags.string), tags.regexp], color: "light-dark(#3f8a3d, #98c379)" },
  { tag: [tags.number, tags.bool, tags.null, tags.atom], color: "light-dark(#a35f00, #d19a66)" },
  { tag: [tags.function(tags.variableName), tags.function(tags.propertyName)], color: "light-dark(#3a6fe0, #61afef)" },
  { tag: [tags.typeName, tags.className, tags.namespace], color: "light-dark(#9a6a00, #e5c07b)" },
  { tag: [tags.propertyName, tags.attributeName], color: "light-dark(#8a5a00, #d19a66)" },
  { tag: [tags.tagName, tags.angleBracket], color: "light-dark(#d03a2e, #e06c75)" },
  { tag: [tags.operator, tags.punctuation], color: "var(--text-muted)" },
  { tag: [tags.meta, tags.documentMeta], color: "var(--text-muted)" },
  { tag: tags.invalid, color: "light-dark(#d03a2e, #e06c75)" },
]);

export const codeBlockTheme = [
  syntaxHighlighting(codeHighlight),
  EditorView.baseTheme({
    ".cm-lp-code": {
      backgroundColor: "var(--bg-secondary)",
      fontFamily: "var(--font-mono)",
      fontSize: "0.92em",
      padding: "0 12px",
      borderLeft: "1px solid var(--border)",
      borderRight: "1px solid var(--border)",
    },
    ".cm-lp-code-start": { borderTop: "1px solid var(--border)", borderRadius: "6px 6px 0 0", paddingTop: "2px" },
    ".cm-lp-code-end": { borderBottom: "1px solid var(--border)", borderRadius: "0 0 6px 6px", paddingBottom: "2px" },
    ".cm-lp-code-start.cm-lp-code-end": { borderRadius: "6px" },
    ".cm-lp-code-shut": { lineHeight: "0", fontSize: "0", height: "6px", paddingBottom: "0" },
    ".cm-lp-code-fence": { color: "var(--text-muted)" },
    ".cm-lp-code-header": {
      display: "inline-flex",
      width: "100%",
      verticalAlign: "top",
      alignItems: "center",
      justifyContent: "space-between",
      color: "var(--text-muted)",
      fontFamily: "var(--font-ui)",
      fontSize: "0.8em",
      lineHeight: "1.4",
    },
    ".cm-lp-code-header-raw": { display: "inline-flex", float: "right" },
    ".cm-lp-code-lang": { textTransform: "lowercase" },
    ".cm-lp-code-copy": {
      display: "inline-flex",
      alignItems: "center",
      padding: "2px 4px",
      color: "inherit",
      background: "transparent",
      border: "1px solid transparent",
      borderRadius: "4px",
      cursor: "pointer",
      "&:hover": { backgroundColor: "var(--bg-hover)", borderColor: "var(--border)" },
      "&.cm-lp-copied": { color: "var(--accent)" },
    },
  }),
];

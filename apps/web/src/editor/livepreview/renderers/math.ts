import type { EditorView } from "@codemirror/view";
import type { SyntaxNode } from "@lezer/common";
import type { SyntaxRenderer } from "../registry.ts";
import { LivePreviewWidget } from "../widget.ts";
import { placeCursorOnClick } from "./click-to-edit.ts";
import "./math.css";

/**
 * LaTeX in Live Preview: `$x$` and `$$x$$` inline, `$$ ... $$` as a block (the syntax is
 * in `editor/math/syntax.ts`), rendered with KaTeX. KaTeX and its stylesheet and fonts are
 * loaded on the first formula, not with the editor. Bad LaTeX shows KaTeX's red error text
 * for that formula; nothing throws. Clicking a formula, or moving the cursor into it,
 * shows the source.
 */

type Katex = typeof import("katex").default;

let katex: Katex | undefined;
let loading: Promise<Katex> | undefined;

/** Load KaTeX and its stylesheet once. */
export function loadKatex(): Promise<Katex> {
  loading ??= Promise.all([import("katex"), import("katex/dist/katex.min.css")]).then(([mod]) => (katex = mod.default));
  return loading;
}

const cache = new Map<string, string>();
const CACHE_LIMIT = 500;

/** KaTeX's HTML for `tex`, cached by source. LaTeX errors come back as KaTeX's error markup. */
export function mathHtml(k: Katex, tex: string, display: boolean): string {
  const key = (display ? "d" : "i") + tex;
  let html = cache.get(key);
  if (html === undefined) {
    try {
      html = k.renderToString(tex, { displayMode: display, throwOnError: false, strict: "ignore", trust: false, maxSize: 50, maxExpand: 1000 });
    } catch (error) {
      // Only a limit being hit (maxExpand) or an internal error gets here.
      const span = document.createElement("span");
      span.className = "katex-error";
      span.title = error instanceof Error ? error.message : String(error);
      span.textContent = tex;
      html = span.outerHTML;
    }
    if (cache.size >= CACHE_LIMIT) cache.delete(cache.keys().next().value as string);
    cache.set(key, html);
  }
  return html;
}

class MathWidget extends LivePreviewWidget {
  readonly key: string;
  constructor(
    readonly tex: string,
    readonly display: boolean,
  ) {
    super();
    this.key = (display ? "block:" : "inline:") + tex;
  }

  get estimatedHeight(): number {
    return this.display ? 52 : -1;
  }

  toDOM(view: EditorView): HTMLElement {
    const dom = document.createElement(this.display ? "div" : "span");
    dom.className = this.display ? "cm-lp-math-block" : "cm-lp-math-inline";
    if (katex) fill(dom, katex, this.tex, this.display);
    else {
      dom.classList.add("cm-lp-math-pending");
      dom.textContent = this.display ? `$$${this.tex}$$` : `$${this.tex}$`;
      void loadKatex().then(
        (k) => {
          dom.classList.remove("cm-lp-math-pending");
          fill(dom, k, this.tex, this.display);
          view.requestMeasure();
        },
        () => dom.classList.add("cm-lp-math-error"),
      );
    }
    placeCursorOnClick(dom, view);
    return dom;
  }

  ignoreEvent(): boolean {
    return false;
  }
}

function fill(dom: HTMLElement, k: Katex, tex: string, display: boolean): void {
  const html = mathHtml(k, tex, display);
  // KaTeX's own output for a string it escaped; `trust` is off, so there are no links or raw HTML.
  dom.innerHTML = html;
  dom.classList.toggle("cm-lp-math-error", html.includes("katex-error"));
}

/** The LaTeX between a node's two `MathMark` children, or null when it is not closed. */
function body(node: SyntaxNode, doc: { sliceString(from: number, to: number): string }): string | null {
  const open = node.firstChild;
  const close = node.lastChild;
  if (!open || !close || open === close || open.name !== "MathMark") return null;
  return doc.sliceString(open.to, close.from);
}

export const inlineMathRenderer: SyntaxRenderer = {
  name: "inline-math",
  nodes: ["InlineMath"],
  reveal: "node",
  render(ref, cx) {
    if (cx.revealed) return false;
    const doc = cx.state.doc;
    const tex = body(ref.node, doc);
    if (tex === null || tex.trim() === "" || doc.lineAt(ref.from).number !== doc.lineAt(ref.to).number) return false;
    cx.replace(ref.from, ref.to, new MathWidget(tex, false));
    return false;
  },
};

export const blockMathRenderer: SyntaxRenderer = {
  name: "block-math",
  nodes: ["BlockMath"],
  kind: "block",
  reveal: "lines",
  render(ref, cx) {
    if (cx.revealed) return;
    // Whole lines can be replaced only when the block is not inside a quote or list.
    if (ref.node.parent?.name !== "Document") return;
    const doc = cx.state.doc;
    const tex = body(ref.node, doc);
    if (tex === null || tex.trim() === "") return;
    cx.replaceBlock(doc.lineAt(ref.from).from, doc.lineAt(ref.to).to, new MathWidget(tex.trim(), true));
  },
};

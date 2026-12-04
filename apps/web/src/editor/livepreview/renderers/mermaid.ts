import type { EditorView } from "@codemirror/view";
import type { SyntaxNode } from "@lezer/common";
import type { SyntaxRenderer } from "../registry.ts";
import { LivePreviewWidget } from "../widget.ts";
import { placeCursorOnClick } from "./click-to-edit.ts";
import "./mermaid.css";

/**
 * Mermaid diagrams in Live Preview: a fenced block whose info string is `mermaid` is drawn
 * with Pele (the `pele` npm package, a dependency-free Mermaid renderer that returns SVG).
 * Pele loads on the first diagram, one chunk per diagram type. The SVG is sanitized with an
 * allow-list before it enters the page. A diagram that does not parse shows Pele's message
 * above its source. Moving the cursor onto the block, or clicking it, shows the source.
 */

const SVG_NS = "http://www.w3.org/2000/svg";

const TAGS = new Set([
  "svg", "g", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "text", "tspan",
  "defs", "marker", "title", "desc", "clippath", "lineargradient", "radialgradient", "stop",
]);

const ATTRS = new Set([
  "class", "id", "style", "viewbox", "width", "height", "x", "y", "x1", "x2", "y1", "y2", "cx", "cy", "r", "rx", "ry",
  "d", "points", "transform", "fill", "fill-opacity", "fill-rule", "stroke", "stroke-width", "stroke-opacity",
  "stroke-dasharray", "stroke-dashoffset", "stroke-linecap", "stroke-linejoin", "stroke-miterlimit", "opacity",
  "text-anchor", "dominant-baseline", "alignment-baseline", "font-size", "font-weight", "font-family", "font-style",
  "letter-spacing", "text-decoration", "dx", "dy", "role", "xmlns", "xml:space", "preserveaspectratio",
  "markerwidth", "markerheight", "refx", "refy", "orient", "markerunits", "clip-path", "offset", "stop-color",
  "stop-opacity", "gradientunits", "gradienttransform", "clippathunits", "data-id", "data-type", "textlength",
  "lengthadjust", "marker-start", "marker-mid", "marker-end", "display", "visibility",
]);

/** A value is safe when it cannot load anything or run anything: no scripts, no external `url(...)`. */
function safeValue(value: string): boolean {
  if (/javascript:|data:|vbscript:|expression\s*\(|@import|<|\\/i.test(value)) return false;
  for (const m of value.matchAll(/url\(\s*([^)]*)\)/gi)) if (!/^["']?#/.test((m[1] ?? "").trim())) return false;
  return true;
}

function copyAttrs(from: Element, to: Element): void {
  for (const attr of Array.from(from.attributes)) {
    const name = attr.name.toLowerCase();
    if (name.startsWith("on") || !safeValue(attr.value)) continue;
    if (!(ATTRS.has(name) || name.startsWith("aria-"))) continue;
    to.setAttribute(attr.name, attr.value);
  }
}

function copyNode(from: Element, into: Element, doc: Document): void {
  for (const child of Array.from(from.childNodes)) {
    if (child.nodeType === 3) {
      into.appendChild(doc.createTextNode(child.textContent ?? ""));
    } else if (child.nodeType === 1) {
      const el = child as Element;
      if (!TAGS.has(el.localName.toLowerCase()) || el.namespaceURI !== SVG_NS) continue;
      const copy = doc.createElementNS(SVG_NS, el.localName);
      copyAttrs(el, copy);
      copyNode(el, copy, doc);
      into.appendChild(copy);
    }
  }
}

/**
 * Rebuild an SVG string from an allow-list of elements and attributes: no `script`, `style`
 * element, `foreignObject`, `use`, `image`, links, event handlers, or `url()` to anything
 * but a local `#id`. Throws when the text is not an SVG document.
 */
export function sanitizeSvg(svg: string, doc: Document = document): SVGSVGElement {
  const parsed = new DOMParser().parseFromString(svg, "image/svg+xml");
  const root = parsed.documentElement;
  if (root.localName !== "svg" || root.namespaceURI !== SVG_NS || parsed.getElementsByTagName("parsererror").length > 0) throw new Error("the diagram is not valid SVG");
  const out = doc.createElementNS(SVG_NS, "svg");
  copyAttrs(root, out);
  copyNode(root, out, doc);
  return out as SVGSVGElement;
}

type Pele = typeof import("pele/lazy");
let peleLoad: Promise<Pele> | undefined;
const results = new Map<string, Promise<string>>();
const CACHE_LIMIT = 100;

/** The sanitized SVG markup for a diagram, cached by source. Rejects with Pele's error. */
export function renderDiagram(source: string): Promise<string> {
  const fontFamily = (typeof document !== "undefined" && getComputedStyle(document.documentElement).getPropertyValue("--font-ui").trim()) || "system-ui, sans-serif";
  const key = `${fontFamily}\n${source}`;
  let hit = results.get(key);
  if (!hit) {
    peleLoad ??= import("pele/lazy");
    hit = peleLoad
      .then((pele) => pele.renderAsync(source, { fontFamily }))
      .then((r) => sanitizeSvg(r.svg).outerHTML);
    if (results.size >= CACHE_LIMIT) results.delete(results.keys().next().value as string);
    results.set(key, hit);
    // A failure is cached too: it would only fail again. Edits change the key.
  }
  return hit;
}

class MermaidWidget extends LivePreviewWidget {
  readonly key: string;
  constructor(readonly source: string) {
    super();
    this.key = source;
  }

  get estimatedHeight(): number {
    return 160;
  }

  toDOM(view: EditorView): HTMLElement {
    const dom = document.createElement("div");
    dom.className = "cm-lp-mermaid";
    const pending = document.createElement("div");
    pending.className = "cm-lp-mermaid-pending";
    pending.textContent = this.source;
    dom.append(pending);
    renderDiagram(this.source).then(
      (markup) => {
        const svg = sanitizeSvg(markup);
        dom.replaceChildren(svg);
        view.requestMeasure();
      },
      (error: unknown) => {
        const box = document.createElement("div");
        box.className = "cm-lp-mermaid-error";
        const title = document.createElement("strong");
        title.textContent = "Diagram error";
        const message = document.createElement("div");
        message.textContent = error instanceof Error ? error.message : String(error);
        const src = document.createElement("pre");
        src.textContent = this.source;
        box.append(title, message, src);
        dom.replaceChildren(box);
        view.requestMeasure();
      },
    );
    placeCursorOnClick(dom, view);
    return dom;
  }

  ignoreEvent(): boolean {
    return false;
  }
}

/** The diagram text of a closed or unclosed ```mermaid block, or null when it is another block. */
function mermaidSource(node: SyntaxNode, doc: { sliceString(from: number, to: number): string }): string | null {
  const info = node.getChild("CodeInfo");
  if (!info || doc.sliceString(info.from, info.to).trim().split(/\s+/)[0]?.toLowerCase() !== "mermaid") return null;
  const text = node.getChild("CodeText");
  return text ? doc.sliceString(text.from, text.to) : "";
}

export const mermaidRenderer: SyntaxRenderer = {
  name: "mermaid",
  nodes: ["FencedCode"],
  kind: "block",
  reveal: "lines",
  render(ref, cx) {
    if (cx.revealed || ref.node.parent?.name !== "Document") return;
    const doc = cx.state.doc;
    const source = mermaidSource(ref.node, doc);
    if (source === null || source.trim() === "") return;
    cx.replaceBlock(doc.lineAt(ref.from).from, doc.lineAt(ref.to).to, new MermaidWidget(source));
  },
};

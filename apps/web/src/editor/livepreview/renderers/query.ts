import type { EditorState, Text } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import type { SyntaxNode } from "@lezer/common";
import { linkContext, type LinkHost } from "../../links/host.ts";
import type { SyntaxRenderer } from "../registry.ts";
import { LivePreviewWidget } from "../widget.ts";
import { placeCursorOnClick } from "./click-to-edit.ts";
import { LiveQuery, type QueryView } from "./query-live.ts";
import "./query.css";

/**
 * `query` blocks in Live Preview (row P5-02): a closed fenced block whose info string is
 * `query` is drawn as the list of notes its text finds, run through the core's `query` request
 * (docs/design/query-language.md, "Query blocks"). The file keeps the plain fenced block, which
 * Obsidian renders itself. The list asks again when the vault changes. A query that does not
 * parse shows its errors in the block. A click on a note opens it; a click anywhere else on the
 * block shows the source, as the cursor moving onto it does.
 */

/** What to undo when a widget's DOM goes away, by that DOM (equal widgets share their DOM). */
const cleanups = new WeakMap<HTMLElement, () => void>();

class QueryWidget extends LivePreviewWidget {
  readonly key: string;
  constructor(
    readonly source: string,
    private readonly host: () => LinkHost | null,
  ) {
    super();
    this.key = source;
  }

  get estimatedHeight(): number {
    return 64;
  }

  toDOM(view: EditorView): HTMLElement {
    const dom = document.createElement("div");
    dom.className = "cm-lp-query";
    dom.dataset["state"] = "loading";
    dom.setAttribute("role", "region");
    dom.setAttribute("aria-label", "Query results");
    const status = document.createElement("div");
    status.className = "cm-lp-query-count";
    status.textContent = "Searching…";
    dom.append(status);
    placeCursorOnClick(dom, view);
    const host = this.host();
    if (!host) return dom;
    const live = new LiveQuery(host, this.source, (v) => {
      draw(dom, v, host);
      view.requestMeasure();
    });
    cleanups.set(dom, () => live.dispose());
    live.start();
    return dom;
  }

  destroy(dom: HTMLElement): void {
    cleanups.get(dom)?.();
    cleanups.delete(dom);
  }
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls: string, text?: string): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
}

/** Replace the block's content with `view`. Text only: note names and messages are never markup. */
export function draw(dom: HTMLElement, view: QueryView, host: Pick<LinkHost, "open">): void {
  dom.dataset["state"] = view.kind === "hits" ? "ready" : view.kind;
  dom.classList.toggle("cm-lp-query-error", view.kind !== "hits");
  if (view.kind === "hits") {
    const count = el("div", "cm-lp-query-count", `${view.hits.length}${view.truncated ? "+" : ""} ${view.hits.length === 1 ? "note" : "notes"}`);
    if (view.hits.length === 0) {
      dom.replaceChildren(count, el("div", "cm-lp-query-empty", "No results"));
      return;
    }
    const list = el("ul", "cm-lp-query-list");
    for (const hit of view.hits) {
      const item = el("li", "cm-lp-query-item");
      const link = el("a", "cm-lp-query-hit", hit.title);
      link.href = "#";
      link.dataset["path"] = hit.path;
      link.title = hit.path;
      link.addEventListener("click", (e) => {
        e.preventDefault();
        e.stopPropagation();
        host.open(hit.path);
      });
      item.append(link);
      const slash = hit.path.lastIndexOf("/");
      if (slash > 0) item.append(el("span", "cm-lp-query-hit-dir", hit.path.slice(0, slash)));
      list.append(item);
    }
    dom.replaceChildren(count, list);
    if (view.truncated) dom.append(el("div", "cm-lp-query-more", "There may be more results than shown."));
    return;
  }
  if (view.kind === "error") {
    dom.replaceChildren(el("strong", "", "Query failed"), el("div", "", view.message));
    return;
  }
  const list = el("ul", "cm-lp-query-errors");
  for (const e of view.errors) list.append(el("li", "", e.message));
  dom.replaceChildren(el("strong", "", "Query error"), list);
}

/**
 * The query text of a closed top-level ```query block that Live Preview draws as results, or
 * null: another language, an unclosed fence (it would swallow the rest of the note while being
 * typed), an empty block, or an editor with no vault to ask.
 */
export function queryBlockSource(state: EditorState, node: SyntaxNode): string | null {
  if (node.parent?.name !== "Document") return null;
  const doc: Text = state.doc;
  const info = node.getChild("CodeInfo");
  if (!info || doc.sliceString(info.from, info.to).trim().split(/\s+/)[0]?.toLowerCase() !== "query") return null;
  let marks = 0;
  for (let c = node.firstChild; c; c = c.nextSibling) if (c.name === "CodeMark") marks++;
  if (marks < 2) return null;
  const ctx = state.facet(linkContext);
  if (!ctx?.host()) return null;
  const text = node.getChild("CodeText");
  const source = text ? doc.sliceString(text.from, text.to).trim() : "";
  return source === "" ? null : source;
}

export const queryRenderer: SyntaxRenderer = {
  name: "query",
  nodes: ["FencedCode"],
  kind: "block",
  reveal: "lines",
  render(ref, cx) {
    if (cx.revealed) return;
    const source = queryBlockSource(cx.state, ref.node);
    if (source === null) return;
    const host = cx.state.facet(linkContext)!.host;
    const doc = cx.state.doc;
    cx.replaceBlock(doc.lineAt(ref.from).from, doc.lineAt(ref.to).to, new QueryWidget(source, host));
  },
};

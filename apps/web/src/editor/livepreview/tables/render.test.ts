import { EditorSelection } from "@codemirror/state";
import { EditorView, runScopeHandlers } from "@codemirror/view";
import { afterEach, describe, expect, it } from "vitest";
import { createEditor, type EditorHandle } from "../../create.ts";
import { blockDecorations } from "../plugin.ts";
import { renderCell } from "./inline.ts";
import { TableWidget } from "./widget.ts";

const NOTE = ["Intro line", "", "| Name | Qty |", "|:-----|----:|", "| **Apple** | 3 |", "| [[Pear\\|the pear]] | `a\\|b` |", "", "After"].join("\n");

let editor: EditorHandle | undefined;
afterEach(() => {
  editor?.destroy();
  editor = undefined;
});

function open(doc: string, cursor = 0): EditorView {
  const parent = document.createElement("div");
  document.body.appendChild(parent);
  editor = createEditor({ parent, doc });
  editor.view.dispatch({ selection: EditorSelection.cursor(cursor) });
  return editor.view;
}

function widgets(view: EditorView): TableWidget[] {
  const out: TableWidget[] = [];
  view.state.field(blockDecorations).decorations.between(0, view.state.doc.length, (_f, _t, d) => {
    const w = (d.spec as { widget?: unknown }).widget;
    if (w instanceof TableWidget) out.push(w);
  });
  return out;
}

const html = (nodes: Node[]) => {
  const div = document.createElement("div");
  nodes.forEach((n) => div.appendChild(n));
  return div.innerHTML;
};

describe("table renderer", () => {
  it("replaces the table with a widget while the cursor is elsewhere", () => {
    const view = open(NOTE, 0);
    const [w] = widgets(view);
    expect(w).toBeDefined();
    expect(w!.source).toBe(NOTE.split("\n").slice(2, 6).join("\n"));
    expect(w!.rowCount).toBe(3);
  });

  it("shows the raw lines, with the source class, while the cursor is in the table", () => {
    const view = open(NOTE, NOTE.indexOf("Apple"));
    expect(widgets(view)).toHaveLength(0);
    view.requestMeasure();
    const classes = [...view.dom.querySelectorAll(".cm-lp-table-src")].length;
    expect(classes).toBe(4);
  });

  it("renders the widget as an HTML table with alignment and inline Markdown", () => {
    const view = open(NOTE, 0);
    const dom = widgets(view)[0]!.toDOM(view);
    const rows = [...dom.querySelectorAll("tr")].map((tr) => [...tr.children].map((c) => c.innerHTML));
    expect(rows).toEqual([
      ["Name", "Qty"],
      ["<strong>Apple</strong>", "3"],
      ['<span class="cm-lp-wikilink">the pear</span>', "<code>a|b</code>"],
    ]);
    const aligned = [...dom.querySelectorAll("th")].map((c) => c.className);
    expect(aligned).toEqual(["cm-lp-align-left", "cm-lp-align-right"]);
  });

  it("puts the cursor in the clicked cell, which reveals the raw table", () => {
    const view = open(NOTE, 0);
    const dom = view.dom.querySelector(".cm-lp-table-wrap");
    expect(dom).not.toBeNull();
    const cell = [...dom!.querySelectorAll("td")].find((c) => c.textContent === "3")!;
    cell.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0 }));
    const head = view.state.selection.main.head;
    const line = view.state.doc.lineAt(head);
    expect(line.text).toContain("| 3 |");
    expect(widgets(view)).toHaveLength(0);
  });

  it("is two widgets equal when the source is", () => {
    expect(new TableWidget("a", 1).eq(new TableWidget("a", 1))).toBe(true);
    expect(new TableWidget("a", 1).eq(new TableWidget("b", 1))).toBe(false);
  });

  it("leaves a table inside a quote as raw text", () => {
    const view = open("> | a |\n> |---|\n> | b |\n\nend", 20);
    expect(widgets(view)).toHaveLength(0);
  });
});

describe("table keys", () => {
  const press = (view: EditorView, key: string, shift = false) =>
    runScopeHandlers(view, new KeyboardEvent("keydown", { key, shiftKey: shift, bubbles: true, cancelable: true }), "editor");

  it("Tab moves between cells inside a table, and Enter in the last row adds a row", () => {
    const doc = "| a | b |\n|---|---|\n| 1 | 2 |";
    const view = open(doc, 3);
    expect(press(view, "Tab")).toBe(true);
    const sel = view.state.selection.main;
    expect(view.state.sliceDoc(sel.from, sel.to)).toBe("b");
    expect(press(view, "Tab", true)).toBe(true);
    const a = view.state.selection.main;
    expect(view.state.sliceDoc(a.from, a.to)).toBe("a");
    view.dispatch({ selection: EditorSelection.cursor(view.state.doc.length - 3) });
    expect(press(view, "Enter")).toBe(true);
    expect(view.state.doc.lines).toBe(4);
  });

  it("Tab outside a table is left to the other bindings and the table is untouched", () => {
    const table = "| a |\n|---|";
    const view = open("plain text\n\n" + table, 2);
    press(view, "Tab");
    expect(view.state.doc.toString().endsWith(table)).toBe(true);
  });
});

describe("renderCell", () => {
  const r = (s: string) => html(renderCell(document, s));
  it("renders emphasis, strikethrough, code and escapes", () => {
    expect(r("*a* **b** ~~c~~ `d`")).toBe("<em>a</em> <strong>b</strong> <del>c</del> <code>d</code>");
    expect(r("a \\| b \\* c")).toBe("a | b * c");
  });
  it("shows a wikilink's alias, with an escaped or bare pipe, else its target", () => {
    expect(r("[[Note\\|alias]]")).toBe('<span class="cm-lp-wikilink">alias</span>');
    expect(r("x [[Folder/Note#H]] y")).toBe('x <span class="cm-lp-wikilink">Folder/Note#H</span> y');
  });
  it("leaves a wikilink inside code as code", () => {
    expect(r("`[[a]]`")).toBe("<code>[[a]]</code>");
  });
  it("renders links, <br> and CJK", () => {
    expect(r("[t](http://x.y)")).toBe('<span class="cm-lp-link">t</span>');
    expect(r("a<br>b")).toBe("a<br>b");
    expect(r("日本語 😀")).toBe("日本語 😀");
  });
  it("renders emphasis around a wikilink", () => {
    expect(r("**[[a]]**")).toBe('<strong><span class="cm-lp-wikilink">a</span></strong>');
  });
});

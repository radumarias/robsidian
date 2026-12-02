// The table widget: a rendered HTML table that replaces the table's lines while the cursor is
// elsewhere. It is read-only; a click puts the cursor in the cell (inside the source), which
// shows the raw table again, where the table commands apply.

import { EditorSelection } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { LivePreviewWidget } from "../widget.ts";
import { renderCell } from "./inline.ts";
import { parseTable, type Align, type ParsedTable } from "./model.ts";

/** Rough rendered height of a row, for the height map before the widget is drawn. */
const ROW_HEIGHT = 34;

export class TableWidget extends LivePreviewWidget {
  readonly key: string;

  constructor(
    /** The table's source: whole lines, header first. */
    readonly source: string,
    readonly rowCount: number,
  ) {
    super();
    this.key = source;
  }

  get estimatedHeight(): number {
    return this.rowCount * ROW_HEIGHT + 8;
  }

  ignoreEvent(): boolean {
    // Mouse handling is ours; see `toDOM`.
    return true;
  }

  toDOM(view: EditorView): HTMLElement {
    const doc = view.dom.ownerDocument;
    const wrap = doc.createElement("div");
    wrap.className = "cm-lp-table-wrap";
    const parsed = parseTable(this.source);
    if (!parsed) {
      wrap.textContent = this.source;
      return wrap;
    }
    wrap.appendChild(buildTable(doc, parsed));
    wrap.addEventListener("mousedown", (event) => this.click(view, wrap, event));
    return wrap;
  }

  private click(view: EditorView, wrap: HTMLElement, event: MouseEvent): void {
    if (event.button !== 0) return;
    const cell = (event.target as Element | null)?.closest<HTMLElement>("td, th");
    const start = view.posAtDOM(wrap);
    let pos: number;
    if (cell && cell.dataset.from !== undefined && cell.dataset.to !== undefined) {
      const from = Number(cell.dataset.from);
      const to = Number(cell.dataset.to);
      // Where in the cell's text the click landed, mapped onto its source (rendered and
      // source lengths differ, so this is approximate).
      pos = start + from + Math.round((to - from) * clickFraction(cell, event.clientX));
    } else pos = start;
    event.preventDefault();
    view.dispatch({ selection: EditorSelection.cursor(pos), scrollIntoView: true, userEvent: "select.pointer" });
    view.focus();
  }
}

/** How far along the cell's text a click at `x` is, 0 to 1; 1 when the browser cannot say. */
function clickFraction(cell: HTMLElement, x: number): number {
  try {
    const range = cell.ownerDocument.createRange();
    range.selectNodeContents(cell);
    const rect = range.getBoundingClientRect();
    return rect.width > 0 ? Math.min(1, Math.max(0, (x - rect.left) / rect.width)) : 1;
  } catch {
    return 1;
  }
}

const ALIGN_CLASS: Record<Align, string | null> = { none: null, left: "cm-lp-align-left", center: "cm-lp-align-center", right: "cm-lp-align-right" };

function buildTable(doc: Document, { data, layout }: ParsedTable): HTMLTableElement {
  const table = doc.createElement("table");
  table.className = "cm-lp-table";
  const head = table.createTHead();
  const body = table.createTBody();
  data.rows.forEach((row, r) => {
    const tr = (r === 0 ? head : body).insertRow();
    const line = layout.lines[r === 0 ? 0 : r + 1];
    row.forEach((text, c) => {
      const cell = doc.createElement(r === 0 ? "th" : "td");
      const cls = ALIGN_CLASS[data.aligns[c]!];
      if (cls) cell.className = cls;
      const span = line?.cells[c];
      if (line && span) {
        cell.dataset.from = String(line.from + span.from);
        cell.dataset.to = String(line.from + span.to);
      } else if (line) {
        // A cell the source row does not have: put the cursor at the end of the row.
        cell.dataset.from = cell.dataset.to = String(line.to);
      }
      for (const node of renderCell(doc, text)) cell.appendChild(node);
      tr.appendChild(cell);
    });
  });
  return table;
}

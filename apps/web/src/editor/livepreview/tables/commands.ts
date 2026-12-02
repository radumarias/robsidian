// Table commands: cell navigation, rows, columns, alignment and formatting. They act when the
// cursor is in a top-level GFM table and return `false` elsewhere, so a keymap can fall through
// to the editor's other bindings. Each one rewrites the table as formatted text (see
// `formatTable`) in one transaction; cell content is never changed.

import { ensureSyntaxTree, syntaxTree } from "@codemirror/language";
import { EditorSelection, type ChangeSpec, type EditorState, type StateCommand } from "@codemirror/state";
import type { KeyBinding } from "@codemirror/view";
import {
  formatTable,
  insertColumn,
  insertRow,
  locate,
  offsetInCell,
  parseTable,
  removeColumn,
  removeRow,
  setAlign,
  type Align,
  type CellRef,
  type ParsedTable,
  type TableData,
} from "./model.ts";

/** The table the main cursor is in. */
export interface TableContext {
  /** Document offsets of the table's first and last line (start and end). */
  readonly from: number;
  readonly to: number;
  readonly source: string;
  readonly parsed: ParsedTable;
  readonly ref: CellRef;
  /** The cursor's offset within its cell's content. */
  readonly inCell: number;
}

/** Find the table at `pos`: a top-level `Table` node, parsed. */
export function tableAt(state: EditorState, pos: number = state.selection.main.head): TableContext | null {
  const tree = ensureSyntaxTree(state, state.doc.length, 50) ?? syntaxTree(state);
  let node = tree.resolveInner(pos, -1);
  const find = () => {
    while (node.name !== "Table" && node.parent) node = node.parent;
    return node.name === "Table";
  };
  if (!find()) {
    node = tree.resolveInner(pos, 1);
    if (!find()) return null;
  }
  if (node.parent?.name !== "Document") return null;
  const doc = state.doc;
  const from = doc.lineAt(node.from).from;
  const to = doc.lineAt(node.to).to;
  const source = doc.sliceString(from, to);
  const parsed = parseTable(source);
  if (!parsed) return null;
  const offset = Math.max(0, Math.min(pos - from, source.length));
  const ref = locate(parsed.layout, offset);
  return { from, to, source, parsed, ref, inCell: offsetInCell(parsed.layout, offset, ref) };
}

/** Replace `source` by `text` with the smallest single change. */
function diff(from: number, source: string, text: string): ChangeSpec {
  let start = 0;
  const max = Math.min(source.length, text.length);
  while (start < max && source[start] === text[start]) start++;
  let end = 0;
  while (end < max - start && source[source.length - 1 - end] === text[text.length - 1 - end]) end++;
  return { from: from + start, to: from + source.length - end, insert: text.slice(start, text.length - end) };
}

interface Target {
  readonly row: number;
  readonly col: number;
  /** Select the whole cell content (Tab and Enter) or keep a cursor at this offset in it. */
  readonly keep?: number;
}

function commit(state: EditorState, dispatch: (tr: import("@codemirror/state").Transaction) => void, ctx: TableContext, data: TableData, target: Target): void {
  const out = formatTable(data);
  const row = Math.max(0, Math.min(target.row, out.cells.length - 1));
  const cell = out.cells[row]![Math.max(0, Math.min(target.col, data.cols - 1))]!;
  const selection =
    target.keep === undefined
      ? EditorSelection.range(ctx.from + cell.from, ctx.from + cell.to)
      : EditorSelection.cursor(ctx.from + Math.min(cell.from + target.keep, cell.to));
  const changes = out.text === ctx.source ? undefined : diff(ctx.from, ctx.source, out.text);
  dispatch(state.update({ changes, selection, scrollIntoView: true, userEvent: "input" }));
}

type TableOp = (ctx: TableContext) => { data: TableData; target: Target } | null;

/** Wrap an operation on the table at the cursor as a command. */
function tableCommand(op: TableOp): StateCommand {
  return ({ state, dispatch }) => {
    const ctx = tableAt(state);
    if (!ctx) return false;
    const result = op(ctx);
    if (!result) return false;
    commit(state, dispatch, ctx, result.data, result.target);
    return true;
  };
}

const dataOf = (ctx: TableContext) => ctx.parsed.data;

// ---- Navigation ------------------------------------------------------------------------------

/** Tab: the next cell, formatting the table; in the last cell, a new row. */
export const nextCell: StateCommand = tableCommand((ctx) => {
  const data = dataOf(ctx);
  const { row, col, onDelimiter } = ctx.ref;
  if (onDelimiter) return data.rows.length > 1 ? { data, target: { row: 1, col: 0 } } : { data: insertRow(data, 1), target: { row: 1, col: 0 } };
  if (col + 1 < data.cols) return { data, target: { row, col: col + 1 } };
  if (row + 1 < data.rows.length) return { data, target: { row: row + 1, col: 0 } };
  return { data: insertRow(data, row + 1), target: { row: row + 1, col: 0 } };
});

/** Shift-Tab: the previous cell. In the first cell it stays, so Tab never leaves a table by accident. */
export const previousCell: StateCommand = tableCommand((ctx) => {
  const data = dataOf(ctx);
  const { row, col, onDelimiter } = ctx.ref;
  if (onDelimiter) return { data, target: { row: 0, col: data.cols - 1 } };
  if (col > 0) return { data, target: { row, col: col - 1 } };
  if (row > 0) return { data, target: { row: row - 1, col: data.cols - 1 } };
  return { data, target: { row: 0, col: 0 } };
});

/** Enter: the same column one row down; in the last row, a new row. It never splits a row. */
export const nextRow: StateCommand = tableCommand((ctx) => {
  const data = dataOf(ctx);
  const { row, col, onDelimiter } = ctx.ref;
  const next = onDelimiter ? 1 : row + 1;
  if (next < data.rows.length) return { data, target: { row: next, col } };
  return { data: insertRow(data, next), target: { row: next, col } };
});

// ---- Rows and columns ------------------------------------------------------------------------

/** A new empty row below the cursor's row (below the delimiter row when on the header). */
export const addRowBelow: StateCommand = tableCommand((ctx) => {
  const row = ctx.ref.row + 1;
  return { data: insertRow(dataOf(ctx), row), target: { row, col: ctx.ref.col } };
});

/** A new empty row above the cursor's row. The header has nothing above it, so there it does nothing. */
export const addRowAbove: StateCommand = tableCommand((ctx) => {
  if (ctx.ref.row === 0 && !ctx.ref.onDelimiter) return null;
  const row = ctx.ref.row === 0 ? 1 : ctx.ref.row;
  return { data: insertRow(dataOf(ctx), row), target: { row, col: ctx.ref.col } };
});

/** Delete the cursor's body row. The header and the delimiter row stay. */
export const deleteRow: StateCommand = tableCommand((ctx) => {
  const { row, col, onDelimiter } = ctx.ref;
  if (row === 0 || onDelimiter) return null;
  const data = removeRow(dataOf(ctx), row);
  return { data, target: { row: Math.min(row, data.rows.length - 1), col } };
});

export const addColumnRight: StateCommand = tableCommand((ctx) => {
  const col = ctx.ref.col + 1;
  return { data: insertColumn(dataOf(ctx), col), target: { row: ctx.ref.row, col } };
});

export const addColumnLeft: StateCommand = tableCommand((ctx) => ({
  data: insertColumn(dataOf(ctx), ctx.ref.col),
  target: { row: ctx.ref.row, col: ctx.ref.col },
}));

/** Delete the cursor's column; the last remaining column stays. */
export const deleteColumn: StateCommand = tableCommand((ctx) => {
  const data = dataOf(ctx);
  if (data.cols <= 1) return null;
  const next = removeColumn(data, ctx.ref.col);
  return { data: next, target: { row: ctx.ref.row, col: Math.min(ctx.ref.col, next.cols - 1) } };
});

// ---- Alignment and formatting ----------------------------------------------------------------

/** Set the cursor's column to `align`, by the colons of the delimiter row. */
export function alignColumn(align: Align): StateCommand {
  return tableCommand((ctx) => ({
    data: setAlign(dataOf(ctx), ctx.ref.col, align),
    target: { row: ctx.ref.row, col: ctx.ref.col, keep: ctx.inCell },
  }));
}

/** Pad every cell so the pipes line up; the cursor stays where it was in its cell. */
export const formatTableCommand: StateCommand = tableCommand((ctx) => ({
  data: dataOf(ctx),
  target: { row: ctx.ref.row, col: ctx.ref.col, keep: ctx.inCell },
}));

/** The table commands by name, for a command palette. */
export const tableCommands: readonly { readonly id: string; readonly title: string; readonly run: StateCommand }[] = [
  { id: "table:next-cell", title: "Table: next cell", run: nextCell },
  { id: "table:previous-cell", title: "Table: previous cell", run: previousCell },
  { id: "table:add-row-below", title: "Table: add row below", run: addRowBelow },
  { id: "table:add-row-above", title: "Table: add row above", run: addRowAbove },
  { id: "table:delete-row", title: "Table: delete row", run: deleteRow },
  { id: "table:add-column-right", title: "Table: add column right", run: addColumnRight },
  { id: "table:add-column-left", title: "Table: add column left", run: addColumnLeft },
  { id: "table:delete-column", title: "Table: delete column", run: deleteColumn },
  { id: "table:align-left", title: "Table: align column left", run: alignColumn("left") },
  { id: "table:align-center", title: "Table: align column center", run: alignColumn("center") },
  { id: "table:align-right", title: "Table: align column right", run: alignColumn("right") },
  { id: "table:format", title: "Table: format", run: formatTableCommand },
];

/**
 * The bindings. Tab, Shift-Tab and Enter act only inside a table and fall through to the
 * list and quote bindings elsewhere. They must run before those, so install the keymap at
 * `Prec.highest`.
 */
export const tableKeymap: readonly KeyBinding[] = [
  { key: "Tab", run: nextCell, preventDefault: true },
  { key: "Shift-Tab", run: previousCell, preventDefault: true },
  { key: "Enter", run: nextRow, preventDefault: true },
  { key: "Mod-Alt-ArrowDown", run: addRowBelow, preventDefault: true },
  { key: "Mod-Alt-ArrowUp", run: addRowAbove, preventDefault: true },
  { key: "Mod-Alt-ArrowRight", run: addColumnRight, preventDefault: true },
  { key: "Mod-Alt-ArrowLeft", run: addColumnLeft, preventDefault: true },
  { key: "Mod-Alt-Backspace", run: deleteRow, preventDefault: true },
  { key: "Mod-Alt-Shift-Backspace", run: deleteColumn, preventDefault: true },
  { key: "Mod-Alt-l", run: alignColumn("left"), preventDefault: true },
  { key: "Mod-Alt-e", run: alignColumn("center"), preventDefault: true },
  { key: "Mod-Alt-r", run: alignColumn("right"), preventDefault: true },
  { key: "Mod-Alt-f", run: formatTableCommand, preventDefault: true },
];

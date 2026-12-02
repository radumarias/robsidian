// The table model behind Live Preview tables: parse the source of a GFM table, change it, and
// write it back padded. Pure text in, text out, so it is tested without an editor.
//
// Rules this file keeps, and the tests check against the real Lezer GFM parser:
// - Cells are split on `|` that is not escaped by a backslash, exactly as @lezer/markdown does.
//   A pipe inside inline code splits too (that is GFM); write `\|` there.
// - A leading and a trailing pipe are optional; rows may have fewer or more cells than the
//   header. Every table is handled with as many columns as its widest row, so formatting
//   never drops a cell.
// - The content of a cell, trimmed of spaces and tabs, is never changed by anything here
//   except `setCell`, which writes the content it is given (escaping bare pipes).

import { displayWidth } from "./width.ts";

export type Align = "left" | "center" | "right" | "none";

/** A cell of a parsed line. Offsets are into the line text. */
export interface CellSpan {
  /** The content, trimmed of spaces and tabs. */
  readonly text: string;
  /** Where the trimmed content starts. For an empty cell, where typing would go. */
  readonly from: number;
  readonly to: number;
  /** The whole segment between two pipes (or the line edge), padding included. */
  readonly segFrom: number;
  readonly segTo: number;
}

const isBlank = (ch: string | undefined) => ch === " " || ch === "\t";

/**
 * Split one table line into cells the way the Lezer GFM table parser counts them: `|` starts a
 * new cell unless escaped, an outer pipe adds no empty cell, empty cells between pipes count.
 */
export function splitRow(line: string): CellSpan[] {
  const bars: number[] = [];
  let esc = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i]!;
    if (ch === "|" && !esc) bars.push(i);
    esc = !esc && ch === "\\";
  }
  // Segment boundaries: [start, end) between pipes.
  const segs: [number, number][] = [];
  let start = 0;
  for (const b of bars) {
    segs.push([start, b]);
    start = b + 1;
  }
  segs.push([start, line.length]);
  // An outer pipe has only blanks before (or after) it, and adds no empty cell.
  if (bars.length > 0) {
    const blank = (s: [number, number]) => line.slice(s[0], s[1]).trim() === "";
    if (blank(segs[0]!)) segs.shift();
    const last = segs[segs.length - 1];
    if (last && last[0] > bars[bars.length - 1]! && blank(last)) segs.pop();
  }
  return segs.map(([segFrom, segTo]) => {
    let from = segFrom;
    let to = segTo;
    while (from < to && isBlank(line[from])) from++;
    while (to > from && isBlank(line[to - 1])) to--;
    if (from === to) from = to = Math.min(segFrom + 1, segTo);
    return { text: line.slice(from, to), from, to, segFrom, segTo };
  });
}

/** Alignment written by a delimiter cell such as `:--`, `:-:`, `--:`, `---`; `null` when it is not one. */
export function parseAlign(cell: string): Align | null {
  const m = /^(:?)-+(:?)$/.exec(cell);
  if (!m) return null;
  if (m[1] && m[2]) return "center";
  if (m[1]) return "left";
  if (m[2]) return "right";
  return "none";
}

/** A parsed table, normalised to `cols` columns. Row 0 of `rows` is the header. */
export interface TableData {
  readonly indent: string;
  readonly cols: number;
  readonly aligns: readonly Align[];
  /** `rows[0]` is the header; every row has exactly `cols` cells (raw Markdown, trimmed). */
  readonly rows: readonly (readonly string[])[];
}

/** Where each line's cells are in the source, for mapping a cursor to a cell. */
export interface TableLayout {
  /** One per source line: the header, the delimiter row, then the body rows. */
  readonly lines: readonly { readonly from: number; readonly to: number; readonly cells: readonly CellSpan[] }[];
}

export interface ParsedTable {
  readonly data: TableData;
  readonly layout: TableLayout;
}

/** Parse the source of a table (its lines, header first). `null` when it is not a valid table. */
export function parseTable(source: string): ParsedTable | null {
  const raw = source.split("\n");
  if (raw.length < 2) return null;
  const spans: CellSpan[][] = [];
  const lines: { from: number; to: number; cells: CellSpan[] }[] = [];
  let at = 0;
  for (const line of raw) {
    const cells = splitRow(line);
    spans.push(cells);
    lines.push({ from: at, to: at + line.length, cells });
    at += line.length + 1;
  }
  const delim = spans[1]!;
  const aligns: Align[] = [];
  for (const c of delim) {
    const a = parseAlign(c.text);
    if (a === null) return null;
    aligns.push(a);
  }
  if (delim.length === 0 || spans[0]!.length !== delim.length) return null;
  let cols = 0;
  for (const cells of spans) cols = Math.max(cols, cells.length);
  while (aligns.length < cols) aligns.push("none");
  const rows: string[][] = [];
  spans.forEach((cells, i) => {
    if (i === 1) return;
    const row = cells.map((c) => c.text);
    while (row.length < cols) row.push("");
    rows.push(row);
  });
  const indent = /^[ \t]*/.exec(raw[0]!)![0];
  return { data: { indent, cols, aligns, rows }, layout: { lines } };
}

/** Is `ch` at `index` preceded by an odd number of backslashes? */
function escapedAt(text: string, index: number): boolean {
  let n = 0;
  for (let i = index - 1; i >= 0 && text[i] === "\\"; i--) n++;
  return n % 2 === 1;
}

/**
 * Turn what a person typed into the content of one cell: line breaks become spaces, a bare `|`
 * is escaped so the cell stays one cell, surrounding blanks go.
 */
export function cellContent(text: string): string {
  const flat = text.replace(/\r\n|[\r\n]/g, " ");
  let out = "";
  for (let i = 0; i < flat.length; i++) {
    const ch = flat[i]!;
    out += ch === "|" && !escapedAt(flat, i) ? "\\|" : ch;
  }
  return out.replace(/^[ \t]+|[ \t]+$/g, "");
}

// ---- Writing ---------------------------------------------------------------------------------

/** The width a delimiter cell needs at least: `:-:`. */
const MIN_WIDTH = 3;

function delimiterCell(align: Align, width: number): string {
  switch (align) {
    case "left":
      return ":" + "-".repeat(width - 1);
    case "right":
      return "-".repeat(width - 1) + ":";
    case "center":
      return ":" + "-".repeat(width - 2) + ":";
    default:
      return "-".repeat(width);
  }
}

function padCell(text: string, width: number, align: Align): string {
  const gap = Math.max(0, width - displayWidth(text));
  if (align === "right") return " ".repeat(gap) + text;
  if (align === "center") {
    const left = gap >> 1;
    return " ".repeat(left) + text + " ".repeat(gap - left);
  }
  return text + " ".repeat(gap);
}

export interface FormattedTable {
  readonly text: string;
  /** `cells[r][c]`: the content range of row `r` (0 is the header) in `text`. */
  readonly cells: readonly (readonly { readonly from: number; readonly to: number }[])[];
}

/** Write a table with every cell padded so the pipes line up. Never changes a cell's content. */
export function formatTable(data: TableData): FormattedTable {
  const widths: number[] = [];
  for (let c = 0; c < data.cols; c++) {
    let w = MIN_WIDTH;
    for (const row of data.rows) w = Math.max(w, displayWidth(row[c]!));
    widths.push(w);
  }
  const lines: string[] = [];
  const cells: { from: number; to: number }[][] = [];
  let at = 0;
  const pushLine = (line: string, spans: { from: number; to: number }[] | null) => {
    if (spans) cells.push(spans);
    lines.push(line);
    at += line.length + 1;
  };
  const writeRow = (row: readonly string[]) => {
    let line = data.indent + "|";
    const spans: { from: number; to: number }[] = [];
    for (let c = 0; c < data.cols; c++) {
      const text = row[c]!;
      const align = data.aligns[c]!;
      const padded = padCell(text, widths[c]!, align);
      const lead = padded.length - padded.trimStart().length;
      const start = at + line.length + 1 + (text === "" ? 0 : lead);
      spans.push({ from: start, to: start + text.length });
      line += " " + padded + " |";
    }
    pushLine(line, spans);
  };
  writeRow(data.rows[0]!);
  pushLine(data.indent + "|" + widths.map((w, c) => " " + delimiterCell(data.aligns[c]!, w) + " |").join(""), null);
  for (let r = 1; r < data.rows.length; r++) writeRow(data.rows[r]!);
  return { text: lines.join("\n"), cells };
}

// ---- Changing --------------------------------------------------------------------------------

const emptyRow = (cols: number): string[] => Array.from({ length: cols }, () => "");

/** Insert an empty body row so that it becomes `rows[index]` (1 = first body row). */
export function insertRow(data: TableData, index: number): TableData {
  const rows = [...data.rows];
  rows.splice(Math.max(1, Math.min(index, rows.length)), 0, emptyRow(data.cols));
  return { ...data, rows };
}

/** Remove body row `index` (the header, row 0, cannot go). */
export function removeRow(data: TableData, index: number): TableData {
  if (index < 1 || index >= data.rows.length) return data;
  return { ...data, rows: data.rows.filter((_, i) => i !== index) };
}

/** Insert an empty column so that it becomes column `index`. */
export function insertColumn(data: TableData, index: number): TableData {
  const at = Math.max(0, Math.min(index, data.cols));
  const aligns = [...data.aligns];
  aligns.splice(at, 0, "none");
  const rows = data.rows.map((row) => {
    const r = [...row];
    r.splice(at, 0, "");
    return r;
  });
  return { ...data, cols: data.cols + 1, aligns, rows };
}

/** Remove column `index`; a table keeps at least one column. */
export function removeColumn(data: TableData, index: number): TableData {
  if (data.cols <= 1 || index < 0 || index >= data.cols) return data;
  return {
    ...data,
    cols: data.cols - 1,
    aligns: data.aligns.filter((_, i) => i !== index),
    rows: data.rows.map((row) => row.filter((_, i) => i !== index)),
  };
}

/** Set the alignment of column `index`. */
export function setAlign(data: TableData, index: number, align: Align): TableData {
  if (index < 0 || index >= data.cols) return data;
  return { ...data, aligns: data.aligns.map((a, i) => (i === index ? align : a)) };
}

/** Replace the content of one cell with what a person typed (see `cellContent`). */
export function setCell(data: TableData, row: number, col: number, typed: string): TableData {
  if (row < 0 || row >= data.rows.length || col < 0 || col >= data.cols) return data;
  const content = cellContent(typed);
  return { ...data, rows: data.rows.map((r, i) => (i === row ? r.map((c, j) => (j === col ? content : c)) : r)) };
}

// ---- Locating --------------------------------------------------------------------------------

export interface CellRef {
  /** 0 is the header, 1 the first body row. */
  readonly row: number;
  readonly col: number;
  /** The cursor is on the delimiter row; `row` is then 0 and `col` the column it is at. */
  readonly onDelimiter: boolean;
}

/** The cell that offset `offset` of the table source is in. */
export function locate(layout: TableLayout, offset: number): CellRef {
  const lines = layout.lines;
  let li = lines.length - 1;
  for (let i = 0; i < lines.length; i++) {
    if (offset <= lines[i]!.to) {
      li = i;
      break;
    }
  }
  const line = lines[li]!;
  let col = line.cells.length - 1;
  for (let c = 0; c < line.cells.length; c++) {
    if (offset - line.from <= line.cells[c]!.segTo) {
      col = c;
      break;
    }
  }
  return { row: li === 0 ? 0 : li === 1 ? 0 : li - 1, col: Math.max(0, col), onDelimiter: li === 1 };
}

/** The cell's content offset within itself, for keeping a cursor in place across a reformat. */
export function offsetInCell(layout: TableLayout, offset: number, ref: CellRef): number {
  const li = ref.onDelimiter ? 1 : ref.row === 0 ? 0 : ref.row + 1;
  const line = layout.lines[li]!;
  const span = line.cells[ref.col];
  if (!span) return 0;
  return Math.max(0, Math.min(offset - line.from - span.from, span.to - span.from));
}

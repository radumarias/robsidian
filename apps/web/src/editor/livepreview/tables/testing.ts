// Helpers for the table tests: a seeded random generator, a random GFM table writer that uses
// the loose forms the parser accepts, and a reader that asks the real Lezer GFM parser what
// the tables of a document are. Nothing here is imported by the app.
import { GFM, parser as baseParser } from "@lezer/markdown";
import type { Align } from "./model.ts";

const lezer = baseParser.configure(GFM);

export type Rng = () => number;

/** mulberry32: a small seeded generator, so a failing case can be replayed from its seed. */
export function rng(seed: number): Rng {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

export const int = (r: Rng, lo: number, hi: number): number => lo + Math.floor(r() * (hi - lo + 1));
export const pick = <T>(r: Rng, xs: readonly T[]): T => xs[Math.floor(r() * xs.length)]!;
const chance = (r: Rng, p: number) => r() < p;

/** Cell contents that stress the cell splitter and the padding. None starts with a block marker. */
export const CELLS: readonly string[] = [
  "",
  "a",
  "foo bar",
  "x  y",
  "日本語",
  "한글",
  "ＡＢＣ",
  "😀 ok",
  "é",
  "`code`",
  "`a\\|b`",
  "a \\| b",
  "\\|",
  "[[Note]]",
  "[[Note\\|alias]]",
  "see [[Folder/Note#H\\|shown]] now",
  "**bold**",
  "*it*",
  "~~gone~~",
  "[link](http://x.y/z)",
  "a\\",
  "x\\\\",
  "line<br>break",
  "&amp;",
  "tab\there",
  "x_y_z",
  "1.5",
  "no-dash",
  "$x$",
];

/** Words typed into a cell: no pipe, no line break. */
export const TYPED: readonly string[] = ["z", "Q ", " r", "日", "😀", "`c`", "*", "_", "\\", "ab", "é", "[[w]]", "x y"];

export interface Authored {
  readonly source: string;
  /** The cells as written, row by row (header first); rows may be shorter or longer. */
  readonly rows: readonly (readonly string[])[];
  readonly aligns: readonly Align[];
}

const ALIGNS: readonly Align[] = ["none", "left", "center", "right"];

function pad(r: Rng, text: string, side: "left" | "right"): string {
  const n = int(r, 0, 3);
  let s = chance(r, 0.2) ? "\t".repeat(Math.min(n, 1)) + " ".repeat(Math.max(0, n - 1)) : " ".repeat(n);
  // A cell ending in a backslash needs a blank before the pipe, or the pipe is escaped.
  if (side === "right" && /\\$/.test(text) && s === "") s = " ";
  return s;
}

/** A random table written in a random loose style. */
export function authorTable(r: Rng): Authored {
  const cols = int(r, 1, 5);
  const bodyRows = int(r, 0, 5);
  const aligns = Array.from({ length: cols }, () => pick(r, ALIGNS));
  const grid: string[][] = [];
  for (let i = 0; i <= bodyRows; i++) {
    let n = cols;
    if (i > 0 && chance(r, 0.25)) n = int(r, 1, cols + 1); // uneven rows: short, or one too long
    grid.push(Array.from({ length: n }, () => pick(r, CELLS)));
  }
  const leadingForced = cols === 1 || grid.some((row) => !/^\p{L}/u.test(row[0]!));
  const lines: string[] = [];
  const writeRow = (row: readonly string[], header = false) => {
    const leading = leadingForced || chance(r, 0.7);
    // Without a trailing pipe the last cell must not be empty, or it would not be a cell.
    const trailing = row[row.length - 1] === "" || chance(r, 0.7);
    let line = chance(r, 0.1) && leading ? " " : "";
    if (leading) line += "|";
    row.forEach((text, c) => {
      // A first line indented by a tab or four spaces is code, not a table.
      line += (header && c === 0 && !leading ? "" : pad(r, text, "left")) + text + pad(r, text, "right");
      if (c < row.length - 1 || trailing) line += "|";
    });
    lines.push(line);
  };
  writeRow(grid[0]!, true);
  const delimiter = aligns.map((a) => {
    const dashes = "-".repeat(int(r, 1, 6));
    const cell = a === "left" ? ":" + dashes : a === "right" ? dashes + ":" : a === "center" ? ":" + dashes + ":" : dashes;
    return pad(r, "", "left") + cell + pad(r, "", "right");
  });
  lines.push((chance(r, 0.8) || cols === 1 ? "|" : "") + delimiter.join("|") + (chance(r, 0.8) || cols === 1 ? "|" : ""));
  for (let i = 1; i < grid.length; i++) writeRow(grid[i]!);
  return { source: lines.join("\n"), rows: grid, aligns };
}

export interface LezerTable {
  readonly rows: readonly (readonly string[])[];
  /** The delimiter row's cell texts. */
  readonly delimiter: readonly string[];
  readonly from: number;
  readonly to: number;
}

/** The top-level tables of `doc` as the Lezer GFM parser reads them; cell text is trimmed. */
export function lezerTables(doc: string): LezerTable[] {
  const out: LezerTable[] = [];
  const tree = lezer.parse(doc);
  for (let node = tree.topNode.firstChild; node; node = node.nextSibling) {
    if (node.name !== "Table") continue;
    const rows: string[][] = [];
    let delimiter: string[] = [];
    for (let row = node.firstChild; row; row = row.nextSibling) {
      if (row.name === "TableDelimiter") {
        delimiter = doc
          .slice(row.from, row.to)
          .split("|")
          .map((s) => s.trim())
          .filter((s) => s !== "");
      } else if (row.name === "TableHeader" || row.name === "TableRow") {
        const cells: string[] = [];
        // An empty cell has no TableCell node: count the pipes to put it in place.
        for (let part = row.firstChild; part; part = part.nextSibling) {
          if (part.name === "TableCell") cells.push(doc.slice(part.from, part.to).trim());
        }
        rows.push(rowCells(doc.slice(row.from, row.to), cells));
      }
    }
    out.push({ rows, delimiter, from: node.from, to: node.to });
  }
  return out;
}

/**
 * Lezer leaves out the nodes of empty cells, so its cell list is rebuilt with the empty ones
 * in place: walk the row, splitting on pipes the way the parser does (this is the reference
 * rule, written out again here on purpose, apart from the code under test).
 */
function rowCells(line: string, nonEmpty: readonly string[]): string[] {
  const out: string[] = [];
  let k = 0;
  let esc = false;
  let first = true;
  let seen = false; // a non-blank character since the last pipe
  for (const ch of line) {
    if (ch === "|" && !esc) {
      if (!first || seen) out.push(seen ? nonEmpty[k++]! : "");
      first = false;
      seen = false;
    } else if (esc || (ch !== " " && ch !== "\t")) seen = true;
    esc = !esc && ch === "\\";
  }
  if (seen) out.push(nonEmpty[k]!);
  return out;
}

/** Pad every row to `cols` cells. */
export function padRows(rows: readonly (readonly string[])[], cols: number): string[][] {
  return rows.map((row) => Array.from({ length: cols }, (_, i) => row[i] ?? ""));
}

export function widest(rows: readonly (readonly string[])[]): number {
  return rows.reduce((n, row) => Math.max(n, row.length), 0);
}

/** The alignment a delimiter cell text such as `:-:` writes. */
export function alignOf(cell: string): Align {
  const left = cell.startsWith(":");
  const right = cell.endsWith(":");
  return left && right ? "center" : left ? "left" : right ? "right" : "none";
}

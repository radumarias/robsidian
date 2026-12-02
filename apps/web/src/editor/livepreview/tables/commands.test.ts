import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { EditorSelection, EditorState, type StateCommand } from "@codemirror/state";
import { describe, expect, it } from "vitest";
import {
  addColumnLeft,
  addColumnRight,
  addRowAbove,
  addRowBelow,
  alignColumn,
  deleteColumn,
  deleteRow,
  formatTableCommand,
  nextCell,
  nextRow,
  previousCell,
  tableAt,
} from "./commands.ts";
import { cellContent, formatTable, parseTable, type Align } from "./model.ts";
import { alignOf, authorTable, int, lezerTables, padRows, pick, rng, TYPED, widest } from "./testing.ts";
import { displayWidth } from "./width.ts";

function stateOf(doc: string, anchor: number, head = anchor): EditorState {
  return EditorState.create({
    doc,
    selection: EditorSelection.single(anchor, head),
    extensions: [markdown({ base: markdownLanguage, addKeymap: false })],
  });
}

/** `¦` marks the cursor in `marked`. */
function at(marked: string): EditorState {
  const i = marked.indexOf("¦");
  return stateOf(marked.replace("¦", ""), i);
}

function exec(state: EditorState, command: StateCommand): { state: EditorState; handled: boolean } {
  let next = state;
  const handled = command({
    state,
    dispatch: (tr) => {
      next = tr.state;
    },
  });
  return { state: next, handled };
}

const shown = (s: EditorState) => {
  const { from, to } = s.selection.main;
  const d = s.doc.toString();
  return from === to ? d.slice(0, from) + "¦" + d.slice(from) : d.slice(0, from) + "«" + d.slice(from, to) + "»" + d.slice(to);
};

const TABLE = ["| a   | b   |", "| --- | --- |", "| 1   | 2   |"].join("\n");

describe("cell navigation", () => {
  it("Tab moves to the next cell, selecting its content", () => {
    expect(shown(exec(at(`| ¦a   | b   |\n| --- | --- |\n| 1   | 2   |`), nextCell).state)).toBe(
      "| a   | «b»   |\n| --- | --- |\n| 1   | 2   |",
    );
  });
  it("Tab wraps to the first cell of the next row, skipping the delimiter row", () => {
    expect(shown(exec(at("| a   | ¦b   |\n| --- | --- |\n| 1   | 2   |"), nextCell).state)).toBe("| a   | b   |\n| --- | --- |\n| «1»   | 2   |");
  });
  it("Tab in the last cell adds a row and moves into it", () => {
    const out = exec(at("| a   | b   |\n| --- | --- |\n| 1   | ¦2   |"), nextCell).state;
    expect(out.doc.toString()).toBe([...TABLE.split("\n"), "|     |     |"].join("\n"));
    expect(shown(out)).toContain("\n| ¦    |     |");
  });
  it("Tab formats the table on the way", () => {
    const out = exec(at("| ¦a |b\n|-|-\n| long cell | 2"), nextCell).state;
    expect(out.doc.toString()).toBe(["| a         | b   |", "| --------- | --- |", "| long cell | 2   |"].join("\n"));
  });
  it("Shift-Tab moves back, to the end of the previous row, and stays in the first cell", () => {
    expect(shown(exec(at("| a   | b   |\n| --- | --- |\n| ¦1   | 2   |"), previousCell).state)).toContain("| a   | «b»   |");
    expect(shown(exec(at("| ¦a   | b   |\n| --- | --- |\n| 1   | 2   |"), previousCell).state)).toContain("| «a»   |");
  });
  it("Tab from the delimiter row goes to the first body row; Shift-Tab to the end of the header", () => {
    expect(shown(exec(at("| a   | b   |\n| -¦-- | --- |\n| 1   | 2   |"), nextCell).state)).toContain("| «1»   |");
    expect(shown(exec(at("| a   | b   |\n| -¦-- | --- |\n| 1   | 2   |"), previousCell).state)).toContain("| a   | «b»   |");
  });
  it("Enter moves down a column; in the last row it adds a row; it never splits a row", () => {
    const mid = exec(at("| a   | ¦b   |\n| --- | --- |\n| 1   | 2   |"), nextRow).state;
    expect(mid.doc.toString()).toBe(TABLE);
    expect(shown(mid)).toContain("| 1   | «2»   |");
    const last = exec(at("| a   | b   |\n| --- | --- |\n| 1   | 2¦   |"), nextRow).state;
    expect(last.doc.toString().split("\n")).toHaveLength(4);
    expect(shown(last)).toContain("\n|     | ¦    |");
  });
  it("Enter in the header of a header-only table adds the first body row", () => {
    const out = exec(at("| ¦a |\n|---|"), nextRow).state;
    expect(out.doc.toString()).toBe("| a   |\n| --- |\n|     |");
  });
  it("does nothing outside a table, in a quoted table, or in a table-like paragraph", () => {
    expect(exec(at("hello ¦there\n\n" + TABLE), nextCell).handled).toBe(false);
    expect(exec(at("> | a |\n> |---|\n> | ¦1 |"), nextCell).handled).toBe(false);
    expect(exec(at("| a |\n¦| b |"), nextCell).handled).toBe(false);
    expect(exec(at(TABLE + "\n\n¦after"), nextCell).handled).toBe(false);
  });
  it("applies on the first and last character of the table", () => {
    expect(tableAt(at("¦" + TABLE))).not.toBeNull();
    expect(tableAt(at(TABLE + "¦"))).not.toBeNull();
  });
});

describe("rows and columns", () => {
  const T = "| a   | b   |\n| --- | --- |\n| 1   | 2   |";
  it("adds rows above and below", () => {
    expect(exec(at("| a   | b   |\n| --- | --- |\n| ¦1   | 2   |"), addRowAbove).state.doc.toString()).toBe(
      "| a   | b   |\n| --- | --- |\n|     |     |\n| 1   | 2   |",
    );
    expect(exec(at("| a   | b   |\n| --- | --- |\n| ¦1   | 2   |"), addRowBelow).state.doc.toString()).toBe(T + "\n|     |     |");
    // On the header, "below" is the first body row and "above" does not exist.
    expect(exec(at("| ¦a   | b   |\n| --- | --- |\n| 1   | 2   |"), addRowBelow).state.doc.toString()).toBe(
      "| a   | b   |\n| --- | --- |\n|     |     |\n| 1   | 2   |",
    );
    expect(exec(at("| ¦a   | b   |\n| --- | --- |\n| 1   | 2   |"), addRowAbove).handled).toBe(false);
  });
  it("deletes a body row but not the header or the delimiter", () => {
    expect(exec(at("| a   | b   |\n| --- | --- |\n| ¦1   | 2   |"), deleteRow).state.doc.toString()).toBe("| a   | b   |\n| --- | --- |");
    expect(exec(at("| ¦a   | b   |\n| --- | --- |\n| 1   | 2   |"), deleteRow).handled).toBe(false);
    expect(exec(at("| a   | b   |\n| -¦-- | --- |\n| 1   | 2   |"), deleteRow).handled).toBe(false);
  });
  it("adds columns left and right of the cursor's, and deletes one", () => {
    expect(exec(at("| ¦a   | b   |\n| --- | --- |\n| 1   | 2   |"), addColumnRight).state.doc.toString()).toBe(
      ["| a   |     | b   |", "| --- | --- | --- |", "| 1   |     | 2   |"].join("\n"),
    );
    expect(exec(at("| a   | ¦b   |\n| --- | --- |\n| 1   | 2   |"), addColumnLeft).state.doc.toString()).toBe(
      ["| a   |     | b   |", "| --- | --- | --- |", "| 1   |     | 2   |"].join("\n"),
    );
    expect(exec(at("| a   | ¦b   |\n| --- | --- |\n| 1   | 2   |"), deleteColumn).state.doc.toString()).toBe(
      ["| a   |", "| --- |", "| 1   |"].join("\n"),
    );
    expect(exec(at("| ¦a |\n|---|"), deleteColumn).handled).toBe(false);
  });
  it("aligns a column by the delimiter row", () => {
    const left = exec(at("| a   | ¦b   |\n| --- | --- |\n| 1   | 2   |"), alignColumn("right")).state;
    expect(left.doc.toString()).toBe(["| a   |   b |", "| --- | --: |", "| 1   |   2 |"].join("\n"));
    const center = exec(left, alignColumn("center")).state.doc.toString();
    expect(center).toBe(["| a   |  b  |", "| --- | :-: |", "| 1   |  2  |"].join("\n"));
    expect(exec(at("| ¦a |\n|--:|\n| 1 |"), alignColumn("left")).state.doc.toString()).toBe("| a   |\n| :-- |\n| 1   |");
  });
  it("keeps the cursor in place in its cell when it only formats or aligns", () => {
    const s = exec(at("|ab¦c|d|\n|-|-|\n|1|2|"), formatTableCommand).state;
    expect(shown(s)).toBe("| ab¦c | d   |\n| --- | --- |\n| 1   | 2   |");
  });
});

describe("format never changes content", () => {
  it("formats uneven rows, missing pipes, escaped pipes, wikilink aliases and CJK", () => {
    const src = [
      "Name|Link",
      ":-|-:",
      "日本語 | [[a\\|b]]",
      "`x\\|y`",
      "| e\\|f | ",
    ].join("\n");
    const out = exec(at("¦" + src), formatTableCommand).state.doc.toString();
    const lz = lezerTables(out);
    expect(lz).toHaveLength(1);
    expect(lz[0]!.rows).toEqual([
      ["Name", "Link"],
      ["日本語", "[[a\\|b]]"],
      ["`x\\|y`", ""],
      ["e\\|f", ""],
    ]);
    const lines = out.split("\n");
    expect(new Set(lines.map(displayWidth)).size).toBe(1);
  });
  it("does nothing when the table is already formatted", () => {
    const s = at("| ¦a   | b   |\n| --- | --- |\n| 1   | 2   |");
    let changed = false;
    formatTableCommand({ state: s, dispatch: (tr) => (changed = tr.docChanged) });
    expect(changed).toBe(false);
  });
});

// ---- Property test: random tables, random commands and cell edits --------------------------------

interface Model {
  rows: string[][];
  aligns: Align[];
  r: number;
  c: number;
  delim: boolean;
}

const PRE = "intro\n\n";
const POST = "\n\noutro";
const FIRST_LINE = 3;

/** Unescaped pipes of a line, found by the plain rule, independently of the code under test. */
function bars(line: string): number[] {
  const out: number[] = [];
  let esc = false;
  for (let i = 0; i < line.length; i++) {
    if (line[i] === "|" && !esc) out.push(i);
    esc = !esc && line[i] === "\\";
  }
  return out;
}

/** Which cell the cursor is in, read from the document alone (a formatted table has outer pipes). */
function cursorCell(state: EditorState): { r: number; c: number; delim: boolean } {
  const head = state.selection.main.head;
  const line = state.doc.lineAt(head);
  const idx = line.number - FIRST_LINE;
  const c = bars(line.text.slice(0, head - line.from)).length - 1;
  return { r: idx <= 1 ? 0 : idx - 1, c, delim: idx === 1 };
}

const blank = (n: number) => Array.from({ length: n }, () => "");

describe("random tables and commands keep the Markdown table valid", () => {
  const RUNS = 250;

  it("holds through navigation, row and column changes, alignment, formatting and typing", () => {
    const names = ["next", "prev", "enter", "rowBelow", "rowAbove", "delRow", "colRight", "colLeft", "delCol", "align", "format", "type", "typePipe"] as const;
    for (let seed = 1; seed <= RUNS; seed++) {
      const r = rng(seed * 104729);
      const authored = authorTable(r);
      const data = parseTable(authored.source)!.data;
      const f = formatTable(data);
      const doc = PRE + f.text + POST;
      // Start in a random cell's content (row 0 header or a body row), or on the delimiter row.
      const rowIdx = int(r, 0, f.cells.length - 1);
      const colIdx = int(r, 0, data.cols - 1);
      const cell = f.cells[rowIdx]![colIdx]!;
      const model: Model = {
        rows: padRows(data.rows, data.cols).map((row) => row.map((x) => cellContent(x))),
        aligns: [...data.aligns],
        r: rowIdx,
        c: colIdx,
        delim: false,
      };
      let state = stateOf(doc, PRE.length + cell.from, PRE.length + cell.to);
      if (r() < 0.15) {
        const line = state.doc.line(FIRST_LINE + 1);
        state = stateOf(doc, line.from + 2 + 4 * colIdx);
        model.r = 0;
        model.delim = true;
        model.c = cursorCell(state).c;
      }
      const log: string[] = [];
      // Raw typing leaves the table unpadded until the next command formats it.
      let dirty = false;
      for (let step = 0; step < 10; step++) {
        const op = pick(r, names);
        const cols = model.aligns.length;
        const before = state.doc.toString();
        let typedNow = false;
        let pipeCells: string[] = [];
        let pipeOld = "";
        let expectHandled = true;
        const m = model;
        log.push(op);
        let result: { state: EditorState; handled: boolean };
        switch (op) {
          case "next": {
            result = exec(state, nextCell);
            if (m.delim) {
              if (m.rows.length === 1) m.rows.push(blank(cols));
              m.r = 1;
              m.c = 0;
            } else if (m.c + 1 < cols) m.c++;
            else {
              if (m.r + 1 >= m.rows.length) m.rows.push(blank(cols));
              m.r++;
              m.c = 0;
            }
            m.delim = false;
            break;
          }
          case "prev": {
            result = exec(state, previousCell);
            if (m.delim) {
              m.r = 0;
              m.c = cols - 1;
            } else if (m.c > 0) m.c--;
            else if (m.r > 0) {
              m.r--;
              m.c = cols - 1;
            }
            m.delim = false;
            break;
          }
          case "enter": {
            result = exec(state, nextRow);
            const next = m.delim ? 1 : m.r + 1;
            if (next >= m.rows.length) m.rows.splice(next, 0, blank(cols));
            m.r = next;
            m.delim = false;
            break;
          }
          case "rowBelow": {
            result = exec(state, addRowBelow);
            m.rows.splice(m.r + 1, 0, blank(cols));
            m.r++;
            m.delim = false;
            break;
          }
          case "rowAbove": {
            result = exec(state, addRowAbove);
            if (m.r === 0 && !m.delim) expectHandled = false;
            else {
              const at = m.r === 0 ? 1 : m.r;
              m.rows.splice(at, 0, blank(cols));
              m.r = at;
              m.delim = false;
            }
            break;
          }
          case "delRow": {
            result = exec(state, deleteRow);
            if (m.r === 0 || m.delim) expectHandled = false;
            else {
              m.rows.splice(m.r, 1);
              m.r = Math.min(m.r, m.rows.length - 1);
            }
            break;
          }
          case "colRight": {
            result = exec(state, addColumnRight);
            m.rows.forEach((row) => row.splice(m.c + 1, 0, ""));
            m.aligns.splice(m.c + 1, 0, "none");
            m.c++;
            m.delim = false;
            break;
          }
          case "colLeft": {
            result = exec(state, addColumnLeft);
            m.rows.forEach((row) => row.splice(m.c, 0, ""));
            m.aligns.splice(m.c, 0, "none");
            m.delim = false;
            break;
          }
          case "delCol": {
            result = exec(state, deleteColumn);
            if (cols === 1) expectHandled = false;
            else {
              m.rows.forEach((row) => row.splice(m.c, 1));
              m.aligns.splice(m.c, 1);
              m.c = Math.min(m.c, cols - 2);
              m.delim = false;
            }
            break;
          }
          case "align": {
            const a = pick(r, ["left", "center", "right", "none"] as const);
            result = exec(state, alignColumn(a));
            m.aligns[m.c] = a;
            m.delim = false;
            break;
          }
          case "format": {
            result = exec(state, formatTableCommand);
            m.delim = false;
            break;
          }
          default: {
            // Raw typing in a cell, as the editor does it: replace the selection, no command.
            if (m.delim) {
              result = { state, handled: true };
              break;
            }
            const sel = state.selection.main;
            const line = state.doc.lineAt(sel.head);
            const pipes = bars(line.text);
            const segFrom = line.from + pipes[m.c]! + 1;
            const segTo = line.from + pipes[m.c + 1]!;
            if (op === "typePipe") {
              // A bare pipe splits the cell; allowed in body rows only (a header and its
              // delimiter row must keep the same count), and not right after a backslash.
              if (m.r === 0 || state.doc.sliceString(sel.from - 1, sel.from) === "\\") {
                result = { state, handled: true };
                break;
              }
              const seg = state.doc.sliceString(segFrom, segTo);
              const left = seg.slice(0, sel.from - segFrom).replace(/^[ \t]+|[ \t]+$/g, "");
              const right = seg.slice(sel.to - segFrom).replace(/^[ \t]+|[ \t]+$/g, "");
              const next = state.update({ changes: { from: sel.from, to: sel.to, insert: "|" }, selection: EditorSelection.cursor(sel.from + 1) });
              result = { state: next.state, handled: true };
              // The cell becomes `left` and `right`; the rows' other cells stay.
              const old = m.rows[m.r]![m.c]!;
              m.rows[m.r]![m.c] = left;
              pipeCells = [left, right];
              pipeOld = old;
              typedNow = true;
              break;
            }
            const typed = pick(r, TYPED);
            const seg = state.doc.sliceString(segFrom, segTo);
            const content = (seg.slice(0, sel.from - segFrom) + typed + seg.slice(sel.to - segFrom)).replace(/^[ \t]+|[ \t]+$/g, "");
            const next = state.update({ changes: { from: sel.from, to: sel.to, insert: typed }, selection: EditorSelection.cursor(sel.from + typed.length) });
            result = { state: next.state, handled: true };
            m.rows[m.r]![m.c] = content;
            typedNow = true;
            break;
          }
        }
        expect(result.handled, `seed ${seed} step ${step} (${log.join(",")}) handled`).toBe(expectHandled);
        state = result.state;
        const after = state.doc.toString();
        if (!expectHandled) {
          expect(after, `seed ${seed}: unhandled leaves the doc`).toBe(before);
          continue;
        }
        const ctx = `seed ${seed} step ${step} (${log.join(",")})\n${after}`;
        expect(after.startsWith(PRE) && after.endsWith(POST), ctx).toBe(true);
        const lz = lezerTables(after);
        expect(lz, ctx).toHaveLength(1);
        if (op === "typePipe" && typedNow) {
          // The split made this row longer than the rest: the table is as wide as its widest row.
          const cols2 = widest(lz[0]!.rows);
          expect(lz[0]!.rows.length, ctx).toBe(m.rows.length);
          const others = m.rows.flat();
          others.splice(others.indexOf(pipeCells[0]!), 1);
          const want = [...others, ...pipeCells].filter((x) => x !== "").sort();
          expect(lz[0]!.rows.flat().filter((x) => x !== "").sort(), `${ctx}\nold cell ${pipeOld}`).toEqual(want);
          // Put the model back in sync with the document, then check a format keeps it.
          state = exec(state, formatTableCommand).state;
          const lz2 = lezerTables(state.doc.toString());
          expect(lz2, ctx).toHaveLength(1);
          expect(lz2[0]!.rows, ctx).toEqual(padRows(lz[0]!.rows, cols2));
          m.rows = padRows(lz2[0]!.rows, cols2);
          m.aligns = Array.from({ length: cols2 }, (_, i) => m.aligns[i] ?? "none");
          const cur = cursorCell(state);
          m.r = cur.r;
          m.c = cur.c;
          dirty = false;
          continue;
        }
        expect(lz[0]!.rows, ctx).toEqual(padRows(m.rows, m.aligns.length));
        expect(lz[0]!.delimiter.map(alignOf), ctx).toEqual(m.aligns);
        if (!typedNow) dirty = op === "type" || op === "typePipe" ? dirty : false;
        if (typedNow) dirty = true;
        if (!dirty) expect(new Set(after.slice(PRE.length, after.length - POST.length).split("\n").map(displayWidth)).size, ctx).toBe(1);
        const cur = cursorCell(state);
        expect(cur, ctx).toEqual({ r: m.r, c: m.c, delim: m.delim });
      }
    }
  });
});

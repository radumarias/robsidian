import { describe, expect, it } from "vitest";
import {
  cellContent,
  formatTable,
  insertColumn,
  insertRow,
  locate,
  parseAlign,
  parseTable,
  removeColumn,
  removeRow,
  setAlign,
  setCell,
  splitRow,
  type TableData,
} from "./model.ts";
import { alignOf, authorTable, int, lezerTables, padRows, pick, rng, widest } from "./testing.ts";
import { charWidth, displayWidth } from "./width.ts";

const cells = (line: string) => splitRow(line).map((c) => c.text);
const fmt = (source: string) => formatTable(parseTable(source)!.data).text;

describe("displayWidth", () => {
  it("counts ASCII as one column", () => expect(displayWidth("abc 123")).toBe(7));
  it("counts CJK, Hangul, kana and fullwidth forms as two", () => {
    expect(displayWidth("日本語")).toBe(6);
    expect(displayWidth("한글")).toBe(4);
    expect(displayWidth("ひらがな")).toBe(8);
    expect(displayWidth("ＡＢＣ")).toBe(6);
  });
  it("counts emoji as two and combining marks as zero", () => {
    expect(displayWidth("😀")).toBe(2);
    expect(displayWidth("é")).toBe(1);
    expect(displayWidth("a‍b")).toBe(2);
  });
  it("counts a tab as one and other control characters as none", () => {
    expect(charWidth(9)).toBe(1);
    expect(charWidth(7)).toBe(0);
  });
});

describe("splitRow", () => {
  it("drops one leading and one trailing pipe, keeps the rest", () => {
    expect(cells("| a | b |")).toEqual(["a", "b"]);
    expect(cells("a | b")).toEqual(["a", "b"]);
    expect(cells("| a | b")).toEqual(["a", "b"]);
    expect(cells("a | b |")).toEqual(["a", "b"]);
    expect(cells("|| a |")).toEqual(["", "a"]);
    expect(cells("| a ||")).toEqual(["a", ""]);
    expect(cells("| |")).toEqual([""]);
  });
  it("does not split on an escaped pipe", () => {
    expect(cells("| a \\| b | c |")).toEqual(["a \\| b", "c"]);
    expect(cells("| [[a\\|b]] | c |")).toEqual(["[[a\\|b]]", "c"]);
    expect(cells("| `x\\|y` | c |")).toEqual(["`x\\|y`", "c"]);
  });
  it("splits on a pipe after an escaped backslash", () => {
    expect(cells("| a\\\\ | b |")).toEqual(["a\\\\", "b"]);
  });
  it("splits on a pipe inside code that is not escaped, as GFM does", () => {
    expect(cells("| `a|b` | c |")).toEqual(["`a", "b`", "c"]);
  });
  it("gives each cell's content range and its segment", () => {
    const [a, b] = splitRow("|  ab  | c |");
    expect(a).toMatchObject({ text: "ab", from: 3, to: 5, segFrom: 1, segTo: 7 });
    expect(b).toMatchObject({ text: "c", from: 9, to: 10 });
  });
  it("places an empty cell's position inside it", () => {
    expect(splitRow("|   |")[0]).toMatchObject({ text: "", from: 2, to: 2 });
    expect(splitRow("||")[0]).toMatchObject({ text: "", from: 1, to: 1 });
  });
});

describe("parseTable", () => {
  it("reads alignment from the delimiter row", () => {
    const t = parseTable("| a | b | c | d |\n|---|:--|:-:|--:|\n| 1 | 2 | 3 | 4 |")!;
    expect(t.data.aligns).toEqual(["none", "left", "center", "right"]);
    expect(parseAlign("::")).toBeNull();
    expect(parseAlign(":-:")).toBe("center");
  });
  it("pads uneven rows to the widest and keeps extra cells", () => {
    const t = parseTable("| a | b |\n|---|---|\n| 1 |\n| 1 | 2 | 3 |")!;
    expect(t.data.cols).toBe(3);
    expect(t.data.rows).toEqual([
      ["a", "b", ""],
      ["1", "", ""],
      ["1", "2", "3"],
    ]);
    expect(t.data.aligns).toEqual(["none", "none", "none"]);
  });
  it("is null when the delimiter row is not one or the counts differ", () => {
    expect(parseTable("| a | b |\n| x | y |")).toBeNull();
    expect(parseTable("| a | b |\n|---|")).toBeNull();
    expect(parseTable("| a |")).toBeNull();
  });
  it("keeps the indent of the header", () => {
    expect(parseTable("  | a |\n  |---|")!.data.indent).toBe("  ");
  });
});

describe("formatTable", () => {
  it("pads cells so the pipes line up and writes the delimiter row to the same width", () => {
    expect(fmt("a|bb\n-|-\nccc|d")).toBe(["| a   | bb  |", "| --- | --- |", "| ccc | d   |"].join("\n"));
  });
  it("aligns by the delimiter row", () => {
    expect(fmt("|a|b|c|\n|:-|:-:|-:|\n|1|2|3|")).toBe(
      ["| a   |  b  |   c |", "| :-- | :-: | --: |", "| 1   |  2  |   3 |"].join("\n"),
    );
  });
  it("pads by display width, so CJK and emoji cells line up", () => {
    const out = fmt("| 日本 | x |\n|---|---|\n| ab | 😀 |").split("\n");
    expect(out[0]).toBe("| 日本 | x   |");
    expect(out[2]).toBe("| ab   | 😀  |");
    expect(new Set(out.map(displayWidth)).size).toBe(1);
  });
  it("keeps escaped pipes, wikilink aliases and code as they are", () => {
    const src = "| [[a\\|b]] | `x\\|y` |\n|---|---|\n| p \\| q | r |";
    expect(parseTable(fmt(src))!.data.rows).toEqual([
      ["[[a\\|b]]", "`x\\|y`"],
      ["p \\| q", "r"],
    ]);
  });
  it("adds the missing pipes and cells of an uneven table", () => {
    expect(fmt("a | b\n--|--\n1")).toBe(["| a   | b   |", "| --- | --- |", "| 1   |     |"].join("\n"));
  });
  it("is idempotent", () => {
    const once = fmt("a|bb|ccc\n:-|-:|:-:\n日本|x");
    expect(fmt(once)).toBe(once);
  });
  it("reports where each cell's content is", () => {
    const t = parseTable("| a | bb |\n|---|---|\n| | c |")!.data;
    const f = formatTable(t);
    const lines = f.text.split("\n");
    expect(lines[0]!.slice(f.cells[0]![1]!.from, f.cells[0]![1]!.to)).toBe("bb");
    expect(f.cells[1]![0]).toEqual({ from: f.text.indexOf("|", f.text.indexOf("\n", f.text.indexOf("\n") + 1)) + 2, to: f.text.indexOf("|", f.text.indexOf("\n", f.text.indexOf("\n") + 1)) + 2 });
  });
  it("keeps a trailing backslash from escaping the closing pipe", () => {
    const rows = parseTable(fmt("| a\\ | b |\n|---|---|\n| x | y |"))!.data.rows;
    expect(rows[0]).toEqual(["a\\", "b"]);
  });
});

describe("edits", () => {
  const base = (): TableData => parseTable("| a | b |\n|---|:-:|\n| 1 | 2 |")!.data;
  it("inserts and removes rows, never the header", () => {
    expect(insertRow(base(), 1).rows).toEqual([["a", "b"], ["", ""], ["1", "2"]]);
    expect(insertRow(base(), 9).rows).toEqual([["a", "b"], ["1", "2"], ["", ""]]);
    expect(removeRow(base(), 1).rows).toEqual([["a", "b"]]);
    expect(removeRow(base(), 0).rows).toHaveLength(2);
  });
  it("inserts and removes columns with their alignment, keeping one", () => {
    const wider = insertColumn(base(), 1);
    expect(wider.rows).toEqual([["a", "", "b"], ["1", "", "2"]]);
    expect(wider.aligns).toEqual(["none", "none", "center"]);
    const narrower = removeColumn(base(), 0);
    expect(narrower.rows).toEqual([["b"], ["2"]]);
    expect(narrower.aligns).toEqual(["center"]);
    expect(removeColumn(narrower, 0).cols).toBe(1);
  });
  it("sets alignment", () => {
    expect(fmt("| a |\n|---|\n| b |")).toContain("| --- |");
    expect(formatTable(setAlign(parseTable("| a |\n|---|")!.data, 0, "right")).text).toBe("|   a |\n| --: |");
  });
  it("escapes a bare pipe, flattens line breaks and trims in setCell and cellContent", () => {
    expect(cellContent("  a | b\n c \\| d  ")).toBe("a \\| b  c \\| d");
    const data = setCell(base(), 1, 0, "x|y");
    expect(data.rows[1]).toEqual(["x\\|y", "2"]);
    expect(parseTable(formatTable(data).text)!.data.rows[1]).toEqual(["x\\|y", "2"]);
  });
});

describe("locate", () => {
  const layout = parseTable("| a | bb |\n|---|---|\n| c | d |")!.layout;
  it("maps an offset to its cell, and the delimiter row to the row above it", () => {
    expect(locate(layout, 3)).toEqual({ row: 0, col: 0, onDelimiter: false });
    expect(locate(layout, 8)).toEqual({ row: 0, col: 1, onDelimiter: false });
    expect(locate(layout, 12)).toMatchObject({ row: 0, onDelimiter: true });
    expect(locate(layout, 23)).toEqual({ row: 1, col: 0, onDelimiter: false });
    expect(locate(layout, 27)).toEqual({ row: 1, col: 1, onDelimiter: false });
  });
});

// ---- Property tests against the Lezer GFM parser -------------------------------------------------

const SEEDS = 300;

describe("random tables against @lezer/markdown", () => {
  it("parses every cell as the Lezer parser does, whatever the pipes and padding", () => {
    for (let seed = 1; seed <= SEEDS; seed++) {
      const t = authorTable(rng(seed));
      const lz = lezerTables(t.source);
      expect(lz, `seed ${seed}: one table\n${t.source}`).toHaveLength(1);
      expect(lz[0]!.rows, `seed ${seed}: the writer's cells\n${t.source}`).toEqual(t.rows);
      const parsed = parseTable(t.source);
      expect(parsed, `seed ${seed}\n${t.source}`).not.toBeNull();
      const cols = widest(t.rows);
      expect(parsed!.data.rows, `seed ${seed}\n${t.source}`).toEqual(padRows(t.rows, cols));
      expect(parsed!.data.aligns.slice(0, t.aligns.length)).toEqual(t.aligns);
    }
  });

  it("formats to one valid table with the same cells, aligned pipes, and a fixed point", () => {
    for (let seed = 1; seed <= SEEDS; seed++) {
      const t = authorTable(rng(seed));
      const data = parseTable(t.source)!.data;
      const out = formatTable(data).text;
      const lz = lezerTables(out);
      expect(lz, `seed ${seed}\n${out}`).toHaveLength(1);
      expect(lz[0]!.rows, `seed ${seed}\n${out}`).toEqual(padRows(t.rows, data.cols));
      expect(lz[0]!.delimiter.map(alignOf), `seed ${seed}`).toEqual(data.aligns);
      const widths = new Set(out.split("\n").map(displayWidth));
      expect(widths.size, `seed ${seed}: one display width\n${out}`).toBe(1);
      expect(formatTable(parseTable(out)!.data).text, `seed ${seed}: idempotent`).toBe(out);
    }
  });

  it("keeps the table valid through random structural edits on the data", () => {
    for (let seed = 1; seed <= SEEDS; seed++) {
      const r = rng(seed * 7919);
      let data = parseTable(authorTable(r).source)!.data;
      const expected = padRows(data.rows, data.cols);
      let aligns = [...data.aligns];
      for (let step = 0; step < 8; step++) {
        const op = int(r, 0, 5);
        if (op === 0) {
          const at = int(r, 1, data.rows.length);
          data = insertRow(data, at);
          expected.splice(at, 0, Array.from({ length: data.cols }, () => ""));
        } else if (op === 1 && data.rows.length > 1) {
          const at = int(r, 1, data.rows.length - 1);
          data = removeRow(data, at);
          expected.splice(at, 1);
        } else if (op === 2) {
          const at = int(r, 0, data.cols);
          data = insertColumn(data, at);
          expected.forEach((row) => row.splice(at, 0, ""));
          aligns.splice(at, 0, "none");
        } else if (op === 3 && data.cols > 1) {
          const at = int(r, 0, data.cols - 1);
          data = removeColumn(data, at);
          expected.forEach((row) => row.splice(at, 1));
          aligns.splice(at, 1);
        } else if (op === 4) {
          const at = int(r, 0, data.cols - 1);
          const a = pick(r, ["none", "left", "center", "right"] as const);
          data = setAlign(data, at, a);
          aligns = aligns.map((x, i) => (i === at ? a : x));
        } else {
          const row = int(r, 0, data.rows.length - 1);
          const col = int(r, 0, data.cols - 1);
          const typed = pick(r, ["", "z", "a | b", "日本 \\| x", "`c`", "[[n\\|a]]", "tail\\"]);
          data = setCell(data, row, col, typed);
          expected[row]![col] = cellContent(typed);
        }
        const out = formatTable(data).text;
        const lz = lezerTables(out);
        expect(lz, `seed ${seed} step ${step}\n${out}`).toHaveLength(1);
        expect(lz[0]!.rows, `seed ${seed} step ${step}\n${out}`).toEqual(expected);
        expect(lz[0]!.delimiter.map(alignOf), `seed ${seed} step ${step}`).toEqual(aligns);
      }
    }
  });
});

import { describe, expect, it } from "vitest";
import type { EditHunk, ProposedEdit } from "../core/protocol.gen.ts";
import { hasHidden, hunkLines, isWhole, lineText, openIndexes, selectable, staleIndexes, visible, wholeLines, wholeState, wholeTitle, type WholeProposal } from "./model.ts";

const hunk = (over: Partial<EditHunk> = {}): EditHunk => ({
  index: 0,
  line: 2,
  start: 0,
  end: 0,
  removed: "",
  inserted: "",
  lead: "",
  trail: "",
  state: "open",
  ...over,
});

describe("visible", () => {
  it("leaves ordinary text, tabs and accents alone", () => {
    expect(visible("a b\tc é 会議 😀")).toEqual([{ kind: "text", text: "a b\tc é 会議 😀" }]);
    expect(hasHidden("plain text")).toBe(false);
  });

  it("shows bidi controls and zero-width characters as markers and never as themselves", () => {
    const parts = visible("pay\u202Eevil\u202C\u200Bto\u2066x\u2069\uFEFF\u200D");
    const codes = parts.filter((p) => p.kind === "mark").map((p) => (p.kind === "mark" ? p.code : ""));
    expect(codes).toEqual(["U+202E", "U+202C", "U+200B", "U+2066", "U+2069", "U+FEFF", "U+200D"]);
    expect(JSON.stringify(parts)).not.toMatch(/[\u202A-\u202E\u2066-\u2069\u200B-\u200F\uFEFF]/u);
    expect(hasHidden("a\u200Bb")).toBe(true);
    const named = parts.find((p) => p.kind === "mark");
    expect(named).toMatchObject({ name: "RIGHT-TO-LEFT OVERRIDE" });
  });

  it("marks tag characters, control characters, odd spaces and Hangul fillers", () => {
    const codes = (s: string) => visible(s).flatMap((p) => (p.kind === "mark" ? [p.code] : []));
    expect(codes("a\u{E0041}b")).toEqual(["U+E0041"]);
    expect(codes("a\u0007b\u007Fc")).toEqual(["U+0007", "U+007F"]);
    expect(codes("a\u00A0b\u2003c")).toEqual(["U+00A0", "U+2003"]);
    expect(codes("a\u3164b")).toEqual(["U+3164"]);
    expect(codes("a\u2028b")).toEqual(["U+2028"]);
  });
});

describe("hunkLines", () => {
  it("shows a changed word inside its line, marked on both sides", () => {
    const { before, after } = hunkLines(hunk({ lead: "- [ ] ", removed: "call Ana", inserted: "call Bo", trail: " today" }));
    expect(before.map(lineText)).toEqual(["- [ ] call Ana today"]);
    expect(after.map(lineText)).toEqual(["- [ ] call Bo today"]);
    expect(before[0]?.map((s) => s.changed)).toEqual([false, true, false]);
  });

  it("splits a multi-line change into lines, with the lead and the trail on the first and the last", () => {
    const { before, after } = hunkLines(hunk({ lead: "a ", removed: "x\ny", inserted: "x\ny\nz", trail: " b" }));
    expect(before.map(lineText)).toEqual(["a x", "y b"]);
    expect(after.map(lineText)).toEqual(["a x", "y", "z b"]);
  });

  it("shows an insertion of whole lines with the next line as context on both sides", () => {
    const { before, after } = hunkLines(hunk({ inserted: "New\n", trail: "Notes" }));
    expect(before.map(lineText)).toEqual(["Notes"]);
    expect(after.map(lineText)).toEqual(["New", "Notes"]);
  });

  it("never cuts the text short", () => {
    const long = "x".repeat(50_000);
    const { after } = hunkLines(hunk({ inserted: long }));
    expect(lineText(after[0] ?? [])).toHaveLength(50_000);
  });

  it("makes hidden characters in the inserted text visible", () => {
    const { after } = hunkLines(hunk({ inserted: "ok\u202E\u200Bgo" }));
    expect(after.map(lineText)).toEqual(["ok<U+202E><U+200B>go"]);
  });
});

describe("hunks and errors", () => {
  it("offers only open hunks", () => {
    const hs = [hunk({ index: 0 }), hunk({ index: 1, state: "stale" }), hunk({ index: 2, state: "accepted" }), hunk({ index: 3, state: "rejected" }), hunk({ index: 4 })];
    expect(hs.map(selectable)).toEqual([true, false, false, false, true]);
    expect(openIndexes({ hunks: hs } as never)).toEqual([0, 4]);
  });

  it("reads the stale indexes of a proposalStale error", () => {
    expect(staleIndexes({ kind: "conflict", code: "proposalStale", detail: "1,3" })).toEqual([1, 3]);
    expect(staleIndexes({ kind: "conflict", code: "proposalStale", detail: null })).toEqual([]);
    expect(staleIndexes({ kind: "conflict", code: "boardChanged", detail: "1" })).toEqual([]);
  });
});

describe("a new note and a move", () => {
  const base = { id: "p", fileId: "f", path: "Ideas/Trip.md", created: 1, summary: null, hunks: [] as never[], closed: false };
  const create = (text: string, state: "open" | "stale" = "open"): WholeProposal => ({ ...base, change: { type: "create", text, state } }) as unknown as WholeProposal;
  const move = (from: string, to: string): WholeProposal => ({ ...base, path: from, change: { type: "move", from, to, state: "stale" } }) as unknown as WholeProposal;

  it("tells a whole proposal from an edit", () => {
    expect(isWhole({ ...base, change: { type: "edit" } } as unknown as ProposedEdit)).toBe(false);
    expect(isWhole(create("x"))).toBe(true);
    expect(isWhole(move("A.md", "B.md"))).toBe(true);
    expect(wholeState(create("x", "stale"))).toBe("stale");
    expect(wholeState(move("A.md", "B.md"))).toBe("stale");
  });

  it("shows the text of a new note after, with nothing before, line by line", () => {
    const { before, after } = wholeLines(create("# Trip\nPack.\n\nEnd\n"));
    expect(before).toEqual([]);
    expect(after.map(lineText)).toEqual(["# Trip", "Pack.", "", "End"]);
    expect(after.every((l) => l.every((s) => s.changed))).toBe(true);
    expect(wholeLines(create("")).after.map(lineText)).toEqual([""]);
    expect(wholeLines(create("one line")).after.map(lineText)).toEqual(["one line"]);
  });

  it("shows a move as the old path and the new one, never cut short and with hidden characters marked", () => {
    const { before, after } = wholeLines(move("Plan.md", `Archive/${"x".repeat(5000)}\u202E.md`));
    expect(before.map(lineText)).toEqual(["Plan.md"]);
    expect(lineText(after[0] ?? [])).toBe(`Archive/${"x".repeat(5000)}<U+202E>.md`);
    expect(wholeTitle(move("A\u200B.md", "B.md")).paths.map((p) => p.map((x) => (x.kind === "mark" ? x.code : x.text)))).toEqual([["A", "U+200B", ".md"], ["B.md"]]);
    expect(wholeTitle(create("x")).label).toBe("New note");
    expect(wholeTitle(move("A.md", "B.md")).label).toBe("Move note");
  });

  it("makes hidden characters in the text of a new note visible", () => {
    expect(wholeLines(create("ok\u202E\u200Bgo")).after.map(lineText)).toEqual(["ok<U+202E><U+200B>go"]);
  });
});

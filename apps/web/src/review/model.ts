// The pure part of the review of agent edits (row P3-09, docs/design/agent-tools.md, "Notes for the
// review UI"): what a hunk shows, with every invisible character made visible, and which hunks a
// stale refusal names. Nothing here touches the DOM, so the rules are tested on their own.
import type { CoreError, EditHunk, HunkState, ProposedChange, ProposedEdit } from "../core/protocol.gen.ts";

/** A run of text, or one character shown as a marker because it would not show as itself. */
export type Part = { kind: "text"; text: string } | { kind: "mark"; code: string; name: string };

/** A piece of a line: `changed` marks the text the hunk removes (before) or inserts (after). */
export interface Segment {
  parts: Part[];
  changed: boolean;
}

/** One line of a hunk, as a list of segments. */
export type Line = Segment[];

const NAMES: Record<number, string> = {
  0x00ad: "SOFT HYPHEN",
  0x061c: "ARABIC LETTER MARK",
  0x115f: "HANGUL CHOSEONG FILLER",
  0x1160: "HANGUL JUNGSEONG FILLER",
  0x180e: "MONGOLIAN VOWEL SEPARATOR",
  0x200b: "ZERO WIDTH SPACE",
  0x200c: "ZERO WIDTH NON-JOINER",
  0x200d: "ZERO WIDTH JOINER",
  0x200e: "LEFT-TO-RIGHT MARK",
  0x200f: "RIGHT-TO-LEFT MARK",
  0x2028: "LINE SEPARATOR",
  0x2029: "PARAGRAPH SEPARATOR",
  0x202a: "LEFT-TO-RIGHT EMBEDDING",
  0x202b: "RIGHT-TO-LEFT EMBEDDING",
  0x202c: "POP DIRECTIONAL FORMATTING",
  0x202d: "LEFT-TO-RIGHT OVERRIDE",
  0x202e: "RIGHT-TO-LEFT OVERRIDE",
  0x2060: "WORD JOINER",
  0x2061: "FUNCTION APPLICATION",
  0x2062: "INVISIBLE TIMES",
  0x2063: "INVISIBLE SEPARATOR",
  0x2064: "INVISIBLE PLUS",
  0x2066: "LEFT-TO-RIGHT ISOLATE",
  0x2067: "RIGHT-TO-LEFT ISOLATE",
  0x2068: "FIRST STRONG ISOLATE",
  0x2069: "POP DIRECTIONAL ISOLATE",
  0x3164: "HANGUL FILLER",
  0xfeff: "ZERO WIDTH NO-BREAK SPACE",
  0xffa0: "HALFWIDTH HANGUL FILLER",
};

/**
 * Characters that do not show as themselves: format characters (bidi controls, zero-width
 * characters, tag characters), control characters other than the line break and the tab, line and
 * paragraph separators, spaces other than the ordinary one, and the blank letters of Hangul.
 */
const HIDDEN = /[\p{Cf}\p{Cc}\p{Zl}\p{Zp}\p{Zs}\u115F\u1160\u3164\uFFA0]/u;

function isHidden(ch: string): boolean {
  return ch !== " " && ch !== "\n" && ch !== "\t" && HIDDEN.test(ch);
}

/** `U+202E` for a code point. */
export function codeOf(ch: string): string {
  const cp = ch.codePointAt(0) ?? 0;
  return `U+${cp.toString(16).toUpperCase().padStart(4, "0")}`;
}

function nameOf(ch: string): string {
  const cp = ch.codePointAt(0) ?? 0;
  if (NAMES[cp]) return NAMES[cp];
  if (cp >= 0xe0000 && cp <= 0xe007f) return "TAG CHARACTER";
  if (cp < 0x20 || (cp >= 0x7f && cp < 0xa0)) return "CONTROL CHARACTER";
  if (/\p{Zs}/u.test(ch)) return "SPACE";
  return "INVISIBLE CHARACTER";
}

/**
 * `text` as parts: its ordinary characters as text and every hidden one as a marker with its
 * code. The hidden characters themselves are never in the output, so none of them can reorder
 * or hide what is around it.
 */
export function visible(text: string): Part[] {
  const parts: Part[] = [];
  let run = "";
  for (const ch of text) {
    if (isHidden(ch)) {
      if (run) parts.push({ kind: "text", text: run });
      run = "";
      parts.push({ kind: "mark", code: codeOf(ch), name: nameOf(ch) });
    } else {
      run += ch;
    }
  }
  if (run) parts.push({ kind: "text", text: run });
  return parts;
}

/** True when `text` holds a character `visible` would show as a marker. */
export function hasHidden(text: string): boolean {
  for (const ch of text) if (isHidden(ch)) return true;
  return false;
}

/**
 * `lead + middle + trail` cut into lines, with the middle marked as changed. A line break in
 * the middle starts a new line; the lead stays on the first line and the trail on the last.
 */
function sideLines(lead: string, middle: string, trail: string): Line[] {
  const pieces: { text: string; changed: boolean }[][] = [[]];
  const push = (text: string, changed: boolean) => {
    const lines = text.split("\n");
    lines.forEach((line, i) => {
      if (i > 0) pieces.push([]);
      if (line) pieces[pieces.length - 1]?.push({ text: line, changed });
    });
  };
  push(lead, false);
  push(middle, true);
  push(trail, false);
  return pieces.map((line) => line.map(({ text, changed }) => ({ parts: visible(text), changed })));
}

/**
 * The two sides of a hunk: the base text's lines `lead + removed + trail` and the proposed text's
 * lines `lead + inserted + trail`. The full `removed` and `inserted`, never cut short.
 */
export function hunkLines(h: EditHunk): { before: Line[]; after: Line[] } {
  return { before: sideLines(h.lead, h.removed, h.trail), after: sideLines(h.lead, h.inserted, h.trail) };
}

/** The text of a line, markers written as `<U+202E>`, for a label or a test. */
export function lineText(line: Line): string {
  return line.map((s) => s.parts.map((p) => (p.kind === "text" ? p.text : `<${p.code}>`)).join("")).join("");
}

/** A hunk the user can choose to accept. */
export function selectable(h: EditHunk): boolean {
  return h.state === "open";
}

/** The indexes of the hunks a proposal offers for acceptance. */
export function openIndexes(p: ProposedEdit): number[] {
  return p.hunks.filter(selectable).map((h) => h.index);
}

/** The hunks a `conflict`/`proposalStale` error names (its `detail` is indexes joined by commas). */
export function staleIndexes(error: Pick<CoreError, "kind" | "code" | "detail">): number[] {
  if (error.kind !== "conflict" || error.code !== "proposalStale" || !error.detail) return [];
  return error.detail
    .split(",")
    .map((n) => Number(n))
    .filter((n) => Number.isInteger(n) && n >= 0);
}

/** "Hunk 2" (1-based, as the person counts) with the line of the base text it starts at. */
export function hunkTitle(h: EditHunk): string {
  return `Hunk ${h.index + 1}, line ${h.line}`;
}

/** A proposal of a new note or a move: decided whole, with no hunks (docs/design/agent-tools.md, "Create and move"). */
export type WholeProposal = ProposedEdit & { change: Exclude<ProposedChange, { type: "edit" }> };

/** True for a create or a move. */
export function isWhole(p: ProposedEdit): p is WholeProposal {
  return p.change.type !== "edit";
}

/** Where a create or a move stands: open, stale (the path is taken or the note moved), accepted or rejected. */
export function wholeState(p: WholeProposal): HunkState {
  return p.change.state;
}

/** One line of text drawn as a changed piece: every character visible, none hidden. */
function changedLine(text: string): Line {
  return [{ parts: visible(text), changed: true }];
}

/**
 * The two sides of a create or a move. A create has nothing before and the new text after, line by
 * line (a closing line break does not make an empty last line). A move shows the old path before and
 * the new one after. Everything goes through `visible`, and nothing is cut short.
 */
export function wholeLines(p: WholeProposal): { before: Line[]; after: Line[] } {
  if (p.change.type === "create") {
    const lines = p.change.text.split("\n");
    if (lines.length > 1 && lines[lines.length - 1] === "") lines.pop();
    return { before: [], after: lines.map(changedLine) };
  }
  return { before: [changedLine(p.change.from)], after: [changedLine(p.change.to)] };
}

/** What a create or a move says it does, for a heading: the paths as parts, hidden characters marked. */
export function wholeTitle(p: WholeProposal): { label: string; paths: Part[][] } {
  if (p.change.type === "create") return { label: "New note", paths: [visible(p.path)] };
  return { label: "Move note", paths: [visible(p.change.from), visible(p.change.to)] };
}

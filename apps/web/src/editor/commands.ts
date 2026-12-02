// Editing commands for Markdown notes. Each is a CodeMirror `StateCommand`: it needs only an
// `EditorState` and a `dispatch`, so it runs the same in a browser, a webview and a unit test.
// Nothing here knows about React.
import { indentLess, insertTab } from "@codemirror/commands";
import { ensureSyntaxTree, indentUnit, syntaxTree } from "@codemirror/language";
import {
  EditorSelection,
  type ChangeSpec,
  type EditorState,
  type SelectionRange,
  type StateCommand,
  type Text,
} from "@codemirror/state";
import type { SyntaxNode } from "@lezer/common";

/** The syntax tree, parsed far enough to be asked about `state`'s whole document. */
function treeOf(state: EditorState) {
  return ensureSyntaxTree(state, state.doc.length, 50) ?? syntaxTree(state);
}

/** True when `pos` is in a code block or inline code, where Markdown commands stay out. */
export function inCode(state: EditorState, pos: number): boolean {
  for (let n: SyntaxNode | null = treeOf(state).resolveInner(pos, -1); n; n = n.parent) {
    if (n.name === "FencedCode" || n.name === "CodeBlock" || n.name === "InlineCode") return true;
  }
  return false;
}

/** `scheme://rest` or `mailto:rest`, with no whitespace. */
export function isUrl(text: string): boolean {
  return /^(?:[a-z][a-z0-9+.-]*:\/\/|mailto:)\S+$/i.test(text);
}

// ---- Wrapping: bold, italic, strikethrough, inline code, highlight ----------------------------

/** Syntax node names that mean "this marker pair is real", so `**a** and **b**` is not one bold run. */
const NODE_FOR: Record<string, string | undefined> = {
  "**": "StrongEmphasis",
  "*": "Emphasis",
  "~~": "Strikethrough",
  "`": "InlineCode",
};

function hasAncestor(state: EditorState, from: number, to: number, name: string): boolean {
  for (let n: SyntaxNode | null = treeOf(state).resolveInner(from, 1); n; n = n.parent) {
    if (n.name === name && n.from <= from && n.to >= to) return true;
  }
  return false;
}

/** How many `*` (at most 3) sit directly before `pos`, or after it. */
function starsBefore(doc: Text, pos: number): number {
  let n = 0;
  while (n < 3 && pos - n > 0 && doc.sliceString(pos - n - 1, pos - n) === "*") n++;
  return n;
}
function starsAfter(doc: Text, pos: number): number {
  let n = 0;
  while (n < 3 && pos + n < doc.length && doc.sliceString(pos + n, pos + n + 1) === "*") n++;
  return n;
}

/** `*` runs encode both: 1 is italic, 2 is bold, 3 is both. */
function starRunActive(marker: string, run: number): boolean {
  return marker === "**" ? run >= 2 : run === 1 || run === 3;
}

/** Are the characters just outside [from, to] this marker, and does the syntax tree agree? */
function wrappedOutside(state: EditorState, from: number, to: number, marker: string): boolean {
  const { doc } = state;
  const m = marker.length;
  if (from - m < 0 || to + m > doc.length) return false;
  if (marker[0] === "*") {
    if (!starRunActive(marker, Math.min(starsBefore(doc, from), starsAfter(doc, to)))) return false;
  } else if (doc.sliceString(from - m, from) !== marker || doc.sliceString(to, to + m) !== marker) return false;
  const name = NODE_FOR[marker];
  return !name || hasAncestor(state, from, to, name);
}

/** Does the selected text itself start and end with this marker, as one run? */
function wrappedInside(state: EditorState, from: number, to: number, marker: string): boolean {
  const m = marker.length;
  if (to - from < 2 * m) return false;
  const text = state.doc.sliceString(from, to);
  if (marker[0] === "*") {
    const lead = /^\*{1,3}/.exec(text)?.[0].length ?? 0;
    const tail = /\*{1,3}$/.exec(text)?.[0].length ?? 0;
    if (lead === text.length || !starRunActive(marker, Math.min(lead, tail))) return false;
  } else if (!text.startsWith(marker) || !text.endsWith(marker)) return false;
  const name = NODE_FOR[marker];
  return !name || hasAncestor(state, from, to, name);
}

function wrapRange(state: EditorState, range: SelectionRange, marker: string) {
  const { doc } = state;
  const m = marker.length;
  let { from, to } = range;

  if (range.empty) {
    // `**|**` with the cursor between the markers: take them out again.
    const between =
      from >= m &&
      to + m <= doc.length &&
      (marker[0] === "*"
        ? starsBefore(doc, from) === m && starsAfter(doc, to) === m
        : doc.sliceString(from - m, from) === marker && doc.sliceString(to, to + m) === marker);
    if (between) {
      return {
        changes: [
          { from: from - m, to: from },
          { from: to, to: to + m },
        ],
        range: EditorSelection.cursor(from - m),
      };
    }
    // `**bold¦**`: the marker is already open, so the second press steps out of it.
    if (from > 0 && to + m <= doc.length) {
      const closes = marker[0] === "*" ? starRunActive(marker, starsAfter(doc, to)) : doc.sliceString(to, to + m) === marker;
      const name = NODE_FOR[marker];
      if (closes && doc.sliceString(to, to + m) === marker && (!name || hasAncestor(state, from - 1, to, name))) {
        return { range: EditorSelection.cursor(to + m) };
      }
    }
    return { changes: { from, insert: marker + marker }, range: EditorSelection.cursor(from + m) };
  }

  // Whitespace at the edge of the selection would make `** a**`, which is not emphasis.
  const text = doc.sliceString(from, to);
  const trimmed = text.trim();
  if (trimmed) {
    from += text.length - text.trimStart().length;
    to -= text.length - text.trimEnd().length;
  }

  if (wrappedOutside(state, from, to, marker)) {
    return {
      changes: [
        { from: from - m, to: from },
        { from: to, to: to + m },
      ],
      range: EditorSelection.range(from - m, to - m),
    };
  }
  if (wrappedInside(state, from, to, marker)) {
    return {
      changes: [
        { from, to: from + m },
        { from: to - m, to },
      ],
      range: EditorSelection.range(from, to - 2 * m),
    };
  }
  return {
    changes: [
      { from, insert: marker },
      { from: to, insert: marker },
    ],
    range: EditorSelection.range(from + m, to + m),
  };
}

/** Toggle a symmetric Markdown marker around each selection. With no selection it inserts the pair and puts the cursor between. */
export function toggleWrap(marker: string): StateCommand {
  return ({ state, dispatch }) => {
    dispatch(state.update(state.changeByRange((range) => wrapRange(state, range, marker)), { scrollIntoView: true, userEvent: "input" }));
    return true;
  };
}

export const toggleBold = toggleWrap("**");
export const toggleItalic = toggleWrap("*");
export const toggleStrikethrough = toggleWrap("~~");
export const toggleInlineCode = toggleWrap("`");

// ---- Links -----------------------------------------------------------------------------------

/**
 * `[selection]()` with the cursor in the parentheses. A selected URL becomes `[](url)` with
 * the cursor in the brackets; no selection gives `[]()`.
 */
export const insertLink: StateCommand = ({ state, dispatch }) => {
  dispatch(
    state.update(
      state.changeByRange((range) => {
        const text = state.sliceDoc(range.from, range.to);
        if (isUrl(text)) {
          return { changes: { from: range.from, to: range.to, insert: `[](${text})` }, range: EditorSelection.cursor(range.from + 1) };
        }
        return {
          changes: { from: range.from, to: range.to, insert: `[${text}]()` },
          range: EditorSelection.cursor(range.from + (range.empty ? 1 : text.length + 3)),
        };
      }),
      { scrollIntoView: true, userEvent: "input" },
    ),
  );
  return true;
};

// ---- Lists and tasks -------------------------------------------------------------------------

/** Quote prefix, bullet or number, and the spaces after it. */
const LIST_ITEM = /^(\s*(?:>\s*)*)([-*+]|\d{1,9}[.)])(\s+)/;
const TASK_ITEM = /^(\s*(?:>\s*)*)([-*+]|\d{1,9}[.)])(\s+)\[([ xX])\](?=\s|$)/;

/** The distinct lines the selection touches (a range ending at a line start does not touch that line). */
function selectedLines(state: EditorState) {
  const seen = new Set<number>();
  const lines = [];
  for (const r of state.selection.ranges) {
    const last = r.empty ? r.to : state.doc.lineAt(r.to).from === r.to && r.to > r.from ? r.to - 1 : r.to;
    for (let pos = r.from; pos <= last; ) {
      const line = state.doc.lineAt(pos);
      if (!seen.has(line.from)) {
        seen.add(line.from);
        lines.push(line);
      }
      pos = line.to + 1;
    }
  }
  return lines;
}

/**
 * Task checkbox on each selected line: `- [ ]` and `- [x]` swap, a list item gains `[ ] `, and any
 * other line becomes a `- [ ] ` task. Lines in code are left alone.
 */
export const toggleTask: StateCommand = ({ state, dispatch }) => {
  const changes: ChangeSpec[] = [];
  for (const line of selectedLines(state)) {
    if (inCode(state, line.from)) continue;
    const task = TASK_ITEM.exec(line.text);
    if (task) {
      const at = line.from + task[1]!.length + task[2]!.length + task[3]!.length + 1;
      changes.push({ from: at, to: at + 1, insert: task[4] === " " ? "x" : " " });
      continue;
    }
    const item = LIST_ITEM.exec(line.text);
    if (item) changes.push({ from: line.from + item[0].length, insert: "[ ] " });
    else changes.push({ from: line.from + /^\s*/.exec(line.text)![0].length, insert: "- [ ] " });
  }
  if (!changes.length) return true; // nothing to toggle, but keep Mod-Enter from inserting a blank line
  const change = state.changes(changes);
  // Cursors at a line start end up after the new `- [ ] `, not before it.
  dispatch(state.update({ changes: change, selection: state.selection.map(change, 1), userEvent: "input", scrollIntoView: true }));
  return true;
};

function onlyListLines(state: EditorState) {
  const lines = selectedLines(state);
  return lines.length > 0 && lines.every((l) => LIST_ITEM.test(l.text) && !inCode(state, l.from)) ? lines : null;
}

/** Tab: indent the selected list items one level; anywhere else insert a tab (or indent a multi-line selection). */
export const indentListMore: StateCommand = (target) => {
  const { state, dispatch } = target;
  const lines = onlyListLines(state);
  if (!lines) return insertTab(target);
  const unit = state.facet(indentUnit);
  dispatch(state.update({ changes: lines.map((l) => ({ from: l.from, insert: unit })), userEvent: "input.indent", scrollIntoView: true }));
  return true;
};

/** Shift-Tab: take one level of indentation off the selected list items. */
export const indentListLess: StateCommand = (target) => {
  const { state, dispatch } = target;
  const lines = onlyListLines(state);
  if (!lines) return indentLess(target);
  const unit = state.facet(indentUnit);
  const changes: ChangeSpec[] = [];
  for (const l of lines) {
    const lead = /^[ \t]*/.exec(l.text)![0];
    if (!lead) continue;
    if (lead.startsWith("\t")) changes.push({ from: l.from, to: l.from + 1 });
    else changes.push({ from: l.from, to: l.from + Math.min(unit.length, /^ */.exec(lead)![0].length) });
  }
  if (changes.length) dispatch(state.update({ changes, userEvent: "delete.dedent", scrollIntoView: true }));
  return true;
};

// ---- Comments: %% ... %% ---------------------------------------------------------------------

const COMMENT = /^%% ?([\s\S]*?) ?%%$/;

/** The `%% ` and ` %%` just outside [from, to], as lengths, or null. */
function commentOutside(doc: Text, from: number, to: number): [number, number] | null {
  for (const open of ["%% ", "%%"]) {
    if (from < open.length || doc.sliceString(from - open.length, from) !== open) continue;
    for (const close of [" %%", "%%"]) {
      if (to + close.length <= doc.length && doc.sliceString(to, to + close.length) === close) return [open.length, close.length];
    }
  }
  return null;
}

/**
 * Obsidian comments. A selection is wrapped in `%% ... %%`, or unwrapped when it already is (the
 * markers may be inside or just outside the selection). With no selection the whole line toggles.
 */
export const toggleComment: StateCommand = ({ state, dispatch }) => {
  const { doc } = state;
  const spec = state.changeByRange((range) => {
    let { from, to } = range;
    let head = range.head;
    if (range.empty) {
      const line = doc.lineAt(range.head);
      const lead = /^\s*/.exec(line.text)![0].length;
      const body = line.text.trim();
      if (!body) {
        return { changes: { from: line.from + lead, insert: "%%  %%" }, range: EditorSelection.cursor(line.from + lead + 3) };
      }
      from = line.from + lead;
      to = from + body.length;
      head = range.head;
    }
    const text = doc.sliceString(from, to);
    const inner = COMMENT.exec(text);
    if (inner) {
      const lost = text.startsWith("%% ") ? 3 : 2;
      const body = inner[1]!;
      const map = (p: number) => Math.max(from, Math.min(from + body.length, p - lost));
      return {
        changes: { from, to, insert: body },
        range: range.empty ? EditorSelection.cursor(map(head)) : EditorSelection.range(from, from + body.length),
      };
    }
    const outside = commentOutside(doc, from, to);
    if (outside) {
      return {
        changes: [
          { from: from - outside[0], to: from },
          { from: to, to: to + outside[1] },
        ],
        range: range.empty ? EditorSelection.cursor(head - outside[0]) : EditorSelection.range(from - outside[0], to - outside[0]),
      };
    }
    return {
      changes: [
        { from, insert: "%% " },
        { from: to, insert: " %%" },
      ],
      range: range.empty ? EditorSelection.cursor(head <= from ? head : head >= to ? head + 6 : head + 3) : EditorSelection.range(from + 3, to + 3),
    };
  });
  dispatch(state.update(spec, { scrollIntoView: true, userEvent: "input" }));
  return true;
};

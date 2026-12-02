import { Facet, type EditorSelection, type EditorState } from "@codemirror/state";

/**
 * When a node's Markdown syntax is shown instead of rendered.
 *
 * - `node`: while any selection range touches the node's own range. A cursor right before or
 *   right after `**bold**` touches it. This is the rule for inline elements: only the
 *   element under the cursor opens, the rest of the line stays rendered.
 * - `lines`: while any selection range touches any line the node spans, from the start of
 *   its first line to the end of its last. This is the rule for headings, list markers
 *   and every block: the cursor anywhere on the line, or anywhere in the block, opens it.
 * - `never`: always rendered. The renderer can still ask `touches` for finer rules.
 */
export type RevealRule = "node" | "lines" | "never";

/** Whether any selection range touches `[from, to]`, ends included. */
export function selectionTouches(selection: EditorSelection, from: number, to: number): boolean {
  for (const r of selection.ranges) if (r.from <= to && r.to >= from) return true;
  return false;
}

/** Whether any selection range touches a line that `[from, to]` is on. */
export function selectionTouchesLines(state: EditorState, from: number, to: number): boolean {
  const doc = state.doc;
  const start = doc.lineAt(from).from;
  const end = to === from ? doc.lineAt(from).to : doc.lineAt(to).to;
  return selectionTouches(state.selection, start, end);
}

/**
 * For an editor that only shows a note (an embed): no syntax is ever shown, wherever the
 * selection is. Provide `true`.
 */
export const revealDisabled = Facet.define<boolean, boolean>({ combine: (values) => values.includes(true) });

/** Whether the rule shows the syntax of the node at `[from, to]` in this state. */
export function isRevealed(rule: RevealRule, state: EditorState, from: number, to: number): boolean {
  if (state.facet(revealDisabled)) return false;
  switch (rule) {
    case "node":
      return selectionTouches(state.selection, from, to);
    case "lines":
      return selectionTouchesLines(state, from, to);
    case "never":
      return false;
  }
}

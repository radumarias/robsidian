// Helpers for editor tests: write a document with selection markers, run a command, read it back.
// `¦` is a cursor, `«` and `»` open and close a selection (the head is at `»`; write `»«` for a
// backwards selection). They are not Markdown, so they cannot clash with the text under test.
import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { indentUnit } from "@codemirror/language";
import { livePreviewMarkdown } from "./livepreview/syntax/index.ts";
import { languages } from "@codemirror/language-data";
import { mathSyntax } from "./math/syntax.ts";
import { EditorSelection, EditorState, type SelectionRange, type StateCommand } from "@codemirror/state";

export function stateFrom(marked: string): EditorState {
  let doc = "";
  const ranges: SelectionRange[] = [];
  let anchor: number | null = null;
  for (const ch of marked) {
    if (ch === "¦") ranges.push(EditorSelection.cursor(doc.length));
    else if (ch === "«") anchor = doc.length;
    else if (ch === "»") {
      ranges.push(EditorSelection.range(anchor ?? doc.length, doc.length));
      anchor = null;
    } else doc += ch;
  }
  return EditorState.create({
    doc,
    selection: ranges.length ? EditorSelection.create(ranges, ranges.length - 1) : undefined,
    extensions: [markdown({ base: markdownLanguage, addKeymap: false, extensions: [...livePreviewMarkdown, mathSyntax], codeLanguages: languages }), EditorState.allowMultipleSelections.of(true), indentUnit.of("\t")],
  });
}

export function show(state: EditorState): string {
  const marks: [number, string][] = [];
  for (const r of state.selection.ranges) {
    if (r.empty) marks.push([r.from, "¦"]);
    else marks.push([r.from, "«"], [r.to, "»"]);
  }
  marks.sort((a, b) => a[0] - b[0]);
  let out = "";
  let at = 0;
  for (const [pos, ch] of marks) {
    out += state.doc.sliceString(at, pos) + ch;
    at = pos;
  }
  return out + state.doc.sliceString(at);
}

/** Run a command on a marked document and return the marked result. */
export function run(command: StateCommand, marked: string): string {
  let state = stateFrom(marked);
  const handled = command({
    state,
    dispatch: (tr) => {
      state = tr.state;
    },
  });
  if (!handled) throw new Error("command did not handle the state");
  return show(state);
}

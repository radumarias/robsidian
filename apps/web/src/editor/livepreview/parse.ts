// Parsing ahead in short slices (P5-09d). CodeMirror's own background parse runs in idle
// time, but in Chromium, which has `navigator.scheduling.isInputPending`, it parses for up
// to 100 ms at a time when no input is pending: scrolling a long note into text it had not
// parsed gave one long task and dropped frames (performance.md, P5-09b). This plugin does
// the same parse in slices of a few milliseconds, each its own task, so that CodeMirror's
// parser finds the work done. See "Parsing ahead" in docs/design/live-preview.md.
import { ensureSyntaxTree, language, syntaxTree } from "@codemirror/language";
import { ViewPlugin, type EditorView, type ViewUpdate } from "@codemirror/view";

/** Parse time per task. CodeMirror counts it in whole milliseconds, so a slice can run 1 ms over. */
const SLICE_MS = 3;

/**
 * How far past the end of the viewport the tree is parsed, in stages: a little first, so
 * the lines in view get their block widgets soon; then as far as CodeMirror's own parser
 * goes (`Work.MaxParseAhead`, 100,000 characters), so it does not start a slice of its own;
 * then far enough that a scroll does not reach unparsed text in any usual note.
 */
const STAGES = [20_000, 100_000, 1_000_000];

type Cancel = () => void;

interface Scheduler {
  postTask(task: () => void, options: { priority: "background"; signal: AbortSignal }): Promise<unknown>;
}

/** Run `task` in a task of its own, after rendering and input when the browser can tell. */
function later(task: () => void): Cancel {
  const scheduler = (globalThis as { scheduler?: Partial<Scheduler> }).scheduler;
  if (typeof scheduler?.postTask === "function") {
    const abort = new AbortController();
    scheduler.postTask(task, { priority: "background", signal: abort.signal }).catch(() => undefined);
    return () => abort.abort();
  }
  const timer = setTimeout(task, 0);
  return () => clearTimeout(timer);
}

class ParseAhead {
  private cancel: Cancel | null = null;

  constructor(readonly view: EditorView) {
    this.schedule();
  }

  update(u: ViewUpdate): void {
    if (u.docChanged || u.viewportChanged || syntaxTree(u.state) !== syntaxTree(u.startState)) this.schedule();
  }

  destroy(): void {
    this.cancel?.();
    this.cancel = null;
  }

  /** Where the next stage ends, or `null` when the editor's tree reaches the last one. */
  private target(): number | null {
    const { state, viewport } = this.view;
    if (!state.facet(language)) return null;
    const have = syntaxTree(state).length;
    const len = state.doc.length;
    for (const ahead of STAGES) {
      const to = Math.min(len, viewport.to + ahead);
      if (to > have) return to;
    }
    return null;
  }

  private schedule(): void {
    if (this.cancel || this.target() === null) return;
    this.cancel = later(() => this.step());
  }

  private step(): void {
    this.cancel = null;
    const upto = this.target();
    if (upto === null) return;
    const tree = ensureSyntaxTree(this.view.state, upto, SLICE_MS);
    // Done to this stage: hand the tree to the editor, as `forceParsing` does. The update
    // that follows schedules the next stage.
    if (tree && tree !== syntaxTree(this.view.state)) this.view.dispatch({});
    else if (!tree) this.schedule();
  }
}

/** Parses the note ahead of the viewport in slices of `SLICE_MS`. */
export const parseAhead = ViewPlugin.fromClass(ParseAhead);

// STOPGAP: a search hit has no position in its note (index.md, "Full-text search"), so after
// the note opens the panel looks for the query's first match in the editor's text and selects
// it. When a hit carries `span`, replace this with a jump to that range.
import { EditorSelection } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { getActiveEditor } from "../commands/activeEditor.ts";
import { useShell } from "../state/index.ts";
import { findFirstMatch } from "./model.ts";

const titleOf = (path: string) => (path.split("/").pop() ?? path).replace(/\.md$/i, "");

/** Open `path` in the focused pane. */
export function openNote(path: string): void {
  useShell.getState().dispatch({ type: "openTab", path, title: titleOf(path) });
}

/** The editor of `path` once its text has arrived from the core. */
function readyEditor(path: string): EditorView | null {
  const view = getActiveEditor();
  if (!view || view.contentDOM.getAttribute("aria-label") !== `Editing ${path}`) return null;
  return view.dom.dataset["docSync"] === "synced" ? view : null;
}

/** Select the first match of `query` in `path`'s editor. Waits for the editor; gives up after `timeoutMs`. */
export function revealFirstMatch(path: string, query: string, timeoutMs = 4000): Promise<boolean> {
  return new Promise((resolve) => {
    const started = Date.now();
    const attempt = () => {
      const view = readyEditor(path);
      if (view) {
        const m = findFirstMatch(view.state.doc.toString(), query);
        if (!m) return resolve(false);
        view.dispatch({ selection: EditorSelection.range(m.from, m.to), effects: EditorView.scrollIntoView(m.from, { y: "center" }) });
        view.focus();
        return resolve(true);
      }
      if (Date.now() - started > timeoutMs) return resolve(false);
      setTimeout(attempt, 50);
    };
    attempt();
  });
}

/** Open a hit's note and select the first match in it. */
export async function openHit(path: string, query: string): Promise<boolean> {
  openNote(path);
  return revealFirstMatch(path, query);
}

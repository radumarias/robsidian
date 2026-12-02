import { EditorView } from "@codemirror/view";
import { useShell } from "../state/index.ts";
import { noteName } from "./indexModel.ts";

/** The editor of the note tab for `path`, once it is on screen. */
function editorFor(path: string): { dom: HTMLElement; view: EditorView; synced: boolean } | null {
  for (const el of document.querySelectorAll<HTMLElement>(".cm-content[aria-label]")) {
    if (el.getAttribute("aria-label") !== `Editing ${path}`) continue;
    const dom = el.closest<HTMLElement>(".cm-editor");
    const view = dom ? EditorView.findFromDOM(dom) : null;
    if (dom && view) return { dom, view, synced: dom.dataset["docSync"] !== "loading" };
  }
  return null;
}

/** Put the cursor at `at` (UTF-16 units) in the open editor of `path` and scroll it into view. */
export function scrollEditorTo(path: string, at: number): boolean {
  const ed = editorFor(path);
  if (!ed || !ed.synced) return false;
  const pos = Math.min(Math.max(0, at), ed.view.state.doc.length);
  ed.view.dispatch({ selection: { anchor: pos }, effects: EditorView.scrollIntoView(pos, { y: "start", yMargin: 24 }) });
  ed.view.focus();
  return true;
}

/**
 * Open a note in a tab (or show its open tab) and, when `at` is given, scroll its editor to that
 * position. The editor mounts after the tab does, so the scroll waits for it, a few frames at most.
 */
export function openNote(path: string, at?: number): void {
  useShell.getState().dispatch({ type: "openTab", path, title: noteName(path) });
  if (at === undefined) return;
  let tries = 0;
  const attempt = () => {
    if (scrollEditorTo(path, at) || ++tries > 120) return;
    setTimeout(attempt, 25);
  };
  attempt();
}

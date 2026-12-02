import { useShell } from "../state/index.ts";
import { PASTE_NOTE_PATH } from "../views/paths.ts";

/** Sidebar entry for the "Paste a note" view, which needs a whole pane. */
export function PastePanel() {
  const dispatch = useShell((s) => s.dispatch);
  return (
    <div className="panel-empty">
      <p>Paste Markdown and see what the core reads from it: properties, tags, links and more.</p>
      <button type="button" className="btn" onClick={() => dispatch({ type: "openTab", path: PASTE_NOTE_PATH, title: "Paste a note" })}>
        Open Paste a note
      </button>
    </div>
  );
}

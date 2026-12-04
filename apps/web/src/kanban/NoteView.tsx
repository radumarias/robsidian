import { lazy, Suspense, useEffect, useState } from "react";
import { getCore } from "../core/index.ts";
import type { FileId, KanbanBoard } from "../core/protocol.gen.ts";
import { isSingleFilePath } from "../singlefile/files.ts";
import { useVaultSession } from "../vault/index.ts";

// CodeMirror and the board view load when a note opens that needs them, not with the shell.
const EditorView = lazy(() => import("../editor/EditorView.tsx").then((m) => ({ default: m.EditorView })));
const BoardView = lazy(() => import("./BoardView.tsx").then((m) => ({ default: m.BoardView })));

type Probe = { state: "checking" } | { state: "plain" } | { state: "board"; id: FileId; board: KanbanBoard };

const loading = <div className="pane-empty muted">Loading</div>;

/**
 * The view of a note tab (row P5-04b): a note with `kanban-plugin` frontmatter opens as a board,
 * with a toggle to its Markdown source; any other note opens in the editor. The core says whether
 * a note is a board (`kanbanBoard`), so the check is the core's frontmatter reader, not a guess.
 * Notes outside an open vault (a single file, the in-memory vault) are never boards.
 */
export function NoteView({ path, title }: { path: string; title: string }) {
  const vaultOpen = useVaultSession((s) => s.phase.phase === "open");
  const eligible = vaultOpen && !isSingleFilePath(path) && path.toLowerCase().endsWith(".md");
  const [mode, setMode] = useState<"board" | "source">("board");
  const [probe, setProbe] = useState<Probe>({ state: "checking" });

  // Read again each time the board is shown, so edits made in the source appear.
  useEffect(() => {
    if (!eligible || mode !== "board") return;
    let current = true;
    void (async () => {
      try {
        const core = getCore();
        const id = (await core.request<"idForPath">({ type: "idForPath", path })).value;
        const board = id === null ? null : await core.kanbanBoard(id);
        if (current) setProbe(id !== null && board !== null ? { state: "board", id, board } : { state: "plain" });
      } catch {
        // A note the core cannot read as a board still opens in the editor.
        if (current) setProbe({ state: "plain" });
      }
    })();
    return () => {
      current = false;
    };
  }, [eligible, mode, path]);

  /** Back from the source: the board is read again, since the text may have changed. */
  const showBoard = () => {
    if (mode === "board") return;
    setProbe({ state: "checking" });
    setMode("board");
  };

  const editor = (
    <Suspense fallback={<div className="pane-empty muted">Loading editor</div>}>
      <EditorView path={path} title={title} />
    </Suspense>
  );
  if (!eligible) return editor;
  if (mode === "board" && probe.state === "checking") return loading;
  if (mode === "board" && probe.state === "plain") return editor;

  const toggle = (
    <div className="kb-modebar" role="group" aria-label="Note view">
      <button type="button" className="kb-mode" aria-pressed={mode === "board"} onClick={showBoard}>
        Board
      </button>
      <button type="button" className="kb-mode" aria-pressed={mode === "source"} onClick={() => setMode("source")}>
        Markdown
      </button>
    </div>
  );
  return (
    <div className="kb-note">
      {toggle}
      {mode === "source" ? (
        editor
      ) : probe.state === "board" ? (
        <Suspense fallback={loading}>
          <article className="kb-view" aria-label={title}>
            <h1 className="editor-title">{title}</h1>
            <BoardView key={`${probe.id}`} id={probe.id} initial={probe.board} />
          </article>
        </Suspense>
      ) : null}
    </div>
  );
}

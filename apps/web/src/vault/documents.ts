import { history, historyKeymap, redo } from "@codemirror/commands";
import { Annotation, Compartment, EditorState, Transaction } from "@codemirror/state";
import { EditorView, ViewPlugin, keymap } from "@codemirror/view";
import type { CoreClient } from "../core/client.ts";
import type { FileId } from "../core/protocol.gen.ts";
import type { DocumentSource } from "../editor/source.ts";

type Client = Pick<CoreClient, "request">;

/** Where a note's text is, shown as `data-vault-doc` on the editor (`.cm-editor`). */
export type VaultDocState = "loading" | "saved" | "dirty" | "saving" | "missing" | "error";

/** Marks the transaction that puts the loaded text in, which is not an edit to save. */
const loadedText = Annotation.define<boolean>();

/** How long typing must pause before the text is written. */
export const SAVE_DELAY_MS = 300;

/**
 * TEMPORARY (until P1-05a binds the editor to the note's Yjs document with `openDoc`,
 * `applyUpdate` and `closeDoc`): a note of the open vault as plain text. The text is read with
 * `readText` when the editor opens, and the whole text is written back with `writeFile`
 * after a pause in typing and when the editor closes. The core diffs a write onto a note into
 * its document, so nothing is lost, but two tabs on one note would overwrite each other.
 *
 * It is installed through `setDocumentSourceFactory`, so P1-05a replaces it there and nothing
 * else changes.
 */
export function vaultDocumentSource(client: Client, path: string, saveDelayMs = SAVE_DELAY_MS): DocumentSource {
  const editable = new Compartment();
  let id: FileId | null = null;
  let view: EditorView | null = null;
  let pending: string | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let disposed = false;
  let saving: Promise<void> = Promise.resolve();

  const show = (state: VaultDocState) => {
    if (view) view.dom.dataset["vaultDoc"] = state;
  };

  const writeNow = async () => {
    if (timer) clearTimeout(timer);
    timer = null;
    const text = pending;
    pending = null;
    if (text === null || id === null) return;
    show("saving");
    try {
      // By id, so a note renamed while it is open is written at its new path.
      const entry = (await client.request<"entry">({ type: "entry", id })).value;
      await client.request<"writeFile">({ type: "writeFile", path: entry.path, bytes: new TextEncoder().encode(text), overwrite: true, modified: null });
      if (pending === null) show("saved");
    } catch (e) {
      show("error");
      console.error("Saving the note failed", e);
    }
  };
  // Saves run one after another, so an older text never lands after a newer one.
  const save = () => {
    saving = saving.then(writeNow);
    return saving;
  };

  const load = async (v: EditorView) => {
    try {
      const found = (await client.request<"idForPath">({ type: "idForPath", path })).value;
      if (found === null) {
        show("missing");
        return;
      }
      id = found;
      const text = (await client.request<"readText">({ type: "readText", id })).value;
      if (disposed) return;
      v.dispatch({
        changes: { from: 0, to: v.state.doc.length, insert: text },
        annotations: [loadedText.of(true), Transaction.addToHistory.of(false)],
        effects: editable.reconfigure([]),
      });
      show("saved");
    } catch (e) {
      show("error");
      console.error("Loading the note failed", e);
    }
  };

  return {
    path,
    initialText: () => "",
    extensions: () => [
      // Read-only until the text is in, so nothing typed before it is lost.
      editable.of([EditorView.editable.of(false), EditorState.readOnly.of(true)]),
      ViewPlugin.define((v) => {
        view = v;
        show("loading");
        void load(v);
        return {
          destroy() {
            view = null;
          },
        };
      }),
      EditorView.updateListener.of((u) => {
        if (!u.docChanged || u.transactions.some((t) => t.annotation(loadedText))) return;
        pending = u.state.doc.toString();
        show("dirty");
        if (timer) clearTimeout(timer);
        timer = setTimeout(() => void save(), saveDelayMs);
      }),
      // TEMPORARY, as in the memory source: plain undo until the Yjs `UndoManager` (P1-05a).
      history(),
      keymap.of([...historyKeymap, { key: "Mod-Shift-z", run: redo, preventDefault: true }]),
    ],
    dispose: () => {
      disposed = true;
      if (pending !== null) void save();
    },
  };
}

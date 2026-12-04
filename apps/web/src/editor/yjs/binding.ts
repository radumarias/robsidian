// The CodeMirror side of a note's Yjs document: `yCollab` with an explicit `Y.UndoManager`
// that tracks only this editor's own transactions (P0-S4; document-model.md, "Undo").
import { Facet, Prec, Transaction, type Extension } from "@codemirror/state";
import { EditorView, keymap, ViewPlugin, type Command, type ViewUpdate } from "@codemirror/view";
import { redo as historyRedo, undo as historyUndo } from "@codemirror/commands";
import { yCollab } from "y-codemirror.next";
import * as Y from "yjs";

/** The name of the note's one shared text (document-model.md, "Shape and options"). */
export const TEXT_ROOT = "markdown";

/**
 * The origin of every update that did not come from this editor: other tabs, outside
 * changes, sync, the snapshot itself. A unique object never put in an `UndoManager`'s
 * `trackedOrigins`, so none of it can be undone here. `null` would be tracked by default.
 */
export const CORE: unique symbol = Symbol("robsidian-core");

/**
 * The origin of an edit the user accepted from the review of an agent's proposal (row P3-09): the
 * core applied it with origin `agent`, and the editor applies it with this origin, which the undo
 * manager tracks. Ctrl-Z then takes an accepted hunk back like any edit typed here, and the undo
 * goes to the core as an ordinary update. It is never sent back to the core as a local edit.
 */
export const ACCEPTED: unique symbol = Symbol("robsidian-accepted-edit");

/**
 * An undo manager that tracks only accepted agent edits so far. `yCollab` adds the editor's own
 * sync origin when it binds, so the manager ends up tracking exactly the edits typed in this
 * editor and the agent edits its user accepted.
 */
export function localUndoManager(text: Y.Text): Y.UndoManager {
  return new Y.UndoManager(text, { trackedOrigins: new Set([ACCEPTED]) });
}

/** The `Y.UndoManager` of the editor's binding, read by the undo and redo commands. */
export const undoManagerFacet = Facet.define<Y.UndoManager, Y.UndoManager | null>({
  combine: (values) => values[values.length - 1] ?? null,
});

/**
 * Undo: the Yjs undo manager when the note is bound to a Yjs document, CodeMirror's history
 * otherwise (single-file tabs keep `history()`).
 */
export const undoLocal: Command = (view) => {
  const manager = view.state.facet(undoManagerFacet);
  if (!manager) return historyUndo(view);
  manager.undo();
  return true;
};

/** Redo, the counterpart of `undoLocal`. */
export const redoLocal: Command = (view) => {
  const manager = view.state.facet(undoManagerFacet);
  if (!manager) return historyRedo(view);
  manager.redo();
  return true;
};

const undoKeymap = Prec.high(
  keymap.of([
    { key: "Mod-z", run: undoLocal, preventDefault: true },
    { key: "Mod-y", mac: "Mod-Shift-z", run: redoLocal, preventDefault: true },
    { key: "Mod-Shift-z", run: redoLocal, preventDefault: true },
  ]),
);

/** The first part of a transaction's user event ("input.type" gives "input.type"), or null. */
function eventOf(update: ViewUpdate): string | null {
  for (const tr of update.transactions) {
    if (!tr.docChanged) continue;
    return tr.annotation(Transaction.userEvent) ?? null;
  }
  return null;
}

/**
 * Starts a new undo step when the kind of edit changes (typing, then a paste), as
 * CodeMirror's history does; `Y.UndoManager` alone only groups by time. Must come before
 * `yCollab`, so it runs before the sync plugin writes the change into the `Y.Text`.
 */
function undoGrouping(manager: Y.UndoManager): Extension {
  return ViewPlugin.define(() => {
    let last: string | null = null;
    return {
      update(update) {
        if (!update.docChanged) return;
        const event = eventOf(update);
        // Changes the sync plugin makes from Yjs carry no user event and are not tracked.
        if (event === null) return;
        if (event !== last) manager.stopCapturing();
        last = event;
      },
    };
  });
}

/**
 * Everything that binds an editor to `text`: sync both ways, undo and redo scoped to this
 * editor, and their keys. `manager` must be made with `localUndoManager`.
 */
export function yjsBinding(text: Y.Text, manager: Y.UndoManager): Extension {
  return [undoManagerFacet.of(manager), undoGrouping(manager), yCollab(text, null, { undoManager: manager }), undoKeymap];
}

/** The text a view shows replaced by `text`, as one change the sync plugin does not see. */
export function replaceAll(view: EditorView, text: string): { from: number; to: number; insert: string } {
  return { from: 0, to: view.state.doc.length, insert: text };
}

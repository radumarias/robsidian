import { EditorView } from "@codemirror/view";
import type { Extension } from "@codemirror/state";
import { history, historyKeymap, redo } from "@codemirror/commands";
import { keymap } from "@codemirror/view";

/**
 * Where an open note's text lives. The editor never owns the text: it asks a source for the
 * starting text and for the extensions that keep the two in step.
 *
 * P1-05a replaces the in-memory source below with one bound to the note's Yjs document
 * (`yCollab` plus an explicit `UndoManager`, per the P0-S4 finding). That row sets its factory
 * with `setDocumentSourceFactory`; nothing else in this module needs to change.
 */
export interface DocumentSource {
  readonly path: string;
  /** The text the editor starts with. */
  initialText(): string;
  /** Extensions that bind the editor to this source: change sync, undo and redo. */
  extensions(): Extension;
  /** Called when the editor for this source is destroyed. */
  dispose(): void;
}

export type DocumentSourceFactory = (path: string) => DocumentSource;

const memoryTexts = new Map<string, string>();

/**
 * A plain in-memory text per path. It lasts for the page's lifetime, so closing and
 * reopening a tab keeps the text, and nothing is saved anywhere.
 */
export function memoryDocumentSource(path: string): DocumentSource {
  return {
    path,
    initialText: () => memoryTexts.get(path) ?? "",
    extensions: () => [
      EditorView.updateListener.of((update) => {
        if (update.docChanged) memoryTexts.set(path, update.state.doc.toString());
      }),
      // TEMPORARY, remove with this source: local undo for the plain-text stand-in. The base
      // editor set deliberately has no `history()`; with Yjs, undo goes through the
      // `UndoManager` so that it only ever removes the local user's edits (P0-S4).
      history(),
      // `historyKeymap` binds Mod-Shift-z only on macOS and Linux; Windows would fall through to the browser.
      keymap.of([...historyKeymap, { key: "Mod-Shift-z", run: redo, preventDefault: true }]),
    ],
    dispose: () => {},
  };
}

/** Forget every in-memory text. For tests. */
export function clearMemoryDocuments(): void {
  memoryTexts.clear();
}

/** A note moved: its text follows it. Works for a folder too (every path inside moves). */
export function moveMemoryDocuments(from: string, to: string): void {
  for (const [p, text] of [...memoryTexts]) {
    if (p !== from && !p.startsWith(`${from}/`)) continue;
    memoryTexts.delete(p);
    memoryTexts.set(to + p.slice(from.length), text);
  }
}

/** A note or folder is gone: forget its text. */
export function dropMemoryDocuments(path: string): void {
  for (const p of [...memoryTexts.keys()]) if (p === path || p.startsWith(`${path}/`)) memoryTexts.delete(p);
}

let factory: DocumentSourceFactory = memoryDocumentSource;

/** Replace how notes are loaded. P1-05a installs the Yjs-backed factory here. */
export function setDocumentSourceFactory(next: DocumentSourceFactory): void {
  factory = next;
}

/** The factory now in use, so another source can fall back to it. */
export function getDocumentSourceFactory(): DocumentSourceFactory {
  return factory;
}

export function openDocumentSource(path: string): DocumentSource {
  return factory(path);
}

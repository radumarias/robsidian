import type { Extension } from "@codemirror/state";
import * as Y from "yjs";
import { localUndoManager, TEXT_ROOT, yjsBinding } from "./yjs/binding.ts";

/**
 * Where an open note's text lives. The editor never owns the text: it asks a source for the
 * starting text and for the extensions that keep the two in step.
 *
 * Vault notes are bound to their Yjs document in the core (`yjs/coreSource.ts`, installed
 * with `installCoreDocumentSource` once a vault is open). Until then, the in-memory source
 * below stands in, with the same binding: `yCollab` and an `UndoManager` per editor.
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

const memoryDocs = new Map<string, Y.Doc>();

function memoryDoc(path: string): Y.Doc {
  let doc = memoryDocs.get(path);
  if (!doc) {
    doc = new Y.Doc();
    memoryDocs.set(path, doc);
  }
  return doc;
}

/**
 * A `Y.Doc` per path in memory, for the in-memory vault. It lasts for the page's lifetime,
 * so closing and reopening a tab keeps the text, two panes on one note share it, and nothing
 * is saved anywhere. Undo is per editor, as with the core's documents.
 */
export function memoryDocumentSource(path: string): DocumentSource {
  const text = memoryDoc(path).getText(TEXT_ROOT);
  const undo = localUndoManager(text);
  return {
    path,
    initialText: () => text.toString(),
    extensions: () => yjsBinding(text, undo),
    dispose: () => undo.destroy(),
  };
}

/** Forget every in-memory text. For tests. */
export function clearMemoryDocuments(): void {
  memoryDocs.clear();
}

/** A note moved: its text follows it. Works for a folder too (every path inside moves). */
export function moveMemoryDocuments(from: string, to: string): void {
  for (const [p, doc] of [...memoryDocs]) {
    if (p !== from && !p.startsWith(`${from}/`)) continue;
    memoryDocs.delete(p);
    memoryDocs.set(to + p.slice(from.length), doc);
  }
}

/** A note or folder is gone: forget its text. */
export function dropMemoryDocuments(path: string): void {
  for (const p of [...memoryDocs.keys()]) if (p === path || p.startsWith(`${path}/`)) memoryDocs.delete(p);
}

let factory: DocumentSourceFactory = memoryDocumentSource;

/** Replace how notes are loaded. `installCoreDocumentSource` installs the core-backed one. */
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

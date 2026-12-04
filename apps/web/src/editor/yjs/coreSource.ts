// A note's editor bound to its Yjs document in the core (core-api.md, "Document sessions";
// worker-protocol.md: `openDoc`, `applyUpdate`, `closeDoc` and `doc` messages).
//
// The editor keeps a `Y.Doc`; the core keeps the note's `yrs` document. Updates go both ways
// as Yjs v1 updates:
// - every local Yjs update is sent with `applyUpdate` in the task that made it (edits of one
//   task go out merged), without waiting for the previous request's reply: the core applies
//   one session's updates in the order sent, and an edit is durable once the worker has
//   committed it, so nothing waits in the page where a killed tab would lose it
//   (storage.md, "Crash safety in the browser");
// - every update from the core (other tabs and panes, outside changes, sync) is applied with
//   the `CORE` origin, which the undo manager never tracks, so undo only removes this
//   editor's own edits;
// - a `Reset` with the lineage this editor has keeps its `Y.Doc` (and undo stack), applies
//   the snapshot and sends back what the core lacks; with another lineage the `Y.Doc` and its
//   undo stack are replaced (document-model.md, "Lineage", E41);
// - a new epoch (another core instance) reopens the session and treats its snapshot the
//   same way.
import { Compartment, EditorState, Transaction, type Extension } from "@codemirror/state";
import { EditorView, ViewPlugin } from "@codemirror/view";
import * as Y from "yjs";
import type { CoreClient } from "../../core/client.ts";
import { CoreRequestError } from "../../core/client.ts";
import type { DocEvent, DocSnapshot, FileId, LineageId, SessionId } from "../../core/protocol.gen.ts";
import { getDocumentSourceFactory, setDocumentSourceFactory, type DocumentSource } from "../source.ts";
import { ACCEPTED, CORE, TEXT_ROOT, localUndoManager, replaceAll, yjsBinding } from "./binding.ts";

/** What a note session needs from the core client. A test passes a mock core. */
export type DocCore = Pick<CoreClient, "request" | "onDoc" | "onEpoch">;

/** The note's id for a tab's path, or null when the vault has no such note. */
export type ResolveFileId = (path: string) => Promise<FileId | null>;

/**
 * `pending`: a local edit is not yet answered by the core; `synced`: every local edit is (the
 * core keeps each applied update in its state store, so it survives a reload).
 */
type Change = "loaded" | "replaced" | "failed" | "pending" | "synced";

/** How far the editor is with the core, shown as `data-doc-sync` on `.cm-editor`. */
export type DocSync = "loading" | "pending" | "synced" | "failed";

/**
 * One editor's session on one note: its `Y.Doc`, its undo manager and the core session
 * that keeps them in step. Free of CodeMirror, so it can be tested on its own.
 */
export class NoteSession {
  doc: Y.Doc;
  text: Y.Text;
  undo: Y.UndoManager;
  /** The core session, while one is open. Changes on every reopen. */
  session: SessionId | null = null;
  lineage: LineageId | null = null;
  fileId: FileId | null = null;
  loaded = false;
  error: unknown = null;

  private readonly core: DocCore;
  private readonly path: string;
  private readonly resolveId: ResolveFileId;
  private outbox: Uint8Array[] = [];
  /** `applyUpdate` requests sent and not yet answered. */
  private inflight = 0;
  private scheduled = false;
  private closed = false;
  /** `close` is done: a session opened after it is closed at once. */
  private finished = false;
  private readonly listeners = new Set<(change: Change) => void>();
  private readonly idle = new Set<() => void>();
  private readonly stops: (() => void)[] = [];
  /** Resolves once the first snapshot is applied, or the open failed. */
  readonly opened: Promise<void>;

  constructor(core: DocCore, path: string, resolveId: ResolveFileId) {
    this.core = core;
    this.path = path;
    this.resolveId = resolveId;
    ({ doc: this.doc, text: this.text, undo: this.undo } = this.makeDoc());
    this.stops.push(core.onDoc((session, event) => this.onDoc(session, event)));
    this.stops.push(core.onEpoch(() => void this.reopen()));
    this.opened = this.open();
  }

  /** Hear when the note loads, is replaced by another lineage, or fails to open. */
  onChange(listener: (change: Change) => void): () => void {
    this.listeners.add(listener);
    return () => void this.listeners.delete(listener);
  }

  /** Resolves when every local edit made so far has been answered by the core. */
  settled(): Promise<void> {
    if (this.inflight === 0 && (this.outbox.length === 0 || this.session === null)) return Promise.resolve();
    return new Promise((resolve) => this.idle.add(resolve));
  }

  /**
   * Sends what is still queued, then ends the core session and frees the document. Edits made
   * up to the call are not lost.
   */
  async close(): Promise<void> {
    if (this.closed) return;
    this.closed = true;
    await this.opened;
    this.flush();
    await this.settled();
    for (const stop of this.stops.splice(0)) stop();
    const session = this.session;
    this.session = null;
    if (session !== null) {
      await this.core.request({ type: "closeDoc", session }).catch(() => {});
    }
    this.finished = true;
    this.undo.destroy();
    this.doc.destroy();
  }

  private makeDoc(): { doc: Y.Doc; text: Y.Text; undo: Y.UndoManager } {
    const doc = new Y.Doc();
    const text = doc.getText(TEXT_ROOT);
    doc.on("update", (update: Uint8Array, origin: unknown) => {
      // An accepted agent edit is already in the core: only what undo does to it is sent.
      if (origin === CORE || origin === ACCEPTED || doc !== this.doc) return;
      this.outbox.push(update);
      this.emit("pending");
      this.schedule();
    });
    return { doc, text, undo: localUndoManager(text) };
  }

  private emit(change: Change): void {
    for (const l of [...this.listeners]) l(change);
  }

  private async open(): Promise<void> {
    try {
      this.fileId ??= await this.resolveId(this.path);
      if (this.fileId === null) throw new Error(`"${this.path}" is not a note in the vault`);
      const reply = await this.core.request({ type: "openDoc", id: this.fileId });
      if (this.finished) {
        // Closed while reopening: nothing to show any more.
        await this.core.request({ type: "closeDoc", session: reply.value.session }).catch(() => {});
        return;
      }
      this.adopt(reply.value);
    } catch (error) {
      this.error = error;
      console.error(`Could not open ${this.path}`, error);
      this.emit("failed");
    }
  }

  /** After a new epoch every session is gone: open again and resync. */
  private async reopen(): Promise<void> {
    if (this.closed || this.fileId === null) return;
    this.session = null;
    await this.open();
  }

  private onDoc(session: SessionId, event: DocEvent): void {
    if (session !== this.session) return;
    if (event.type === "update") {
      if (event.origin.type === "agent") {
        // Its own undo step: not merged into what was typed before or after it.
        this.undo.stopCapturing();
        Y.applyUpdate(this.doc, event.update, ACCEPTED);
        this.undo.stopCapturing();
      } else {
        Y.applyUpdate(this.doc, event.update, CORE);
      }
    } else if (event.type === "reset") this.adopt(event.snapshot);
  }

  /** A snapshot from `openDoc` or a `Reset`. */
  private adopt(snapshot: DocSnapshot): void {
    this.session = snapshot.session;
    if (this.lineage === null) {
      // The first snapshot. The editor was read-only until now, so the document is empty.
      Y.applyUpdate(this.doc, snapshot.update, CORE);
      this.lineage = snapshot.lineage;
      this.loaded = true;
      this.emit("loaded");
    } else if (snapshot.lineage === this.lineage) {
      // Same history: keep the document and its undo stack, and send what the core lacks
      // (edits in flight when the core reloaded or restarted, or that it refused).
      Y.applyUpdate(this.doc, snapshot.update, CORE);
      this.outbox = [Y.encodeStateAsUpdate(this.doc, snapshot.stateVector)];
      this.schedule();
    } else {
      // Another history: its items are not this document's, so a merge would double the
      // text. Start again from the snapshot; unsent edits and the undo stack go.
      const old = { doc: this.doc, undo: this.undo };
      const next = this.makeDoc();
      Y.applyUpdate(next.doc, snapshot.update, CORE);
      this.doc = next.doc;
      this.text = next.text;
      this.undo = next.undo;
      this.lineage = snapshot.lineage;
      this.outbox = [];
      this.emit("replaced");
      old.undo.destroy();
      old.doc.destroy();
    }
  }

  private schedule(): void {
    if (this.scheduled) return;
    this.scheduled = true;
    // Edits made in one task go out as one update, still in that task.
    queueMicrotask(() => {
      this.scheduled = false;
      this.flush();
    });
  }

  private flush(): void {
    const session = this.session;
    const lineage = this.lineage;
    if (session === null || lineage === null || this.outbox.length === 0) {
      if (this.inflight === 0) {
        if (session !== null && this.outbox.length === 0) this.emit("synced");
        this.wakeIdle();
      }
      return;
    }
    const update = Y.mergeUpdates(this.outbox);
    this.outbox = [];
    this.inflight++;
    void this.core
      .request({ type: "applyUpdate", session, lineage, update })
      .then(
        () => {},
        (error: unknown) => this.refused(error),
      )
      .finally(() => {
        this.inflight--;
        this.flush();
      });
  }

  private refused(error: unknown): void {
    if (error instanceof CoreRequestError) {
      // A `Reset` follows a stale lineage or a failed commit; a new epoch reopens the session
      // and resyncs by state vector. Either way the update is sent again or replaced.
      if (error.code === "lineageChanged" || error.kind === "storage") return;
      if (error.kind === "interrupted") {
        // The leader tab went away: the session is gone with its core. Edits wait for the
        // reopen, whose state-vector diff sends them again.
        this.session = null;
        return;
      }
      // The session or the vault is gone (a closed tab, a closed vault).
      if (error.kind === "notFound" || error.kind === "closed") return;
    }
    console.error(`An edit to ${this.path} was refused`, error);
  }

  private wakeIdle(): void {
    const waiting = [...this.idle];
    this.idle.clear();
    for (const wake of waiting) wake();
  }
}

/**
 * The `DocumentSource` of a vault note: the editor stays read-only until the note's snapshot
 * arrives, and is rebound when a `Reset` replaces the document.
 */
export function coreDocumentSource(core: DocCore, path: string, resolveId: ResolveFileId): DocumentSource & { note: NoteSession } {
  const note = new NoteSession(core, path, resolveId);
  const binding = new Compartment();
  const lock = new Compartment();
  const readOnly = (): Extension => (note.loaded ? [] : EditorState.readOnly.of(true));
  let view: EditorView | null = null;
  let sync: DocSync = "loading";
  const show = () => {
    if (view) view.dom.dataset["docSync"] = sync;
  };
  const stop = note.onChange((change) => {
    if (change === "loaded" || change === "synced") sync = "synced";
    else if (change === "pending" || change === "failed") sync = change;
    show();
    if (!view) return;
    if (change === "loaded") view.dispatch({ effects: lock.reconfigure(readOnly()) });
    if (change === "replaced") {
      // Two steps: the sync plugin is one plugin spec, so a plain reconfigure would keep the
      // instance bound to the old text. Removing it first makes the next one new.
      view.dispatch({ effects: binding.reconfigure([]) });
      view.dispatch({
        changes: replaceAll(view, note.text.toString()),
        effects: binding.reconfigure(yjsBinding(note.text, note.undo)),
        annotations: Transaction.addToHistory.of(false),
      });
    }
  });
  return {
    path,
    note,
    initialText: () => note.text.toString(),
    extensions: () => [
      EditorView.editorAttributes.of({ "data-doc-source": "core" }),
      lock.of(readOnly()),
      binding.of(yjsBinding(note.text, note.undo)),
      ViewPlugin.define((v) => {
        view = v;
        show();
        return {
          destroy() {
            if (view === v) view = null;
          },
        };
      }),
    ],
    dispose: () => {
      stop();
      void note.close();
    },
  };
}

/**
 * Routes vault notes to the core from now on; other paths (single-file tabs) keep the
 * source they had. `resolveId` maps a tab's path to its note's id.
 */
export function installCoreDocumentSource(
  core: DocCore,
  resolveId: ResolveFileId,
  owns: (path: string) => boolean = (path) => !path.startsWith("file:"),
): void {
  const previous = getDocumentSourceFactory();
  setDocumentSourceFactory((path) => (owns(path) ? coreDocumentSource(core, path, resolveId) : previous(path)));
}

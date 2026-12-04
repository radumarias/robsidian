import { beforeAll, describe, expect, it } from "vitest";
import * as Y from "yjs";
import { CoreRequestError } from "../../core/client.ts";
import type { CoreError, DocEvent, DocSnapshot, Epoch, FileId, LineageId, SessionId } from "../../core/protocol.gen.ts";
import { createEditor, type EditorHandle } from "../create.ts";
import { redoLocal, undoLocal } from "./binding.ts";
import { coreDocumentSource, type DocCore, type NoteSession } from "./coreSource.ts";

beforeAll(() => {
  const rect = { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0, toJSON: () => ({}) };
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => rect as DOMRect;
});

const tick = () => new Promise<void>((r) => setTimeout(r, 0));
async function settle(): Promise<void> {
  for (let i = 0; i < 10; i++) await tick();
}

const FILE = "00000000-0000-4000-8000-000000000001" as FileId;

/**
 * The core's side of document sessions, as `robsidian-core` does it, with `yjs` standing in
 * for `yrs`: one document per note, sessions that get every update but their own, `Reset`s,
 * and epochs. Replies and events arrive asynchronously, as from a worker.
 */
class MockCore {
  doc = new Y.Doc();
  lineage = "lineage-1" as LineageId;
  sessions = new Map<SessionId, { open: boolean }>();
  applied: SessionId[] = [];
  /** `applyUpdate` requests received, answered or not. */
  sent = 0;
  closed: SessionId[] = [];
  /** Updates the next `applyUpdate`s fail with, as a failed commit would. */
  failNext: CoreError["kind"][] = [];
  private next = 1;
  private docListeners = new Set<(s: SessionId, e: DocEvent) => void>();
  private epochListeners = new Set<(e: Epoch) => void>();

  constructor(text: string) {
    this.doc.getText("markdown").insert(0, text);
  }

  get text(): string {
    return this.doc.getText("markdown").toString();
  }

  snapshot(session: SessionId): DocSnapshot {
    return {
      session,
      fileId: FILE,
      lineage: this.lineage,
      update: Y.encodeStateAsUpdate(this.doc),
      stateVector: Y.encodeStateVector(this.doc),
    };
  }

  private post(session: SessionId, event: DocEvent): void {
    setTimeout(() => {
      if (!this.sessions.get(session)?.open) return;
      for (const l of [...this.docListeners]) l(session, event);
    }, 0);
  }

  /** A change the core makes itself (an outside edit): every session gets it. */
  outside(change: (text: Y.Text) => void): void {
    const before = Y.encodeStateVector(this.doc);
    change(this.doc.getText("markdown"));
    const update = Y.encodeStateAsUpdate(this.doc, before);
    for (const [s, v] of this.sessions) if (v.open) this.post(s, { type: "update", fileId: FILE, update, origin: { type: "disk" } });
  }

  /** A change the user accepted from a proposal (P3-09): the core applies it with origin `agent`. */
  accepted(change: (text: Y.Text) => void): void {
    const before = Y.encodeStateVector(this.doc);
    change(this.doc.getText("markdown"));
    const update = Y.encodeStateAsUpdate(this.doc, before);
    for (const [s, v] of this.sessions) if (v.open) this.post(s, { type: "update", fileId: FILE, update, origin: { type: "agent" } });
  }

  /** Every open session gets a `Reset` with the core's state now. */
  reset(): void {
    for (const [s, v] of this.sessions) if (v.open) this.post(s, { type: "reset", snapshot: this.snapshot(s) });
  }

  /** A new core instance: sessions are gone, the document is kept (it was in private state). */
  newEpoch(): void {
    this.sessions.clear();
    setTimeout(() => {
      for (const l of [...this.epochListeners]) l("ffffffffffffffff" as Epoch);
    }, 0);
  }

  client: DocCore = {
    request: ((request: { type: string; [k: string]: unknown }) =>
      new Promise((resolve, reject) => {
        if (request.type === "applyUpdate") this.sent++;
        setTimeout(() => {
          try {
            resolve(this.answer(request));
          } catch (e) {
            reject(e);
          }
        }, 0);
      })) as unknown as DocCore["request"],
    onDoc: (l) => {
      this.docListeners.add(l);
      return () => void this.docListeners.delete(l);
    },
    onEpoch: (l) => {
      this.epochListeners.add(l);
      return () => void this.epochListeners.delete(l);
    },
  };

  private error(kind: CoreError["kind"], code: string): CoreRequestError {
    return new CoreRequestError({ kind, code, message: code, retryable: false, fileId: null, path: null, detail: null } as CoreError);
  }

  private answer(request: { type: string; [k: string]: unknown }): unknown {
    switch (request.type) {
      case "openDoc": {
        const session = this.next++ as SessionId;
        this.sessions.set(session, { open: true });
        return { type: "docSnapshot", value: this.snapshot(session) };
      }
      case "applyUpdate": {
        const session = request["session"] as SessionId;
        if (!this.sessions.get(session)?.open) throw this.error("notFound", "session");
        if (request["lineage"] !== this.lineage) throw this.error("conflict", "lineageChanged");
        const failure = this.failNext.shift();
        if (failure) {
          // The core's document is reloaded from state without the update; a reset follows.
          this.post(session, { type: "reset", snapshot: this.snapshot(session) });
          throw this.error(failure, "io");
        }
        const update = request["update"] as Uint8Array;
        Y.applyUpdate(this.doc, update, session);
        this.applied.push(session);
        for (const [s, v] of this.sessions)
          if (v.open && s !== session) this.post(s, { type: "update", fileId: FILE, update, origin: { type: "local" } });
        return { type: "unit" };
      }
      case "closeDoc": {
        const session = request["session"] as SessionId;
        this.sessions.delete(session);
        this.closed.push(session);
        return { type: "unit" };
      }
      default:
        throw this.error("unsupported", "capability");
    }
  }
}

interface Tab {
  editor: EditorHandle;
  note: NoteSession;
  dispose(): void;
}

async function openTab(core: MockCore): Promise<Tab> {
  const source = coreDocumentSource(core.client, "a.md", () => Promise.resolve(FILE));
  const editor = createEditor({ parent: document.createElement("div"), doc: source.initialText(), extensions: source.extensions() });
  await source.note.opened;
  return { editor, note: source.note, dispose: () => (editor.destroy(), source.dispose()) };
}

function type(tab: Tab, at: number, text: string): void {
  tab.editor.view.dispatch({ changes: { from: at, insert: text }, userEvent: "input.type" });
}

describe("a note bound to its document in the core", () => {
  it("starts read-only and shows the snapshot", async () => {
    const core = new MockCore("# Plan\n");
    const source = coreDocumentSource(core.client, "a.md", () => Promise.resolve(FILE));
    const editor = createEditor({ parent: document.createElement("div"), doc: source.initialText(), extensions: source.extensions() });
    expect(editor.view.state.readOnly).toBe(true);
    await source.note.opened;
    expect(editor.getText()).toBe("# Plan\n");
    expect(editor.view.state.readOnly).toBe(false);
  });

  it("two tabs editing one note converge; undo never removes the other tab's text", async () => {
    const core = new MockCore("a\n");
    const t1 = await openTab(core);
    const t2 = await openTab(core);

    // Concurrent edits: each types before seeing the other's.
    type(t1, 1, "x");
    type(t2, 2, "y\n");
    await settle();
    expect(t1.editor.getText()).toBe(core.text);
    expect(t2.editor.getText()).toBe(core.text);
    expect(core.text).toBe("ax\ny\n");

    // Each update from the core arrived with the CORE origin: t1's undo removes only `x`.
    expect(undoLocal(t1.editor.view)).toBe(true);
    await settle();
    expect(t1.editor.getText()).toBe("a\ny\n");
    expect(t2.editor.getText()).toBe("a\ny\n");
    expect(core.text).toBe("a\ny\n");
    // Nothing more to undo in t1: t2's text is not t1's to remove.
    undoLocal(t1.editor.view);
    await settle();
    expect(core.text).toBe("a\ny\n");
    // Redo brings `x` back; t2's undo then removes only `y\n`.
    redoLocal(t1.editor.view);
    await settle();
    expect(core.text).toBe("ax\ny\n");
    undoLocal(t2.editor.view);
    await settle();
    expect(core.text).toBe("ax\n");
    expect(t1.editor.getText()).toBe("ax\n");
    expect(t2.editor.getText()).toBe("ax\n");
    t1.dispose();
    t2.dispose();
  });

  it("applies changes the core makes and never undoes them", async () => {
    const core = new MockCore("a\n");
    const t1 = await openTab(core);
    type(t1, 1, "x");
    await settle();
    core.outside((text) => text.insert(0, "# "));
    await settle();
    expect(t1.editor.getText()).toBe("# ax\n");
    undoLocal(t1.editor.view);
    await settle();
    expect(t1.editor.getText()).toBe("# a\n");
    expect(core.text).toBe("# a\n");
    t1.dispose();
  });

  it("an accepted agent edit is undone by Ctrl-Z as a step of its own, and never sent back as typed", async () => {
    const core = new MockCore("a\nb\n");
    const t1 = await openTab(core);
    type(t1, 1, "x");
    await settle();
    const sent = core.sent;
    // The user accepts two hunks of a proposal in one go: one update from the core, origin agent.
    core.accepted((text) => {
      text.insert(0, "# ");
      text.insert(text.length, "end\n");
    });
    await settle();
    expect(t1.editor.getText()).toBe("# ax\nb\nend\n");
    expect(core.sent).toBe(sent);
    type(t1, 3, "y");
    await settle();
    expect(core.text).toBe("# ayx\nb\nend\n");

    // The first undo takes back what was typed after the accept, the second the whole accepted edit
    // (both hunks), the third what was typed before it. Each reaches the core as an ordinary update.
    expect(undoLocal(t1.editor.view)).toBe(true);
    await settle();
    expect(core.text).toBe("# ax\nb\nend\n");
    undoLocal(t1.editor.view);
    await settle();
    expect(core.text).toBe("ax\nb\n");
    expect(t1.editor.getText()).toBe("ax\nb\n");
    undoLocal(t1.editor.view);
    await settle();
    expect(core.text).toBe("a\nb\n");
    // Redo puts the accepted edit back.
    redoLocal(t1.editor.view);
    redoLocal(t1.editor.view);
    await settle();
    expect(core.text).toBe("# ax\nb\nend\n");
    t1.dispose();
  });

  it("sends each task's edits at once, merged, without waiting for the reply before", async () => {
    const core = new MockCore("");
    const t1 = await openTab(core);
    type(t1, 0, "a");
    await Promise.resolve(); // the first update leaves in the task that made it
    expect(core.sent).toBe(1);
    type(t1, 1, "b");
    type(t1, 2, "c");
    type(t1, 3, "d");
    await Promise.resolve();
    // Sent while the first is still unanswered: nothing waits in the page, where a killed tab
    // would lose it. The three edits of one task go out as one update.
    expect(core.sent).toBe(2);
    expect(core.applied.length).toBe(0);
    await settle();
    expect(core.text).toBe("abcd");
    expect(core.applied.length).toBe(2);
    t1.dispose();
  });

  it("a reset with the same lineage keeps the document and its undo stack, and resends what the core lost", async () => {
    const core = new MockCore("a\n");
    const t1 = await openTab(core);
    const t2 = await openTab(core);
    const doc = t1.note.doc;
    core.failNext.push("storage");
    type(t1, 1, "x");
    await settle();
    // The core lost the update and sent a reset; t1 kept its document and sent it again.
    expect(t1.note.doc).toBe(doc);
    expect(core.text).toBe("ax\n");
    expect(t2.editor.getText()).toBe("ax\n");
    core.reset();
    await settle();
    expect(t1.note.doc).toBe(doc);
    expect(undoLocal(t1.editor.view)).toBe(true);
    await settle();
    expect(core.text).toBe("a\n");
    t1.dispose();
    t2.dispose();
  });

  it("a reset with another lineage replaces the document and its undo stack", async () => {
    const core = new MockCore("a\n");
    const t1 = await openTab(core);
    type(t1, 1, "x");
    await settle();
    const doc = t1.note.doc;
    // The core replaced its history (a join, P1-02d): a new document with other items.
    core.doc = new Y.Doc();
    core.doc.getText("markdown").insert(0, "shared\n");
    core.lineage = "lineage-2" as LineageId;
    core.reset();
    await settle();
    expect(t1.note.doc).not.toBe(doc);
    expect(t1.note.lineage).toBe("lineage-2");
    // Not merged with the old text, which would double it.
    expect(t1.editor.getText()).toBe("shared\n");
    // The old undo stack is gone.
    undoLocal(t1.editor.view);
    await settle();
    expect(core.text).toBe("shared\n");
    // The editor is bound to the new document.
    type(t1, 0, "# ");
    await settle();
    expect(core.text).toBe("# shared\n");
    undoLocal(t1.editor.view);
    await settle();
    expect(core.text).toBe("shared\n");
    t1.dispose();
  });

  it("reopens after a new epoch and resyncs edits the old core never got", async () => {
    const core = new MockCore("a\n");
    const t1 = await openTab(core);
    const t2 = await openTab(core);
    const first = t1.note.session;
    core.newEpoch();
    // Typed before the tab learns of the new epoch: the old session is gone.
    type(t1, 1, "x");
    await settle();
    expect(t1.note.session).not.toBe(first);
    expect(core.text).toBe("ax\n");
    expect(t2.editor.getText()).toBe("ax\n");
    // The undo stack survived: the lineage did not change.
    undoLocal(t1.editor.view);
    await settle();
    expect(core.text).toBe("a\n");
    t1.dispose();
    t2.dispose();
  });

  it("closing a tab sends its last edits, then closes the session", async () => {
    const core = new MockCore("");
    const t1 = await openTab(core);
    const session = t1.note.session as SessionId;
    type(t1, 0, "last words");
    t1.dispose();
    await settle();
    expect(core.text).toBe("last words");
    expect(core.closed).toEqual([session]);
  });
});

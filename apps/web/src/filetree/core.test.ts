import { describe, expect, it, vi } from "vitest";
import { CoreRequestError } from "../core/client.ts";
import type { CoreError, Event as CoreEvent, FileEntry, Request } from "../core/protocol.gen.ts";
import { CoreTreeSource } from "./core.ts";
import type { TreeChange } from "./model.ts";

const fe = (id: string, path: string): FileEntry => ({ id, path, kind: "note", size: 0, modified: 0 }) as FileEntry;

/** A scripted client: `reply` answers each request by type, `emit` plays a core event. */
function mockClient(reply: (r: Request) => unknown) {
  const sent: Request[] = [];
  let listener: ((sub: string, e: CoreEvent) => void) | null = null;
  const client = {
    request: vi.fn(async (r: Request) => {
      sent.push(r);
      const v = reply(r);
      if (v instanceof Error) throw v;
      return { type: "x", value: v };
    }),
    onEvent: vi.fn((l: (sub: never, e: CoreEvent) => void) => {
      listener = l as never;
      return () => {
        listener = null;
      };
    }),
  };
  return { client: client as never, sent, emit: (e: CoreEvent) => listener?.("sub-1" as never, e), listening: () => listener !== null };
}

const err = (kind: string, code: string, message = "no"): CoreRequestError =>
  new CoreRequestError({ kind, code, message, retryable: false, fileId: null, path: null, detail: null } as unknown as CoreError);

const listing: Record<string, { folders: string[]; files: FileEntry[] }> = {
  "": { folders: ["Daily"], files: [fe("id-w", "Welcome.md")] },
  Daily: { folders: ["Daily/Old"], files: [fe("id-d", "Daily/2026.md")] },
  "Daily/Old": { folders: [], files: [] },
};

describe("CoreTreeSource", () => {
  it("walks the vault with list requests", async () => {
    const m = mockClient((r) => (r.type === "list" ? listing[r.dir ?? ""] : undefined));
    const src = new CoreTreeSource(m.client);
    const entries = await src.load();
    expect(m.sent).toEqual([
      { type: "list", dir: null },
      { type: "list", dir: "Daily" },
      { type: "list", dir: "Daily/Old" },
    ]);
    expect(entries).toEqual([
      { path: "Welcome.md", type: "file", modified: 0 },
      { path: "Daily", type: "folder" },
      { path: "Daily/2026.md", type: "file", modified: 0 },
      { path: "Daily/Old", type: "folder" },
    ]);
  });

  it("maps operations to requests, by id for files and by path for folders", async () => {
    const m = mockClient((r) => {
      if (r.type === "list") return listing[r.dir ?? ""];
      if (r.type === "createNote") return fe("id-n", r.path);
      if (r.type === "rename") return fe(r.id, r.to);
      return null;
    });
    const src = new CoreTreeSource(m.client);
    await src.load();
    m.sent.length = 0;
    const seen: TreeChange[] = [];
    src.subscribe((c) => seen.push(c));

    await src.createNote("Untitled.md");
    await src.createFolder("New");
    await src.rename("Welcome.md", "Home.md", "file");
    await src.rename("Daily", "Journal", "folder");
    await src.remove("Journal/2026.md", "file", "trash"); // id followed the folder rename
    await src.remove("Journal", "folder", "trash");

    expect(m.sent).toEqual([
      { type: "createNote", path: "Untitled.md", text: "" },
      { type: "createFolder", path: "New" },
      { type: "rename", id: "id-w", to: "Home.md", options: { updateLinks: true } },
      { type: "renameFolder", from: "Daily", to: "Journal", options: { updateLinks: true } },
      { type: "delete", id: "id-d", mode: "trash" },
      { type: "deleteFolder", path: "Journal", mode: "trash" },
    ]);
    expect(seen).toEqual([
      { type: "created", entry: { path: "Untitled.md", type: "file", modified: 0 } },
      { type: "created", entry: { path: "New", type: "folder" } },
      { type: "renamed", from: "Welcome.md", to: "Home.md", entryType: "file" },
      { type: "renamed", from: "Daily", to: "Journal", entryType: "folder" },
      { type: "deleted", path: "Journal/2026.md", entryType: "file" },
      { type: "deleted", path: "Journal", entryType: "folder" },
    ]);
  });

  it("maps core events to changes, from any origin", async () => {
    const m = mockClient((r) => (r.type === "list" ? { folders: [], files: [] } : undefined));
    const src = new CoreTreeSource(m.client);
    const seen: TreeChange[] = [];
    src.subscribe((c) => seen.push(c));
    const origin = { type: "external" } as never;
    m.emit({ type: "entryCreated", entry: fe("i1", "a.md"), origin });
    m.emit({ type: "entryRenamed", entry: fe("i1", "b.md"), from: "a.md", origin });
    m.emit({ type: "entryDeleted", id: "i1" as never, path: "b.md", origin });
    m.emit({ type: "folderCreated", path: "F", origin });
    m.emit({ type: "folderRenamed", from: "F", to: "G", origin });
    m.emit({ type: "folderDeleted", path: "G", origin });
    m.emit({ type: "scanProgress", done: 1, total: 2 });
    expect(seen).toEqual([
      { type: "created", entry: { path: "a.md", type: "file", modified: 0 } },
      { type: "renamed", from: "a.md", to: "b.md", entryType: "file" },
      { type: "deleted", path: "b.md", entryType: "file" },
      { type: "created", entry: { path: "F", type: "folder" } },
      { type: "renamed", from: "F", to: "G", entryType: "folder" },
      { type: "deleted", path: "G", entryType: "folder" },
    ]);
  });

  it("tracks the id of a file renamed by an event", async () => {
    const m = mockClient((r) => (r.type === "list" ? listing[r.dir ?? ""] : null));
    const src = new CoreTreeSource(m.client);
    await src.load();
    m.emit({ type: "folderRenamed", from: "Daily", to: "J", origin: { type: "external" } as never });
    m.sent.length = 0;
    await src.remove("J/2026.md", "file", "permanent");
    expect(m.sent).toEqual([{ type: "delete", id: "id-d", mode: "permanent" }]);
  });

  it("turns core refusals into tree errors, and unknown files into notFound", async () => {
    const m = mockClient((r) => (r.type === "createFolder" ? err("alreadyExists", "nameCollision", "exists") : r.type === "list" ? listing[r.dir ?? ""] : null));
    const src = new CoreTreeSource(m.client);
    await src.load();
    await expect(src.createFolder("Daily")).rejects.toMatchObject({ code: "nameCollision", message: "exists" });
    await expect(src.rename("ghost.md", "x.md", "file")).rejects.toMatchObject({ code: "notFound" });
  });

  it("stops listening when the last subscriber leaves", () => {
    const m = mockClient(() => undefined);
    const src = new CoreTreeSource(m.client);
    const off = src.subscribe(() => {});
    expect(m.listening()).toBe(true);
    off();
    expect(m.listening()).toBe(false);
  });

  it("keeps .trash and other dot-folders out of the tree", async () => {
    const m = mockClient((r) =>
      r.type === "list"
        ? r.dir === null
          ? { folders: [".trash", "Notes"], files: [fe("id-a", "a.md")] }
          : { folders: [], files: [] }
        : undefined,
    );
    const src = new CoreTreeSource(m.client);
    const seen: TreeChange[] = [];
    src.subscribe((c) => seen.push(c));
    expect((await src.load()).map((e) => e.path)).toEqual(["a.md", "Notes"]);
    expect(m.sent).toEqual([
      { type: "list", dir: null },
      { type: "list", dir: "Notes" },
    ]);
    // A note moved into the trash leaves the tree; what happens inside the trash is not shown.
    m.emit({ type: "entryRenamed", entry: fe("id-a", ".trash/a.md"), from: "a.md", origin: { type: "local" } } as CoreEvent);
    m.emit({ type: "folderCreated", path: ".trash", origin: { type: "local" } } as CoreEvent);
    expect(seen).toEqual([{ type: "deleted", path: "a.md", entryType: "file" }]);
  });
});

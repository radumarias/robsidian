import { describe, expect, it, vi } from "vitest";
import * as Y from "yjs";
import { CoreRequestError } from "../core/client.ts";
import type { CoreError, Request, VaultSummary } from "../core/protocol.gen.ts";
import { getDocumentSourceFactory, memoryDocumentSource, setDocumentSourceFactory } from "../editor/source.ts";
import { MemoryTreeSource } from "../filetree/memory.ts";
import { SwitchableTreeSource } from "../filetree/switchable.ts";
import { initialLayout, layoutReducer, type LayoutAction } from "../layout/model.ts";
import { createMemoryStorage } from "../storage/storage.ts";
import { createVaultSession, LAST_VAULT_KEY, STORAGE_UNSUPPORTED } from "./session.ts";

const summary = (vaultId: string, name: string): VaultSummary => ({ vaultId, name, createdAt: 1, lastOpenedAt: null }) as VaultSummary;
const busy = () =>
  new CoreRequestError({ kind: "busy", code: "vaultInUse", message: "open elsewhere", retryable: true, fileId: null, path: null, detail: null } as unknown as CoreError);

function setup(reply: (r: Request) => unknown) {
  const sent: Request[] = [];
  const client = {
    request: vi.fn(async (r: Request) => {
      sent.push(r);
      const v = reply(r);
      if (v instanceof Error) throw v;
      return { type: "x", value: v };
    }),
    onEvent: vi.fn(() => () => {}),
    onDoc: vi.fn(() => () => {}),
    onEpoch: vi.fn(() => () => {}),
  };
  let layout = layoutReducer(initialLayout(), { type: "openTab", path: "Gone.md", title: "Gone" });
  const shell = { getState: () => ({ layout, dispatch: (a: LayoutAction) => void (layout = layoutReducer(layout, a)) }) };
  const sample = new MemoryTreeSource();
  const tree = new SwitchableTreeSource(sample);
  const storage = createMemoryStorage();
  const session = createVaultSession({ client: () => client as never, storage, tree, sample, shell });
  return { session, sent, storage, tree, sample, tabs: () => layout };
}

const vaultReplies = (r: Request): unknown => {
  switch (r.type) {
    case "listVaults":
      return [summary("v1", "My vault")];
    case "createVault":
      return summary("v1", "My vault");
    case "openVault":
      return { vaultId: "v1", name: "My vault", state: "ready", caps: {}, readOnly: false };
    case "subscribe":
      return 1;
    case "list":
      return { folders: [], files: [{ id: "f1", path: "Kept.md", kind: "note", size: 0, modified: 0 }] };
    default:
      return null;
  }
};

describe("the vault session", () => {
  it("shows the picker on first run and opens a created vault", async () => {
    setDocumentSourceFactory(memoryDocumentSource);
    const { session, sent, storage, tree, tabs } = setup((r) => (r.type === "listVaults" ? [] : vaultReplies(r)));
    await session.start("");
    expect(session.use.getState().phase).toEqual({ phase: "picking" });

    await session.create("My vault");
    expect(sent.map((r) => r.type)).toEqual(["listVaults", "createVault", "openVault", "subscribe", "list"]);
    expect(sent[2]).toMatchObject({ spec: { type: "browser", vaultId: "v1" } });
    expect(session.use.getState().phase).toMatchObject({ phase: "open", info: { name: "My vault" } });
    expect(storage.getItem(LAST_VAULT_KEY)).toBe("v1");
    expect((await tree.load()).map((e) => e.path)).toEqual(["Kept.md"]);
    // A tab restored for a note this vault does not have is closed.
    expect(JSON.stringify(tabs())).not.toContain("Gone.md");
    // Notes now load through the vault.
    expect(getDocumentSourceFactory()).not.toBe(memoryDocumentSource);

    await session.close();
    expect(sent.slice(-3).map((r) => r.type)).toEqual(["unsubscribe", "closeVault", "listVaults"]);
    expect(session.use.getState().phase).toEqual({ phase: "picking" });
    expect(storage.getItem(LAST_VAULT_KEY)).toBeNull();
    expect(getDocumentSourceFactory()).toBe(memoryDocumentSource);
    expect(tree.current).not.toBe(undefined);
  });

  it("opens notes as core documents and closes them before the vault", async () => {
    setDocumentSourceFactory(memoryDocumentSource);
    const { session, sent } = setup((r) => {
      if (r.type === "idForPath") return "f1";
      if (r.type === "openDoc") return { session: 7, fileId: "f1", lineage: "l1", update: Y.encodeStateAsUpdate(new Y.Doc()), stateVector: new Uint8Array([0]) };
      return vaultReplies(r);
    });
    await session.open("v1");
    const source = getDocumentSourceFactory()("Kept.md");
    await vi.waitFor(() => expect(sent.map((r) => r.type)).toContain("openDoc"));
    expect(sent.find((r) => r.type === "idForPath")).toMatchObject({ path: "Kept.md" });
    // Single-file tabs keep their own source.
    expect(getDocumentSourceFactory()("file:1/a.md").initialText()).toBe("");
    await session.close();
    const types = sent.map((r) => r.type);
    expect(types.indexOf("closeDoc")).toBeGreaterThan(-1);
    expect(types.indexOf("closeDoc")).toBeLessThan(types.indexOf("closeVault"));
    source.dispose();
    expect(types.filter((t) => t === "closeDoc")).toHaveLength(1);
  });

  it("reopens the last vault, and says when another tab has it", async () => {
    const { session, storage } = setup((r) => (r.type === "openVault" ? busy() : vaultReplies(r)));
    storage.setItem(LAST_VAULT_KEY, "v1");
    await session.start("");
    expect(session.use.getState().phase).toEqual({ phase: "elsewhere", vaultId: "v1", name: "My vault" });
    session.pick();
    expect(session.use.getState().phase).toEqual({ phase: "picking" });
  });

  it("says plainly when the browser cannot store vaults, and keeps nothing in memory", async () => {
    const unsupported = () =>
      new CoreRequestError({ kind: "unsupported", code: "capability", message: "not supported (capability)", retryable: false, fileId: null, path: null, detail: null } as unknown as CoreError);
    const { session, storage, sent } = setup((r) => (r.type === "openVault" || r.type === "createVault" ? unsupported() : vaultReplies(r)));
    storage.setItem(LAST_VAULT_KEY, "v1");
    await session.start("");
    expect(session.use.getState().phase).toEqual({ phase: "failed", vaultId: "v1", message: STORAGE_UNSUPPORTED, storageUnsupported: true });
    session.pick();
    await session.create("New");
    expect(session.use.getState().notice).toBe(STORAGE_UNSUPPORTED);
    expect(session.use.getState().phase).toEqual({ phase: "picking" });
    expect(sent.map((r) => r.type)).not.toContain("subscribe");
  });

  it("uses the sample vault with ?vault=sample", async () => {
    const { session, sent } = setup(vaultReplies);
    await session.start("?vault=sample");
    expect(session.use.getState().phase).toEqual({ phase: "sample" });
    expect(sent).toEqual([]);
  });

  it("deletes a vault and forgets it as the last one", async () => {
    const { session, storage, sent } = setup(vaultReplies);
    storage.setItem(LAST_VAULT_KEY, "v1");
    await session.remove("v1");
    expect(sent[0]).toEqual({ type: "deleteVault", vaultId: "v1" });
    expect(storage.getItem(LAST_VAULT_KEY)).toBeNull();
  });
});

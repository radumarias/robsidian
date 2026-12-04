import { describe, expect, it, vi } from "vitest";
import * as Y from "yjs";
import { CoreRequestError } from "../core/client.ts";
import type { CoreError, Request, VaultSummary } from "../core/protocol.gen.ts";
import { getDocumentSourceFactory, memoryDocumentSource, setDocumentSourceFactory } from "../editor/source.ts";
import { MemoryTreeSource } from "../filetree/memory.ts";
import { SwitchableTreeSource } from "../filetree/switchable.ts";
import { initialLayout, layoutReducer, type LayoutAction } from "../layout/model.ts";
import { createMemoryStorage } from "../storage/storage.ts";
import type { LockRecord } from "../lock/format.ts";
import { createVaultSession, LAST_VAULT_KEY, LOCK_UNREADABLE, STORAGE_UNSUPPORTED, type HeldKey } from "./session.ts";

const summary = (vaultId: string, name: string): VaultSummary => ({ vaultId, name, createdAt: 1, lastOpenedAt: null }) as VaultSummary;
const leaderChanged = () =>
  new CoreRequestError({ kind: "interrupted", code: "leaderChanged", message: "leader changed", retryable: true, fileId: null, path: null, detail: null } as unknown as CoreError);
const busy = () =>
  new CoreRequestError({ kind: "busy", code: "vaultInUse", message: "open elsewhere", retryable: true, fileId: null, path: null, detail: null } as unknown as CoreError);

interface LockDep {
  read(vaultId: string): LockRecord | null;
  remove(vaultId: string): void;
  ids?(): string[];
}

function setup(reply: (r: Request) => unknown, lock?: LockDep, onLock?: () => void) {
  const sent: Request[] = [];
  const epochListeners: Array<() => void> = [];
  const client = {
    request: vi.fn(async (r: Request) => {
      sent.push(r);
      const v = reply(r);
      if (v instanceof Error) throw v;
      return { type: "x", value: v };
    }),
    onEvent: vi.fn(() => () => {}),
    onDoc: vi.fn(() => () => {}),
    onEpoch: vi.fn((l: () => void) => {
      epochListeners.push(l);
      return () => {};
    }),
  };
  let layout = layoutReducer(initialLayout(), { type: "openTab", path: "Gone.md", title: "Gone" });
  const shell = { getState: () => ({ layout, dispatch: (a: LayoutAction) => void (layout = layoutReducer(layout, a)) }) };
  const sample = new MemoryTreeSource();
  const tree = new SwitchableTreeSource(sample);
  const storage = createMemoryStorage();
  const session = createVaultSession({ client: () => client as never, storage, tree, sample, shell, lock, onLock });
  const epoch = () => epochListeners.forEach((l) => l());
  return { session, sent, storage, tree, sample, epoch, tabs: () => layout, dispatch: shell.getState().dispatch };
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
  it("opens the vault again after a new epoch, and tries an open the leader change interrupted", async () => {
    setDocumentSourceFactory(memoryDocumentSource);
    let interrupt = 1;
    const { session, sent, epoch } = setup((r) => (r.type === "openVault" && interrupt-- > 0 ? leaderChanged() : vaultReplies(r)));
    await session.open("v1");
    expect(sent.map((r) => r.type)).toEqual(["openVault", "openVault", "subscribe", "list"]);
    expect(session.use.getState().phase).toMatchObject({ phase: "open" });

    sent.length = 0;
    epoch();
    await vi.waitFor(() => expect(sent.map((r) => r.type)).toEqual(["openVault", "subscribe", "list"]));
    expect(session.use.getState().phase).toMatchObject({ phase: "open", info: { vaultId: "v1" } });
    await session.close();
  });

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

describe("a locked vault (P1-18)", () => {
  const record = { version: 1, rpId: "localhost" } as unknown as LockRecord;
  const lockOf = (ids: string[], records = new Map(ids.map((id) => [id, record]))) => ({
    read: (id: string) => records.get(id) ?? null,
    remove: vi.fn((id: string) => void records.delete(id)),
    ids: () => [...records.keys()],
  });
  const heldKey = (): HeldKey & { wiped: boolean } => {
    const k = { wiped: false, wipe: () => void (k.wiped = true), fingerprint: async () => "fp" };
    return k;
  };

  it("shows the lock screen without opening the vault in the core", async () => {
    const { session, sent, storage } = setup(vaultReplies, lockOf(["v1"]));
    storage.setItem(LAST_VAULT_KEY, "v1");
    await session.start("");
    expect(session.use.getState().phase).toEqual({ phase: "locked", vaultId: "v1", name: "My vault", record });
    expect(session.use.getState().lockedIds).toEqual(["v1"]);
    expect(sent.map((r) => r.type)).toEqual(["listVaults"]);
    expect(await session.fingerprint()).toBeNull();
  });

  it("keeps the vault locked when its lock data cannot be read", async () => {
    const lock = { read: () => { throw new Error("SecurityError"); }, remove: () => {} };
    const { session, sent } = setup(vaultReplies, lock);
    await session.open("v1");
    const phase = session.use.getState().phase;
    expect(phase).toMatchObject({ phase: "locked", vaultId: "v1", record: null });
    expect(phase.phase === "locked" && phase.problem).toContain(LOCK_UNREADABLE);
    expect(sent.map((r) => r.type)).not.toContain("openVault");
  });

  it("opens after unlock, and Lock vault closes it, clears its tabs and wipes the key", async () => {
    setDocumentSourceFactory(memoryDocumentSource);
    const onLock = vi.fn();
    const { session, sent, tabs, storage } = setup(vaultReplies, lockOf(["v1"]), onLock);
    await session.open("v1");
    const key = heldKey();
    await session.unlock("v1", key);
    expect(session.use.getState().phase).toMatchObject({ phase: "open" });
    expect(session.use.getState().unlocked).toBe(true);
    expect(await session.fingerprint()).toBe("fp");
    await session.lock();
    expect(sent.slice(-2).map((r) => r.type)).toEqual(["unsubscribe", "closeVault"]);
    expect(session.use.getState().phase).toEqual({ phase: "locked", vaultId: "v1", name: "My vault", record, userLocked: true });
    expect(session.use.getState().unlocked).toBe(false);
    expect(key.wiped).toBe(true);
    expect(onLock).toHaveBeenCalledOnce();
    expect(JSON.stringify(tabs())).not.toContain(".md");
    expect(getDocumentSourceFactory()).toBe(memoryDocumentSource);
    // A reload goes back to the lock screen: the last vault is kept, the key is not.
    expect(storage.getItem(LAST_VAULT_KEY)).toBe("v1");
    await session.open("v1");
    expect(session.use.getState().phase).toMatchObject({ phase: "locked" });
  });

  it("closes the vault's note tabs when it locks", async () => {
    setDocumentSourceFactory(memoryDocumentSource);
    const { session, tabs, dispatch } = setup(vaultReplies, lockOf(["v1"]));
    await session.unlock("v1", heldKey());
    dispatch({ type: "openTab", path: "Kept.md", title: "Kept" });
    dispatch({ type: "openTab", path: "file:1/local.md", title: "local" });
    expect(JSON.stringify(tabs())).toContain("Kept.md");
    await session.lock();
    expect(JSON.stringify(tabs())).not.toContain("Kept.md");
    // A single file from the user's disk is not the vault's: it stays.
    expect(JSON.stringify(tabs())).toContain("file:1/local.md");
  });

  it("drops the key when a locked vault is closed, and its record when it is deleted", async () => {
    const lock = lockOf(["v1"]);
    const { session } = setup(vaultReplies, lock);
    const key = heldKey();
    await session.unlock("v1", key);
    await session.close();
    expect(key.wiped).toBe(true);
    await session.open("v1");
    expect(session.use.getState().phase).toMatchObject({ phase: "locked" });
    await session.remove("v1");
    expect(lock.remove).toHaveBeenCalledWith("v1");
  });

  it("creates a protected vault into the setup, and opens vaults without a lock as before", async () => {
    const { session, sent } = setup((r) => (r.type === "listVaults" ? [] : vaultReplies(r)), lockOf([]));
    await session.create("My vault", { protect: true });
    expect(session.use.getState().phase).toEqual({ phase: "protecting", vaultId: "v1", name: "My vault" });
    expect(sent.map((r) => r.type)).not.toContain("openVault");
    await session.open("v1");
    expect(session.use.getState().phase).toMatchObject({ phase: "open" });
    expect(session.use.getState().unlocked).toBe(false);
    await session.lock();
    expect(session.use.getState().phase).toMatchObject({ phase: "open" });
  });

  it("closes restored note tabs when a vault opens locked, and masks shared panels", async () => {
    const { session, tabs, dispatch } = setup(vaultReplies, lockOf(["v1"]));
    dispatch({ type: "openTab", path: "Secret.md", title: "Secret" });
    await session.open("v1");
    expect(session.use.getState().phase).toMatchObject({ phase: "locked" });
    expect(JSON.stringify(tabs())).not.toContain("Secret");
    expect(session.use.getState().masked).toBe(true);
    await session.unlock("v1", heldKey());
    expect(session.use.getState().masked).toBe(false);
    await session.lock();
    expect(session.use.getState().masked).toBe(true);
  });

  it("closes restored note tabs in the sample vault while a vault is locked", async () => {
    const { session, tabs, dispatch, sent } = setup(vaultReplies, lockOf(["v1"]));
    dispatch({ type: "openTab", path: "Secret.md", title: "Secret" });
    await session.start("?vault=sample");
    expect(session.use.getState().phase).toEqual({ phase: "sample" });
    expect(session.use.getState().masked).toBe(true);
    expect(JSON.stringify(tabs())).not.toContain("Secret");
    expect(sent).toEqual([]);
    // Without a lock anywhere, the sample keeps its tabs as before.
    const plain = setup(vaultReplies, lockOf([]));
    plain.dispatch({ type: "openTab", path: "Welcome.md", title: "Welcome" });
    await plain.session.start("?vault=sample");
    expect(plain.session.use.getState().masked).toBe(false);
    expect(JSON.stringify(plain.tabs())).toContain("Welcome.md");
  });

  it("masks when the lock data cannot be listed", async () => {
    const lock = { ...lockOf([]), ids: () => { throw new Error("SecurityError"); } };
    const { session } = setup(vaultReplies, lock);
    await session.start("?vault=sample");
    expect(session.use.getState().masked).toBe(true);
  });

  it("locks even when closing the vault fails, and still wipes the key and closes the tabs", async () => {
    setDocumentSourceFactory(memoryDocumentSource);
    const onLock = vi.fn(() => {
      throw new Error("onLock broke");
    });
    const { session, tree, tabs, dispatch } = setup(vaultReplies, lockOf(["v1"]), onLock);
    const key = heldKey();
    await session.unlock("v1", key);
    dispatch({ type: "openTab", path: "Kept.md", title: "Kept" });
    vi.spyOn(tree, "setTarget").mockRejectedValueOnce(new Error("tree broke"));
    await session.lock();
    expect(session.use.getState().phase).toMatchObject({ phase: "locked", vaultId: "v1" });
    expect(key.wiped).toBe(true);
    expect(onLock).toHaveBeenCalled();
    expect(JSON.stringify(tabs())).not.toContain("Kept.md");
    expect(session.use.getState().notice).toContain("tree broke");
    expect(await session.fingerprint()).toBeNull();
  });

  it("does not wipe the live key on a second unlock with the same key", async () => {
    const { session } = setup(vaultReplies, lockOf(["v1"]));
    const key = heldKey();
    await session.unlock("v1", key);
    await session.unlock("v1", key);
    expect(key.wiped).toBe(false);
    expect(await session.fingerprint()).toBe("fp");
    // Another key replaces it, and the old one is wiped.
    const next = heldKey();
    await session.unlock("v1", next);
    expect(key.wiped).toBe(true);
    expect(next.wiped).toBe(false);
  });

  it("forgets the key when the unlocked vault does not open", async () => {
    const { session } = setup((r) => (r.type === "openVault" ? busy() : vaultReplies(r)), lockOf(["v1"]));
    const key = heldKey();
    await session.unlock("v1", key);
    expect(session.use.getState().phase).toMatchObject({ phase: "elsewhere" });
    expect(key.wiped).toBe(true);
    // Trying again from "open elsewhere" asks for the lock again.
    await session.open("v1");
    expect(session.use.getState().phase).toMatchObject({ phase: "locked" });
  });
});

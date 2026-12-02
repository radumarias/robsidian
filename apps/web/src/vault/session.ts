import { create } from "zustand";
import { CoreRequestError, type CoreClient } from "../core/client.ts";
import type { SubscriptionId, VaultInfo, VaultSummary } from "../core/protocol.gen.ts";
import { getDocumentSourceFactory, setDocumentSourceFactory, type DocumentSourceFactory } from "../editor/source.ts";
import { coreLinkHost } from "../editor/links/coreHost.ts";
import { setLinkHost } from "../editor/links/host.ts";
import { coreDocumentSource, type NoteSession } from "../editor/yjs/coreSource.ts";
import { CoreTreeSource } from "../filetree/core.ts";
import type { TreeEntry } from "../filetree/model.ts";
import type { VaultTreeSource } from "../filetree/source.ts";
import { listPanes, type LayoutAction, type LayoutState } from "../layout/model.ts";
import { isSingleFilePath } from "../singlefile/files.ts";
import type { KeyValueStorage } from "../storage/storage.ts";

/** The `localStorage` key of the vault to reopen on the next start. */
export const LAST_VAULT_KEY = "robsidian.lastVault";

/** Where the app is with its vault. */
export type VaultPhase =
  /** The in-memory sample vault (`?vault=sample`): nothing is saved. */
  | { phase: "sample" }
  /** No vault open: the picker shows. */
  | { phase: "picking" }
  | { phase: "opening"; vaultId: string }
  | { phase: "open"; info: VaultInfo }
  /** Another tab has the vault open. Followers (forwarding to that tab) are a later row. */
  | { phase: "elsewhere"; vaultId: string; name: string }
  | { phase: "failed"; vaultId: string | null; message: string; storageUnsupported?: boolean };

export interface VaultSessionState {
  phase: VaultPhase;
  /** The registry's vaults, most recently opened first. */
  vaults: VaultSummary[];
  /** A problem with a picker action, for the picker to show. */
  notice: string | null;
}

export interface VaultSessionDeps {
  /** The core client; called on first use, so making the session starts no worker. */
  client: () => Pick<CoreClient, "request" | "onEvent" | "onDoc" | "onEpoch">;
  storage: KeyValueStorage;
  /** The tree's switchable source. */
  tree: { setTarget(next: VaultTreeSource): Promise<TreeEntry[]>; createNote?(path: string): Promise<void> };
  /** The sample vault the tree goes back to when the vault closes. */
  sample: VaultTreeSource;
  shell: { getState(): { layout: LayoutState; dispatch(action: LayoutAction): void } };
  /** `navigator.storage.persist()`, asked when a vault is created. */
  persist?: () => void;
}

const message = (e: unknown): string => (e instanceof Error ? e.message : String(e));

/**
 * What the picker says when the core cannot store a vault in this browser: `openVault` or
 * `createVault` failed with `unsupported`/`capability` because the worker has no OPFS sync
 * access handles (some private windows, older browsers). Nothing falls back to a vault kept in
 * memory: notes typed there would be lost at the next reload without warning.
 */
export const STORAGE_UNSUPPORTED =
  "This browser cannot keep a vault here. Robsidian stores vaults in the browser's private file storage and needs fast access to it from a background worker, which this browser or window does not allow (private windows often do not). Open Robsidian in a normal window of a current browser.";
const isCode = (e: unknown, code: string) => e instanceof CoreRequestError && e.code === code;

/**
 * Opens, closes, creates and deletes vaults through the core, and points the file tree and the
 * editor's document factory at the open one.
 */
export function createVaultSession(deps: VaultSessionDeps) {
  const { storage, tree, sample, shell } = deps;
  const client = () => deps.client();
  const use = create<VaultSessionState>()(() => ({ phase: { phase: "picking" }, vaults: [], notice: null }));
  const set = use.setState;
  let sub: SubscriptionId | null = null;
  let previousFactory: DocumentSourceFactory | null = null;
  /** The note sessions of this vault's open editors, closed (and flushed) before the vault. */
  const notes = new Set<NoteSession>();

  const vaultName = (vaultId: string) => use.getState().vaults.find((v) => v.vaultId === vaultId)?.name ?? "This vault";

  /** Tabs restored for notes this vault does not have would open empty: close them. */
  const closeMissingTabs = (entries: TreeEntry[]) => {
    const files = new Set(entries.filter((e) => e.type === "file").map((e) => e.path));
    const { layout, dispatch } = shell.getState();
    for (const pane of listPanes(layout.root))
      for (const t of pane.tabs) if (!isSingleFilePath(t.path) && !files.has(t.path)) dispatch({ type: "closePath", path: t.path });
  };

  /** A tab's path to its note's id, for `openDoc`. */
  const resolveId = async (path: string) => (await client().request<"idForPath">({ type: "idForPath", path })).value;

  /**
   * Vault notes open as their Yjs documents in the core (P1-05a's `coreDocumentSource`, as
   * `installCoreDocumentSource` installs it); single-file tabs keep the source they had. The
   * sessions are kept so that closing the vault sends what they still hold first.
   */
  const installVaultDocuments = () => {
    if (previousFactory) return;
    const previous = getDocumentSourceFactory();
    previousFactory = previous;
    setDocumentSourceFactory((path) => {
      if (isSingleFilePath(path)) return previous(path);
      const source = coreDocumentSource(client(), path, resolveId);
      const { note } = source;
      notes.add(note);
      return {
        ...source,
        dispose: () => {
          notes.delete(note);
          source.dispose();
        },
      };
    });
  };

  /** Links in the editors resolve, autocomplete and open through the open vault's core. */
  const installLinkHost = () =>
    setLinkHost(
      coreLinkHost({
        client: client(),
        openNote: (path, title) => shell.getState().dispatch({ type: "openTab", path, title }),
        createNote: (path) => (tree.createNote ? tree.createNote(path) : Promise.reject(new Error("the tree cannot create notes"))),
      }),
    );

  const api = {
    use,

    /** Starts the session for the page: the sample vault, the last vault, or the picker. */
    async start(search: string = globalThis.location?.search ?? ""): Promise<void> {
      if (new URLSearchParams(search).get("vault") === "sample") {
        set({ phase: { phase: "sample" } });
        return;
      }
      const last = storage.getItem(LAST_VAULT_KEY);
      await api.refresh();
      if (last && use.getState().vaults.some((v) => v.vaultId === last)) await api.open(last);
      else set({ phase: { phase: "picking" } });
    },

    /** Reads the registry again. */
    async refresh(): Promise<void> {
      try {
        const vaults = (await client().request<"listVaults">({ type: "listVaults" })).value;
        set({ vaults });
      } catch (e) {
        set({ notice: `Could not read the vault list: ${message(e)}` });
      }
    },

    async create(name: string): Promise<void> {
      try {
        const created = (await client().request<"createVault">({ type: "createVault", name })).value;
        deps.persist?.();
        set((s) => ({ vaults: [created, ...s.vaults.filter((v) => v.vaultId !== created.vaultId)], notice: null }));
        await api.open(created.vaultId);
      } catch (e) {
        set({ notice: isCode(e, "capability") ? STORAGE_UNSUPPORTED : `Could not create the vault: ${message(e)}` });
      }
    },

    async open(vaultId: string): Promise<void> {
      set({ phase: { phase: "opening", vaultId }, notice: null });
      let info: VaultInfo;
      try {
        info = (await client().request<"openVault">({
          type: "openVault",
          spec: { type: "browser", vaultId },
          options: { readOnly: false, writeDebounceMs: 500 },
        })).value;
      } catch (e) {
        if (isCode(e, "vaultInUse")) {
          set({ phase: { phase: "elsewhere", vaultId, name: vaultName(vaultId) } });
        } else if (isCode(e, "vault")) {
          storage.removeItem(LAST_VAULT_KEY);
          set({ phase: { phase: "picking" }, notice: "That vault no longer exists." });
          await api.refresh();
        } else if (isCode(e, "capability")) {
          set({ phase: { phase: "failed", vaultId, message: STORAGE_UNSUPPORTED, storageUnsupported: true } });
        } else {
          set({ phase: { phase: "failed", vaultId, message: message(e) } });
        }
        return;
      }
      storage.setItem(LAST_VAULT_KEY, vaultId);
      sub = (await client().request<"subscribe">({ type: "subscribe" })).value;
      installVaultDocuments();
      installLinkHost();
      const entries = await tree.setTarget(new CoreTreeSource(client()));
      closeMissingTabs(entries);
      set({ phase: { phase: "open", info } });
    },

    /** Closes the open vault and goes back to the picker. */
    async close(): Promise<void> {
      // Edits still on their way reach the vault before it closes.
      await Promise.all([...notes].map((n) => n.close()));
      notes.clear();
      setLinkHost(null);
      if (previousFactory) {
        setDocumentSourceFactory(previousFactory);
        previousFactory = null;
      }
      await tree.setTarget(sample);
      try {
        if (sub !== null) await client().request<"unsubscribe">({ type: "unsubscribe", sub });
        await client().request<"closeVault">({ type: "closeVault" });
      } catch (e) {
        set({ notice: `The vault did not close cleanly: ${message(e)}` });
      }
      sub = null;
      storage.removeItem(LAST_VAULT_KEY);
      set({ phase: { phase: "picking" } });
      await api.refresh();
    },

    /** Deletes a vault and its notes from this browser. The picker asks first. */
    async remove(vaultId: string): Promise<void> {
      try {
        await client().request<"deleteVault">({ type: "deleteVault", vaultId });
        if (storage.getItem(LAST_VAULT_KEY) === vaultId) storage.removeItem(LAST_VAULT_KEY);
        set((s) => ({ vaults: s.vaults.filter((v) => v.vaultId !== vaultId), notice: null }));
      } catch (e) {
        set({ notice: isCode(e, "vaultInUse") ? "That vault is open in another tab. Close it there first." : `Could not delete the vault: ${message(e)}` });
      }
      await api.refresh();
    },

    /** Back to the picker from the "open elsewhere" or failed state. */
    pick(): void {
      set({ phase: { phase: "picking" }, notice: null });
      void api.refresh();
    },
  };
  return api;
}

export type VaultSession = ReturnType<typeof createVaultSession>;

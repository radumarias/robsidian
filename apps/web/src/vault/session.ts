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
import type { LockRecord } from "../lock/format.ts";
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
  /**
   * Another tab has the vault open and this one cannot follow it. A second tab normally
   * follows the first (P1-01d), so the web app sees this only when the core says `vaultInUse`.
   */
  | { phase: "elsewhere"; vaultId: string; name: string }
  /**
   * The vault has a lock (P1-18) and this tab holds no key for it. The core's `openVault` has
   * not been called, so nothing of the vault is in the page. `record` is `null` with a `problem`
   * when the lock data cannot be read: the vault stays locked.
   */
  | { phase: "locked"; vaultId: string; name: string; record: LockRecord | null; problem?: string; /** "Lock vault" put it here: it waits for a click, no passkey prompt of its own. */ userLocked?: boolean }
  /** A vault just created with "Protect with a passkey": the setup screens, before it opens. */
  | { phase: "protecting"; vaultId: string; name: string }
  | { phase: "failed"; vaultId: string | null; message: string; storageUnsupported?: boolean };

export interface VaultSessionState {
  phase: VaultPhase;
  /** The registry's vaults, most recently opened first. */
  vaults: VaultSummary[];
  /** A problem with a picker action, for the picker to show. */
  notice: string | null;
  /** Vaults with a lock record (or unreadable lock data), for the picker's "Locked" label. */
  lockedIds: string[];
  /** The open vault is a locked one this tab unlocked: "Lock vault" applies. */
  unlocked: boolean;
  /**
   * Some vault in this browser has a lock this tab has not unlocked (or the lock data cannot be
   * listed). Panels over browser-wide state that may hold its note paths (bookmarks, projects)
   * hide their contents while it is true.
   */
  masked: boolean;
}

/** An unlocked vault key, as the session keeps it: in memory, wiped when the vault locks. */
export interface HeldKey {
  wipe(): void;
  fingerprint(): Promise<string>;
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
  /** The lock records (P1-18). `read` throws when the lock data is unreadable or damaged. */
  lock?: { read(vaultId: string): LockRecord | null; remove(vaultId: string): void; ids?(): string[] };
  /** Clears page state that came from the vault (search results, overlays) when it locks. */
  onLock?: () => void;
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

/** How many times opening a vault is tried when the leader tab changes in the middle. */
const OPEN_TRIES = 5;

export const LOCK_UNREADABLE = "The lock data of this vault cannot be read, so it stays locked.";

/**
 * Opens, closes, creates and deletes vaults through the core, and points the file tree and the
 * editor's document factory at the open one.
 */
export function createVaultSession(deps: VaultSessionDeps) {
  const { storage, tree, sample, shell } = deps;
  const client = () => deps.client();
  const use = create<VaultSessionState>()(() => ({ phase: { phase: "picking" }, vaults: [], notice: null, lockedIds: [], unlocked: false, masked: false }));
  const set = use.setState;
  let sub: SubscriptionId | null = null;
  let previousFactory: DocumentSourceFactory | null = null;
  /** The note sessions of this vault's open editors, closed (and flushed) before the vault. */
  const notes = new Set<NoteSession>();
  /** Keys of locked vaults this tab unlocked. Memory only: a reload locks them again. */
  const keys = new Map<string, HeldKey>();
  /** Counts the core's epochs (a leader tab went away); 0 until the first. */
  let epochs = 0;
  let listening = false;
  /** The latest reopen after an epoch; an older one stops when a newer one starts. */
  let reopening = 0;

  /** The vault's lock record: `null` for none, a problem when it cannot be read. */
  const readLock = (vaultId: string): { record: LockRecord | null; problem?: string } => {
    try {
      return { record: deps.lock?.read(vaultId) ?? null };
    } catch (e) {
      return { record: null, problem: `${LOCK_UNREADABLE} (${message(e)})` };
    }
  };
  const isLocked = (vaultId: string) => {
    const l = readLock(vaultId);
    return l.record !== null || l.problem !== undefined;
  };
  /** Recomputes `masked`: a lock record this tab holds no key for, or lock data that cannot be listed. */
  const syncMask = () => {
    let ids: string[] | null;
    try {
      ids = deps.lock?.ids?.() ?? [];
    } catch {
      ids = null;
    }
    set({ masked: ids === null || ids.some((id) => !keys.has(id)) });
  };
  const forgetKey = (vaultId: string) => {
    keys.get(vaultId)?.wipe();
    keys.delete(vaultId);
    syncMask();
  };
  /** Closes every vault note tab (single files from disk stay): restored tabs carry note titles. */
  const closeVaultTabs = () => {
    const { layout, dispatch } = shell.getState();
    for (const pane of listPanes(layout.root)) for (const t of pane.tabs) if (!isSingleFilePath(t.path)) dispatch({ type: "closePath", path: t.path });
  };

  const vaultName = (vaultId: string) => use.getState().vaults.find((v) => v.vaultId === vaultId)?.name ?? "This vault";

  /** Tabs restored for notes this vault does not have would open empty: close them. */
  const closeMissingTabs = (entries: TreeEntry[]) => {
    const files = new Set(entries.filter((e) => e.type === "file").map((e) => e.path));
    const { layout, dispatch } = shell.getState();
    for (const pane of listPanes(layout.root))
      for (const t of pane.tabs) if (!isSingleFilePath(t.path) && !files.has(t.path)) dispatch({ type: "closePath", path: t.path });
  };

  /**
   * `openVault` and `subscribe`, tried again when the leader tab changes in the middle
   * (`interrupted`/`leaderChanged`, or an epoch between the two): the core that answered is
   * gone, and the new one has nothing open for this tab (core-api.md, "Epochs").
   */
  const connect = async (vaultId: string): Promise<{ info: VaultInfo; sub: SubscriptionId }> => {
    for (let attempt = 1; ; attempt++) {
      const at = epochs;
      try {
        const info = (await client().request<"openVault">({
          type: "openVault",
          spec: { type: "browser", vaultId },
          options: { readOnly: false, writeDebounceMs: 500 },
        })).value;
        const subscribed = (await client().request<"subscribe">({ type: "subscribe" })).value;
        if (at === epochs || attempt >= OPEN_TRIES) return { info, sub: subscribed };
        // An epoch came in between: the subscription may be the old core's. Ask again.
        void client().request<"unsubscribe">({ type: "unsubscribe", sub: subscribed }).catch(() => {});
      } catch (e) {
        if (!isCode(e, "leaderChanged") || attempt >= OPEN_TRIES) throw e;
      }
    }
  };

  /**
   * A new epoch: the tab that ran the vault went away and another core took over (this tab's
   * or another's). The open vault is opened and subscribed again, and the tree reloaded, since
   * events may have been lost. Note editors reopen their own sessions (`coreSource.ts`); the
   * worker holds their requests until the vault is open again.
   */
  const onEpoch = async () => {
    epochs++;
    const p = use.getState().phase;
    if (p.phase !== "open") return;
    const mine = ++reopening;
    try {
      const { info, sub: next } = await connect(p.info.vaultId);
      if (mine !== reopening) {
        // The vault was closed (or reopened again) meanwhile: this tab does not keep it.
        if (use.getState().phase.phase !== "open") void client().request<"closeVault">({ type: "closeVault" }).catch(() => {});
        return;
      }
      sub = next;
      await tree.setTarget(new CoreTreeSource(client()));
      const now = use.getState().phase;
      if (mine === reopening && now.phase === "open" && now.info.vaultId === info.vaultId) set({ phase: { phase: "open", info } });
    } catch (e) {
      if (mine === reopening) set({ phase: { phase: "failed", vaultId: p.info.vaultId, message: `The vault could not be opened again after another tab closed: ${message(e)}` } });
    }
  };
  const listenForEpochs = () => {
    if (listening) return;
    listening = true;
    client().onEpoch(() => void onEpoch());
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

  /**
   * Closes the core's vault after open editors flush, and points the tree, the editors and the
   * links back away from it. For a vault this tab unlocked, also closes its tabs, clears
   * vault-derived page state and wipes the key, so nothing of it stays in the page.
   */
  const teardown = async (vaultId: string | null) => {
    const locked = vaultId !== null && keys.has(vaultId);
    // A reopen after an epoch still running stops here.
    reopening++;
    const problems: string[] = [];
    /** Every step runs even when an earlier one failed: a locked vault must not stay half open. */
    const step = async (fn: () => unknown) => {
      try {
        await fn();
      } catch (e) {
        problems.push(message(e));
      }
    };
    try {
      // Edits still on their way reach the vault before it closes.
      await step(() => Promise.all([...notes].map((n) => n.close())));
      notes.clear();
      await step(() => setLinkHost(null));
      await step(() => {
        if (previousFactory) setDocumentSourceFactory(previousFactory);
        previousFactory = null;
      });
      await step(() => tree.setTarget(sample));
      await step(async () => {
        if (sub !== null) await client().request<"unsubscribe">({ type: "unsubscribe", sub });
        await client().request<"closeVault">({ type: "closeVault" });
      });
      sub = null;
    } finally {
      if (locked && vaultId !== null) {
        try {
          closeVaultTabs();
        } catch (e) {
          problems.push(message(e));
        }
        try {
          deps.onLock?.();
        } catch (e) {
          problems.push(message(e));
        }
        forgetKey(vaultId);
      }
      if (problems.length) set({ notice: `The vault did not close cleanly: ${problems.join("; ")}` });
    }
  };

  const api = {
    use,

    /** Starts the session for the page: the sample vault, the last vault, or the picker. */
    async start(search: string = globalThis.location?.search ?? ""): Promise<void> {
      if (new URLSearchParams(search).get("vault") === "sample") {
        syncMask();
        // Tabs restored from an earlier session may be a locked vault's notes: not in the sample.
        if (use.getState().masked) closeVaultTabs();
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
        set({ vaults, lockedIds: vaults.filter((v) => isLocked(v.vaultId)).map((v) => v.vaultId) });
        syncMask();
      } catch (e) {
        set({ notice: `Could not read the vault list: ${message(e)}` });
      }
    },

    /** Creates a vault and opens it, or with `protect` shows the passkey setup first. */
    async create(name: string, options: { protect?: boolean } = {}): Promise<void> {
      try {
        const created = (await client().request<"createVault">({ type: "createVault", name })).value;
        deps.persist?.();
        set((s) => ({ vaults: [created, ...s.vaults.filter((v) => v.vaultId !== created.vaultId)], notice: null }));
        if (options.protect) set({ phase: { phase: "protecting", vaultId: created.vaultId, name: created.name || name } });
        else await api.open(created.vaultId);
      } catch (e) {
        set({ notice: isCode(e, "capability") ? STORAGE_UNSUPPORTED : `Could not create the vault: ${message(e)}` });
      }
    },

    async open(vaultId: string): Promise<void> {
      if (!keys.has(vaultId)) {
        const lock = readLock(vaultId);
        if (lock.record || lock.problem) {
          // Tabs restored from an earlier unlocked session carry its note titles.
          closeVaultTabs();
          syncMask();
          set({ phase: { phase: "locked", vaultId, name: vaultName(vaultId), ...lock }, notice: null });
          return;
        }
      }
      set({ phase: { phase: "opening", vaultId }, notice: null });
      listenForEpochs();
      let info: VaultInfo;
      try {
        ({ info, sub } = await connect(vaultId));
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
      installVaultDocuments();
      installLinkHost();
      const entries = await tree.setTarget(new CoreTreeSource(client()));
      closeMissingTabs(entries);
      set({ phase: { phase: "open", info }, unlocked: keys.has(vaultId) });
    },

    /** The lock screen or the setup unwrapped the vault key: keep it in memory and open. */
    async unlock(vaultId: string, key: HeldKey): Promise<void> {
      // A second call with the same key (a double submit) must not wipe the live key.
      if (keys.get(vaultId) !== key) forgetKey(vaultId);
      keys.set(vaultId, key);
      syncMask();
      set((s) => ({ lockedIds: s.lockedIds.includes(vaultId) ? s.lockedIds : [...s.lockedIds, vaultId] }));
      try {
        await api.open(vaultId);
      } finally {
        // Not open (another tab has it, it failed): the key is not kept for a later open.
        const p = use.getState().phase;
        if (!(p.phase === "open" && p.info.vaultId === vaultId)) forgetKey(vaultId);
      }
    },

    /** The open vault's key fingerprint, or `null` when no unlocked vault is open (e2e hook). */
    async fingerprint(): Promise<string | null> {
      const p = use.getState().phase;
      const key = p.phase === "open" ? keys.get(p.info.vaultId) : undefined;
      return key ? key.fingerprint() : null;
    },

    /**
     * "Lock vault": closes the vault as "Switch vault" does, clears what the page holds of it
     * (tabs, tree, link host, search, overlays), drops the key and shows the lock screen.
     */
    async lock(): Promise<void> {
      const p = use.getState().phase;
      if (p.phase !== "open" || !keys.has(p.info.vaultId)) return;
      const { vaultId, name } = p.info;
      try {
        await teardown(vaultId);
      } finally {
        // Fails closed: whatever went wrong above, the key is gone and the lock screen shows.
        forgetKey(vaultId);
        set({ phase: { phase: "locked", vaultId, name: name || vaultName(vaultId), ...readLock(vaultId), userLocked: true }, unlocked: false });
      }
    },

    /** Closes the open vault and goes back to the picker. A locked vault is locked again. */
    async close(): Promise<void> {
      const p = use.getState().phase;
      await teardown(p.phase === "open" ? p.info.vaultId : null);
      storage.removeItem(LAST_VAULT_KEY);
      set({ phase: { phase: "picking" }, unlocked: false });
      await api.refresh();
    },

    /** Deletes a vault and its notes from this browser. The picker asks first. */
    async remove(vaultId: string): Promise<void> {
      try {
        await client().request<"deleteVault">({ type: "deleteVault", vaultId });
        if (storage.getItem(LAST_VAULT_KEY) === vaultId) storage.removeItem(LAST_VAULT_KEY);
        deps.lock?.remove(vaultId);
        forgetKey(vaultId);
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

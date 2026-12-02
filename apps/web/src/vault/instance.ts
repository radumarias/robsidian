import { useOverlay } from "../commands/overlay.ts";
import { getCore } from "../core/index.ts";
import { createLockStore } from "../lock/store.ts";
import { search } from "../search/instance.ts";
import { sampleSource, vaultSource } from "../filetree/instance.ts";
import { useShell } from "../state/index.ts";
import { createBrowserStorage } from "../storage/storage.ts";
import { createVaultSession } from "./session.ts";

/** The lock records of P1-18, in `localStorage`, read and written without swallowing errors. */
export const lockStore = createLockStore();

/** The page's vault session, over the page's core worker. */
export const vaultSession = createVaultSession({
  client: getCore,
  storage: createBrowserStorage(),
  tree: vaultSource,
  sample: sampleSource,
  shell: useShell,
  // Asks the browser not to evict the vault's OPFS data under storage pressure. The UI
  // thread asks: it is not available in workers (storage.md).
  persist: () => void globalThis.navigator?.storage?.persist?.().catch(() => false),
  lock: lockStore,
  onLock: () => {
    search.reset();
    useOverlay.getState().close();
  },
});

export const useVaultSession = vaultSession.use;

let started = false;
/** Starts the session once for the page. */
export function startVaultSession(): void {
  if (started) return;
  started = true;
  void vaultSession.start();
}

import { useShell } from "../state/index.ts";
import { MemoryTreeSource } from "./memory.ts";
import { createTreeStore } from "./store.ts";
import { SwitchableTreeSource } from "./switchable.ts";

/** The in-memory sample vault, shown with `?vault=sample` and before any vault is open. */
export const sampleSource = new MemoryTreeSource();

/**
 * The app's vault, as the tree and the quick switcher see it. It forwards to the sample vault
 * until the vault session (`src/vault/`) opens a vault in the core and switches it to a
 * `CoreTreeSource`.
 */
export const vaultSource = new SwitchableTreeSource(sampleSource);
export const fileTree = createTreeStore(vaultSource, useShell);

let stop: (() => void) | null = null;

/** Start following the vault once for the page: tabs follow renames and close on delete even when the panel is hidden. */
export function installFileTree(): void {
  stop ??= fileTree.start();
}

import { useShell } from "../state/index.ts";
import { MemoryTreeSource } from "./memory.ts";
import { createTreeStore } from "./store.ts";

/**
 * The app's vault. It is in memory until the core serves a real one; then this becomes a
 * `CoreTreeSource(getCore())` and nothing else changes.
 */
export const vaultSource = new MemoryTreeSource();
export const fileTree = createTreeStore(vaultSource, useShell);

let stop: (() => void) | null = null;

/** Start following the vault once for the page: tabs follow renames and close on delete even when the panel is hidden. */
export function installFileTree(): void {
  stop ??= fileTree.start();
}

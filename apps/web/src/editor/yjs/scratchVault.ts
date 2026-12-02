// TEMPORARY, for development and the end-to-end tests: with `?scratch-vault` in the URL, the
// sample notes the file tree shows are also created in an in-memory vault in the core, and
// note tabs are bound to their documents there instead of to the in-memory stand-in.
//
// It goes when the vault picker (P1-01c) opens real vaults: that row installs
// `installCoreDocumentSource` with its own path-to-id lookup, and tests open a vault with
// `openVault` (spec `memory`) and `createNote`.
import { getCore } from "../../core/index.ts";
import { SAMPLE_ENTRIES } from "../../filetree/memory.ts";
import { installCoreDocumentSource } from "./coreSource.ts";

export function wantsScratchVault(): boolean {
  return typeof location !== "undefined" && new URLSearchParams(location.search).has("scratch-vault");
}

/** Opens the scratch vault and routes note tabs to it. Sets `data-scratch-vault` on `<html>` when done. */
export async function installScratchVault(): Promise<void> {
  const core = getCore();
  const notes = SAMPLE_ENTRIES.filter((e) => e.type === "file").map((e) => [e.path, ""] as [string, string]);
  try {
    const entries = await core.openScratchVault(notes);
    const ids = new Map(entries.map((e) => [e.path as string, e.id]));
    installCoreDocumentSource(core, (path) => Promise.resolve(ids.get(path) ?? null));
    document.documentElement.dataset.scratchVault = "ready";
  } catch (error) {
    console.error("Could not open the scratch vault", error);
    document.documentElement.dataset.scratchVault = "failed";
  }
}

import { getCore } from "../core/index.ts";
import { vaultSession } from "../vault/instance.ts";
import { downloadBlob, exportFileName, exportVaultZip } from "./vaultExport.ts";

export { exportFileName, exportVaultZip, vaultSources } from "./vaultExport.ts";
export { zipSources, type ZipSource } from "./zip.ts";

let running: Promise<void> | null = null;

/** Zips the open vault and downloads it. One export at a time; resolves when the download starts. */
export function exportOpenVault(): Promise<void> {
  running ??= (async () => {
    const phase = vaultSession.use.getState().phase;
    if (phase.phase !== "open") return;
    const blob = await exportVaultZip(getCore());
    downloadBlob(blob, exportFileName(phase.info.name));
  })()
    .catch((e: unknown) => window.alert(`Could not export the vault: ${e instanceof Error ? e.message : String(e)}`))
    .finally(() => {
      running = null;
    });
  return running;
}

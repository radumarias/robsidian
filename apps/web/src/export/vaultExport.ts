// Export and backup of the open vault as a zip (row P1-15b): every file the core stores, notes,
// attachments and the `.obsidian` folder, at its own path with its own bytes, so the zip unpacks
// into a folder Obsidian opens as a vault. Nothing but the vault's files goes in: the core keeps
// its private state in a store of its own, not among the files (docs/design/storage.md).
import type { CoreClient } from "../core/client.ts";
import { DeflateWorkerError } from "./deflate.ts";
import { startDeflatePool } from "./deflatePool.ts";
import { zipSources, type ZipSource } from "./zip.ts";

/** A name the core uses for a file in flight (a move that breaks a cycle). It is not the user's. */
const TEMP_PREFIX = ".robsidian-move-";

const isTemp = (path: string): boolean => path.split("/").some((segment) => segment.startsWith(TEMP_PREFIX));

/** The vault's entries as zip sources, folders before the files in them. */
export async function vaultSources(client: Pick<CoreClient, "request">): Promise<ZipSource[]> {
  const { entries } = (await client.request<"listFiles">({ type: "listFiles", dir: null, recursive: true })).value;
  const sources: ZipSource[] = [];
  for (const entry of [...entries].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0))) {
    if (isTemp(entry.path)) continue;
    if (entry.kind === "dir") {
      sources.push({ kind: "dir", path: entry.path, modified: entry.modified });
    } else {
      const path = entry.path;
      sources.push({
        kind: "file",
        path,
        modified: entry.modified,
        size: entry.size,
        read: async (offset, len) =>
          (await client.request<"readFileRange">({ type: "readFileRange", path, offset, len })).value,
      });
    }
  }
  return sources;
}

/**
 * The whole vault as a zip. The files are deflated in a pool of Web Workers (P5-09c), started
 * before the vault is listed so that they are ready for the first file. Where there are no
 * workers, or one fails, the export is run again with the page deflating: slower, and the same
 * zip.
 */
export async function exportVaultZip(client: Pick<CoreClient, "request">): Promise<Blob> {
  const pool = startDeflatePool();
  try {
    return await zipSources(await vaultSources(client), pool ? { deflater: pool } : {});
  } catch (e) {
    if (!(e instanceof DeflateWorkerError)) throw e;
    console.warn(`export: ${e.message}; deflating on the page instead`);
  } finally {
    pool?.close();
  }
  return zipSources(await vaultSources(client));
}

/** `My vault` becomes `My vault 2026-12-02.zip`, without characters a file name cannot hold. */
export function exportFileName(vaultName: string, now: Date = new Date()): string {
  const base = [...vaultName].map((c) => (/[\\/:*?"<>|]/.test(c) || c.charCodeAt(0) < 32 ? "_" : c)).join("").trim() || "vault";
  return `${base} ${now.toISOString().slice(0, 10)}.zip`;
}

/** Hands `blob` to the user as a download. */
export function downloadBlob(blob: Blob, name: string): void {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

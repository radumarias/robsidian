// Export and backup of the open vault as a zip (row P1-15b): every file the core stores, notes,
// attachments and the `.obsidian` folder, at its own path with its own bytes, so the zip unpacks
// into a folder Obsidian opens as a vault. Nothing but the vault's files goes in: the core keeps
// its private state in a store of its own, not among the files (docs/design/storage.md).
import { CoreRequestError, type CoreClient } from "../core/client.ts";
import { DeflateWorkerError } from "./deflate.ts";
import { startDeflatePool } from "./deflatePool.ts";
import { RANGE_BYTES, zipSources, type ZipSource } from "./zip.ts";

/** A name the core uses for a file in flight (a move that breaks a cycle). It is not the user's. */
const TEMP_PREFIX = ".robsidian-move-";

const isTemp = (path: string): boolean => path.split("/").some((segment) => segment.startsWith(TEMP_PREFIX));

/** What one `readFiles` serves at most: the core's `READ_FILES_MAX_BYTES` (a sum of `len`s) and `READ_FILES_MAX_COUNT`. */
export const BATCH_MAX_BYTES = 2 * 1024 * 1024;
export const BATCH_MAX_COUNT = 512;

type Waiting = { path: string; offset: number; len: number; resolve: (bytes: Uint8Array) => void; reject: (e: unknown) => void };

/**
 * Reads of small files, sent to the core as `readFiles` (P5-09g): reads asked for in the same
 * turn of the event loop go in one request, up to the core's caps, and the core's answer is cut
 * into one result for each. One request for each of 5,000 notes cost the core's worker most of
 * the export's time. A file that fails fails its own read only; a request the core serves in part
 * has the rest asked for again.
 */
export class FileBatcher {
  private waiting: Waiting[] = [];
  private scheduled = false;
  /** Requests sent, for the tests and the profile. */
  requests = 0;

  constructor(private readonly client: Pick<CoreClient, "request">) {}

  read(path: string, offset: number, len: number): Promise<Uint8Array> {
    return new Promise((resolve, reject) => {
      this.waiting.push({ path, offset, len, resolve, reject });
      if (!this.scheduled) {
        this.scheduled = true;
        queueMicrotask(() => {
          this.scheduled = false;
          this.send();
        });
      }
    });
  }

  /** Sends everything waiting, in requests that each fit the caps; their replies may come in any order. */
  private send(): void {
    while (this.waiting.length > 0) {
      let bytes = 0;
      let n = 0;
      while (n < this.waiting.length && n < BATCH_MAX_COUNT && bytes + this.waiting[n]!.len <= BATCH_MAX_BYTES) bytes += this.waiting[n++]!.len;
      // A read over the cap would never fit: it goes alone and the core fails it.
      const group = this.waiting.splice(0, Math.max(1, n));
      void this.ask(group);
    }
  }

  private async ask(group: Waiting[]): Promise<void> {
    this.requests++;
    try {
      const { value } = await this.client.request<"readFiles">({
        type: "readFiles",
        reads: group.map(({ path, offset, len }) => ({ path, offset, len })),
      });
      let at = 0;
      for (const [i, result] of value.results.entries()) {
        const w = group[i]!;
        if (result.error) {
          w.reject(new CoreRequestError(result.error));
        } else {
          // A view of the reply's buffer: nothing is copied here.
          w.resolve(value.bytes.subarray(at, at + result.len));
          at += result.len;
        }
      }
      // The core served what fit; the rest is asked for again.
      const rest = group.slice(value.results.length);
      if (rest.length > 0 && value.results.length === 0) {
        for (const w of rest) w.reject(new Error("readFiles served nothing"));
      } else if (rest.length > 0) {
        this.waiting.unshift(...rest);
        this.send();
      }
    } catch (e) {
      for (const w of group) w.reject(e);
    }
  }
}

/** The vault's entries as zip sources, folders before the files in them. */
export async function vaultSources(client: Pick<CoreClient, "request">): Promise<ZipSource[]> {
  const batcher = new FileBatcher(client);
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
        // Reads under a range's size, the small files', go in batches; a range of a big file by itself.
        read: async (offset, len) =>
          len < RANGE_BYTES
            ? batcher.read(path, offset, len)
            : (await client.request<"readFileRange">({ type: "readFileRange", path, offset, len })).value,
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

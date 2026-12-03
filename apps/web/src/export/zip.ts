// A zip of a vault, built as a stream: each file is read in ranges and fed to the zip writer, so
// the vault is never held whole in memory (the zip's parts are, as Blobs the browser may spill to
// disk). Plain `.zip` (deflate or stored, no encryption, no zip64 needed below 4 GB per file), so
// every unzip tool and Obsidian's own folder opener take it.
import { Zip, ZipDeflate, ZipPassThrough } from "fflate";

/** One entry of the zip: a file with its bytes in ranges, or a folder. */
export type ZipSource =
  | { kind: "dir"; path: string; modified: number }
  | { kind: "file"; path: string; modified: number; read: (offset: number, len: number) => Promise<Uint8Array> };

/** The size of one read from the core: 2 MB, so the worker holds at most about that much of a file at a time (P1-15c, storage.md's attachment memory budget). */
export const RANGE_BYTES = 2 * 1024 * 1024;

/** Formats that are compressed already: stored, not deflated again. */
const STORED = /\.(png|jpe?g|gif|webp|avif|heic|mp3|m4a|ogg|opus|flac|aac|mp4|m4v|mov|webm|mkv|zip|gz|7z|rar|pdf)$/i;

/** The zip format keeps DOS times: 1980 to 2099. Anything else is clamped. */
function dosTime(ms: number): number {
  const lo = Date.UTC(1980, 0, 2);
  const hi = Date.UTC(2099, 11, 30);
  return Number.isFinite(ms) ? Math.min(hi, Math.max(lo, ms)) : lo;
}

/**
 * Zips `sources` in order and resolves with the finished zip. Folders are entries of their own
 * (a trailing `/`), so an empty folder survives. File bytes are stored exactly as the core
 * holds them: no newline, encoding or case change.
 */
export async function zipSources(sources: Iterable<ZipSource>, options: { rangeBytes?: number } = {}): Promise<Blob> {
  const range = options.rangeBytes ?? RANGE_BYTES;
  const parts: BlobPart[] = [];
  let failure: Error | null = null;
  const zip = new Zip((err, chunk) => {
    if (err) failure = err;
    else parts.push(chunk as BlobPart);
  });
  for (const source of sources) {
    if (source.kind === "dir") {
      const entry = new ZipPassThrough(`${source.path}/`);
      entry.mtime = dosTime(source.modified);
      zip.add(entry);
      entry.push(new Uint8Array(0), true);
      continue;
    }
    const entry = STORED.test(source.path) ? new ZipPassThrough(source.path) : new ZipDeflate(source.path, { level: 6 });
    entry.mtime = dosTime(source.modified);
    zip.add(entry);
    let offset = 0;
    for (;;) {
      const bytes = await source.read(offset, range);
      offset += bytes.length;
      // A short read is the end of the file; an empty one past it. Either way, finish.
      const last = bytes.length < range;
      entry.push(bytes, last);
      if (last) break;
    }
    if (failure) throw failure;
  }
  zip.end();
  if (failure) throw failure;
  return new Blob(parts, { type: "application/zip" });
}

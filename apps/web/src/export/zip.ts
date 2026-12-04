// A zip of a vault, built as a stream: each file is read in ranges and fed to the zip writer, so
// the vault is never held whole in memory (the zip's parts are, as Blobs the browser may spill to
// disk). Plain `.zip` (deflate or stored, no encryption, no zip64 needed below 4 GB per file), so
// every unzip tool and Obsidian's own folder opener take it.
import { Zip, ZipDeflate, ZipPassThrough, type DeflateOptions } from "fflate";

/**
 * One entry of the zip: a file with its bytes in ranges, or a folder. `size`, when known, is the
 * file's size as listed: a file listed smaller than a range may be read ahead of its turn.
 */
export type ZipSource =
  | { kind: "dir"; path: string; modified: number }
  | { kind: "file"; path: string; modified: number; size?: number; read: (offset: number, len: number) => Promise<Uint8Array> };

/** The size of one read from the core: 2 MB, so the worker holds at most about that much of a file at a time (P1-15c, storage.md's attachment memory budget). */
export const RANGE_BYTES = 2 * 1024 * 1024;

/**
 * Small files whose read is sent before their turn (P5-09b): one request per file, each awaited
 * before the next, left both the worker and the page idle for most of an export of small notes.
 * The reads ahead stop at a file that needs more than one range, and hold at most one range's
 * bytes in all, so the worker and the page hold no more than they did.
 */
const AHEAD_FILES = 64;

/** Formats that are compressed already: stored, not deflated again. */
const STORED = /\.(png|jpe?g|gif|webp|avif|heic|mp3|m4a|ogg|opus|flac|aac|mp4|m4v|mov|webm|mkv|zip|gz|7z|rar|pdf)$/i;

/**
 * fflate's memory level for a file of `size` bytes: the one its one-shot `deflateSync` picks
 * for that size. A streamed `ZipDeflate` sizes its hash table from its 96 KB input buffer
 * instead (2^18 entries, 512 KB zeroed per file), which made deflate three times slower on a
 * vault of small notes (P5-09b); the output is the same. Unknown size: fflate's own choice.
 */
export function memLevel(size: number | undefined): DeflateOptions["mem"] {
  if (size === undefined) return undefined;
  const bits = Math.ceil(Math.max(8, Math.min(13, Math.log(Math.max(1, size)))) * 1.5);
  return Math.max(0, Math.min(12, bits - 12)) as DeflateOptions["mem"];
}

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
  const all = [...sources];
  // Reads sent ahead, by index in `all`: the first (and, by its listed size, only) range.
  const ahead = new Map<number, Promise<Uint8Array>>();
  let aheadBytes = 0;
  let next = 0;
  const small = (s: ZipSource): s is Extract<ZipSource, { kind: "file" }> & { size: number } => s.kind === "file" && s.size !== undefined && s.size < range;
  /** Sends the reads of the small files after `from`, within the window. */
  const readAhead = (from: number) => {
    next = Math.max(next, from);
    while (next < all.length && next < from + AHEAD_FILES) {
      const s = all[next]!;
      if (s.kind === "dir") {
        next++;
        continue;
      }
      if (!small(s) || aheadBytes + s.size > range) break;
      const read = s.read(0, range);
      // Awaited in its turn; a failure seen before then is not an unhandled rejection.
      read.catch(() => {});
      ahead.set(next, read);
      aheadBytes += s.size;
      next++;
    }
  };
  for (const [i, source] of all.entries()) {
    readAhead(i);
    if (source.kind === "dir") {
      const entry = new ZipPassThrough(`${source.path}/`);
      entry.mtime = dosTime(source.modified);
      zip.add(entry);
      entry.push(new Uint8Array(0), true);
      continue;
    }
    const entry = STORED.test(source.path) ? new ZipPassThrough(source.path) : new ZipDeflate(source.path, { level: 6, mem: memLevel(source.size) });
    entry.mtime = dosTime(source.modified);
    zip.add(entry);
    let offset = 0;
    let first = ahead.get(i);
    if (first) {
      ahead.delete(i);
      aheadBytes -= source.size ?? 0;
    }
    for (;;) {
      const bytes = await (first ?? source.read(offset, range));
      first = undefined;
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

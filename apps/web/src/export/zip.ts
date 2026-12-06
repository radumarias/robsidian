// A zip of a vault, built as a stream: each file is read in ranges and fed to the zip writer, so
// the vault is never held whole in memory (the zip's parts are, as Blobs the browser may spill to
// disk). Plain `.zip` (deflate or stored, no encryption, no zip64 needed below 4 GB per file), so
// every unzip tool and Obsidian's own folder opener take it. The bytes are compressed by a
// `Deflater`: a pool of Web Workers on the page (P5-09c), or the page itself where there are none.
import { Zip, ZipPassThrough, type DeflateOptions, type ZipInputFile } from "fflate";
import { inlineDeflater, type Deflater } from "./deflate.ts";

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
 * bytes in all, so the worker and the page hold no more than they did. They are sent in waves
 * (P5-09g): when half the files sent ahead have been used, as many again go at once, because
 * the reads sent in one turn become one `readFiles` request to the core (`FileBatcher`); sent
 * one at a time as each file is used, they would be a request each again.
 */
const AHEAD_FILES = 1024;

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

/** A file's entry in the zip: its compressed bytes arrive from the `Deflater`, with the CRC and size of the file's own bytes at the last one. */
function fileEntry(path: string, stored: boolean, modified: number): ZipInputFile {
  // `flag` is bits 1 and 2 of the general purpose flag: 0 for level 6 (fflate's `dbf`).
  return { filename: path, crc: 0, size: 0, compression: stored ? 0 : 8, flag: 0, mtime: dosTime(modified) };
}

/**
 * Zips `sources` in order and resolves with the finished zip. Folders are entries of their own
 * (a trailing `/`), so an empty folder survives. File bytes are stored exactly as the core
 * holds them: no newline, encoding or case change.
 *
 * The page reads ranges and hands them to `deflater` without waiting for them to be compressed,
 * so reading, deflating and the page's own work overlap. A file's entry is added when its first
 * range is ready, so the entries are in `sources` order whichever file a worker finishes first.
 * Rejects with the `deflater`'s error if it fails; the caller may then run again with another.
 */
export async function zipSources(sources: Iterable<ZipSource>, options: { rangeBytes?: number; deflater?: Deflater } = {}): Promise<Blob> {
  const range = options.rangeBytes ?? RANGE_BYTES;
  const deflater = options.deflater ?? inlineDeflater;
  const parts: BlobPart[] = [];
  let failure: Error | null = null;
  /** Called when a stream ends or fails, for the wait at the end. */
  let settled: (() => void) | null = null;
  let live = 0;
  const fail = (e: Error) => {
    failure ??= e;
    settled?.();
  };
  const zip = new Zip((err, chunk) => {
    if (err) fail(err);
    else parts.push(chunk as BlobPart);
  });
  const all = [...sources];
  // Reads sent ahead, by index in `all`: the first (and, by its listed size, only) range, asked
  // for a byte longer than the listed size, so that a file that has grown is seen to have.
  const ahead = new Map<number, { read: Promise<Uint8Array>; asked: number }>();
  let aheadBytes = 0;
  let next = 0;
  const small = (s: ZipSource): s is Extract<ZipSource, { kind: "file" }> & { size: number } => s.kind === "file" && s.size !== undefined && s.size < range;
  /** Sends the reads of the small files after `from`, within the window. */
  const readAhead = (from: number) => {
    next = Math.max(next, from);
    // Wait until half the files sent ahead have been used, then send as many again at once, so
    // that the core can serve them in a batch (P5-09g): refilled one at a time they are a request
    // each.
    if (ahead.size > AHEAD_FILES / 2) return;
    while (next < all.length && next < from + AHEAD_FILES) {
      const s = all[next]!;
      if (s.kind === "dir") {
        next++;
        continue;
      }
      if (!small(s) || aheadBytes + s.size > range) break;
      const asked = Math.min(range, s.size + 1);
      const read = s.read(0, asked);
      // Awaited in its turn; a failure seen before then is not an unhandled rejection.
      read.catch(() => {});
      ahead.set(next, { read, asked });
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
    const stored = STORED.test(source.path);
    const entry = fileEntry(source.path, stored, source.modified);
    zip.add(entry);
    live++;
    const stream = deflater.open(stored, memLevel(source.size), {
      chunk: (bytes, final, crc, size) => {
        if (final) {
          entry.crc = crc;
          entry.size = size;
          live--;
        }
        entry.ondata!(null, bytes as Uint8Array<ArrayBuffer>, final);
        if (final) settled?.();
      },
      fail,
    });
    let offset = 0;
    let first = ahead.get(i);
    if (first) {
      ahead.delete(i);
      aheadBytes -= source.size ?? 0;
    }
    for (;;) {
      const asked = first?.asked ?? range;
      const bytes = await (first?.read ?? source.read(offset, range));
      first = undefined;
      offset += bytes.length;
      // A short read is the end of the file; an empty one past it. Either way, finish.
      const last = bytes.length < asked;
      // At most the deflater's bound is in its hands: wait here, and the next read waits too.
      await deflater.room(bytes.length);
      if (failure) throw failure;
      stream.push(bytes, last);
      readAhead(i);
      if (last) break;
    }
    if (failure) throw failure;
  }
  // Every stream has handed over its last chunk once `live` is back to none.
  deflater.flush();
  while (live > 0 && !failure) await new Promise<void>((resolve) => (settled = resolve));
  if (failure) throw failure;
  zip.end();
  if (failure) throw failure;
  return new Blob(parts, { type: "application/zip" });
}

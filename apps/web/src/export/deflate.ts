// The compressor of one zip entry, and the worker protocol that runs it off the page's main
// thread (row P5-09c). `openCodec` is the one place a file's bytes become a deflate (or stored)
// stream with a CRC: the worker runs it, and so does the fallback on the page when no worker can
// be had. The zip writer (`zip.ts`) sees only `Deflater`.
import { deflateSync, ZipDeflate, ZipPassThrough, type DeflateOptions } from "fflate";

/** Compressed output of a file, in order: `crc` and `size` (of the file's own bytes) are set on the final chunk. */
export type ChunkSink = (chunk: Uint8Array, final: boolean, crc: number, size: number) => void;

/** One file's compressor: `push` its bytes in order; the last push has `final` set. */
export interface FileCodec {
  push(bytes: Uint8Array, final: boolean): void;
}

/** A level 6 deflate stream, or, for formats that are compressed already, a stored one. */
export function openCodec(stored: boolean, mem: DeflateOptions["mem"], sink: ChunkSink): FileCodec {
  const z = stored ? new ZipPassThrough("") : new ZipDeflate("", { level: 6, mem });
  z.ondata = (err, chunk, final) => {
    if (err) throw err;
    sink(chunk, final, z.crc, z.size);
  };
  return z;
}

/**
 * Deflates a whole file (which most of a vault is) in one call, to the raw deflate stream
 * `openCodec` would make at level 6. The browser's own `CompressionStream` does it in zlib, twice
 * as fast as fflate on a vault of notes (P5-09c); where it has no `deflate-raw` the work is
 * fflate's, without a stream's 96 KB buffer for each of thousands of notes.
 */
export type WholeDeflate = (bytes: Uint8Array, mem: DeflateOptions["mem"]) => Promise<Uint8Array>;

/** `CompressionStream("deflate-raw")` of one buffer. */
export async function nativeDeflate(bytes: Uint8Array): Promise<Uint8Array> {
  const stream = new CompressionStream("deflate-raw");
  const writer = stream.writable.getWriter();
  // A failure shows on the readable side, which is awaited below.
  writer.write(bytes as Uint8Array<ArrayBuffer>).catch(() => {});
  writer.close().catch(() => {});
  const reader = stream.readable.getReader();
  const parts: Uint8Array[] = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    parts.push(value);
    size += value.length;
  }
  if (parts.length === 1) return parts[0]!;
  const out = new Uint8Array(size);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

/** The compressor for whole files here: the browser's, or fflate's one-shot. */
export function wholeDeflate(): WholeDeflate {
  let native = false;
  try {
    new CompressionStream("deflate-raw");
    native = true;
  } catch {
    // No such stream in this browser.
  }
  return native ? (bytes) => nativeDeflate(bytes) : (bytes, mem) => Promise.resolve(deflateSync(bytes, { level: 6, mem }));
}

/** The CRC of `bytes`: a pass-through stream's. */
function crcOf(bytes: Uint8Array): number {
  const crc = new ZipPassThrough("");
  crc.ondata = () => {};
  crc.push(bytes, true);
  return crc.crc;
}

/** What a file's stream reports to the zip writer. `fail` is called at most once, and no chunk follows it. */
export interface StreamHandlers {
  chunk: ChunkSink;
  fail: (error: Error) => void;
}

/** Where the zip writer sends the bytes to be compressed. */
export interface Deflater {
  /** Starts the stream of one file. */
  open(stored: boolean, mem: DeflateOptions["mem"], handlers: StreamHandlers): DeflateStream;
  /** Resolves when `bytes` more can be pushed without passing the in-flight bound; rejects if the deflater has failed. */
  room(bytes: number): Promise<void>;
  /** Sends what has been held back to be sent with more (small files are batched); the last call before waiting for the end. */
  flush(): void;
  /** Ends the workers. Safe to call twice. */
  close(): void;
}

export interface DeflateStream {
  push(bytes: Uint8Array, final: boolean): void;
}

/** A compressor that runs on the calling thread: the fallback, and what tests use. */
export const inlineDeflater: Deflater = {
  open(stored, mem, handlers) {
    return openCodec(stored, mem, handlers.chunk);
  },
  room: () => Promise.resolve(),
  flush() {},
  close() {},
};

/** The deflate workers could not be started, or stopped working. The export is run again on the page. */
export class DeflateWorkerError extends Error {
  override name = "DeflateWorkerError";
}

// ---- The worker protocol ------------------------------------------------------------------
//
// One message carries the next bytes of one file, or of many small ones (a message to and from a
// worker costs more than deflating a 3 KB note). `data` holds the items' bytes one after
// another, `len` each one's share.

/** The next bytes of file `id`. `stored` and `mem` are read on the file's first item. */
export interface DeflateItem {
  id: number;
  final: boolean;
  stored: boolean;
  mem: DeflateOptions["mem"];
  len: number;
}

/** Page to worker. */
export interface DeflateRequest {
  items: DeflateItem[];
  data: ArrayBuffer;
}

/** What came of one item: the lengths of the compressed chunks it made, in order. `n` is its bytes, which are no longer in flight. */
export type DeflateResult =
  | { id: number; n: number; chunks: number[]; final: boolean; crc: number; size: number }
  | { id: number; n: number; error: string };

/** Worker to page: one result for each item of the request, and the chunks they made one after another in `data`. */
export interface DeflateReply {
  items: DeflateResult[];
  data: ArrayBuffer;
}

/**
 * The worker's side: holds the open streams, runs each request to the end (deflate is
 * synchronous) and replies once. `post` takes the reply, whose buffer is for transfer.
 */
export function deflateHost(
  post: (reply: DeflateReply, transfer: ArrayBuffer[]) => void,
  whole: WholeDeflate = wholeDeflate(),
): (req: DeflateRequest) => Promise<void> {
  interface Open {
    codec: FileCodec;
    out: Uint8Array[];
    crc: number;
    size: number;
  }
  const streams = new Map<number, Open>();
  const start = (item: DeflateItem): Open => {
    const s = { out: [], crc: 0, size: 0 } as unknown as Open;
    s.codec = openCodec(item.stored, item.mem, (chunk, _final, crc, size) => {
      s.out.push(chunk);
      s.crc = crc;
      s.size = size;
    });
    streams.set(item.id, s);
    return s;
  };
  const run = async (req: DeflateRequest): Promise<void> => {
    const results: DeflateResult[] = [];
    const made: Uint8Array[] = [];
    let offset = 0;
    for (const item of req.items) {
      const bytes = new Uint8Array(req.data, offset, item.len);
      offset += item.len;
      try {
        if (item.final && !item.stored && !streams.has(item.id)) {
          const chunk = await whole(bytes, item.mem);
          results.push({ id: item.id, n: item.len, chunks: [chunk.length], final: true, crc: crcOf(bytes), size: item.len });
          made.push(chunk);
          continue;
        }
        const s = streams.get(item.id) ?? start(item);
        s.codec.push(bytes, item.final);
        results.push({ id: item.id, n: item.len, chunks: s.out.map((c) => c.length), final: item.final, crc: s.crc, size: s.size });
        made.push(...s.out);
        s.out = [];
        if (item.final) streams.delete(item.id);
      } catch (e) {
        streams.delete(item.id);
        results.push({ id: item.id, n: item.len, error: e instanceof Error ? e.message : String(e) });
      }
    }
    const data = new Uint8Array(made.reduce((n, c) => n + c.length, 0));
    let at = 0;
    for (const c of made) {
      data.set(c, at);
      at += c.length;
    }
    post({ items: results, data: data.buffer }, [data.buffer]);
  };
  // One request at a time, in the order they came: a file's chunks must reach its stream in order.
  let queue: Promise<void> = Promise.resolve();
  return (req) => (queue = queue.then(() => run(req)));
}

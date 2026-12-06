// A small pool of Web Workers that deflate for the export (row P5-09c). Deflate was most of the
// export's time and all of it ran on the page (P5-09b); here each file's bytes go to one worker,
// which keeps the file's stream, so a file in several ranges is still one deflate stream.
// Small files, which are nearly all of a vault's, are sent a batch at a time.
import type { DeflateOptions } from "fflate";
import {
  DeflateWorkerError,
  type DeflateItem,
  type DeflateReply,
  type DeflateRequest,
  type DeflateStream,
  type Deflater,
  type StreamHandlers,
} from "./deflate.ts";

/** What the pool needs of a `Worker`. */
export interface WorkerLike {
  postMessage(message: DeflateRequest, transfer: Transferable[]): void;
  terminate(): void;
  onmessage: ((event: { data: DeflateReply }) => void) | null;
  onerror: ((event: unknown) => void) | null;
  onmessageerror: ((event: unknown) => void) | null;
}

/**
 * The most file bytes the pool holds at once, sent to a worker and not yet compressed: 8 MB, so
 * four workers each have a 2 MB range to work on (storage.md, "Export memory"). The page holds
 * nothing else of a file but the one range it is reading and the reads sent ahead of small files.
 */
export const INFLIGHT_BYTES = 8 * 1024 * 1024;

/** A file whole in one push, up to this many bytes, goes in a batch with others. */
const BATCH_FILE_BYTES = 64 * 1024;
/** A batch is sent at this many bytes or files, or after `BATCH_WAIT_MS`. */
const BATCH_BYTES = 128 * 1024;
const BATCH_FILES = 32;
const BATCH_WAIT_MS = 3;

/** A worker that answers nothing for this long is taken to have died. One request is at most a range, a fraction of a second of work. */
const STALL_MS = 30_000;

/**
 * How many workers: one core is left for the core's worker, up to four. With one request for
 * each file the core's worker was the export's longest path and three deflaters made it 5 to
 * 10 percent slower than two (P5-09c); reading in batches and without re-preparing a statement
 * for each file (P5-09g) takes its busy time from 160-230 to 90-100 ms, and three on a 4-core
 * container are as fast or faster (performance.md, "Batched reads").
 */
export function poolSize(cores: number | undefined): number {
  return Math.max(1, Math.min(4, (cores ?? 2) - 1));
}

interface Stream {
  handlers: StreamHandlers;
  stored: boolean;
  mem: DeflateOptions["mem"];
  /** The worker holding the stream, once something of it is sent. */
  worker: number | null;
  done: boolean;
}

export class WorkerDeflater implements Deflater {
  private readonly workers: WorkerLike[] = [];
  /** Bytes sent to each worker and not yet answered. */
  private readonly load: number[] = [];
  private readonly streams = new Map<number, Stream>();
  private batch: { items: DeflateItem[]; bytes: Uint8Array[]; size: number } = { items: [], bytes: [], size: 0 };
  private batchTimer: ReturnType<typeof setTimeout> | undefined;
  private waiting: { bytes: number; resolve: () => void; reject: (e: Error) => void }[] = [];
  private inflight = 0;
  private requests = 0;
  private nextId = 0;
  private error: DeflateWorkerError | null = null;
  private watchdog: ReturnType<typeof setTimeout> | undefined;
  private closed = false;

  /** Starts `count` workers with `spawn`. Throws a `DeflateWorkerError` if one cannot be started. */
  constructor(
    spawn: () => WorkerLike,
    count: number,
    private readonly limit = INFLIGHT_BYTES,
    private readonly stallMs = STALL_MS,
  ) {
    try {
      for (let i = 0; i < count; i++) {
        const w = spawn();
        const index = i;
        w.onmessage = (e) => this.reply(index, e.data);
        w.onerror = (e) => this.fail(`a deflate worker failed${errorText(e)}`);
        w.onmessageerror = () => this.fail("a deflate worker sent a message that could not be read");
        this.workers.push(w);
        this.load.push(0);
      }
    } catch (e) {
      this.close();
      throw new DeflateWorkerError(`could not start the deflate workers: ${e instanceof Error ? e.message : String(e)}`);
    }
  }

  open(stored: boolean, mem: DeflateOptions["mem"], handlers: StreamHandlers): DeflateStream {
    if (this.error) throw this.error;
    const id = this.nextId++;
    const stream: Stream = { handlers, stored, mem, worker: null, done: false };
    this.streams.set(id, stream);
    return {
      push: (bytes, final) => {
        if (this.error) throw this.error;
        const item: DeflateItem = { id, final, stored, mem, len: bytes.length };
        this.inflight += bytes.length;
        if (final && stream.worker === null && bytes.length <= BATCH_FILE_BYTES) {
          this.add(item, bytes);
          return;
        }
        // Only a buffer the bytes fill can be handed over; a view of a bigger one is copied.
        const own = bytes.byteOffset === 0 && bytes.byteLength === bytes.buffer.byteLength ? bytes : bytes.slice();
        stream.worker ??= this.lightest();
        this.send(stream.worker, [item], own.buffer as ArrayBuffer);
      },
    };
  }

  room(bytes: number): Promise<void> {
    if (this.error) return Promise.reject(this.error);
    if (this.inflight === 0 || this.inflight + bytes <= this.limit) return Promise.resolve();
    // What is held back for a batch is in flight too, and nothing frees it but being sent.
    this.flush();
    return new Promise((resolve, reject) => this.waiting.push({ bytes, resolve, reject }));
  }

  flush(): void {
    clearTimeout(this.batchTimer);
    const { items, bytes, size } = this.batch;
    if (!items.length || this.error || this.closed) return;
    this.batch = { items: [], bytes: [], size: 0 };
    const data = new Uint8Array(size);
    let at = 0;
    for (const b of bytes) {
      data.set(b, at);
      at += b.length;
    }
    this.send(this.lightest(), items, data.buffer);
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    clearTimeout(this.watchdog);
    clearTimeout(this.batchTimer);
    for (const w of this.workers) {
      w.onmessage = w.onerror = w.onmessageerror = null;
      w.terminate();
    }
    this.workers.length = 0;
    this.waiting = [];
    this.batch = { items: [], bytes: [], size: 0 };
  }

  /** Holds a small whole file back for a batch. */
  private add(item: DeflateItem, bytes: Uint8Array): void {
    const b = this.batch;
    b.items.push(item);
    b.bytes.push(bytes);
    b.size += bytes.length;
    if (b.size >= BATCH_BYTES || b.items.length >= BATCH_FILES) this.flush();
    else if (b.items.length === 1) {
      this.batchTimer = setTimeout(() => {
        try {
          this.flush();
        } catch {
          // The failure is reported to the streams already.
        }
      }, BATCH_WAIT_MS);
    }
  }

  /** The worker with the least waiting for it: a file stays on the worker it starts on. */
  private lightest(): number {
    let worker = 0;
    for (let i = 1; i < this.workers.length; i++) if (this.load[i]! < this.load[worker]!) worker = i;
    return worker;
  }

  private send(worker: number, items: DeflateItem[], data: ArrayBuffer): void {
    const n = items.reduce((sum, i) => sum + i.len, 0);
    this.load[worker]! += n;
    this.requests++;
    this.arm();
    try {
      this.workers[worker]!.postMessage({ items, data }, [data]);
    } catch (e) {
      this.fail(`a deflate worker could not be sent bytes: ${e instanceof Error ? e.message : String(e)}`);
      throw this.error!;
    }
  }

  private reply(worker: number, r: DeflateReply): void {
    if (this.closed) return;
    this.requests--;
    this.arm();
    let at = 0;
    try {
      for (const item of r.items) {
        this.inflight -= item.n;
        this.load[worker]! -= item.n;
        const s = this.streams.get(item.id);
        if (!s || s.done) continue;
        if ("error" in item) {
          this.fail(`a deflate worker could not compress a file: ${item.error}`);
          return;
        }
        for (const [i, len] of item.chunks.entries()) {
          s.handlers.chunk(new Uint8Array(r.data, at, len), item.final && i === item.chunks.length - 1, item.crc, item.size);
          at += len;
        }
        // A last request that made no chunk still ends the stream.
        if (item.final && item.chunks.length === 0) s.handlers.chunk(new Uint8Array(0), true, item.crc, item.size);
        if (item.final) {
          s.done = true;
          this.streams.delete(item.id);
        }
      }
    } catch (e) {
      this.fail(`the zip writer refused a chunk: ${e instanceof Error ? e.message : String(e)}`);
      return;
    }
    this.wake();
  }

  /** Lets the waiters that now fit go on, in their order. */
  private wake(): void {
    while (this.waiting.length) {
      const w = this.waiting[0]!;
      if (this.inflight !== 0 && this.inflight + w.bytes > this.limit) break;
      this.waiting.shift();
      w.resolve();
    }
  }

  /** Runs while requests are unanswered: no reply for `stallMs` fails the pool. */
  private arm(): void {
    clearTimeout(this.watchdog);
    if (this.requests > 0 && !this.closed) this.watchdog = setTimeout(() => this.fail("a deflate worker stopped answering"), this.stallMs);
  }

  private fail(message: string): void {
    if (this.error || this.closed) return;
    const error = new DeflateWorkerError(message);
    this.error = error;
    clearTimeout(this.watchdog);
    clearTimeout(this.batchTimer);
    for (const s of this.streams.values()) if (!s.done) s.handlers.fail(error);
    this.streams.clear();
    for (const w of this.waiting) w.reject(error);
    this.waiting = [];
  }
}

function errorText(e: unknown): string {
  const message = (e as { message?: unknown } | null)?.message;
  return typeof message === "string" && message ? `: ${message}` : "";
}

/** The pool for this page, or `null` where there are no Web Workers to be had. */
export function startDeflatePool(): WorkerDeflater | null {
  if (typeof Worker === "undefined") return null;
  try {
    return new WorkerDeflater(
      () => new Worker(new URL("./deflate.worker.ts", import.meta.url), { type: "module", name: "robsidian-deflate" }) as unknown as WorkerLike,
      poolSize(typeof navigator === "undefined" ? undefined : navigator.hardwareConcurrency),
    );
  } catch {
    return null;
  }
}

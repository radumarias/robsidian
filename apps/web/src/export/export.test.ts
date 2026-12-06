import { describe, expect, it, vi } from "vitest";
import { CompressionStream as NodeCompressionStream } from "node:stream/web";
import { inflateSync, unzipSync } from "fflate";
import { DeflateWorkerError, deflateHost, nativeDeflate, openCodec, wholeDeflate, type DeflateReply, type DeflateRequest, type WholeDeflate } from "./deflate.ts";
import { WorkerDeflater, poolSize, startDeflatePool, type WorkerLike } from "./deflatePool.ts";
import { exportFileName, exportVaultZip, vaultSources } from "./vaultExport.ts";
import { memLevel, zipSources, type ZipSource } from "./zip.ts";

const bytesOf = (blob: Blob) => blob.arrayBuffer().then((b) => new Uint8Array(b));
// jsdom and node have different Uint8Array classes: compare as plain arrays.
const enc = (s: string) => Uint8Array.from(unescape(encodeURIComponent(s)), (c) => c.charCodeAt(0));
const arr = (b: Uint8Array | undefined) => Array.from(b ?? []);

/** A fake core holding `files`, serving `listFiles` and `readFileRange` as the real one does. */
function fakeCore(files: Record<string, Uint8Array | null>) {
  const reads: number[] = [];
  return {
    reads,
    request: (req: { type: string; [k: string]: unknown }) => {
      if (req.type === "listFiles") {
        const entries = Object.entries(files).map(([path, data]) => ({ path, kind: data ? "file" : "dir", size: data?.length ?? 0, modified: 1_700_000_000_000 }));
        return Promise.resolve({ type: "fileList", value: { entries } });
      }
      const data = files[req.path as string];
      const offset = req.offset as number;
      const len = req.len as number;
      reads.push(len);
      return Promise.resolve({ type: "bytes", value: (data ?? new Uint8Array()).slice(offset, offset + len) });
    },
  } as never;
}

describe("zip export", () => {
  it("keeps every file's bytes and the folders, empty ones too", async () => {
    const binary = Uint8Array.from({ length: 300 }, (_, i) => i % 256);
    const files = { ".obsidian": null, ".obsidian/app.json": enc('{"a":1}'), Empty: null, "Notes": null, "Notes/Plan.md": enc("# Plan\r\nünï\r\n"), "pic.png": binary, "zero.md": new Uint8Array() };
    const blob = await zipSources(await vaultSources(fakeCore(files)), { rangeBytes: 64 });
    const out = unzipSync(await bytesOf(blob));
    expect(Object.keys(out).sort()).toEqual([".obsidian/", ".obsidian/app.json", "Empty/", "Notes/", "Notes/Plan.md", "pic.png", "zero.md"]);
    expect(arr(out["Notes/Plan.md"])).toEqual(arr(files["Notes/Plan.md"]));
    expect(arr(out["pic.png"])).toEqual(arr(binary));
    expect(arr(out["zero.md"])).toEqual([]);
  });

  it("reads in ranges and finishes on a short or an empty read", async () => {
    const core = fakeCore({ "a.bin": new Uint8Array(128) });
    const blob = await zipSources(await vaultSources(core), { rangeBytes: 64 });
    expect(unzipSync(await bytesOf(blob))["a.bin"]?.length).toBe(128);
    expect((core as unknown as { reads: number[] }).reads).toEqual([64, 64, 64]);
  });

  it("sends the reads of small files ahead, within one range's bytes, and keeps the order", async () => {
    const sent: string[] = [];
    const waiting: (() => void)[] = [];
    const file = (path: string, size: number): ZipSource => ({
      kind: "file",
      path,
      modified: 0,
      size,
      read: (offset) => {
        sent.push(`${path}@${offset}`);
        return new Promise((resolve) => waiting.push(() => resolve(new Uint8Array(offset === 0 ? size : 0).fill(path.charCodeAt(0)))));
      },
    });
    const sources = [file("a.md", 10), { kind: "dir", path: "d", modified: 0 } as const, file("b.md", 20), file("c.md", 30), file("big.bin", 64), file("e.md", 5)];
    const done = zipSources(sources, { rangeBytes: 64 });
    await Promise.resolve();
    // a, b and c (60 bytes) are asked for at once; the file of a whole range waits for its turn.
    expect(sent).toEqual(["a.md@0", "b.md@0", "c.md@0"]);
    while (!sent.includes("e.md@0") || waiting.length) {
      waiting.shift()?.();
      await new Promise((r) => setTimeout(r, 0));
    }
    const out = unzipSync(await bytesOf(await done));
    expect(Object.keys(out)).toEqual(["a.md", "d/", "b.md", "c.md", "big.bin", "e.md"]);
    expect(out["c.md"]?.length).toBe(30);
    expect(out["big.bin"]?.length).toBe(64);
    expect(sent).toEqual(["a.md@0", "b.md@0", "c.md@0", "big.bin@0", "big.bin@64", "e.md@0"]);
  });

  it("reads on past the listed size of a file that has grown since it was listed", async () => {
    const data = Uint8Array.from({ length: 150 }, (_, i) => i);
    const source: ZipSource = { kind: "file", path: "grown.md", modified: 0, size: 10, read: (offset, len) => Promise.resolve(data.slice(offset, offset + len)) };
    const out = unzipSync(await bytesOf(await zipSources([source], { rangeBytes: 64 })));
    expect(arr(out["grown.md"])).toEqual(arr(data));
  });

  it("sizes deflate's memory by the file, as fflate's one-shot deflate does", () => {
    expect(memLevel(undefined)).toBeUndefined();
    expect(memLevel(0)).toBe(0);
    expect(memLevel(2_600)).toBe(0);
    expect(memLevel(100_000)).toBe(6);
    expect(memLevel(2 ** 30)).toBe(8);
  });

  it("deflates a whole file to a raw deflate stream, with the browser's stream where there is one and with fflate where not", async () => {
    const inputs = [new Uint8Array(), enc("a"), text(3000, "some words"), Uint8Array.from({ length: 5000 }, (_, i) => (i * 7919) % 256)];
    // jsdom has no CompressionStream: fflate.
    const viaFflate = wholeDeflate();
    vi.stubGlobal("CompressionStream", NodeCompressionStream);
    try {
      const viaBrowser = wholeDeflate();
      for (const bytes of inputs) {
        expect(arr(inflateSync(await viaFflate(bytes, memLevel(bytes.length))))).toEqual(arr(bytes));
        expect(arr(inflateSync(await viaBrowser(bytes, memLevel(bytes.length))))).toEqual(arr(bytes));
        expect(arr(inflateSync(await nativeDeflate(bytes)))).toEqual(arr(bytes));
        // The streaming codec's output is a stream to the same bytes.
        let streamed = new Uint8Array();
        openCodec(false, memLevel(bytes.length), (chunk) => (streamed = new Uint8Array([...streamed, ...chunk]))).push(bytes, true);
        expect(arr(inflateSync(streamed))).toEqual(arr(bytes));
      }
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("leaves out a file the core is moving", async () => {
    const files = { ".robsidian-move-1": enc("x"), "a.md": enc("a") };
    const out = unzipSync(await bytesOf(await zipSources(await vaultSources(fakeCore(files)))));
    expect(Object.keys(out)).toEqual(["a.md"]);
  });

  it("names the download after the vault and the day", () => {
    expect(exportFileName("My vault", new Date("2026-12-02T10:00:00Z"))).toBe("My vault 2026-12-02.zip");
    expect(exportFileName("a/b:c", new Date("2026-12-02T10:00:00Z"))).toBe("a_b_c 2026-12-02.zip");
    expect(exportFileName("  ", new Date("2026-12-02T10:00:00Z"))).toBe("vault 2026-12-02.zip");
  });
});

/** A worker that runs the deflate host on this thread, answering a tick after each request. `failOn` makes request number N fail. */
class FakeWorker implements WorkerLike {
  onmessage: WorkerLike["onmessage"] = null;
  onerror: WorkerLike["onerror"] = null;
  onmessageerror: WorkerLike["onmessageerror"] = null;
  terminated = false;
  requests = 0;
  private readonly host: (req: DeflateRequest) => Promise<void>;
  private readonly post = (reply: DeflateReply) =>
    setTimeout(() => {
      this.shared.inflight -= reply.items.reduce((n, i) => n + i.n, 0);
      this.onmessage?.({ data: reply });
    }, 0);
  constructor(
    private readonly shared: { sent: number; inflight: number; peak: number; failOn?: number; silent?: boolean },
    whole?: WholeDeflate,
  ) {
    this.host = deflateHost(this.post, whole);
  }
  postMessage(message: DeflateRequest) {
    const s = this.shared;
    if (++s.sent === s.failOn) {
      setTimeout(() => this.onerror?.({ message: "boom" }), 0);
      return;
    }
    if (s.silent) return;
    s.inflight += message.data.byteLength;
    s.peak = Math.max(s.peak, s.inflight);
    this.requests++;
    void this.host(message);
  }
  terminate() {
    this.terminated = true;
  }
}

const sharedState = (extra: { failOn?: number; silent?: boolean } = {}) => ({ sent: 0, inflight: 0, peak: 0, ...extra });
const text = (n: number, tag: string) => enc(`${tag} `.repeat(n));

describe("zip export in deflate workers", () => {
  const files = (): Record<string, Uint8Array | null> => {
    const out: Record<string, Uint8Array | null> = { Notes: null, Empty: null };
    for (let i = 0; i < 40; i++) out[`Notes/n${String(i).padStart(2, "0")}.md`] = text(30 + i * 7, `note${i}`);
    out["Notes/big.md"] = text(900, "big line");
    out["pic.png"] = Uint8Array.from({ length: 700 }, (_, i) => (i * 31) % 251);
    out["zero.md"] = new Uint8Array();
    return out;
  };
  const check = (zip: Uint8Array, original: Record<string, Uint8Array | null>) => {
    const out = unzipSync(zip);
    const expected = Object.keys(original).map((p) => (original[p] ? p : `${p}/`));
    expect(Object.keys(out).sort()).toEqual(expected.sort());
    for (const [p, data] of Object.entries(original)) if (data) expect(arr(out[p])).toEqual(arr(data));
    return Object.keys(out);
  };

  it("makes the same zip as the page does, entries in the vault's order, files in several ranges included", async () => {
    const original = files();
    const sources = await vaultSources(fakeCore(original));
    const inline = Object.keys(unzipSync(await bytesOf(await zipSources(sources, { rangeBytes: 256 }))));
    const shared = sharedState();
    const pool = new WorkerDeflater(() => new FakeWorker(shared), 3);
    const blob = await zipSources(await vaultSources(fakeCore(original)), { rangeBytes: 256, deflater: pool });
    pool.close();
    expect(check(await bytesOf(blob), original)).toEqual(inline);
    expect(shared.sent).toBeGreaterThan(40);
  });

  it("makes the same zip with the browser's own compression stream in the workers", async () => {
    const original = files();
    vi.stubGlobal("CompressionStream", NodeCompressionStream);
    try {
      const native = wholeDeflate();
      const pool = new WorkerDeflater(() => new FakeWorker(sharedState(), native), 3);
      const blob = await zipSources(await vaultSources(fakeCore(original)), { rangeBytes: 256, deflater: pool });
      pool.close();
      check(await bytesOf(blob), original);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("keeps more than the bound out of the workers' hands, and still finishes", async () => {
    const original = files();
    const shared = sharedState();
    const pool = new WorkerDeflater(() => new FakeWorker(shared), 3, 600);
    const blob = await zipSources(await vaultSources(fakeCore(original)), { rangeBytes: 256, deflater: pool });
    pool.close();
    check(await bytesOf(blob), original);
    // The bound, and the one request that may exceed it when nothing else is in flight.
    expect(shared.peak).toBeLessThanOrEqual(600);
  });

  it("rejects with a worker error when a worker fails, and the export then runs again on the page", async () => {
    const original = files();
    const shared = sharedState({ failOn: 12 });
    const pool = new WorkerDeflater(() => new FakeWorker(shared), 2);
    await expect(zipSources(await vaultSources(fakeCore(original)), { rangeBytes: 256, deflater: pool })).rejects.toBeInstanceOf(DeflateWorkerError);
    pool.close();
    // Through exportVaultZip: no Worker in jsdom, so this is the page's own deflate.
    check(await bytesOf(await exportVaultZip(fakeCore(original))), original);
  });

  it("fails, instead of waiting for ever, on a worker that answers nothing", async () => {
    const shared = sharedState({ silent: true });
    const pool = new WorkerDeflater(() => new FakeWorker(shared), 1, undefined, 20);
    await expect(zipSources(await vaultSources(fakeCore(files())), { rangeBytes: 256, deflater: pool })).rejects.toThrow(/stopped answering/);
    pool.close();
  });

  it("falls back to the page when a worker cannot be started or Worker does not exist", () => {
    expect(() => new WorkerDeflater(() => { throw new Error("no"); }, 2)).toThrow(DeflateWorkerError);
    expect(startDeflatePool()).toBeNull();
  });

  it("ends the workers it was given", () => {
    const made: FakeWorker[] = [];
    const pool = new WorkerDeflater(() => made[made.push(new FakeWorker(sharedState())) - 1]!, 3);
    pool.close();
    pool.close();
    expect(made.map((w) => w.terminated)).toEqual([true, true, true]);
  });

  it("leaves two cores to the page and the core's worker, and runs between one and four workers", () => {
    expect([undefined, 1, 2, 4, 6, 8, 64].map(poolSize)).toEqual([1, 1, 1, 2, 4, 4, 4]);
  });
});

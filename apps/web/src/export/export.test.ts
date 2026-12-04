import { describe, expect, it } from "vitest";
import { unzipSync } from "fflate";
import { exportFileName, vaultSources } from "./vaultExport.ts";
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

  it("sizes deflate's memory by the file, as fflate's one-shot deflate does", () => {
    expect(memLevel(undefined)).toBeUndefined();
    expect(memLevel(0)).toBe(0);
    expect(memLevel(2_600)).toBe(0);
    expect(memLevel(100_000)).toBe(6);
    expect(memLevel(2 ** 30)).toBe(8);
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

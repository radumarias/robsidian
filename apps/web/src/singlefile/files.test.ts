import { beforeEach, describe, expect, it, vi } from "vitest";
import { clearSingleFiles, isDirty, registerSingleFile, saveSingleFile, setText } from "./files.ts";

const enc = (s: string) => new TextEncoder().encode(s);
beforeEach(clearSingleFiles);

describe("single files", () => {
  it("gets a file: path, unique per open name", () => {
    expect(registerSingleFile("a.md", enc("x"), null).path).toBe("file:a.md");
    expect(registerSingleFile("a.md", enc("y"), null).path).toBe("file:a.md (2)");
  });

  it("tracks dirty and clears it on save to the handle, keeping CRLF", async () => {
    const write = vi.fn<(b: Uint8Array) => Promise<void>>(async () => {});
    const f = registerSingleFile("a.md", enc("a\r\nb"), { write });
    expect(isDirty(f.path)).toBe(false);
    setText(f.path, "a\nb!");
    expect(isDirty(f.path)).toBe(true);
    expect(await saveSingleFile(f.path)).toBe(true);
    expect(new TextDecoder().decode(write.mock.calls[0]?.[0] as Uint8Array)).toBe("a\r\nb!");
    expect(isDirty(f.path)).toBe(false);
    setText(f.path, "a\nb");
    expect(isDirty(f.path)).toBe(true);
  });
});

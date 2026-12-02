import { describe, expect, it } from "vitest";
import { decodeFile, detectLineEnding, encodeFile, UnsupportedEncodingError } from "./text.ts";

const enc = (s: string) => new TextEncoder().encode(s);
const withBom = (s: string) => new Uint8Array([0xef, 0xbb, 0xbf, ...enc(s)]);

describe("decodeFile", () => {
  it("strips the BOM and normalizes CRLF for the editor", () => {
    const f = decodeFile(withBom("# Hi\r\nline\r\n"));
    expect(f.bom).toBe(true);
    expect(f.eol).toBe("\r\n");
    expect(f.text).toBe("# Hi\nline\n");
  });

  it("detects the dominant ending", () => {
    expect(detectLineEnding("a\nb\n")).toBe("\n");
    expect(detectLineEnding("a\r\nb\r\nc\n")).toBe("\r\n");
    expect(detectLineEnding("a\rb\rc")).toBe("\r");
    expect(detectLineEnding("no breaks")).toBe("\n");
  });

  it("rejects non UTF-8 input", () => {
    expect(() => decodeFile(new Uint8Array([0xff, 0xfe, 0x41, 0x00]))).toThrow(UnsupportedEncodingError);
    expect(() => decodeFile(new Uint8Array([0xc3, 0x28]))).toThrow(UnsupportedEncodingError);
  });
});

describe("encodeFile round trip", () => {
  const cases: [string, Uint8Array][] = [
    ["plain LF", enc("a\nb\n")],
    ["CRLF", enc("a\r\nb\r\n")],
    ["BOM + CRLF", withBom("a\r\nb é 日本\r\n")],
    ["BOM + LF", withBom("a\nb")],
    ["CR only", enc("a\rb\r")],
    ["mixed endings", enc("a\r\nb\nc\r\nd\n")],
    ["empty", new Uint8Array()],
    ["BOM only", withBom("")],
  ];
  it.each(cases)("writes %s back byte for byte when unchanged", (_n, bytes) => {
    const f = decodeFile(bytes);
    expect(Array.from(encodeFile(f.text, f))).toEqual(Array.from(bytes));
  });

  it("keeps CRLF and BOM when edited", () => {
    const f = decodeFile(withBom("a\r\nb\r\n"));
    expect(Array.from(encodeFile("a\nb\nc\n", f))).toEqual(Array.from(withBom("a\r\nb\r\nc\r\n")));
  });

  it("keeps LF without BOM when edited", () => {
    const f = decodeFile(enc("a\n"));
    expect(Array.from(encodeFile("a\nz\n", f))).toEqual(Array.from(enc("a\nz\n")));
  });

  it("keeps CR when edited", () => {
    const f = decodeFile(enc("a\rb"));
    expect(Array.from(encodeFile("a\nb\nc", f))).toEqual(Array.from(enc("a\rb\rc")));
  });
});

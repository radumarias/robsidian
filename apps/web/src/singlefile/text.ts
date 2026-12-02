/**
 * Decode and encode a single Markdown file without disturbing its bytes.
 *
 * The editor works on text with `\n` line breaks and no byte-order mark. The original bytes,
 * the BOM and the dominant line ending are kept next to it, so that an untouched file is written
 * back byte for byte and an edited one keeps its style.
 */
export type LineEnding = "\n" | "\r\n" | "\r";

export interface FileFormat {
  bom: boolean;
  eol: LineEnding;
  /** The bytes as read or last written. */
  bytes: Uint8Array;
  /** The editor text those bytes decode to. */
  text: string;
}

export class UnsupportedEncodingError extends Error {
  constructor() {
    super("Only UTF-8 text files can be opened.");
    this.name = "UnsupportedEncodingError";
  }
}

const BOM = [0xef, 0xbb, 0xbf];
const hasBom = (b: Uint8Array) => b.length >= 3 && BOM.every((v, i) => b[i] === v);

/** The most common line ending in `text`; `\n` when there is none or on a tie. */
export function detectLineEnding(text: string): LineEnding {
  let crlf = 0;
  let lf = 0;
  let cr = 0;
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c === 13) {
      if (text.charCodeAt(i + 1) === 10) {
        crlf++;
        i++;
      } else cr++;
    } else if (c === 10) lf++;
  }
  if (crlf > lf && crlf >= cr) return "\r\n";
  if (cr > lf && cr > crlf) return "\r";
  return "\n";
}

/** Read `bytes` as UTF-8. Throws `UnsupportedEncodingError` for anything else. */
export function decodeFile(bytes: Uint8Array): FileFormat {
  const bom = hasBom(bytes);
  let raw: string;
  try {
    raw = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bom ? bytes.subarray(3) : bytes);
  } catch {
    throw new UnsupportedEncodingError();
  }
  if (!bom && bytes.length >= 2 && ((bytes[0] === 0xff && bytes[1] === 0xfe) || (bytes[0] === 0xfe && bytes[1] === 0xff))) {
    throw new UnsupportedEncodingError();
  }
  return { bom, eol: detectLineEnding(raw), bytes, text: raw.replace(/\r\n|\r/g, "\n") };
}

/**
 * The bytes to write for `text`. Unchanged text gives back the original bytes, so a file with
 * mixed line endings is only normalized once it is edited.
 */
export function encodeFile(text: string, format: FileFormat): Uint8Array {
  if (text === format.text) return format.bytes;
  const body = new TextEncoder().encode(format.eol === "\n" ? text : text.replace(/\n/g, format.eol));
  if (!format.bom) return body;
  const out = new Uint8Array(body.length + 3);
  out.set(BOM);
  out.set(body, 3);
  return out;
}

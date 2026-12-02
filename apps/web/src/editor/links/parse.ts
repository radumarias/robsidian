// Parsing of link text. Pure functions, no editor and no I/O. They split what is written (a
// wikilink's inner text, a Markdown link's destination, an embed's options) into its parts, the
// way the core's parser does (`crates/core/src/markdown/link.rs`); where the link points is the
// core's to say (`resolveLinks`), never decided here.
import type { LinkTarget } from "../../core/protocol.gen.ts";

export interface WikiInner {
  /** What the link names. */
  target: LinkTarget;
  /** The text after the first `|`: the shown text of a link, the options of an embed. */
  alias: string | null;
  /** Offsets into the inner text: where the target text ends (before `|`, and a `\` before it). */
  targetEnd: number;
  /** Offset of the first `#` of the target, or -1. */
  hash: number;
  /** Offset of the first `|`, or -1. */
  pipe: number;
}

/**
 * `target`, `target|alias`, `target#heading`, `target#^block`, `#heading`: the text between
 * `[[` and `]]`. `null` when nothing is named (`[[|alias]]`, `[[#]]`). A pipe escaped for a
 * table cell (`\|`) counts as a pipe.
 */
export function parseWikiInner(inner: string): WikiInner | null {
  const pipe = inner.indexOf("|");
  let targetEnd = pipe < 0 ? inner.length : pipe;
  if (pipe > 0 && inner[pipe - 1] === "\\") targetEnd = pipe - 1;
  const text = inner.slice(0, targetEnd);
  const alias = pipe < 0 ? null : inner.slice(pipe + 1).trim() || null;
  const hash = text.indexOf("#");
  const path = (hash < 0 ? text : text.slice(0, hash)).trim();
  const fragment = hash < 0 ? null : text.slice(hash + 1).trim();
  let heading: string | null = null;
  let block: string | null = null;
  if (fragment?.startsWith("^")) block = fragment.slice(1).trim() || null;
  else heading = fragment || null;
  if (!path && !heading && !block) return null;
  return { target: { path, heading, block }, alias, targetEnd, hash, pipe };
}

/** The text a wikilink shows when it has no alias: `Note`, `Note > Heading`, `Heading`. */
export function wikiLabel(inner: WikiInner): string {
  if (inner.alias) return inner.alias;
  const { path, heading, block } = inner.target;
  const fragment = heading ?? (block ? `^${block}` : null);
  if (fragment === null) return path;
  return path ? `${path} > ${fragment}` : fragment;
}

const IMAGE = new Set(["png", "jpg", "jpeg", "gif", "bmp", "svg", "webp", "avif"]);
const AUDIO = new Set(["mp3", "wav", "m4a", "ogg", "3gp", "flac", "aac"]);
const VIDEO = new Set(["mp4", "webm", "ogv", "mov", "mkv"]);

export type FileClass = "note" | "image" | "audio" | "video" | "pdf" | "other";

/** What kind of file a link path names, from its extension. A dot in a note's name is not one. */
export function fileClass(path: string): FileClass {
  const name = path.slice(path.lastIndexOf("/") + 1);
  const dot = name.lastIndexOf(".");
  if (dot <= 0) return "note";
  const ext = name.slice(dot + 1).toLowerCase();
  if (ext === "md") return "note";
  if (IMAGE.has(ext)) return "image";
  if (AUDIO.has(ext)) return "audio";
  if (VIDEO.has(ext)) return "video";
  if (ext === "pdf") return "pdf";
  // `v1.2 notes`: a dot with spaces after it is part of a note's name.
  return /^[a-z0-9]{1,5}$/.test(ext) ? "other" : "note";
}

export interface EmbedOptions {
  width: number | null;
  height: number | null;
  /** The text of the options that are not a size: an image's alt text. */
  alt: string | null;
}

/** `300`, `300x200`, or `alt text|300`: the part of an embed after the pipe. */
export function parseEmbedOptions(alias: string | null): EmbedOptions {
  const out: EmbedOptions = { width: null, height: null, alt: null };
  if (!alias) return out;
  const parts = alias.split("|").map((p) => p.trim());
  const last = parts[parts.length - 1] ?? "";
  const size = /^(\d+)(?:x(\d+))?$/.exec(last);
  if (size) {
    out.width = Number(size[1]);
    out.height = size[2] ? Number(size[2]) : null;
    parts.pop();
  }
  const alt = parts.join("|").trim();
  out.alt = alt || null;
  return out;
}

/** The target of a Markdown link's destination, or `null` for an external one (`https:`, `mailto:`, `//host`). */
export function parseMarkdownDestination(url: string): LinkTarget | null {
  const text = (url.startsWith("<") && url.endsWith(">") ? url.slice(1, -1) : url).trim();
  if (text.startsWith("//") || /^[A-Za-z][A-Za-z0-9+.-]+:/.test(text)) return null;
  const hash = text.indexOf("#");
  const decode = (s: string): string => {
    try {
      return decodeURIComponent(s);
    } catch {
      return s;
    }
  };
  const path = decode((hash < 0 ? text : text.slice(0, hash)).trim());
  const fragment = hash < 0 ? null : decode(text.slice(hash + 1)).trim();
  let heading: string | null = null;
  let block: string | null = null;
  if (fragment?.startsWith("^")) block = fragment.slice(1).trim() || null;
  else heading = fragment || null;
  if (!path && !heading && !block) return null;
  return { path, heading, block };
}

/** A key that is equal for equal targets. */
export function targetKey(t: LinkTarget): string {
  return `${t.path}\u0000${t.heading ?? ""}\u0000${t.block ?? ""}`;
}

/** The text of a note without its properties block, for showing it in an embed. */
export function stripProperties(text: string): string {
  const m = /^---[ \t]*\r?\n[\s\S]*?\r?\n(?:---|\.\.\.)[ \t]*(?:\r?\n|$)/.exec(text);
  return m ? text.slice(m[0].length).replace(/^\s*\n/, "") : text;
}

/**
 * Where a note is made for a link to a note that does not exist: the link's own path, with
 * `.md` added. `null` when the path is not one a note can have.
 */
export function newNotePath(target: LinkTarget): string | null {
  let path = target.path.trim().replace(/^\/+/, "");
  if (!path || path.split("/").some((s) => s === "" || s === "." || s === ".." || s.startsWith("."))) return null;
  if (!/\.md$/i.test(path)) path += ".md";
  return path;
}

/** The title a tab for `path` shows: the file name without `.md`. */
export function titleOf(path: string): string {
  return (path.slice(path.lastIndexOf("/") + 1) || path).replace(/\.md$/i, "");
}

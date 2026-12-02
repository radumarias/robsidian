/** Name checks for create, rename and move. Obsidian's rules. */
import { baseName, isWithin, joinPath, parentOf, type EntryType, type TreeEntry } from "./model.ts";

/** Characters Obsidian refuses in a file or folder name. */
export const FORBIDDEN_CHARS = '* " \\ / < > : | ?'.split(" ");
/** Allowed, but they break links to a note. */
export const LINK_UNSAFE_CHARS = ["#", "^", "[", "]", "|"];

export interface NameCheck {
  /** Set when the name cannot be used. */
  error: string | null;
  /** Set when the name works but is a bad idea. */
  warning: string | null;
}

const MAX_NAME_BYTES = 255;

/**
 * Check the `name` a user typed for the entry at `selfPath` (null for a new one) in `dir`.
 * `name` is the full final name, extension included. Collisions are case-insensitive and also
 * cover folders: a file and a folder cannot share a name.
 */
export function checkName(
  name: string,
  opts: { dir: string; entries: readonly TreeEntry[]; selfPath: string | null; isNote: boolean },
): NameCheck {
  const ok: NameCheck = { error: null, warning: null };
  if (name.trim() === "") return { ...ok, error: "Name cannot be empty." };
  if (name === "." || name === "..") return { ...ok, error: `"${name}" is not a valid name.` };
  const bad = FORBIDDEN_CHARS.filter((c) => name.includes(c));
  if (bad.length > 0) return { ...ok, error: `A name cannot contain ${FORBIDDEN_CHARS.join(" ")}` };
  if (name.endsWith(" ")) return { ...ok, error: "A name cannot end with a space." };
  if (name.endsWith(".")) return { ...ok, error: "A name cannot end with a period." };
  if (new TextEncoder().encode(name).length > MAX_NAME_BYTES) return { ...ok, error: "That name is too long." };
  const clash = opts.entries.some(
    (e) => e.path !== opts.selfPath && e.path.toLowerCase() === joinPath(opts.dir, name).toLowerCase(),
  );
  if (clash) return { ...ok, error: `"${name}" already exists here.` };
  if (opts.isNote) {
    const unsafe = LINK_UNSAFE_CHARS.filter((c) => name.includes(c));
    if (unsafe.length > 0) return { ...ok, warning: `${unsafe.join(" ")} in a note name can break links to it.` };
  }
  return ok;
}

/** Can `path` be dropped on `destDir` at all? Not where it already is, and a folder not into itself. */
export function canDropInto(path: string, type: EntryType, destDir: string): boolean {
  if (parentOf(path) === destDir) return false;
  return !(type === "folder" && isWithin(destDir, path));
}

/** Why `path` cannot move into `destDir`, or null when it can. */
export function checkMove(
  path: string,
  type: EntryType,
  destDir: string,
  entries: readonly TreeEntry[],
): string | null {
  if (parentOf(path) === destDir) return "It is already in that folder.";
  if (type === "folder" && isWithin(destDir, path)) return "A folder cannot be moved into itself.";
  const target = joinPath(destDir, baseName(path)).toLowerCase();
  if (entries.some((e) => e.path.toLowerCase() === target)) return `"${baseName(path)}" already exists in that folder.`;
  return null;
}

/** Pure file tree model: flat entries in, a sorted tree and visible rows out. */

export type EntryType = "file" | "folder";

/** One thing in the vault: a file or a folder, by vault-relative path (no leading or trailing slash). */
export interface TreeEntry {
  path: string;
  type: EntryType;
}

export interface TreeNode {
  path: string;
  name: string;
  type: EntryType;
  children: TreeNode[];
}

/** What happened in the vault. Every source reports changes in these terms. */
export type TreeChange =
  | { type: "created"; entry: TreeEntry }
  | { type: "renamed"; from: string; to: string; entryType: EntryType }
  | { type: "deleted"; path: string; entryType: EntryType }
  | { type: "reset"; entries: TreeEntry[] };

export const baseName = (path: string): string => path.slice(path.lastIndexOf("/") + 1);
export const parentOf = (path: string): string => (path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "");
export const joinPath = (dir: string, name: string): string => (dir ? `${dir}/${name}` : name);

/** Is `path` equal to `ancestor` or inside it? The root `""` contains everything. */
export const isWithin = (path: string, ancestor: string): boolean =>
  ancestor === "" || path === ancestor || path.startsWith(`${ancestor}/`);

/** Re-root `path` from `from` to `to` (for a path equal to or inside `from`). */
export const reroot = (path: string, from: string, to: string): string => (path === from ? to : `${to}${path.slice(from.length)}`);

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

/** Natural, case-insensitive order: `Note 2` before `Note 10`, `a` and `B` by letter. Ties fall back to code units, so the order is total. */
export function compareNames(a: string, b: string): number {
  return collator.compare(a, b) || (a < b ? -1 : a > b ? 1 : 0);
}

/** Folders first, then files; each group in natural order. */
export function compareNodes(a: { name: string; type: EntryType }, b: { name: string; type: EntryType }): number {
  if (a.type !== b.type) return a.type === "folder" ? -1 : 1;
  return compareNames(a.name, b.name);
}

/** Build the tree. Missing parent folders are made up, so a file at `a/b.md` always has its `a`. */
export function buildTree(entries: readonly TreeEntry[]): TreeNode {
  const root: TreeNode = { path: "", name: "", type: "folder", children: [] };
  const byPath = new Map<string, TreeNode>([["", root]]);
  const folder = (path: string): TreeNode => {
    const have = byPath.get(path);
    if (have) return have;
    const node: TreeNode = { path, name: baseName(path), type: "folder", children: [] };
    byPath.set(path, node);
    folder(parentOf(path)).children.push(node);
    return node;
  };
  for (const e of entries) {
    if (e.type === "folder") {
      folder(e.path);
    } else if (!byPath.has(e.path)) {
      const node: TreeNode = { path: e.path, name: baseName(e.path), type: "file", children: [] };
      byPath.set(e.path, node);
      folder(parentOf(e.path)).children.push(node);
    }
  }
  for (const node of byPath.values()) node.children.sort(compareNodes);
  return root;
}

export interface Row {
  node: TreeNode;
  depth: number;
}

/**
 * The rows on screen: expanded folders show their children. With a scope filter, files out of
 * scope are hidden, and so are folders that hold nothing in scope (unless the folder itself is).
 */
export function visibleRows(root: TreeNode, expanded: ReadonlySet<string>, inScope: (path: string) => boolean = () => true): Row[] {
  const hasScoped = (n: TreeNode): boolean => (n.type === "file" ? inScope(n.path) : inScope(n.path) || n.children.some(hasScoped));
  const rows: Row[] = [];
  const walk = (n: TreeNode, depth: number) => {
    for (const c of n.children) {
      if (!hasScoped(c)) continue;
      rows.push({ node: c, depth });
      if (c.type === "folder" && expanded.has(c.path)) walk(c, depth + 1);
    }
  };
  walk(root, 0);
  return rows;
}

/** Apply a change to a flat entry list. Changes are idempotent: replaying one is harmless. */
export function applyChange(entries: readonly TreeEntry[], change: TreeChange): TreeEntry[] {
  switch (change.type) {
    case "reset":
      return [...change.entries];
    case "created":
      return entries.some((e) => e.path === change.entry.path) ? [...entries] : [...entries, change.entry];
    case "deleted":
      return entries.filter((e) => !(change.entryType === "folder" ? isWithin(e.path, change.path) : e.path === change.path));
    case "renamed": {
      if (!entries.some((e) => e.path === change.from)) return [...entries];
      return entries.map((e) =>
        (change.entryType === "folder" ? isWithin(e.path, change.from) : e.path === change.from)
          ? { ...e, path: reroot(e.path, change.from, change.to) }
          : e,
      );
    }
  }
}

/** Every ancestor folder of `path`, outermost first. */
export function ancestors(path: string): string[] {
  const out: string[] = [];
  for (let p = parentOf(path); p; p = parentOf(p)) out.unshift(p);
  return out;
}

export type FileIconKind = "note" | "image" | "pdf" | "audio" | "video" | "canvas" | "other";

const EXT: Record<string, FileIconKind> = {
  md: "note",
  markdown: "note",
  png: "image", jpg: "image", jpeg: "image", gif: "image", svg: "image", webp: "image", avif: "image", bmp: "image",
  pdf: "pdf",
  mp3: "audio", wav: "audio", m4a: "audio", ogg: "audio", flac: "audio", "3gp": "audio",
  mp4: "video", webm: "video", mov: "video", mkv: "video", ogv: "video",
  canvas: "canvas",
};

export function fileIconKind(name: string): FileIconKind {
  const dot = name.lastIndexOf(".");
  return dot < 0 ? "other" : (EXT[name.slice(dot + 1).toLowerCase()] ?? "other");
}

export const isNote = (name: string): boolean => fileIconKind(name) === "note" && /\.md$/i.test(name);

/** A tab's title for a path: the file name without `.md`. */
export const titleOf = (path: string): string => baseName(path).replace(/\.md$/i, "");

/** A free `Untitled.md` / `Untitled 1.md` ... (or folder name) in `dir`, checked case-insensitively. */
export function uniqueName(entries: readonly TreeEntry[], dir: string, stem: string, ext: string): string {
  const taken = new Set(entries.filter((e) => parentOf(e.path) === dir).map((e) => baseName(e.path).toLowerCase()));
  for (let i = 0; ; i++) {
    const name = `${stem}${i === 0 ? "" : ` ${i}`}${ext}`;
    if (!taken.has(name.toLowerCase())) return name;
  }
}

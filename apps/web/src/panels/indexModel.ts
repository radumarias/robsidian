// View-model logic of the index panels (backlinks, links, tags, aliases, outline). No React and
// no core here, so it is tested on its own (`indexModel.test.ts`).
import type { AliasRef, FileId, Heading, LinkRef, Mention, TagCount } from "../core/protocol.gen.ts";

/** A note's name as the panels show it: the file name without its folders and `.md`. */
export const noteName = (path: string): string => (path.split("/").pop() ?? path).replace(/\.md$/i, "");

/** The results of one source note, in the order the core returned them. */
export interface SourceGroup<T> {
  id: FileId;
  path: string;
  items: T[];
}

/** Group results by source note. Groups keep the order of their first item; so do the items. */
export function groupBySource<T>(items: readonly T[], source: (item: T) => { id: FileId; path: string }): SourceGroup<T>[] {
  const groups: SourceGroup<T>[] = [];
  const byId = new Map<FileId, SourceGroup<T>>();
  for (const item of items) {
    const { id, path } = source(item);
    let g = byId.get(id);
    if (!g) {
      g = { id, path, items: [] };
      byId.set(id, g);
      groups.push(g);
    }
    g.items.push(item);
  }
  return groups;
}

export const groupBacklinks = (links: readonly LinkRef[]): SourceGroup<LinkRef>[] =>
  groupBySource(links, (l) => ({ id: l.from, path: l.fromPath }));

export const groupMentions = (mentions: readonly Mention[]): SourceGroup<Mention>[] =>
  groupBySource(mentions, (m) => ({ id: m.id, path: m.path }));

/** The line of `text` around `at`, cut to about `max` units, with `…` where it was cut. */
export function contextLine(text: string, at: number, max = 140): { text: string } {
  const from = text.lastIndexOf("\n", Math.max(0, at - 1)) + 1;
  const nl = text.indexOf("\n", at);
  const to = nl < 0 ? text.length : nl;
  let start = from;
  let end = to;
  if (end - start > max) {
    start = Math.max(from, at - Math.floor(max / 3));
    end = Math.min(to, start + max);
  }
  return { text: `${start > from ? "…" : ""}${text.slice(start, end).trim()}${end < to ? "…" : ""}` };
}

/** What a link says about itself: `Note#Heading`, `Note#^block`, or just `Note`. */
export function linkLabel(l: Pick<LinkRef, "target">): string {
  const { path, heading, block } = l.target;
  const tail = heading !== null ? `#${heading}` : block !== null ? `#^${block}` : "";
  return `${path}${tail}` || tail || "(this note)";
}

/** Outgoing links split into those that resolve and those that do not. */
export function splitOutgoing(links: readonly LinkRef[]): { resolved: LinkRef[]; unresolved: LinkRef[] } {
  const resolved: LinkRef[] = [];
  const unresolved: LinkRef[] = [];
  for (const l of links) (l.to === null ? unresolved : resolved).push(l);
  return { resolved, unresolved };
}

/** A node of the tag tree. */
export interface TagNode {
  /** The last segment: `design` of `project/design`. */
  segment: string;
  /** The full tag without `#`, as the core spells it (a made-up parent uses its children's spelling). */
  name: string;
  /** Occurrences, children's included; 0 for a parent that no list entry names. */
  count: number;
  notes: number;
  children: TagNode[];
}

/**
 * Build the tree of nested tags from the core's flat list. The core already counts a nested tag
 * under its parents, so counts are copied and not summed. A parent missing from the list gets a
 * node with no count of its own.
 */
export function buildTagTree(tags: readonly TagCount[]): TagNode[] {
  const roots: TagNode[] = [];
  const index = new Map<string, TagNode>();
  const node = (parts: string[], listed?: TagCount): TagNode => {
    const key = parts.join("/").toLowerCase();
    let n = index.get(key);
    if (!n) {
      const parent = parts.length > 1 ? node(parts.slice(0, -1)) : undefined;
      n = { segment: parts[parts.length - 1] ?? "", name: parts.join("/"), count: 0, notes: 0, children: [] };
      index.set(key, n);
      (parent ? parent.children : roots).push(n);
    }
    if (listed) {
      n.name = listed.name;
      n.count = listed.count;
      n.notes = listed.notes;
      n.segment = listed.name.split("/").pop() ?? n.segment;
    }
    return n;
  };
  for (const t of tags) node(t.name.split("/"), t);
  const sort = (ns: TagNode[]) => {
    ns.sort((a, b) => a.segment.localeCompare(b.segment, undefined, { sensitivity: "base" }) || (a.segment < b.segment ? -1 : 1));
    for (const n of ns) sort(n.children);
  };
  sort(roots);
  return roots;
}

/** The tree flattened in display order with its depth, honouring which nodes are collapsed. */
export function visibleTags(tree: readonly TagNode[], collapsed: ReadonlySet<string>): { node: TagNode; depth: number }[] {
  const out: { node: TagNode; depth: number }[] = [];
  const walk = (ns: readonly TagNode[], depth: number) => {
    for (const n of ns) {
      out.push({ node: n, depth });
      if (!collapsed.has(n.name)) walk(n.children, depth + 1);
    }
  };
  walk(tree, 0);
  return out;
}

/** Aliases of the whole vault sorted for display (case-insensitive, then by note). */
export function sortAliases(aliases: readonly AliasRef[]): AliasRef[] {
  return [...aliases].sort(
    (a, b) => a.alias.localeCompare(b.alias, undefined, { sensitivity: "base" }) || (a.path < b.path ? -1 : a.path > b.path ? 1 : 0),
  );
}

/** A heading with its indent: levels are shown relative to the shallowest heading of the note. */
export function outlineRows(headings: readonly Heading[]): { heading: Heading; depth: number }[] {
  const min = headings.reduce((m, h) => Math.min(m, h.level), 6);
  return headings.map((heading) => ({ heading, depth: heading.level - min }));
}

/** A snippet cut into the runs a view renders, the matched ones marked. */
export function markSegments(snippet: { text: string; marks: readonly { start: number; end: number }[] }): { text: string; marked: boolean }[] {
  const out: { text: string; marked: boolean }[] = [];
  let at = 0;
  for (const m of snippet.marks) {
    if (m.start > at) out.push({ text: snippet.text.slice(at, m.start), marked: false });
    out.push({ text: snippet.text.slice(m.start, m.end), marked: true });
    at = m.end;
  }
  if (at < snippet.text.length) out.push({ text: snippet.text.slice(at), marked: false });
  return out;
}

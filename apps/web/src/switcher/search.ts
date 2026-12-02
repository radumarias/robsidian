import { fuzzyMatch } from "../commands/fuzzy.ts";
import type { NoteEntry } from "./source.ts";

export type MatchedOn = "title" | "path" | "alias" | "heading";

export interface NoteResult {
  note: NoteEntry;
  matchedOn: MatchedOn;
  /** The text that matched: the title, path, alias or heading. */
  text: string;
  /** Indexes in `text` to highlight. */
  positions: number[];
  score: number;
}

/** A title match beats a path match beats an alias, which beats a heading. */
const WEIGHT: Record<MatchedOn, number> = { title: 1, alias: 0.92, path: 0.8, heading: 0.6 };

function best(note: NoteEntry, query: string): NoteResult | null {
  let top: NoteResult | null = null;
  const consider = (matchedOn: MatchedOn, text: string) => {
    const m = fuzzyMatch(query, text);
    if (!m) return;
    const score = m.score * WEIGHT[matchedOn];
    if (!top || score > top.score) top = { note, matchedOn, text, positions: m.positions, score };
  };
  consider("title", note.title);
  consider("path", note.path.replace(/\.md$/i, ""));
  for (const a of note.aliases ?? []) consider("alias", a);
  for (const h of note.headings ?? []) consider("heading", h);
  return top;
}

const collator = new Intl.Collator();
const byTitle = (a: NoteEntry, b: NoteEntry) => collator.compare(a.title, b.title);

/**
 * Notes matching `query` on title, path, aliases and headings, best first, at most `limit` of
 * them. With no query: `recent` paths first (most recent first), then the rest by title.
 */
export function searchNotes(notes: readonly NoteEntry[], query: string, recent: readonly string[] = [], limit = Infinity): NoteResult[] {
  if (query.trim() === "") {
    const rank = (p: string) => {
      const i = recent.indexOf(p);
      return i < 0 ? Infinity : i;
    };
    return [...notes]
      .sort((a, b) => rank(a.path) - rank(b.path) || byTitle(a, b))
      .slice(0, limit)
      .map((note) => ({ note, matchedOn: "title" as const, text: note.title, positions: [], score: 0 }));
  }
  const out: NoteResult[] = [];
  for (const note of notes) {
    const r = best(note, query);
    if (!r) continue;
    const i = recent.indexOf(note.path);
    if (i >= 0) r.score += 2 * (1 - i / (recent.length + 1));
    out.push(r);
  }
  return out.sort((a, b) => b.score - a.score || byTitle(a.note, b.note)).slice(0, limit);
}

/** True when some note's title or path is exactly what was typed, so there is nothing to create. */
export function hasExactMatch(notes: readonly NoteEntry[], query: string): boolean {
  const q = query.trim().toLowerCase().replace(/\.md$/, "");
  return notes.some((n) => n.title.toLowerCase() === q || n.path.toLowerCase().replace(/\.md$/, "") === q);
}

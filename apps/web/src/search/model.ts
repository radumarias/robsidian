// The search panel's view-model: pure functions, so they are tested without a browser.
import type { SearchHit, Snippet } from "../core/protocol.gen.ts";

/** One note in the results. A hit is one note today; grouping keeps the panel right if a later row returns several per note. */
export interface ResultGroup {
  path: string;
  title: string;
  snippets: Snippet[];
}

/** Group hits by file, in the order of the best hit of each file. */
export function groupByFile(hits: readonly SearchHit[]): ResultGroup[] {
  const groups = new Map<string, ResultGroup>();
  for (const hit of hits) {
    let g = groups.get(hit.path);
    if (!g) groups.set(hit.path, (g = { path: hit.path, title: hit.title, snippets: [] }));
    g.snippets.push(hit.snippet);
  }
  return [...groups.values()];
}

/** A piece of snippet text: plain, or a match to highlight. */
export interface Segment {
  text: string;
  mark: boolean;
}

/**
 * Cut the snippet at its marks (UTF-16 ranges of its own text). Ranges that are out of order,
 * overlap or fall outside the text are clipped or skipped, so bad marks never lose text.
 */
export function snippetSegments(snippet: Snippet): Segment[] {
  const { text } = snippet;
  const out: Segment[] = [];
  let at = 0;
  for (const m of snippet.marks) {
    const start = Math.max(at, Math.min(m.start, text.length));
    const end = Math.min(m.end, text.length);
    if (end <= start) continue;
    if (start > at) out.push({ text: text.slice(at, start), mark: false });
    out.push({ text: text.slice(start, end), mark: true });
    at = end;
  }
  if (at < text.length) out.push({ text: text.slice(at), mark: false });
  return out;
}

/** The words and phrases of a query, the way the core reads them (index.md, "Full-text search"). */
export interface QueryTerms {
  /** Each is the start of a word. */
  words: string[];
  /** Each is a run of words that match in order. */
  phrases: string[][];
}

const WORD = /[\p{L}\p{N}\p{M}_]+/gu;

export function queryTerms(query: string): QueryTerms {
  const words: string[] = [];
  const phrases: string[][] = [];
  const parts = query.split('"');
  parts.forEach((part, i) => {
    const tokens = part.match(WORD) ?? [];
    // Odd parts are inside quotes, unless the last one is an unclosed quote: still a phrase.
    if (i % 2 === 1) {
      if (tokens.length > 0) phrases.push(tokens);
    } else words.push(...tokens);
  });
  return { words, phrases };
}

/** True when the query has something the core would search for. */
export const hasTerms = (query: string): boolean => {
  const t = queryTerms(query);
  return t.words.length + t.phrases.length > 0;
};

/** Lower case, accents removed, with the position of every folded unit in the original text. */
function fold(text: string): { folded: string; start: number[]; end: number[] } {
  let folded = "";
  const start: number[] = [];
  const end: number[] = [];
  let i = 0;
  for (const ch of text) {
    const piece = ch.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();
    for (let k = 0; k < piece.length; k++) {
      start.push(i);
      end.push(i + ch.length);
    }
    folded += piece;
    i += ch.length;
  }
  return { folded, start, end };
}

const escape = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const isScriptWithoutSpaces = (s: string) => /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Thai}]/u.test(s);

/**
 * STOPGAP until a hit carries a position (the design note says a later row adds `span`): the
 * first place in `text` where a term of the query matches, as a range of `text`. Words match at
 * the start of a word, phrases as written, case and accents ignored, runs of CJK anywhere.
 * Returns null when nothing matches (the note changed since it was indexed).
 */
export function findFirstMatch(text: string, query: string): { from: number; to: number } | null {
  const terms = queryTerms(query);
  const f = fold(text);
  const patterns: string[] = [];
  const word = (w: string) => {
    const folded = fold(w).folded;
    return isScriptWithoutSpaces(w) ? escape(folded) : `(?<![\\p{L}\\p{N}_])${escape(folded)}`;
  };
  for (const w of terms.words) patterns.push(word(w));
  for (const p of terms.phrases) patterns.push(p.map((w) => escape(fold(w).folded)).join("[^\\p{L}\\p{N}_]+"));
  let best: { from: number; to: number } | null = null;
  for (const p of patterns) {
    const m = new RegExp(p, "u").exec(f.folded);
    if (!m || m[0].length === 0) continue;
    const from = f.start[m.index];
    const to = f.end[m.index + m[0].length - 1];
    if (from === undefined || to === undefined) continue;
    if (!best || from < best.from) best = { from, to };
  }
  return best;
}

/** Move the selection by `by`, wrapping, in a list of `count` rows (-1 means none yet). */
export function moveSelection(current: number, by: number, count: number): number {
  if (count <= 0) return -1;
  if (current < 0) return by > 0 ? 0 : count - 1;
  return (current + by + count) % count;
}

/** A debounced function: `call` waits `ms` after the last call; `flush` runs it now; `cancel` drops it. */
export function debounce<A extends unknown[]>(fn: (...args: A) => void, ms: number) {
  let timer: ReturnType<typeof setTimeout> | null = null;
  let pending: A | null = null;
  const cancel = () => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
    pending = null;
  };
  return {
    call(...args: A) {
      if (timer !== null) clearTimeout(timer);
      pending = args;
      timer = setTimeout(() => {
        const a = pending;
        timer = null;
        pending = null;
        if (a) fn(...a);
      }, ms);
    },
    flush() {
      const a = pending;
      cancel();
      if (a) fn(...a);
    },
    cancel,
  };
}

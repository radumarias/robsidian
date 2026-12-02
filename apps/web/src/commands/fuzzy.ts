// A small fuzzy matcher: the query's characters must appear in order in the text. Matches that
// start words, run together, or start the text score higher; gaps cost a little.

export interface FuzzyMatch {
  score: number;
  /** Indexes in the text of the matched characters, for highlighting. */
  positions: number[];
}

const BONUS_START = 8;
const BONUS_WORD = 6;
const BONUS_CAMEL = 4;
const BONUS_CONSECUTIVE = 5;
const BASE = 10;
const GAP = 1;
const BONUS_SUBSTRING = 12;
const NEG = -1e9;

/** Where `q` occurs in `lower` as one run, preferring the start of a word; -1 if it does not. */
function contiguousRun(lower: string, q: string): number {
  let first = -1;
  for (let at = lower.indexOf(q); at >= 0; at = lower.indexOf(q, at + 1)) {
    if (first < 0) first = at;
    if (boundaryBonus(lower, at) > 0) return at;
  }
  return first;
}

function boundaryBonus(text: string, j: number): number {
  if (j === 0) return BONUS_START;
  const prev = text[j - 1] ?? "";
  const cur = text[j] ?? "";
  if (/[\s/\\_\-.:()[\]]/.test(prev)) return BONUS_WORD;
  if (prev === prev.toLowerCase() && prev !== prev.toUpperCase() && cur !== cur.toLowerCase()) return BONUS_CAMEL;
  return 0;
}

/**
 * Score `query` against `text`, or null when it does not match. Case-insensitive; spaces in the
 * query are ignored. An empty query matches everything with score 0.
 */
export function fuzzyMatch(query: string, text: string): FuzzyMatch | null {
  const raw = query.replace(/\s+/g, "");
  const q = raw.toLowerCase();
  if (q === "") return { score: 0, positions: [] };
  const lower = text.toLowerCase();
  const n = q.length;
  const m = text.length;
  if (n > m) return null;
  // `lower` can differ in length from `text` for odd Unicode; then match on `lower` only.
  if (lower.length !== m) return null;
  // Most texts do not hold the query's characters in order: say so in one pass, before the
  // table below (the quick switcher runs this on every note of the vault per keystroke).
  for (let i = 0, j = 0; i < n; i++, j++) {
    j = lower.indexOf(q[i]!, j);
    if (j < 0) return null;
  }

  // score[i][j]: best score with q[i] matched at text[j]. from[i][j]: where q[i-1] matched.
  const score: number[][] = [];
  const from: number[][] = [];
  for (let i = 0; i < n; i++) {
    const row = new Array<number>(m).fill(NEG);
    const back = new Array<number>(m).fill(-1);
    // Best earlier match for q[i-1], decayed by the gap to the current column.
    let run = NEG;
    let runAt = -1;
    for (let j = 0; j < m; j++) {
      if (i > 0 && j > 0) {
        const prevRow = score[i - 1]!;
        run -= GAP;
        const cand = prevRow[j - 1]!;
        if (cand > NEG / 2 && cand >= run) {
          run = cand;
          runAt = j - 1;
        }
      }
      if (lower[j] !== q[i]) continue;
      const bonus = boundaryBonus(text, j) + (text[j] === raw[i] ? 1 : 0);
      if (i === 0) {
        row[j] = BASE + bonus - Math.min(j, 6) * GAP;
        continue;
      }
      if (run <= NEG / 2) continue;
      let best = run + BASE + bonus;
      let at = runAt;
      const prevRow = score[i - 1]!;
      if (j > 0 && prevRow[j - 1]! > NEG / 2) {
        const consecutive = prevRow[j - 1]! + BASE + bonus + BONUS_CONSECUTIVE;
        if (consecutive >= best) {
          best = consecutive;
          at = j - 1;
        }
      }
      row[j] = best;
      back[j] = at;
    }
    score.push(row);
    from.push(back);
  }

  const last = score[n - 1]!;
  let end = -1;
  let top = NEG;
  for (let j = 0; j < m; j++) {
    // Prefer shorter texts on ties by subtracting the unmatched tail slightly.
    const s = last[j]! - (m - 1 - j) * 0.01;
    if (last[j]! > NEG / 2 && s > top) {
      top = s;
      end = j;
    }
  }
  if (end < 0) return null;
  const positions = new Array<number>(n);
  let j = end;
  for (let i = n - 1; i >= 0; i--) {
    positions[i] = j;
    j = from[i]![j]!;
  }
  let result: FuzzyMatch = { score: Math.round(last[end]! * 100) / 100 - m * 0.01, positions };
  // The query as one run of the text beats the same letters spread out: show and rank that.
  const run = contiguousRun(lower, q);
  if (run >= 0) {
    result = { score: result.score + BONUS_SUBSTRING + (boundaryBonus(text, run) > 0 ? 2 : 0), positions: Array.from({ length: n }, (_, k) => run + k) };
  }
  return result;
}

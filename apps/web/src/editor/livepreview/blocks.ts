// The block renderers' state (P5-09d): which nodes have a block renderer, whether each one's
// syntax is revealed, and their decorations, kept up to date incrementally. See "Block
// decorations, incrementally" in docs/design/live-preview.md.
//
// The unit of work is a top-level block of the syntax tree: a child of `Document`, such as a
// paragraph, a list or a table. Lezer reuses the subtrees of the blocks a change does not
// reach, so a block whose subtree is the same object as before, at the same place and on
// lines no change touched, renders to the same decorations. A transaction re-walks and
// re-renders only the blocks between the unchanged ones at the start and at the end of
// the note, whether it changed the document or only handed over a longer tree.
import { syntaxTree } from "@codemirror/language";
import type { EditorSelection, EditorState, Text, Transaction } from "@codemirror/state";
import { Decoration, type DecorationSet } from "@codemirror/view";
import { Tree, type TreeBuffer } from "@lezer/common";
import { BlockMatcher, Collector, type BlockItem } from "./build.ts";
import { syntaxRenderers, type RendererRegistry, type ResolvedRenderer } from "./registry.ts";
import { isRevealed, revealDisabled } from "./reveal.ts";

/** The top-level blocks of a tree: subtrees (or buffers of several) and where they start. */
interface Tops {
  readonly units: readonly (Tree | TreeBuffer)[];
  readonly from: readonly number[];
}

const noTops: Tops = { units: [], from: [] };

/**
 * The children of the top node, looking through the anonymous nodes Lezer adds to balance a
 * long list of children. One flat pass over arrays; no syntax nodes are made.
 */
function topsOf(tree: Tree): Tops {
  const units: (Tree | TreeBuffer)[] = [];
  const from: number[] = [];
  const add = (t: Tree, at: number): void => {
    for (let i = 0; i < t.children.length; i++) {
      const child = t.children[i]!;
      const pos = at + t.positions[i]!;
      if (child instanceof Tree && child.type.isAnonymous) add(child, pos);
      else {
        units.push(child);
        from.push(pos);
      }
    }
  };
  add(tree, 0);
  return { units, from };
}

/** A node with block renderers, as offsets from the start of its group. */
export interface BlockSpan {
  readonly start: number;
  readonly end: number;
  readonly renderers: readonly ResolvedRenderer[];
}

/** The items of one top-level block that has any, and the decorations they made. */
export interface BlockGroup {
  /** The top-level block (or buffer of blocks). */
  readonly from: number;
  readonly to: number;
  readonly items: readonly BlockSpan[];
  /** One flag per (item, renderer), in order: whether its syntax is revealed. */
  readonly reveals: readonly boolean[];
  /** Where its decorations lie; `lo > hi` when it made none. */
  readonly lo: number;
  readonly hi: number;
}

export interface BlockState {
  /** The tree the groups were taken from. */
  readonly tree: Tree;
  readonly tops: Tops;
  /** In document order; their extents do not overlap. */
  readonly groups: readonly BlockGroup[];
  readonly decorations: DecorationSet;
  /**
   * Every group's decorations stay on the lines of its block, so a change elsewhere cannot
   * move them and the next transaction may update the set in place. When a renderer breaks
   * that, every transaction rebuilds from scratch, as before P5-09d.
   */
  readonly local: boolean;
}

const nothing: BlockState = { tree: Tree.empty, tops: noTops, groups: [], decorations: Decoration.none, local: true };

const unitEnd = (tops: Tops, k: number): number => tops.from[k]! + tops.units[k]!.length;

/**
 * Walks the top-level nodes of units `[k0, k1)` once, depth first, and hands each unit's items
 * to `onUnit`. The walk stops at the nodes the matcher says to skip, as `collectBlocks` does.
 */
function walkUnits(tree: Tree, tops: Tops, k0: number, k1: number, matcher: BlockMatcher, onUnit: (k: number, items: BlockItem[]) => void): void {
  if (k0 >= k1) return;
  const c = tree.cursor();
  if (!c.childAfter(tops.from[k0]!)) return;
  const last = unitEnd(tops, k1 - 1);
  let k = k0;
  let items: BlockItem[] = [];
  const flush = (): void => {
    if (items.length) onUnit(k, items);
    items = [];
  };
  do {
    if (c.from >= last) break;
    while (k < k1 - 1 && c.from >= unitEnd(tops, k)) {
      flush();
      k++;
    }
    // Pre-order over this top-level node's subtree, then back to it.
    let depth = 0;
    for (;;) {
      if (matcher.visit(c, items) && c.firstChild()) {
        depth++;
        continue;
      }
      while (depth > 0 && !c.nextSibling()) {
        c.parent();
        depth--;
      }
      if (depth === 0) break;
    }
  } while (c.nextSibling());
  flush();
}

/**
 * Renders units into groups; their ranges go to `out`. `local` is false when a group's
 * decorations leave its block's lines or reach into the group before it.
 */
function renderUnits(state: EditorState, tree: Tree, tops: Tops, k0: number, k1: number, registry: RendererRegistry, out: Collector): { groups: BlockGroup[]; local: boolean } {
  const groups: BlockGroup[] = [];
  const doc = state.doc;
  let local = true;
  let prevHi = -Infinity;
  walkUnits(tree, tops, k0, k1, new BlockMatcher(registry, doc), (k, items) => {
    const from = tops.from[k]!;
    const group = renderGroup(out, from, unitEnd(tops, k), items);
    if (group.lo <= group.hi) {
      if (group.lo < doc.lineAt(from).from || group.hi > doc.lineAt(group.to).to || group.lo <= prevHi) local = false;
      prevHi = group.hi;
    }
    groups.push(group);
  });
  return { groups, local };
}

function renderGroup(out: Collector, from: number, to: number, items: readonly BlockItem[]): BlockGroup {
  const first = out.ranges.length;
  const flags = out.flags!;
  flags.length = 0;
  const spans: BlockSpan[] = [];
  for (const item of items) {
    for (const r of item.renderers) out.run(r, item.node);
    spans.push({ start: item.node.from - from, end: item.node.to - from, renderers: item.renderers });
  }
  let lo = Infinity;
  let hi = -Infinity;
  for (let i = first; i < out.ranges.length; i++) {
    const r = out.ranges[i]!;
    if (r.from < lo) lo = r.from;
    if (r.to > hi) hi = r.to;
  }
  return { from, to, items: spans, reveals: flags.slice(), lo, hi };
}

/** Everything from scratch. */
export function buildBlockState(state: EditorState, on: boolean): BlockState {
  const registry = state.facet(syntaxRenderers);
  if (!on || registry.block.size === 0) return nothing;
  const tree = syntaxTree(state);
  const tops = topsOf(tree);
  const out = new Collector(state, "block", []);
  // When `local` is false a renderer decorated outside its block's lines: the groups still
  // give the reveal flags and the arrow keys, and every change rebuilds everything.
  const { groups, local } = renderUnits(state, tree, tops, 0, tops.units.length, registry, out);
  return { tree, tops, groups, decorations: out.ranges.length ? Decoration.set(out.ranges, true) : Decoration.none, local };
}

/** The first group whose `key` is at or after `pos`. */
function lowerBound(groups: readonly BlockGroup[], pos: number, key: (g: BlockGroup) => number): number {
  let lo = 0;
  let hi = groups.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (key(groups[mid]!) < pos) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

/** The highest `hi` among `groups[0, end)`, which is the last one that has decorations. */
function extentBefore(groups: readonly BlockGroup[], end: number): number {
  for (let i = end - 1; i >= 0; i--) if (groups[i]!.lo <= groups[i]!.hi) return groups[i]!.hi;
  return -Infinity;
}

/** The lowest `lo` among `groups[start, ...)`. */
function extentFrom(groups: readonly BlockGroup[], start: number): number {
  for (let i = start; i < groups.length; i++) if (groups[i]!.lo <= groups[i]!.hi) return groups[i]!.lo;
  return Infinity;
}

const shift = (g: BlockGroup, d: number): BlockGroup => (d === 0 ? g : { ...g, from: g.from + d, to: g.to + d, lo: g.lo + d, hi: g.hi + d });

/**
 * The tree or the document changed: keep the top-level blocks that are the same subtree, at
 * the same place, on lines no change touched, at the start and at the end of the list; walk
 * and render the ones between. `null` when the result could not be proved equal to a full
 * rebuild, and the caller rebuilds.
 */
function updateStructure(value: BlockState, tr: Transaction, registry: RendererRegistry): { next: BlockState; fresh: readonly BlockGroup[] } | null {
  const state = tr.state;
  const doc = state.doc;
  const tree = syntaxTree(state);
  const O = value.tops;
  const N = topsOf(tree);
  const nO = O.units.length;
  const nN = N.units.length;
  // The lines the changes touch, in the old document: a block that ends before the first of
  // them or starts after the last is outside them.
  let firstLine = Infinity;
  let lastLine = -1;
  if (tr.docChanged) {
    let a = -1;
    let b = -1;
    tr.changes.iterChangedRanges((fromA, toA) => {
      if (a < 0) a = fromA;
      b = toA;
    });
    const old = tr.startState.doc;
    firstLine = old.lineAt(a).from;
    lastLine = old.lineAt(b).to;
  }
  const delta = doc.length - tr.startState.doc.length;
  let i = 0;
  while (i < nO && i < nN && O.units[i] === N.units[i] && O.from[i] === N.from[i] && unitEnd(O, i) < firstLine) i++;
  let j = 0;
  while (j < nO - i && j < nN - i && O.units[nO - 1 - j] === N.units[nN - 1 - j] && O.from[nO - 1 - j]! + delta === N.from[nN - 1 - j] && O.from[nO - 1 - j]! > lastLine) j++;

  const groups = value.groups;
  // Old groups: [0, ga) before the changed blocks, [ga, gb) in them, [gb, ...) after them.
  const ga = i < nO ? lowerBound(groups, O.from[i]!, (g) => g.from) : groups.length;
  const gb = j > 0 ? lowerBound(groups, O.from[nO - j]!, (g) => g.from) : groups.length;
  const out = new Collector(state, "block", []);
  const { groups: fresh, local } = renderUnits(state, tree, N, i, nN - j, registry, out);
  if (!local) return null;

  // The window the old groups' decorations are in after mapping, and the new ones'.
  let lo = Infinity;
  let hi = -Infinity;
  for (let g = ga; g < gb; g++) {
    const old = groups[g]!;
    if (old.lo > old.hi) continue;
    lo = Math.min(lo, tr.changes.mapPos(old.lo, -1));
    hi = Math.max(hi, tr.changes.mapPos(old.hi, 1));
  }
  for (const g of fresh) {
    if (g.lo > g.hi) continue;
    lo = Math.min(lo, g.lo);
    hi = Math.max(hi, g.hi);
  }
  let decorations = value.decorations.map(tr.changes);
  if (lo <= hi) {
    // Nothing outside the changed blocks may fall in the window, or it would be dropped.
    if (extentBefore(groups, ga) >= lo || extentFrom(groups, gb) + delta <= hi) return null;
    decorations = decorations.update({ add: out.ranges, sort: true, filterFrom: lo, filterTo: hi, filter: () => false });
  }
  const next = groups.slice(0, ga).concat(fresh);
  for (let g = gb; g < groups.length; g++) next.push(shift(groups[g]!, delta));
  return { next: { tree, tops: N, groups: next, decorations, local: true }, fresh };
}

/** The groups whose lines any of these ranges touch, by index. */
function touched(groups: readonly BlockGroup[], doc: Text, selections: readonly EditorSelection[], into: Set<number>): void {
  for (const sel of selections) {
    for (const r of sel.ranges) {
      const from = doc.lineAt(r.from).from;
      const to = doc.lineAt(r.to).to;
      for (let g = lowerBound(groups, from, (x) => x.to); g < groups.length && groups[g]!.from <= to; g++) into.add(g);
    }
  }
}

/**
 * Re-renders the groups whose reveal flags flipped. Only a group that an old or a new
 * selection range touches can flip: every reveal rule asks whether a range touches the
 * node or its lines. `fresh` groups were rendered for this state already.
 */
function updateReveals(value: BlockState, state: EditorState, selections: readonly EditorSelection[], fresh: ReadonlySet<BlockGroup>): BlockState | null {
  const groups = value.groups;
  if (groups.length === 0) return value;
  const candidates = new Set<number>();
  touched(groups, state.doc, selections, candidates);
  const flipped: number[] = [];
  for (const g of [...candidates].sort((a, b) => a - b)) {
    const group = groups[g]!;
    if (fresh.has(group)) continue;
    let f = 0;
    let differs = false;
    for (const item of group.items) {
      for (const r of item.renderers) {
        if (isRevealed(r.reveal, state, group.from + item.start, group.from + item.end) !== group.reveals[f++]) differs = true;
      }
      if (differs) break;
    }
    if (differs) flipped.push(g);
  }
  if (flipped.length === 0) return value;

  const registry = state.facet(syntaxRenderers);
  const out = new Collector(state, "block", []);
  const next = groups.slice();
  const windows: [number, number][] = [];
  for (const g of flipped) {
    const old = groups[g]!;
    const k = unitAt(value.tops, old.from);
    const rendered = renderUnits(state, value.tree, value.tops, k, k + 1, registry, out);
    // The unit is unchanged, so it still has items; anything else is a bug to recover from.
    if (!rendered.local || rendered.groups.length !== 1) return null;
    next[g] = rendered.groups[0]!;
  }
  for (const g of flipped) {
    const lo = Math.min(groups[g]!.lo, next[g]!.lo);
    const hi = Math.max(groups[g]!.hi, next[g]!.hi);
    if (lo > hi) continue;
    // The window must hold no other group's decorations, before or after.
    if (Math.max(extentBefore(groups, g), extentBefore(next, g)) >= lo || Math.min(extentFrom(groups, g + 1), extentFrom(next, g + 1)) <= hi) return null;
    windows.push([lo, hi]);
  }
  let decorations = value.decorations;
  if (windows.length) {
    decorations = decorations.update({
      add: out.ranges,
      sort: true,
      filterFrom: windows[0]![0],
      filterTo: windows[windows.length - 1]![1],
      filter: (from) => !windows.some(([lo, hi]) => from >= lo && from <= hi),
    });
  }
  return { ...value, groups: next, decorations };
}

/** The unit that starts at `pos`. */
function unitAt(tops: Tops, pos: number): number {
  let lo = 0;
  let hi = tops.from.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (tops.from[mid]! < pos) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

/**
 * The next block state. `rebuild` says something the decorations depend on changed as a
 * whole (the mode, the renderers, data a renderer reads); otherwise only the blocks a
 * change reaches and the groups whose reveal flags flip are rendered again.
 */
export function updateBlockState(value: BlockState, tr: Transaction, on: boolean, rebuild: boolean): BlockState {
  const state = tr.state;
  const registry = state.facet(syntaxRenderers);
  if (!on || registry.block.size === 0) return nothing;
  if (rebuild || !value.local || value === nothing || state.facet(revealDisabled) !== tr.startState.facet(revealDisabled)) return buildBlockState(state, on);
  let next: BlockState | null = value;
  let fresh: ReadonlySet<BlockGroup> = new Set();
  if (tr.docChanged || syntaxTree(state) !== value.tree) {
    const done = updateStructure(value, tr, registry);
    if (!done) return buildBlockState(state, on);
    next = done.next;
    fresh = new Set(done.fresh);
  }
  if (tr.selection || tr.docChanged) {
    next = updateReveals(next, state, [tr.startState.selection.map(tr.changes), state.selection], fresh);
    if (!next) return buildBlockState(state, on);
  }
  return next;
}

/** Each item with a block renderer, its position, and whether each of its renderers is revealed. */
export function* blockSpans(value: BlockState): Generator<{ from: number; to: number; revealed: readonly boolean[] }> {
  for (const g of value.groups) {
    let f = 0;
    for (const item of g.items) {
      yield { from: g.from + item.start, to: g.from + item.end, revealed: g.reveals.slice(f, (f += item.renderers.length)) };
    }
  }
}

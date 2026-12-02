import { ensureSyntaxTree, syntaxTree } from "@codemirror/language";
import { EditorSelection, Prec, StateEffect, StateField, type EditorState, type Extension, type StateCommand } from "@codemirror/state";
import { Decoration, EditorView, keymap, ViewPlugin, type Command, type DecorationSet, type ViewUpdate } from "@codemirror/view";
import { blockReveals, buildBlocks, buildInline, collectBlocks, type BlockItem } from "./build.ts";
import { syntaxRenderers } from "./registry.ts";

// ---- Mode -------------------------------------------------------------------------------------

/** Switch Live Preview on (`true`) or to source mode (`false`). */
export const setLivePreview = StateEffect.define<boolean>();

/**
 * Rebuild the decorations although nothing the framework watches changed: data a renderer
 * reads from the state (link resolutions) arrived.
 */
export const refreshLivePreview = StateEffect.define<null>();

const refreshes = (tr: { effects: readonly StateEffect<unknown>[] }): boolean => tr.effects.some((e) => e.is(refreshLivePreview));

/** Whether this editor is in Live Preview (`true`) or source mode. */
export const livePreviewMode = StateField.define<boolean>({
  create: () => true,
  update(on, tr) {
    for (const e of tr.effects) if (e.is(setLivePreview)) on = e.value;
    return on;
  },
});

export function isLivePreview(state: EditorState): boolean {
  return state.field(livePreviewMode, false) ?? false;
}

/** Mod-e: switch between Live Preview and source mode, as in Obsidian. */
export const toggleLivePreview: StateCommand = ({ state, dispatch }) => {
  if (state.field(livePreviewMode, false) === undefined) return false;
  dispatch(state.update({ effects: setLivePreview.of(!isLivePreview(state)) }));
  return true;
};

// ---- Block decorations: a state field over the whole document ----------------------------------

interface BlockState {
  readonly items: readonly BlockItem[];
  readonly reveals: readonly boolean[];
  readonly decorations: DecorationSet;
}

const noBlocks: BlockState = { items: [], reveals: [], decorations: Decoration.none };

function computeBlocks(state: EditorState): BlockState {
  if (!isLivePreview(state)) return noBlocks;
  const registry = state.facet(syntaxRenderers);
  if (registry.block.size === 0) return noBlocks;
  const items = collectBlocks(syntaxTree(state), registry, state.doc);
  return { items, reveals: blockReveals(state, items), decorations: buildBlocks(state, items) };
}

function sameFlags(a: readonly boolean[], b: readonly boolean[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

/**
 * Block widgets change line heights, so CodeMirror takes them only from state (a plugin
 * runs after the height map is built). The walk is redone when the document, the tree,
 * the mode or the registry changes. A selection change alone recomputes only the reveal
 * flags, and rebuilds the set only when one flipped.
 */
export const blockDecorations = StateField.define<BlockState>({
  create: computeBlocks,
  update(value, tr) {
    const s = tr.state;
    const p = tr.startState;
    if (
      tr.docChanged ||
      refreshes(tr) ||
      syntaxTree(s) !== syntaxTree(p) ||
      isLivePreview(s) !== isLivePreview(p) ||
      s.facet(syntaxRenderers) !== p.facet(syntaxRenderers)
    )
      return computeBlocks(s);
    if (!tr.selection || value.items.length === 0) return value;
    const reveals = blockReveals(s, value.items);
    if (sameFlags(reveals, value.reveals)) return value;
    return { items: value.items, reveals, decorations: buildBlocks(s, value.items) };
  },
  provide: (f) => EditorView.decorations.from(f, (v) => v.decorations),
});

// ---- Inline decorations: a view plugin over the visible ranges -------------------------------

/** How long the plugin may spend parsing ahead to cover the viewport, per update. */
const PARSE_BUDGET_MS = 5;

/**
 * Where the perf script collects build times: when `globalThis[TIMINGS_GLOBAL]` is an array,
 * every inline build pushes its duration in milliseconds. Absent in normal use.
 */
export const TIMINGS_GLOBAL = "__robsidianLivePreviewTimings";

function timingSink(): number[] | undefined {
  const sink = (globalThis as Record<string, unknown>)[TIMINGS_GLOBAL];
  return Array.isArray(sink) ? (sink as number[]) : undefined;
}

class InlinePlugin {
  decorations: DecorationSet;

  constructor(view: EditorView) {
    this.decorations = this.build(view);
  }

  update(u: ViewUpdate): void {
    const s = u.state;
    const p = u.startState;
    if (
      u.docChanged ||
      u.transactions.some(refreshes) ||
      u.viewportChanged ||
      u.selectionSet ||
      syntaxTree(s) !== syntaxTree(p) ||
      isLivePreview(s) !== isLivePreview(p) ||
      s.facet(syntaxRenderers) !== p.facet(syntaxRenderers)
    )
      this.decorations = this.build(u.view);
  }

  build(view: EditorView): DecorationSet {
    const sink = timingSink();
    const start = sink ? performance.now() : 0;
    const state = view.state;
    let result = Decoration.none;
    if (isLivePreview(state)) {
      const registry = state.facet(syntaxRenderers);
      // The tree as far as the viewport, parsing a little more if it falls short; when the
      // budget runs out, the language's background parse finishes and the next update draws.
      const tree = ensureSyntaxTree(state, view.viewport.to, PARSE_BUDGET_MS) ?? syntaxTree(state);
      result = buildInline(state, tree, registry, view.visibleRanges);
    }
    if (sink) sink.push(performance.now() - start);
    return result;
  }
}

const inlineDecorations = ViewPlugin.fromClass(InlinePlugin, { decorations: (p) => p.decorations });

// ---- Keys -------------------------------------------------------------------------------------

/**
 * Arrow keys into a rendered block. Vertical motion would otherwise jump over a block widget;
 * Obsidian enters the block, which reveals its source.
 */
function enterBlock(dir: 1 | -1): Command {
  return (view) => {
    const state = view.state;
    if (!isLivePreview(state)) return false;
    const { items, reveals } = state.field(blockDecorations);
    const sel = state.selection;
    if (items.length === 0 || sel.ranges.length > 1 || !sel.main.empty) return false;
    const doc = state.doc;
    const here = doc.lineAt(sel.main.head);
    const targetNo = here.number + dir;
    if (targetNo < 1 || targetNo > doc.lines) return false;
    let flag = 0;
    for (const item of items) {
      const hidden = item.renderers.some((_, i) => !reveals[flag + i]);
      flag += item.renderers.length;
      if (!hidden) continue;
      const edge = doc.lineAt(dir > 0 ? item.node.from : item.node.to).number;
      if (edge !== targetNo) continue;
      const target = doc.line(targetNo);
      const column = sel.main.head - here.from;
      view.dispatch({ selection: EditorSelection.cursor(target.from + Math.min(column, target.length)), scrollIntoView: true, userEvent: "select" });
      return true;
    }
    return false;
  };
}

export const livePreviewKeymap = [
  { key: "Mod-e", run: toggleLivePreview, preventDefault: true },
  { key: "ArrowDown", run: enterBlock(1) },
  { key: "ArrowUp", run: enterBlock(-1) },
];

// ---- The extension ----------------------------------------------------------------------------

export interface LivePreviewOptions {
  /** Start in source mode. Default: Live Preview. */
  source?: boolean;
}

/**
 * Live Preview: the framework only. Renderers come from `syntaxRenderers`, which other
 * extensions fill; `livePreview()` alone renders nothing.
 */
export function livePreview(options: LivePreviewOptions = {}): Extension {
  return [
    options.source ? livePreviewMode.init(() => false) : livePreviewMode,
    blockDecorations,
    inlineDecorations,
    EditorView.editorAttributes.compute([livePreviewMode], (state) => ({ class: isLivePreview(state) ? "cm-live-preview" : "cm-source-mode" })),
    Prec.high(keymap.of(livePreviewKeymap)),
  ];
}

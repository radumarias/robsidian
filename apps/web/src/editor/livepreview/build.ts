import type { EditorState, Range, Text } from "@codemirror/state";
import { Decoration, type DecorationSet, type WidgetType } from "@codemirror/view";
import type { NodeType, SyntaxNode, SyntaxNodeRef, Tree } from "@lezer/common";
import type { RendererKind, RenderContext, RendererRegistry, ResolvedRenderer } from "./registry.ts";
import { isRevealed, selectionTouches, selectionTouchesLines } from "./reveal.ts";

// Decorations are values: one instance per class is enough, and equal instances let
// CodeMirror skip DOM work when a rebuilt set has not changed.
const hidden = Decoration.replace({});
const markCache = new Map<string, Decoration>();
const lineCache = new Map<string, Decoration>();

function markFor(cls: string): Decoration {
  let d = markCache.get(cls);
  if (!d) markCache.set(cls, (d = Decoration.mark({ class: cls })));
  return d;
}

function lineFor(cls: string): Decoration {
  let d = lineCache.get(cls);
  if (!d) lineCache.set(cls, (d = Decoration.line({ class: cls })));
  return d;
}

/**
 * Collects what renderers add. One per build; `revealed` is set before each render call, and
 * pushed to `flags` when the caller keeps them.
 */
export class Collector implements RenderContext {
  readonly ranges: Range<Decoration>[] = [];
  revealed = false;
  current = "";

  constructor(
    readonly state: EditorState,
    readonly kind: RendererKind,
    readonly flags?: boolean[],
  ) {}

  touches(from: number, to: number): boolean {
    return selectionTouches(this.state.selection, from, to);
  }

  touchesLines(from: number, to: number): boolean {
    return selectionTouchesLines(this.state, from, to);
  }

  hide(from: number, to: number): void {
    if (to > from) this.ranges.push(hidden.range(from, to));
  }

  mark(from: number, to: number, mark: string | Decoration): void {
    if (to > from) this.ranges.push((typeof mark === "string" ? markFor(mark) : mark).range(from, to));
  }

  line(at: number, deco: string | Decoration): void {
    const start = this.state.doc.lineAt(at).from;
    this.ranges.push((typeof deco === "string" ? lineFor(deco) : deco).range(start));
  }

  replace(from: number, to: number, widget: WidgetType): void {
    this.ranges.push(Decoration.replace({ widget }).range(from, to));
  }

  widget(at: number, widget: WidgetType, side = 1): void {
    this.ranges.push(Decoration.widget({ widget, side }).range(at));
  }

  replaceBlock(from: number, to: number, widget: WidgetType): void {
    this.blockOnly("replaceBlock");
    this.ranges.push(Decoration.replace({ widget, block: true }).range(from, to));
  }

  widgetBlock(at: number, widget: WidgetType, side = 1): void {
    this.blockOnly("widgetBlock");
    this.ranges.push(Decoration.widget({ widget, side, block: true }).range(at));
  }

  private blockOnly(what: string): void {
    if (this.kind !== "block") throw new Error(`live preview renderer ${this.current}: ${what} needs kind "block"`);
  }

  run(r: ResolvedRenderer, node: SyntaxNodeRef): boolean {
    this.current = r.renderer.name;
    this.revealed = isRevealed(r.reveal, this.state, node.from, node.to);
    this.flags?.push(this.revealed);
    return r.renderer.render(node, this) !== false;
  }

  finish(): DecorationSet {
    return this.ranges.length ? Decoration.set(this.ranges, true) : Decoration.none;
  }
}

/**
 * Inline decorations for the given ranges (the view's `visibleRanges`). Only nodes that
 * overlap a range are visited; a node spanning two ranges is rendered once.
 */
export function buildInline(state: EditorState, tree: Tree, registry: RendererRegistry, ranges: readonly { from: number; to: number }[]): DecorationSet {
  if (registry.inline.size === 0) return Decoration.none;
  const out = new Collector(state, "inline");
  let prevTo = -1;
  for (const { from, to } of ranges) {
    tree.iterate({
      from,
      to,
      enter: (node) => {
        const list = registry.inline.get(node.name);
        // Visited, with its children up to `prevTo`, during the previous range.
        if (!list || node.from <= prevTo) return undefined;
        let descend = true;
        for (const r of list) if (!out.run(r, node)) descend = false;
        return descend ? undefined : false;
      },
    });
    prevTo = to;
  }
  return out.finish();
}

/** A node some block renderer handles, found by `collectBlocks`. */
export interface BlockItem {
  readonly node: SyntaxNode;
  readonly renderers: readonly ResolvedRenderer[];
}

/**
 * Decides, node by node, which nodes are block items and whether the walk goes inside. Node
 * types are looked up once, not per node.
 */
export class BlockMatcher {
  private readonly types = new Map<NodeType, { list: readonly ResolvedRenderer[] | undefined; select: boolean; stop: boolean }>();
  private readonly deep: boolean;

  constructor(
    readonly registry: RendererRegistry,
    readonly doc?: Text,
  ) {
    this.deep = registry.scanInline;
  }

  /** Adds the node to `items` if a renderer takes it; returns whether to visit its children. */
  visit(node: SyntaxNodeRef, items: BlockItem[]): boolean {
    let t = this.types.get(node.type);
    if (!t) {
      const list = this.registry.block.get(node.name);
      t = { list, select: !!this.doc && !!list?.some((r) => r.renderer.select), stop: !this.deep && node.type.is("LeafBlock") };
      this.types.set(node.type, t);
    }
    if (t.list) {
      const doc = this.doc;
      // A renderer with a `select` keeps only the nodes it accepts.
      const list = t.select && doc ? t.list.filter((r) => !r.renderer.select || r.renderer.select(node, doc)) : t.list;
      if (list.length) items.push({ node: node.node, renderers: list });
    }
    return !t.stop;
  }
}

/**
 * Every node of the document that has a block renderer. The walk skips the inside of leaf
 * blocks (paragraphs, headings, code) unless a renderer asked for `scanInline`, so it costs
 * about one step per block, not per character run.
 */
export function collectBlocks(tree: Tree, registry: RendererRegistry, doc?: Text): BlockItem[] {
  const items: BlockItem[] = [];
  if (registry.block.size === 0) return items;
  const matcher = new BlockMatcher(registry, doc);
  tree.iterate({ enter: (node) => (matcher.visit(node, items) ? undefined : false) });
  return items;
}

/** One flag per (item, renderer): whether its syntax is revealed in this state. */
export function blockReveals(state: EditorState, items: readonly BlockItem[]): boolean[] {
  const flags: boolean[] = [];
  for (const item of items) for (const r of item.renderers) flags.push(isRevealed(r.reveal, state, item.node.from, item.node.to));
  return flags;
}

/** Block decorations for the collected items. */
export function buildBlocks(state: EditorState, items: readonly BlockItem[]): DecorationSet {
  if (items.length === 0) return Decoration.none;
  const out = new Collector(state, "block");
  for (const item of items) for (const r of item.renderers) out.run(r, item.node);
  return out.finish();
}

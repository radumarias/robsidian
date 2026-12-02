import { Facet, type EditorState, type Extension, type Text } from "@codemirror/state";
import type { Decoration, WidgetType } from "@codemirror/view";
import type { SyntaxNodeRef } from "@lezer/common";
import type { RevealRule } from "./reveal.ts";

/**
 * Where a renderer's decorations come from.
 *
 * - `inline`: a view plugin runs it on nodes in the visible ranges only, after every change,
 *   scroll or cursor move. It may hide, mark, add line classes and replace text inside one
 *   line with an inline widget. It may not hide a line break or add a block widget:
 *   CodeMirror refuses both from a plugin, because they change the editor's height map.
 * - `block`: a state field runs it on every matching node of the whole document, so that
 *   heights are right before a block scrolls into view. It may do everything an inline
 *   renderer does, plus `replaceBlock` and `widgetBlock`. Use it only for nodes that
 *   become a block widget: tables, code blocks with a rendered view, math and diagrams,
 *   embeds.
 */
export type RendererKind = "inline" | "block";

/** What a renderer can add for the node it was given. Positions are document offsets. */
export interface RenderContext {
  readonly state: EditorState;
  /** The renderer's reveal rule says the node's syntax is shown now. */
  readonly revealed: boolean;
  /** Whether any selection range touches `[from, to]`, ends included. */
  touches(from: number, to: number): boolean;
  /** Whether any selection range touches a line that `[from, to]` is on. */
  touchesLines(from: number, to: number): boolean;
  /** Hide `[from, to]`. Inline renderers: within one line. */
  hide(from: number, to: number): void;
  /** Wrap `[from, to]` in a span with this class, or with this mark decoration. */
  mark(from: number, to: number, mark: string | Decoration): void;
  /** Add a class, or this line decoration, to the line at `at`. */
  line(at: number, deco: string | Decoration): void;
  /** Show `widget` in place of `[from, to]`. Inline renderers: within one line. */
  replace(from: number, to: number, widget: WidgetType): void;
  /** Insert an inline widget at `at`; `side` < 0 puts it before a cursor there, > 0 after. */
  widget(at: number, widget: WidgetType, side?: number): void;
  /** Block renderers only: show a block widget in place of whole lines `[from, to]`. */
  replaceBlock(from: number, to: number, widget: WidgetType): void;
  /** Block renderers only: a block widget above (`side` < 0) or below (`side` > 0) the line at `at`. */
  widgetBlock(at: number, widget: WidgetType, side?: number): void;
}

/** One kind of Markdown syntax rendered in Live Preview. */
export interface SyntaxRenderer {
  /** For error messages and tests. */
  readonly name: string;
  /** The Lezer node names it renders, such as `ATXHeading1` or `StrongEmphasis`. */
  readonly nodes: readonly string[];
  /** Default `inline`. */
  readonly kind?: RendererKind;
  /** Default `node` for inline renderers and `lines` for block renderers. */
  readonly reveal?: RevealRule;
  /**
   * Block renderers only: also look for the node inside paragraphs, headings and other
   * leaf blocks. Needed for a block widget made from inline syntax, such as an embed alone
   * on its line. It makes the document walk deeper, so leave it off otherwise.
   */
  readonly scanInline?: boolean;
  /**
   * Block renderers only: look at a node of `nodes` before it is kept, and return `false` to
   * leave it out of the block list. It makes a renderer for a common node (a paragraph) cost
   * nothing for the nodes that have nothing to render. It runs on every document change, for
   * every such node, so keep it to a test on the node's text.
   */
  select?(node: SyntaxNodeRef, doc: Text): boolean;
  /**
   * Add decorations for one node. The node reference is only valid during the call; take
   * `node.node` to keep it or to walk its children. Return `false` to skip the node's
   * children (inline renderers only), for example inside code.
   */
  render(node: SyntaxNodeRef, cx: RenderContext): void | false;
}

/** The registered renderers, keyed by node name, in registration order. */
export interface RendererRegistry {
  readonly inline: ReadonlyMap<string, readonly ResolvedRenderer[]>;
  readonly block: ReadonlyMap<string, readonly ResolvedRenderer[]>;
  /** Some block renderer has `scanInline`. */
  readonly scanInline: boolean;
  readonly size: number;
}

/** A renderer with its defaults filled in. */
export interface ResolvedRenderer {
  readonly renderer: SyntaxRenderer;
  readonly kind: RendererKind;
  readonly reveal: RevealRule;
}

/** Build the lookup the framework uses. Several renderers for one node all run, in the order given. */
export function createRegistry(renderers: readonly SyntaxRenderer[]): RendererRegistry {
  const inline = new Map<string, ResolvedRenderer[]>();
  const block = new Map<string, ResolvedRenderer[]>();
  let scanInline = false;
  for (const renderer of renderers) {
    const kind = renderer.kind ?? "inline";
    if (renderer.nodes.length === 0) throw new Error(`live preview renderer ${renderer.name} names no node`);
    if (renderer.scanInline && kind !== "block") throw new Error(`live preview renderer ${renderer.name}: scanInline is for block renderers`);
    const resolved: ResolvedRenderer = { renderer, kind, reveal: renderer.reveal ?? (kind === "block" ? "lines" : "node") };
    const map = kind === "block" ? block : inline;
    for (const name of new Set(renderer.nodes)) {
      const list = map.get(name);
      if (list) list.push(resolved);
      else map.set(name, [resolved]);
    }
    if (renderer.scanInline) scanInline = true;
  }
  return { inline, block, scanInline, size: renderers.length };
}

/**
 * The registry. Each Live Preview row adds its renderers with `registerRenderers(...)` (or
 * `syntaxRenderers.of(renderer)` for one); the framework reads the combined value. Order
 * follows CodeMirror's extension precedence.
 */
export const syntaxRenderers = Facet.define<SyntaxRenderer, RendererRegistry>({
  combine: (renderers) => createRegistry(renderers),
});

/** Register renderers with Live Preview. */
export function registerRenderers(...renderers: SyntaxRenderer[]): Extension {
  return renderers.map((r) => syntaxRenderers.of(r));
}

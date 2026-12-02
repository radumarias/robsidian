// Live Preview (P1-06a): the framework that later rows plug renderers into. See
// docs/design/live-preview.md.
import type { Extension } from "@codemirror/state";
import { livePreview, type LivePreviewOptions } from "./plugin.ts";
import { registerRenderers } from "./registry.ts";
import { defaultRenderers, rendererExtensions } from "./renderers/index.ts";
import { inlineSyntaxExtensions } from "./renderers/extensions.ts";
import { tablesExtension } from "./tables/index.ts";

export { blockReveals, buildBlocks, buildInline, collectBlocks, type BlockItem } from "./build.ts";
export {
  blockDecorations,
  isLivePreview,
  livePreview,
  livePreviewKeymap,
  livePreviewMode,
  refreshLivePreview,
  setLivePreview,
  TIMINGS_GLOBAL,
  toggleLivePreview,
  type LivePreviewOptions,
} from "./plugin.ts";
export {
  createRegistry,
  registerRenderers,
  syntaxRenderers,
  type RenderContext,
  type RendererKind,
  type RendererRegistry,
  type ResolvedRenderer,
  type SyntaxRenderer,
} from "./registry.ts";
export * from "./renderers/index.ts";
export { linkAt, linkOpener } from "./renderers/links.ts";
export { toggleTask } from "./renderers/lists.ts";
export { highlightSyntax, livePreviewMarkdown } from "./syntax/index.ts";
export { tablesExtension } from "./tables/index.ts";
export { isRevealed, revealDisabled, selectionTouches, selectionTouchesLines, type RevealRule } from "./reveal.ts";
export { LivePreviewWidget } from "./widget.ts";

/** Live Preview with the renderers the editor ships. */
export function livePreviewExtensions(options: LivePreviewOptions = {}): Extension {
  return [livePreview(options), registerRenderers(...defaultRenderers), inlineSyntaxExtensions, rendererExtensions, tablesExtension];
}

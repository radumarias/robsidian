import type { SyntaxRenderer } from "../registry.ts";
import type { Extension } from "@codemirror/state";
import { calloutRenderer, calloutTheme } from "./callouts.ts";
import { codeBlockRenderer, codeBlockTheme } from "./codeblocks.ts";
import { emphasisRenderer } from "./emphasis.ts";
import { headingRenderer, setextHeadingRenderer } from "./headings.ts";
import { tableRenderer } from "./tables.ts";
import { blockMathRenderer, inlineMathRenderer } from "./math.ts";
import { mermaidRenderer } from "./mermaid.ts";
import { queryRenderer } from "./query.ts";
import { highlightRenderer, inlineCodeRenderer, strikethroughRenderer } from "./inline.ts";
import { autolinkRenderer, bareUrlRenderer, linkRenderer } from "./links.ts";
import { customTaskRenderer, listMarkRenderer, taskMarkerRenderer } from "./lists.ts";
import { blockquoteRenderer, quoteMarkRenderer } from "./quotes.ts";
import { horizontalRuleRenderer } from "./rules.ts";
import { embedBlockRenderer, embedRenderer, noteLinkRenderer, wikilinkRenderer, wikilinkTheme } from "./wikilinks.ts";

export {
  embedBlockRenderer,
  embedRenderer,
  noteLinkRenderer,
  wikilinkRenderer,
  tableRenderer,
  blockMathRenderer,
  inlineMathRenderer,
  mermaidRenderer,
  queryRenderer,
  autolinkRenderer,
  bareUrlRenderer,
  blockquoteRenderer,
  calloutRenderer,
  codeBlockRenderer,
  customTaskRenderer,
  emphasisRenderer,
  headingRenderer,
  highlightRenderer,
  horizontalRuleRenderer,
  inlineCodeRenderer,
  linkRenderer,
  listMarkRenderer,
  quoteMarkRenderer,
  setextHeadingRenderer,
  strikethroughRenderer,
  taskMarkerRenderer,
};

/** The renderers the editor installs. Each Live Preview row adds its own here. */
export const defaultRenderers: readonly SyntaxRenderer[] = [
  // P1-06b: inline syntax
  headingRenderer,
  setextHeadingRenderer,
  emphasisRenderer,
  strikethroughRenderer,
  highlightRenderer,
  inlineCodeRenderer,
  linkRenderer,
  autolinkRenderer,
  bareUrlRenderer,
  listMarkRenderer,
  taskMarkerRenderer,
  customTaskRenderer,
  blockquoteRenderer,
  quoteMarkRenderer,
  horizontalRuleRenderer,
  // P1-06d: blocks
  codeBlockRenderer,
  calloutRenderer,
  // P1-06e: math and diagrams
  inlineMathRenderer,
  blockMathRenderer,
  mermaidRenderer,
  // P5-02: query blocks
  queryRenderer,
  // P1-06f: tables
  tableRenderer,
  // P1-06c: wikilinks, links to notes, embeds
  wikilinkRenderer,
  noteLinkRenderer,
  embedRenderer,
  embedBlockRenderer,
];

/** Styles and highlight rules the block renderers need. */
export const rendererExtensions: readonly Extension[] = [codeBlockTheme, calloutTheme, wikilinkTheme];

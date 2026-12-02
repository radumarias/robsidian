import type { SyntaxRenderer } from "../registry.ts";
import { emphasisRenderer } from "./emphasis.ts";
import { headingRenderer, setextHeadingRenderer } from "./headings.ts";
import { highlightRenderer, inlineCodeRenderer, strikethroughRenderer } from "./inline.ts";
import { autolinkRenderer, bareUrlRenderer, linkRenderer } from "./links.ts";
import { customTaskRenderer, listMarkRenderer, taskMarkerRenderer } from "./lists.ts";
import { blockquoteRenderer, quoteMarkRenderer } from "./quotes.ts";
import { horizontalRuleRenderer } from "./rules.ts";

export {
  autolinkRenderer,
  bareUrlRenderer,
  blockquoteRenderer,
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
];

import type { SyntaxRenderer } from "../registry.ts";
import type { Extension } from "@codemirror/state";
import { calloutRenderer, calloutTheme } from "./callouts.ts";
import { codeBlockRenderer, codeBlockTheme } from "./codeblocks.ts";
import { emphasisRenderer } from "./emphasis.ts";
import { headingRenderer } from "./headings.ts";

export { calloutRenderer, codeBlockRenderer, emphasisRenderer, headingRenderer };

/** The renderers the editor installs. Each Live Preview row adds its own here. */
export const defaultRenderers: readonly SyntaxRenderer[] = [headingRenderer, emphasisRenderer, codeBlockRenderer, calloutRenderer];

/** Styles and highlight rules the renderers need. */
export const rendererExtensions: readonly Extension[] = [codeBlockTheme, calloutTheme];

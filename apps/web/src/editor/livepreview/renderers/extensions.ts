import type { Extension } from "@codemirror/state";
import { linkClick } from "./links.ts";
import { inlineSyntaxTheme } from "./theme.ts";

/** What the inline renderers need besides the renderers: their styles and Mod-click on links. */
export const inlineSyntaxExtensions: Extension = [inlineSyntaxTheme, linkClick];

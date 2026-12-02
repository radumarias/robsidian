import type { MarkdownExtension } from "@lezer/markdown";
import { highlightSyntax } from "./highlight.ts";
import { wikilinkSyntax } from "./wikilink.ts";

export { highlightSyntax, wikilinkSyntax };

/** Markdown grammar extensions Live Preview renderers need, for the editor's `markdown({ extensions })`. */
export const livePreviewMarkdown: MarkdownExtension[] = [highlightSyntax, wikilinkSyntax];

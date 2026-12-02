import type { MarkdownExtension } from "@lezer/markdown";
import { highlightSyntax } from "./highlight.ts";

export { highlightSyntax };

/** Markdown grammar extensions Live Preview renderers need, for the editor's `markdown({ extensions })`. */
export const livePreviewMarkdown: MarkdownExtension[] = [highlightSyntax];

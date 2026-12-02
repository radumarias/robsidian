import type { SyntaxRenderer } from "../registry.ts";
import { emphasisRenderer } from "./emphasis.ts";
import { headingRenderer } from "./headings.ts";
import { blockMathRenderer, inlineMathRenderer } from "./math.ts";
import { mermaidRenderer } from "./mermaid.ts";

export { blockMathRenderer, emphasisRenderer, headingRenderer, inlineMathRenderer, mermaidRenderer };

/** The renderers the editor installs. Each Live Preview row adds its own here. */
export const defaultRenderers: readonly SyntaxRenderer[] = [headingRenderer, emphasisRenderer, inlineMathRenderer, blockMathRenderer, mermaidRenderer];

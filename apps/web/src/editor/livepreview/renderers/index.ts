import type { SyntaxRenderer } from "../registry.ts";
import { emphasisRenderer } from "./emphasis.ts";
import { headingRenderer } from "./headings.ts";

export { emphasisRenderer, headingRenderer };

/** The renderers the editor installs. Each Live Preview row adds its own here. */
export const defaultRenderers: readonly SyntaxRenderer[] = [headingRenderer, emphasisRenderer];

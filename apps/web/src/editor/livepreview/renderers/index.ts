import type { SyntaxRenderer } from "../registry.ts";
import { emphasisRenderer } from "./emphasis.ts";
import { headingRenderer } from "./headings.ts";
import { tableRenderer } from "./tables.ts";

export { emphasisRenderer, headingRenderer, tableRenderer };

/** The renderers the editor installs. Each Live Preview row adds its own here. */
export const defaultRenderers: readonly SyntaxRenderer[] = [headingRenderer, emphasisRenderer, tableRenderer];

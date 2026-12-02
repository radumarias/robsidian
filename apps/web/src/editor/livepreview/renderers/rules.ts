import type { SyntaxRenderer } from "../registry.ts";
import { LivePreviewWidget } from "../widget.ts";

/** A horizontal line across the editor's column. */
class RuleWidget extends LivePreviewWidget {
  readonly key = "hr";
  toDOM(): HTMLElement {
    const el = document.createElement("span");
    el.className = "cm-lp-hr";
    el.setAttribute("role", "separator");
    return el;
  }
}

/** `---`, `***`, `___`: drawn as a line, shown as typed while the cursor is on it. */
export const horizontalRuleRenderer: SyntaxRenderer = {
  name: "horizontal-rule",
  nodes: ["HorizontalRule"],
  reveal: "lines",
  render(ref, cx) {
    // `---` on the first line opens front matter, not a rule.
    if (ref.from === 0) return;
    if (cx.revealed) cx.mark(ref.from, ref.to, "cm-lp-hr-source");
    else cx.replace(ref.from, ref.to, new RuleWidget());
  },
};

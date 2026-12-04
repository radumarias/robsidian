// The mindmap of a note, as Mermaid `mindmap` text built from its outline. No React and no core
// here, so it is tested on its own (`mindmapModel.test.ts`). Pele draws the text (`MindmapPanel`).
import type { Heading } from "../core/protocol.gen.ts";

/**
 * Text that is safe inside a quoted Mermaid mindmap node, `["..."]`. A quote cannot be escaped with
 * a backslash there, so the characters that would end or alter the node are written as Mermaid
 * entity codes (`#quot;`). Brackets, parentheses and emoji are kept: inside quotes they are text.
 * Line breaks become spaces.
 */
export function escapeNodeText(text: string): string {
  return text
    .replace(/[\r\n\u2028\u2029]+/g, " ")
    .replace(/#/g, "#35;")
    .replace(/&/g, "#amp;")
    .replace(/</g, "#lt;")
    .replace(/>/g, "#gt;")
    .replace(/"/g, "#quot;")
    .trim();
}

/**
 * Mermaid `mindmap` text for a note: the note's name is the root and each heading is a node.
 * A heading nests under the nearest earlier heading with a lower level, so a skipped level
 * (an H1 followed by an H3) nests one step down, not two, and a deeper heading that comes first
 * sits at the top. Only headings are used: list items are not in the index the outline comes from.
 * Returns null when the note has no headings, so the view shows a message and no lone root.
 */
export function mindmapSource(name: string, headings: readonly Heading[]): string | null {
  if (headings.length === 0) return null;
  const lines = ["mindmap", `  root(("${escapeNodeText(name) || "Note"}"))`];
  const stack: number[] = [];
  headings.forEach((h, i) => {
    while (stack.length > 0 && (stack[stack.length - 1] ?? 0) >= h.level) stack.pop();
    stack.push(h.level);
    lines.push(`${"  ".repeat(stack.length + 1)}n${i}["${escapeNodeText(h.text) || "(untitled)"}"]`);
  });
  return lines.join("\n") + "\n";
}

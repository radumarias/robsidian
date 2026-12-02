import type { Text } from "@codemirror/state";
import type { SyntaxNode } from "@lezer/common";
import { linkNode } from "../../links/nodes.ts";
import { resolutionOf, resolutions } from "../../links/state.ts";
import type { SyntaxRenderer } from "../registry.ts";
import { embedWidget } from "./embed-widgets.ts";

/**
 * Whether an embed is the only thing on its line, in a paragraph of the document itself (not
 * in a list or a quote, whose lines carry markers): then it is drawn as a block.
 */
export function isBlockEmbed(doc: Text, node: SyntaxNode): boolean {
  const para = node.parent;
  if (para?.name !== "Paragraph" || para.parent?.name !== "Document") return false;
  const line = doc.lineAt(node.from);
  return node.to <= line.to && line.text.trim() === doc.sliceString(node.from, node.to);
}

/**
 * An embed alone on its line becomes a block: a note's text, an image on its own line, or a
 * box for a file that is only named. It is found through its paragraph (a leaf block, which the
 * block walk visits anyway) and only for paragraphs that hold `![[`, so ordinary text costs a
 * test on its text and nothing more. The paragraph is revealed as a whole: with the cursor on
 * any of its lines, its embeds show as text.
 */
export const embedBlockRenderer: SyntaxRenderer = {
  name: "embed-block",
  nodes: ["Paragraph"],
  kind: "block",
  reveal: "lines",
  select: (node, doc) => doc.sliceString(node.from, node.to).includes("![["),
  render(ref, cx) {
    if (cx.revealed) return;
    const doc = cx.state.doc;
    const revision = cx.state.field(resolutions, false)?.revision ?? 0;
    for (let child = ref.node.firstChild; child; child = child.nextSibling) {
      if (child.name !== "WikiEmbed" || !isBlockEmbed(doc, child)) continue;
      const link = linkNode(cx.state, child);
      if (!link?.wiki) continue;
      const line = doc.lineAt(child.from);
      cx.replaceBlock(line.from, line.to, embedWidget(cx.state, link.target, link.wiki, resolutionOf(cx.state, link.target), revision, true));
    }
  },
};

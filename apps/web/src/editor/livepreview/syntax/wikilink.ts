import type { MarkdownConfig } from "@lezer/markdown";
import { tags } from "@lezer/highlight";

const BANG = 33;
const OPEN = 91;
const CLOSE = 93;
const NEWLINE = 10;

/**
 * Obsidian's `[[wikilinks]]` and `![[embeds]]` as a Markdown extension: a `WikiLink` or
 * `WikiEmbed` node whose first and last children are `WikiLinkMark`s (`[[` or `![[`, and `]]`).
 * What is between the marks is plain text for the renderers to split (`links/parse.ts`).
 *
 * As in Obsidian, the link ends at the first `]]`, stays on one line, and is not empty. It runs
 * before the CommonMark link and image parsers, so `![[x]]` is never an image. Code and
 * escapes never reach it (`\[[x]]` is text).
 */
export const wikilinkSyntax: MarkdownConfig = {
  defineNodes: [
    { name: "WikiLink", style: { "WikiLink/...": tags.link } },
    { name: "WikiEmbed", style: { "WikiEmbed/...": tags.link } },
    { name: "WikiLinkMark", style: tags.processingInstruction },
  ],
  parseInline: [
    {
      name: "WikiLink",
      before: "Escape",
      parse(cx, next, pos) {
        const embed = next === BANG;
        const open = embed ? pos + 1 : pos;
        if ((!embed && next !== OPEN) || cx.char(open) !== OPEN || cx.char(open + 1) !== OPEN) return -1;
        let i = open + 2;
        let blank = true;
        for (;; i++) {
          const ch = cx.char(i);
          if (ch < 0 || ch === NEWLINE) return -1;
          if (ch === CLOSE && cx.char(i + 1) === CLOSE) break;
          if (ch !== 32 && ch !== 9) blank = false;
        }
        if (blank) return -1;
        return cx.addElement(
          cx.elt(embed ? "WikiEmbed" : "WikiLink", pos, i + 2, [cx.elt("WikiLinkMark", pos, open + 2), cx.elt("WikiLinkMark", i, i + 2)]),
        );
      },
    },
  ],
};

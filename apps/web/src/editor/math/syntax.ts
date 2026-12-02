import type { BlockContext, Element, InlineContext, Line, MarkdownConfig } from "@lezer/markdown";

/**
 * Obsidian's math syntax as a Lezer Markdown extension. The base parser has no math node.
 *
 * - `InlineMath`: `$x^2$` or `$$x^2$$` inside a paragraph, on one line. Children: a
 *   `MathMark` for each delimiter.
 * - `BlockMath`: a line that starts with `$$`, up to the line that ends with `$$`. It may also
 *   sit on one line (`$$ x $$`). Children: a `MathMark` for the opening and one for the
 *   closing `$$`. Unclosed, it ends at the next blank line or the end of its container and
 *   has only the opening mark, which is how a renderer tells it is not math. A stray `$$`
 *   therefore cannot swallow the rest of a note, and math cannot contain a blank line.
 *
 * The rules that keep prose with dollar signs out of it, as in Obsidian:
 * - the opening `$` is followed by something that is not a space, and the closing `$` is
 *   preceded by something that is not a space and followed by something that is not a
 *   digit, so "costs $5 and $10" is text;
 * - single-dollar math holds no other unescaped `$`: the first one must close it, or there
 *   is no math, so "$10 and $x$" is "$10 and " followed by the formula `x`;
 * - `\$` is a literal dollar: the Escape parser takes the pair before this one sees it, and
 *   inside a formula the backslash skips the next character;
 * - code never reaches it: inline code is parsed first, and fenced code is another block.
 */
const DOLLAR = 36;
const BACKSLASH = 92;

function isSpace(code: number): boolean {
  return code === 32 || code === 9 || code === 10 || code === 13;
}

function isDigit(code: number): boolean {
  return code >= 48 && code <= 57;
}

/** Where the closing delimiter of math that opens at 0 with `n` dollars begins in `text`, or -1. */
export function findInlineClose(text: string, n: 1 | 2): number {
  if (text.length <= n || isSpace(text.charCodeAt(n))) return -1;
  for (let i = n; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c === 10) return -1;
    if (c === BACKSLASH) {
      i++;
      continue;
    }
    if (c !== DOLLAR || (n === 2 && text.charCodeAt(i + 1) !== DOLLAR)) continue;
    return isSpace(text.charCodeAt(i - 1)) || isDigit(text.charCodeAt(i + n)) ? -1 : i;
  }
  return -1;
}

function inlineMath(cx: InlineContext, next: number, pos: number): number {
  if (next !== DOLLAR) return -1;
  const n = cx.char(pos + 1) === DOLLAR ? 2 : 1;
  const close = findInlineClose(cx.slice(pos, cx.end), n);
  if (close < 0) return -1;
  const end = pos + close + n;
  return cx.addElement(cx.elt("InlineMath", pos, end, [cx.elt("MathMark", pos, pos + n), cx.elt("MathMark", end - n, end)]));
}

/** Where a closing `$$` begins when the line's last characters, trailing space aside, are `$$`; else -1. */
function closeOfLine(text: string, from: number): number {
  let end = text.length;
  while (end > from && isSpace(text.charCodeAt(end - 1))) end--;
  return end - 2 >= from && text.charCodeAt(end - 1) === DOLLAR && text.charCodeAt(end - 2) === DOLLAR ? end - 2 : -1;
}

function blockMath(cx: BlockContext, line: Line): boolean {
  if (line.indent >= 4 || line.next !== DOLLAR || line.text.charCodeAt(line.pos + 1) !== DOLLAR) return false;
  const base = cx.lineStart;
  const first = base + line.pos;
  const marks: Element[] = [cx.elt("MathMark", first, first + 2)];
  const text = line.text;
  const inner = text.indexOf("$$", line.pos + 2);
  if (inner >= 0) {
    // `$$ x $$` alone on a line. With text after the closing `$$` it is inline math in a
    // paragraph (`$$x$$ is the formula`) and the inline parser takes it.
    if (closeOfLine(text, line.pos + 2) !== inner) return false;
    marks.push(cx.elt("MathMark", base + inner, base + inner + 2));
    cx.nextLine();
    cx.addElement(cx.elt("BlockMath", first, base + inner + 2, marks));
    return true;
  }
  let end = base + text.length;
  while (cx.nextLine() && line.next >= 0) {
    end = cx.lineStart + line.text.length;
    const close = closeOfLine(line.text, line.pos);
    if (close >= 0) {
      marks.push(cx.elt("MathMark", cx.lineStart + close, cx.lineStart + close + 2));
      end = cx.lineStart + close + 2;
      cx.nextLine();
      break;
    }
  }
  cx.addElement(cx.elt("BlockMath", first, end, marks));
  return true;
}

export const mathSyntax: MarkdownConfig = {
  defineNodes: [{ name: "BlockMath", block: true }, "InlineMath", "MathMark"],
  parseBlock: [
    {
      name: "BlockMath",
      parse: blockMath,
      // A `$$` line ends a paragraph, as a fence does.
      endLeaf: (_cx, line) => line.indent < 4 && line.next === DOLLAR && line.text.charCodeAt(line.pos + 1) === DOLLAR,
      before: "FencedCode",
    },
  ],
  parseInline: [{ name: "InlineMath", parse: inlineMath, before: "Emphasis" }],
};

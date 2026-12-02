import type { Text } from "@codemirror/state";
import type { SyntaxNode } from "@lezer/common";

/** The end of the spaces and tabs that start at `pos`, not going past `limit`. */
export function skipSpaces(doc: Text, pos: number, limit: number): number {
  let end = pos;
  while (end < limit) {
    const ch = doc.sliceString(end, end + 1);
    if (ch !== " " && ch !== "\t") break;
    end++;
  }
  return end;
}

/** The children of `node` with this name, in order. */
export function childrenNamed(node: SyntaxNode, name: string): SyntaxNode[] {
  const out: SyntaxNode[] = [];
  for (let c = node.firstChild; c; c = c.nextSibling) if (c.name === name) out.push(c);
  return out;
}

/** How many ancestors of `node` have this name. */
export function depthOf(node: SyntaxNode, name: string): number {
  let n = 0;
  for (let p = node.parent; p; p = p.parent) if (p.name === name) n++;
  return n;
}

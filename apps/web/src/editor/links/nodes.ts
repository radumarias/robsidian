// Finding the links in a note's syntax tree, and what each one names.
import { syntaxTree } from "@codemirror/language";
import type { EditorState } from "@codemirror/state";
import type { SyntaxNode } from "@lezer/common";
import type { LinkTarget } from "../../core/protocol.gen.ts";
import { parseMarkdownDestination, parseWikiInner, targetKey, type WikiInner } from "./parse.ts";

/** A link or embed in the text and what it names. */
export interface LinkNode {
  kind: "wiki" | "embed" | "markdown";
  from: number;
  to: number;
  target: LinkTarget;
  key: string;
  /** Wikilinks and embeds: the parts of the text between the brackets, and where it starts. */
  wiki: WikiInner | null;
  innerFrom: number;
  innerTo: number;
}

/** The link a syntax node is, or `null` for any other node or a link that names nothing. */
export function linkNode(state: EditorState, node: SyntaxNode): LinkNode | null {
  if (node.name === "WikiLink" || node.name === "WikiEmbed") {
    const open = node.firstChild;
    const close = node.lastChild;
    if (!open || !close || open === close) return null;
    const innerFrom = open.to;
    const innerTo = close.from;
    const wiki = parseWikiInner(state.sliceDoc(innerFrom, innerTo));
    if (!wiki) return null;
    return { kind: node.name === "WikiEmbed" ? "embed" : "wiki", from: node.from, to: node.to, target: wiki.target, key: targetKey(wiki.target), wiki, innerFrom, innerTo };
  }
  if (node.name === "Link") {
    // `[text](destination)`; a reference link has no URL child.
    const url = node.getChild("URL");
    if (!url) return null;
    const target = parseMarkdownDestination(state.sliceDoc(url.from, url.to));
    if (!target) return null;
    return { kind: "markdown", from: node.from, to: node.to, target, key: targetKey(target), wiki: null, innerFrom: url.from, innerTo: url.to };
  }
  return null;
}

/** Every distinct target the note's links name, by key. */
export function collectTargets(state: EditorState): Map<string, LinkTarget> {
  const out = new Map<string, LinkTarget>();
  syntaxTree(state).iterate({
    enter: (ref) => {
      if (ref.name !== "WikiLink" && ref.name !== "WikiEmbed" && ref.name !== "Link") return undefined;
      const link = linkNode(state, ref.node);
      if (link && !out.has(link.key)) out.set(link.key, link.target);
      return false;
    },
  });
  return out;
}

/** The link at `pos`, if `pos` is on one. */
export function linkAt(state: EditorState, pos: number): LinkNode | null {
  const tree = syntaxTree(state);
  for (const side of [-1, 1] as const) {
    for (let node: SyntaxNode | null = tree.resolveInner(pos, side); node; node = node.parent) {
      const link = linkNode(state, node);
      if (link && link.from <= pos && pos <= link.to) return link;
      if (node.name === "Paragraph" || node.name === "Document") break;
    }
  }
  return null;
}

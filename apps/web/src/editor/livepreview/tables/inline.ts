// Inline Markdown inside a rendered table cell: emphasis, code, strikethrough, links, escapes,
// `<br>` and wikilinks. A cell is its own tiny document, so the view's inline renderers do
// not reach it; this draws the same subset by hand. Wikilinks are found here with a pattern
// (and `\|` or `|` splits the alias) until the Markdown grammar has a wikilink node.

import { GFM, parser as baseParser } from "@lezer/markdown";
import type { SyntaxNode } from "@lezer/common";

const parser = baseParser.configure(GFM);

/** One private-use character stands for each wikilink while the cell is parsed. */
const PLACEHOLDER_BASE = 0xe100;
const MAX_WIKILINKS = 0x1000;

export interface Wikilink {
  readonly target: string;
  readonly alias: string | null;
}

/** The text of a wikilink as shown: its alias, else its target. */
export function wikilinkLabel(link: Wikilink): string {
  return (link.alias ?? link.target).replace(/\\\|/g, "|");
}

function parseWikilink(inner: string): Wikilink {
  // In a table the alias separator is written `\|`; a bare `|` reads the same way here.
  const bar = inner.indexOf("|");
  if (bar < 0) return { target: inner.trim(), alias: null };
  return { target: inner.slice(0, bar).replace(/\\$/, "").trim(), alias: inner.slice(bar + 1).trim() };
}

/** Replace wikilinks outside inline code by placeholder characters. */
function extractWikilinks(text: string): { text: string; links: Wikilink[] } {
  if (!text.includes("[[")) return { text, links: [] };
  const code: [number, number][] = [];
  parser.parse(text).iterate({
    enter: (n) => {
      if (n.name === "InlineCode") code.push([n.from, n.to]);
    },
  });
  const links: Wikilink[] = [];
  const out = text.replace(/\[\[([^\][\n]+?)\]\]/g, (m, inner: string, at: number) => {
    if (links.length >= MAX_WIKILINKS || code.some(([f, t]) => at >= f && at < t)) return m;
    links.push(parseWikilink(inner));
    return String.fromCharCode(PLACEHOLDER_BASE + links.length - 1);
  });
  return { text: out, links };
}

/** Build the DOM for the inline Markdown of one table cell. */
export function renderCell(doc: Document, source: string): Node[] {
  const { text, links } = extractWikilinks(source);
  const tree = parser.parse(text);
  const out: Node[] = [];

  /** Append plain text, turning placeholder characters back into wikilinks. */
  const addText = (into: Node[], s: string) => {
    let buf = "";
    const flush = () => {
      if (buf) into.push(doc.createTextNode(buf));
      buf = "";
    };
    for (const ch of s) {
      const code = ch.codePointAt(0)!;
      const link = code >= PLACEHOLDER_BASE && code < PLACEHOLDER_BASE + MAX_WIKILINKS ? links[code - PLACEHOLDER_BASE] : undefined;
      if (link) {
        flush();
        const a = doc.createElement("span");
        a.className = "cm-lp-wikilink";
        a.textContent = wikilinkLabel(link);
        into.push(a);
      } else buf += ch;
    }
    flush();
  };

  const element = (tag: string, cls: string | null, children: Node[]): Node => {
    const el = doc.createElement(tag);
    if (cls) el.className = cls;
    for (const c of children) el.appendChild(c);
    return el;
  };

  /** Children of `node` between `from` and `to`, with text in the gaps. */
  const walk = (node: SyntaxNode, from: number, to: number, skip: (n: SyntaxNode) => boolean = () => false): Node[] => {
    const into: Node[] = [];
    let pos = from;
    for (let child = node.firstChild; child; child = child.nextSibling) {
      if (child.from < from || child.to > to) continue;
      if (child.from > pos) addText(into, text.slice(pos, child.from));
      if (!skip(child)) into.push(...nodeToDom(child));
      pos = child.to;
    }
    if (pos < to) addText(into, text.slice(pos, to));
    return into;
  };

  const marks = (n: SyntaxNode) => n.name === "EmphasisMark" || n.name === "StrikethroughMark" || n.name === "CodeMark" || n.name === "LinkMark";

  const nodeToDom = (n: SyntaxNode): Node[] => {
    switch (n.name) {
      case "Emphasis":
        return [element("em", null, walk(n, n.from, n.to, marks))];
      case "StrongEmphasis":
        return [element("strong", null, walk(n, n.from, n.to, marks))];
      case "Strikethrough":
        return [element("del", null, walk(n, n.from, n.to, marks))];
      case "InlineCode": {
        let from = n.from;
        let to = n.to;
        const first = n.firstChild;
        const last = n.lastChild;
        if (first?.name === "CodeMark") from = first.to;
        if (last?.name === "CodeMark" && last !== first) to = last.from;
        // Inside a table, GFM reads `\|` in code as a pipe.
        const code = doc.createElement("code");
        code.textContent = text.slice(from, to).replace(/\\\|/g, "|").trim();
        return [code];
      }
      case "Escape":
        return [doc.createTextNode(text.slice(n.from + 1, n.to))];
      case "Link": {
        const labels = n.getChildren("LinkMark");
        const open = labels[0];
        const close = labels[1];
        const inner = open && close ? walk(n, open.to, close.from, marks) : walk(n, n.from, n.to, marks);
        return [element("span", "cm-lp-link", inner)];
      }
      case "Image": {
        const labels = n.getChildren("LinkMark");
        const open = labels[0];
        const close = labels[1];
        const alt = open && close ? text.slice(open.to, close.from) : "";
        return [element("span", "cm-lp-image", [doc.createTextNode(alt)])];
      }
      case "URL":
      case "Autolink":
        return [element("span", "cm-lp-link", [doc.createTextNode(text.slice(n.from, n.to).replace(/^<|>$/g, ""))])];
      case "HTMLTag": {
        const tag = text.slice(n.from, n.to);
        if (/^<br\s*\/?>$/i.test(tag)) return [doc.createElement("br")];
        return [doc.createTextNode(tag)];
      }
      default:
        return [element("span", null, walk(n, n.from, n.to))];
    }
  };

  // The cell is one paragraph; anything else (a stray list marker) is shown as plain text.
  const top = tree.topNode;
  if (top.firstChild?.name === "Paragraph" && top.firstChild.to >= text.length) {
    out.push(...walk(top.firstChild, top.firstChild.from, top.firstChild.to));
  } else addText(out, text);
  return out;
}

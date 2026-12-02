import { GFM, parser as base } from "@lezer/markdown";
import { describe, expect, it } from "vitest";
import { wikilinkSyntax } from "./wikilink.ts";

const parser = base.configure([GFM, wikilinkSyntax]);

/** `Name[from,to]` for every wikilink node, with the text it covers. */
function links(doc: string): string[] {
  const out: string[] = [];
  parser.parse(doc).iterate({
    enter: (n) => {
      if (n.name === "WikiLink" || n.name === "WikiEmbed") out.push(`${n.name}:${doc.slice(n.from, n.to)}`);
    },
  });
  return out;
}

describe("wikilink grammar", () => {
  it("finds links and embeds in a line", () => {
    expect(links("a [[one]] b ![[two.png|300]] c [[three#H|alias]]")).toEqual(["WikiLink:[[one]]", "WikiEmbed:![[two.png|300]]", "WikiLink:[[three#H|alias]]"]);
  });

  it("is not an image or a link of its own", () => {
    const names: string[] = [];
    parser.parse("![[a]] [[b]]").iterate({ enter: (n) => void names.push(n.name) });
    expect(names).not.toContain("Image");
    expect(names).not.toContain("Link");
  });

  it("has a mark at each end", () => {
    const marks: string[] = [];
    const doc = "![[a b]] [[c]]";
    parser.parse(doc).iterate({ enter: (n) => void (n.name === "WikiLinkMark" && marks.push(doc.slice(n.from, n.to))) });
    expect(marks).toEqual(["![[", "]]", "[[", "]]"]);
  });

  it("ends at the first ]] and stays on one line", () => {
    expect(links("[[a]]]")).toEqual(["WikiLink:[[a]]"]);
    expect(links("[[two\nlines]]")).toEqual([]);
    expect(links("[[open and no end")).toEqual([]);
  });

  it("needs something between the brackets", () => {
    expect(links("[[]] [[ ]] [[\t]]")).toEqual([]);
  });

  it("ignores escapes and code", () => {
    expect(links("\\[\\[esc]] `[[code]]`\n\n```\n[[fence]]\n```")).toEqual([]);
    expect(links("`x` [[real]]")).toEqual(["WikiLink:[[real]]"]);
  });

  it("works inside emphasis, lists and quotes", () => {
    expect(links("**[[bold]]**\n\n- [[item]]\n\n> [[quote]]")).toEqual(["WikiLink:[[bold]]", "WikiLink:[[item]]", "WikiLink:[[quote]]"]);
  });

  it("works in a table cell with an escaped pipe", () => {
    expect(links("| a | b |\n|---|---|\n| [[x\\|alias]] | ![[img.png\\|50]] |")).toEqual(["WikiLink:[[x\\|alias]]", "WikiEmbed:![[img.png\\|50]]"]);
  });

  it("leaves Markdown links and images alone", () => {
    expect(links("[a](b.md) ![i](p.png) [ref] [[w]]")).toEqual(["WikiLink:[[w]]"]);
  });
});

import { ensureSyntaxTree } from "@codemirror/language";
import { StateEffect, type EditorState } from "@codemirror/state";
import type { DecorationSet } from "@codemirror/view";
import { describe, expect, it } from "vitest";
import type { LinkTarget, ResolvedTarget } from "../../../core/protocol.gen.ts";
import { linkContext, type LinkHost } from "../../links/host.ts";
import { targetKey } from "../../links/parse.ts";
import { resolutions, setResolutions } from "../../links/state.ts";
import { stateFrom } from "../../testing.ts";
import { buildBlocks, buildInline, collectBlocks } from "../build.ts";
import { createRegistry } from "../registry.ts";
import { defaultRenderers } from "./index.ts";

const resolved = (path: string, fragment: "none" | "heading" | "missingHeading" = "none", id = 7): ResolvedTarget => ({
  resolution: { state: "resolved", id: id as never, path: path as never, fragment },
  range: null,
});
const unresolved: ResolvedTarget = { resolution: { state: "unresolved" }, range: null };

const t = (path: string, heading: string | null = null, block: string | null = null): LinkTarget => ({ path, heading, block });

const noHost: LinkHost = {
  resolve: () => Promise.resolve([]),
  suggest: () => Promise.resolve([]),
  readText: () => Promise.resolve(""),
  readBytes: () => Promise.resolve(new Uint8Array()),
  query: () => Promise.resolve({ type: "hits", hits: [], truncated: false }),
  open: () => undefined,
  create: (p) => Promise.resolve(p),
  subscribe: () => () => undefined,
};

/** A state with the link context of `Home.md`, and these answers from the core. */
function withAnswers(marked: string, answers: [LinkTarget, ResolvedTarget][] = [], chain = ["Home.md"]): EditorState {
  let state = stateFrom(marked).update({
    effects: StateEffect.appendConfig.of([resolutions, linkContext.of({ path: chain[chain.length - 1]!, host: () => noHost, chain })]),
  }).state;
  state = state.update({ effects: setResolutions.of({ map: new Map(answers.map(([k, v]) => [targetKey(k), v])), revision: 0 }) }).state;
  return state;
}

function widgetText(deco: { widget?: { toDOM(): HTMLElement } }): string {
  const el = deco.widget!.toDOM();
  return el.textContent || el.className.replace(/cm-lp-/g, "");
}

interface Shown {
  text: string;
  marks: string[];
}

/** What a reader sees of the inline decorations: hidden ranges removed, widgets as `[text]`. */
function inline(state: EditorState): Shown {
  const doc = state.doc.toString();
  const tree = ensureSyntaxTree(state, doc.length, 5000)!;
  const set: DecorationSet = buildInline(state, tree, createRegistry(defaultRenderers), [{ from: 0, to: doc.length }]);
  const cuts: [number, number, string][] = [];
  const marks: [number, string][] = [];
  set.between(0, doc.length, (from, to, deco) => {
    const spec = deco.spec as { widget?: { toDOM(): HTMLElement }; class?: string };
    if (spec.widget) cuts.push([from, to, `[${widgetText(spec as never)}]`]);
    else if (spec.class && to > from) marks.push([from, `${spec.class}:${doc.slice(from, to)}`]);
    else if (!spec.class) cuts.push([from, to, ""]);
  });
  cuts.sort((a, b) => a[0] - b[0]);
  let text = "";
  let at = 0;
  for (const [from, to, insert] of cuts) {
    if (from < at) continue;
    text += doc.slice(at, from) + insert;
    at = to;
  }
  text += doc.slice(at);
  marks.sort((a, b) => a[0] - b[0]);
  return { text, marks: marks.map((m) => m[1]) };
}

const shown = (marked: string, answers?: [LinkTarget, ResolvedTarget][]) => inline(withAnswers(marked, answers)).text;

describe("wikilinks", () => {
  it("show the alias, or the target, and hide the brackets", () => {
    expect(shown("see [[Note]] ¦")).toBe("see Note ");
    expect(shown("see [[Dir/Note|Shown]] ¦")).toBe("see Shown ");
    expect(shown("[[Note#Head]] ¦")).toBe("Note[ > ]Head ");
    expect(shown("[[Note#^b1]] ¦")).toBe("Note[ > ]^b1 ");
    expect(shown("[[#Head]] ¦")).toBe("Head ");
    expect(shown("| [[a\\|b]] |\n¦")).toBe("| b |\n");
  });

  it("show their text while the cursor touches them", () => {
    expect(shown("see [[No¦te|Shown]] now")).toBe("see [[Note|Shown]] now");
    expect(shown("see [[Note]]¦ now")).toBe("see [[Note]] now");
    expect(shown("see [[Note]] ¦now")).toBe("see Note now");
  });

  it("are links in style, and dashed when the core says there is no such note", () => {
    const answers: [LinkTarget, ResolvedTarget][] = [[t("Here"), resolved("Here.md")], [t("Gone"), unresolved]];
    const r = inline(withAnswers("[[Here]] [[Gone]] [[Unknown]] ¦", answers));
    expect(r.marks).toEqual(["cm-lp-wikilink:Here", "cm-lp-wikilink cm-lp-unresolved:Gone", "cm-lp-wikilink:Unknown"]);
  });

  it("with a heading that is missing are still resolved (the note is there)", () => {
    const r = inline(withAnswers("[[Here#Nope]] ¦", [[t("Here", "Nope"), resolved("Here.md", "missingHeading")]]));
    expect(r.marks).toEqual(["cm-lp-wikilink:Here#Nope"]);
  });

  it("are drawn the same with no link context at all", () => {
    expect(inline(stateFrom("[[Note|Shown]] ¦")).text).toBe("Shown ");
  });

  it("dim the Markdown links to notes that are not there", () => {
    const r = inline(withAnswers("[a](Gone.md) [b](Here.md) [c](https://x.org) ¦", [[t("Gone.md"), unresolved], [t("Here.md"), resolved("Here.md")]]));
    expect(r.marks.filter((m) => m.includes("unresolved"))).toEqual(["cm-lp-unresolved:a"]);
  });
});

describe("embeds in a line of text", () => {
  it("draw an image in place and a note as a small box", () => {
    const answers: [LinkTarget, ResolvedTarget][] = [[t("pic.png"), resolved("Media/pic.png")], [t("Other"), resolved("Other.md")], [t("doc.pdf"), resolved("doc.pdf")], [t("gone.png"), unresolved]];
    expect(shown("a ![[pic.png|300]] b ![[Other]] c ![[doc.pdf]] d ![[gone.png]] ¦", answers)).toBe("a [embed embed-image] b [Other] c [PDF: doc.pdf] d [gone.png] ");
  });

  it("show their text under the cursor", () => {
    expect(shown("a ![[pic.png¦]] b", [[t("pic.png"), resolved("pic.png")]])).toBe("a ![[pic.png]] b");
  });
});

describe("embeds alone on a line", () => {
  const registry = createRegistry(defaultRenderers);
  const blocks = (marked: string, answers: [LinkTarget, ResolvedTarget][] = [], chain?: string[]) => {
    const state = withAnswers(marked, answers, chain);
    const tree = ensureSyntaxTree(state, state.doc.length, 5000)!;
    const items = collectBlocks(tree, registry, state.doc).filter((i) => i.renderers.some((r) => r.renderer.name === "embed-block"));
    const set = buildBlocks(state, items);
    const out: string[] = [];
    set.between(0, state.doc.length, (from, to, deco) => {
      const spec = deco.spec as { widget?: { toDOM(): HTMLElement; constructor: { name: string } } };
      if (spec.widget) out.push(`${state.doc.sliceString(from, to)} -> ${spec.widget.constructor.name}`);
    });
    return { out, items: items.length };
  };

  it("become block widgets, one per line, only for paragraphs that hold an embed", () => {
    const text = "Some text\n\n![[Other]]\n\nMore text, no embeds\n\n![[pic.png]]\n![[doc.pdf]]\nand text\n\n¦end";
    const r = blocks(text, [[t("Other"), resolved("Other.md")], [t("pic.png"), resolved("pic.png")], [t("doc.pdf"), resolved("doc.pdf")]]);
    expect(r.items).toBe(2);
    expect(r.out).toEqual(["![[Other]] -> NoteEmbedWidget", "![[pic.png]] -> ImageWidget", "![[doc.pdf]] -> PlaceholderWidget"]);
  });

  it("are not blocks in a list, in a quote, or in the middle of a line", () => {
    expect(blocks("- ![[Other]]\n\n> ![[Other]]\n\ntext ![[Other]]\n\n¦", [[t("Other"), resolved("Other.md")]]).out).toEqual([]);
  });

  it("show their text while the cursor is in the paragraph", () => {
    expect(blocks("![[Other]]¦", [[t("Other"), resolved("Other.md")]]).out).toEqual([]);
  });

  it("say so when the note or the heading is not there", () => {
    const r = blocks("![[Gone]]\n\n![[Here#Nope]]\n\n¦", [[t("Gone"), unresolved], [t("Here", "Nope"), resolved("Here.md", "missingHeading")]]);
    expect(r.out).toEqual(["![[Gone]] -> PlaceholderWidget", "![[Here#Nope]] -> PlaceholderWidget"]);
  });

  it("refuse a note that embeds itself and a chain that is too long", () => {
    expect(blocks("![[Home]]\n\n¦", [[t("Home"), resolved("Home.md")]]).out).toEqual(["![[Home]] -> PlaceholderWidget"]);
    expect(blocks("![[C]]\n\n¦", [[t("C"), resolved("C.md")]], ["A.md", "B.md", "D.md"]).out).toEqual(["![[C]] -> PlaceholderWidget"]);
    expect(blocks("![[C]]\n\n¦", [[t("C"), resolved("C.md")]], ["A.md", "B.md"]).out).toEqual(["![[C]] -> NoteEmbedWidget"]);
  });

  it("wait for the core before drawing a note", () => {
    expect(blocks("![[Other]]\n\n¦").out).toEqual(["![[Other]] -> PlaceholderWidget"]);
  });
});

describe("the block walk", () => {
  it("is not slowed by notes without embeds", () => {
    const parts: string[] = [];
    for (let i = 0; parts.length < 10_000; i++) parts.push(`## Section ${i}`, "", `Some *text* and [[Link ${i}]] and **more**.`, "- item", "", "text", "");
    const state = stateFrom(parts.slice(0, 10_000).join("\n"));
    const tree = ensureSyntaxTree(state, state.doc.length, 60_000)!;
    const reg = createRegistry(defaultRenderers);
    const runs: number[] = [];
    for (let i = 0; i < 7; i++) {
      const t0 = performance.now();
      expect(collectBlocks(tree, reg, state.doc).some((x) => x.renderers.some((r) => r.renderer.name === "embed-block"))).toBe(false);
      runs.push(performance.now() - t0);
    }
    expect(runs.sort((a, b) => a - b)[3]!).toBeLessThan(40);
  });
});

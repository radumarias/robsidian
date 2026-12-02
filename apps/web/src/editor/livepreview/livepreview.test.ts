import { ensureSyntaxTree } from "@codemirror/language";
import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { EditorSelection, EditorState, type Extension } from "@codemirror/state";
import type { DecorationSet, EditorView } from "@codemirror/view";
import { afterEach, describe, expect, it } from "vitest";
import { createEditor } from "../create.ts";
import { stateFrom } from "../testing.ts";
import { buildInline, collectBlocks } from "./build.ts";
import { blockDecorations, isLivePreview, livePreview, livePreviewKeymap, toggleLivePreview } from "./plugin.ts";
import { createRegistry, registerRenderers, syntaxRenderers, type SyntaxRenderer } from "./registry.ts";
import { defaultRenderers, emphasisRenderer } from "./renderers/index.ts";
import { LivePreviewWidget } from "./widget.ts";

class TestWidget extends LivePreviewWidget {
  constructor(readonly key: string) {
    super();
  }
  toDOM(): HTMLElement {
    const el = document.createElement("div");
    el.textContent = this.key;
    return el;
  }
}

/**
 * The text a reader sees: hidden ranges removed, widgets shown as `[key]`. Line classes are
 * listed after the line as `{class}`.
 */
function view(doc: string, set: DecorationSet): string {
  const cut: [number, number, string][] = [];
  const lineClasses = new Map<number, string[]>();
  set.between(0, doc.length, (from, to, deco) => {
    const spec = deco.spec as { widget?: TestWidget; class?: string; attributes?: unknown };
    if (from === to && !spec.widget && spec.class) {
      const list = lineClasses.get(from) ?? [];
      list.push(spec.class);
      lineClasses.set(from, list);
    } else if (spec.widget || (deco as { point?: boolean }).point) {
      cut.push([from, to, spec.widget ? `[${spec.widget.key}]` : ""]);
    }
  });
  let out = "";
  let at = 0;
  let lineStart = 0;
  const flushLine = (end: number) => {
    const cls = lineClasses.get(lineStart);
    if (cls) out += ` {${cls.join(" ")}}`;
    lineStart = end + 1;
  };
  cut.sort((a, b) => a[0] - b[0]);
  for (const [from, to, insert] of cut) {
    if (from < at) continue;
    for (let i = at; i < from; i++) {
      if (doc[i] === "\n") flushLine(i);
      out += doc[i];
    }
    for (let i = from; i < to; i++) if (doc[i] === "\n") flushLine(i);
    out += insert;
    at = to;
  }
  for (let i = at; i < doc.length; i++) {
    if (doc[i] === "\n") flushLine(i);
    out += doc[i];
  }
  flushLine(doc.length);
  return out;
}

function inline(marked: string, renderers: readonly SyntaxRenderer[] = defaultRenderers, ranges?: { from: number; to: number }[]): string {
  const state = stateFrom(marked);
  const doc = state.doc.toString();
  const tree = ensureSyntaxTree(state, doc.length, 5000)!;
  return view(doc, buildInline(state, tree, createRegistry(renderers), ranges ?? [{ from: 0, to: doc.length }]));
}

describe("registry", () => {
  const r = (name: string, nodes: string[], extra: Partial<SyntaxRenderer> = {}): SyntaxRenderer => ({ name, nodes, render: () => {}, ...extra });

  it("keys renderers by node name, split by kind, in registration order", () => {
    const a = r("a", ["Emphasis", "StrongEmphasis"]);
    const b = r("b", ["Emphasis"]);
    const c = r("c", ["FencedCode"], { kind: "block" });
    const reg = createRegistry([a, b, c]);
    expect(reg.inline.get("Emphasis")?.map((x) => x.renderer.name)).toEqual(["a", "b"]);
    expect(reg.inline.get("StrongEmphasis")?.map((x) => x.renderer.name)).toEqual(["a"]);
    expect(reg.inline.has("FencedCode")).toBe(false);
    expect(reg.block.get("FencedCode")?.map((x) => x.renderer.name)).toEqual(["c"]);
    expect(reg.size).toBe(3);
  });

  it("fills in defaults: inline reveals by node, block by lines", () => {
    const reg = createRegistry([r("i", ["Emphasis"]), r("b", ["Table"], { kind: "block" }), r("n", ["Task"], { reveal: "never" })]);
    expect(reg.inline.get("Emphasis")?.[0]).toMatchObject({ kind: "inline", reveal: "node" });
    expect(reg.block.get("Table")?.[0]).toMatchObject({ kind: "block", reveal: "lines" });
    expect(reg.inline.get("Task")?.[0]?.reveal).toBe("never");
  });

  it("lists a renderer once per node even if the name repeats", () => {
    expect(createRegistry([r("a", ["Emphasis", "Emphasis"])]).inline.get("Emphasis")).toHaveLength(1);
  });

  it("refuses a renderer with no node, and scanInline on an inline renderer", () => {
    expect(() => createRegistry([r("empty", [])])).toThrow(/names no node/);
    expect(() => createRegistry([r("x", ["Emphasis"], { scanInline: true })])).toThrow(/scanInline/);
    expect(createRegistry([r("x", ["Image"], { kind: "block", scanInline: true })]).scanInline).toBe(true);
  });

  it("combines everything registered through the facet, in precedence order", () => {
    const state = EditorState.create({
      extensions: [registerRenderers(r("one", ["Emphasis"]), r("two", ["Emphasis"])), syntaxRenderers.of(r("three", ["Emphasis"]))],
    });
    expect(state.facet(syntaxRenderers).inline.get("Emphasis")?.map((x) => x.renderer.name)).toEqual(["one", "two", "three"]);
  });
});

describe("inline rendering", () => {
  it("hides heading marks off the cursor line and keeps the line class", () => {
    expect(inline("# Title\n\ntext¦")).toBe("Title {cm-lp-heading cm-lp-h1}\n\ntext");
    expect(inline("### Three ###\n¦")).toBe("Three {cm-lp-heading cm-lp-h3}\n");
    expect(inline("# Ti¦tle\n\ntext")).toBe("# Title {cm-lp-heading cm-lp-h1}\n\ntext");
  });

  it("hides emphasis marks except on the element under the cursor", () => {
    expect(inline("¦a *it* and **bold** z")).toBe("a it and bold z");
    expect(inline("a *it* and **bo¦ld** z")).toBe("a it and **bold** z");
    expect(inline("a *it*¦ and **bold** z")).toBe("a *it* and bold z");
  });

  it("reveals each nested element on its own", () => {
    expect(inline("¦x **bold *both* bold** y")).toBe("x bold both bold y");
    expect(inline("x **bold *bo¦th* bold** y")).toBe("x **bold *both* bold** y");
  });

  it("applies each renderer's own rule on a shared line", () => {
    // The cursor on the heading line opens the `#`, but emphasis inside follows its own rule.
    expect(inline("# A *b* c¦")).toBe("# A b c {cm-lp-heading cm-lp-h1}");
  });

  it("renders only nodes in the given ranges", () => {
    const doc = "*a*\n\n*b*\n\n*c*\n¦";
    const b = doc.indexOf("*b*");
    expect(inline(doc, defaultRenderers, [{ from: b, to: b + 3 }])).toBe("*a*\n\nb\n\n*c*\n");
  });

  it("visits a node that spans two ranges once", () => {
    let calls = 0;
    const counter: SyntaxRenderer = { name: "count", nodes: ["Paragraph"], render: () => void calls++ };
    inline("one long paragraph\nthat goes on\n¦", [counter], [
      { from: 0, to: 5 },
      { from: 20, to: 25 },
    ]);
    expect(calls).toBe(1);
  });

  it("skips a node's children when the renderer returns false", () => {
    const stop: SyntaxRenderer = { name: "stop", nodes: ["StrongEmphasis"], render: () => false };
    // Either order: a `false` from any renderer of the node stops the descent.
    expect(inline("¦x **a *b* c**", [stop, emphasisRenderer])).toBe("x a *b* c");
    expect(inline("¦x **a *b* c**", [emphasisRenderer, stop])).toBe("x a *b* c");
    expect(inline("¦x **a *b* c**", [emphasisRenderer])).toBe("x a b c");
  });

  it("offers inline widgets and marks", () => {
    const w: SyntaxRenderer = {
      name: "w",
      nodes: ["InlineCode"],
      render: (n, cx) => {
        if (!cx.revealed) cx.replace(n.from, n.to, new TestWidget("code"));
        cx.mark(n.from, n.to, "x");
      },
    };
    expect(inline("¦a `c` b", [w])).toBe("a [code] b");
    expect(inline("a `c¦` b", [w])).toBe("a `c` b");
  });

  it("refuses block decorations from an inline renderer", () => {
    const bad: SyntaxRenderer = { name: "bad", nodes: ["Paragraph"], render: (n, cx) => cx.replaceBlock(n.from, n.to, new TestWidget("x")) };
    expect(() => inline("¦text", [bad])).toThrow(/bad: replaceBlock needs kind "block"/);
  });
});

// ---- Block renderers through the state field ----------------------------------------------------

const codeBlock: SyntaxRenderer = {
  name: "code-block",
  nodes: ["FencedCode"],
  kind: "block",
  render(n, cx) {
    if (!cx.revealed) cx.replaceBlock(n.from, n.to, new TestWidget(cx.state.doc.sliceString(n.from, n.to)));
  },
};

function blockState(marked: string, more: Extension = []): EditorState {
  const s = stateFrom(marked);
  return EditorState.create({
    doc: s.doc,
    selection: s.selection,
    extensions: [markdown({ base: markdownLanguage, addKeymap: false }), livePreview(), registerRenderers(codeBlock), more],
  });
}

const blockView = (state: EditorState) => view(state.doc.toString(), state.field(blockDecorations).decorations);
const DOC = "intro\n```\ncode\n```\nafter\n";

describe("block rendering", () => {
  it("replaces a block off the cursor and reveals it with the cursor inside", () => {
    expect(blockView(blockState(`¦${DOC}`))).toBe("intro\n[```\ncode\n```]\nafter\n");
    expect(blockView(blockState("intro\n```\nco¦de\n```\nafter\n"))).toBe(DOC);
    expect(blockView(blockState("intro\n```\ncode\n```¦\nafter\n"))).toBe(DOC);
  });

  it("rebuilds only when a reveal flips on a selection change", () => {
    let state = blockState(`¦${DOC}`);
    const before = state.field(blockDecorations);
    state = state.update({ selection: { anchor: 2 } }).state;
    expect(state.field(blockDecorations)).toBe(before);
    state = state.update({ selection: { anchor: DOC.indexOf("code") } }).state;
    expect(state.field(blockDecorations).decorations).not.toBe(before.decorations);
    expect(blockView(state)).toBe(DOC);
  });

  it("follows edits", () => {
    let state = blockState(`${DOC}¦`);
    state = state.update({ changes: { from: 0, insert: "```\nnew\n```\n" } }).state;
    expect(blockView(state)).toBe("[```\nnew\n```]\nintro\n[```\ncode\n```]\nafter\n");
    // Typed at the cursor, the new block starts at the cursor, so it stays revealed.
    state = state.update({ changes: { from: state.doc.length, insert: "```\nend" } }).state;
    expect(blockView(state)).toBe("[```\nnew\n```]\nintro\n[```\ncode\n```]\nafter\n```\nend");
  });

  it("does not look inside paragraphs unless asked", () => {
    const visited: string[] = [];
    const spy: SyntaxRenderer = { name: "spy", nodes: ["Emphasis", "Paragraph"], kind: "block", render: (n) => void visited.push(n.name) };
    const state = stateFrom("a *b* c\n¦");
    const tree = ensureSyntaxTree(state, state.doc.length, 5000)!;
    expect(collectBlocks(tree, createRegistry([spy])).map((i) => i.node.name)).toEqual(["Paragraph"]);
    const deep = { ...spy, scanInline: true };
    expect(collectBlocks(tree, createRegistry([deep])).map((i) => i.node.name)).toEqual(["Paragraph", "Emphasis"]);
  });

  it("walks a 10,000-line note within budget", () => {
    const parts: string[] = [];
    for (let i = 0; parts.length < 10_000; i++) parts.push(`## Section ${i}`, "", `Some *text* and **more** ${i}.`, "- item", "```", "code", "```", "");
    const doc = parts.slice(0, 10_000).join("\n");
    const state = EditorState.create({ doc, extensions: [markdown({ base: markdownLanguage })] });
    const tree = ensureSyntaxTree(state, doc.length, 60_000)!;
    const reg = createRegistry([codeBlock]);
    expect(collectBlocks(tree, reg).length).toBe(1250);
    const runs: number[] = [];
    for (let i = 0; i < 9; i++) {
      const t0 = performance.now();
      collectBlocks(tree, reg);
      runs.push(performance.now() - t0);
    }
    const median = runs.sort((a, b) => a - b)[4]!;
    // LP_BENCH=1 pnpm exec vitest run src/editor/livepreview --reporter=verbose prints it.
    if ((globalThis as { process?: { env: Record<string, string | undefined> } }).process?.env.LP_BENCH) console.log(`block walk over 10,000 lines: median ${median.toFixed(2)} ms`);
    // The budget in docs/design/live-preview.md is 2 ms; this bound only catches a walk that
    // goes quadratic or deep, without failing on a busy test machine.
    expect(median).toBeLessThan(25);
  });
});

describe("mode", () => {
  it("toggles between Live Preview and source mode, and source mode renders nothing", () => {
    let state = blockState(`¦${DOC}`);
    expect(isLivePreview(state)).toBe(true);
    toggleLivePreview({ state, dispatch: (tr) => (state = tr.state) });
    expect(isLivePreview(state)).toBe(false);
    expect(blockView(state)).toBe(DOC);
    toggleLivePreview({ state, dispatch: (tr) => (state = tr.state) });
    expect(blockView(state)).toBe("intro\n[```\ncode\n```]\nafter\n");
  });

  it("can start in source mode", () => {
    const state = EditorState.create({ extensions: [livePreview({ source: true })] });
    expect(isLivePreview(state)).toBe(false);
  });

  it("binds Mod-e", () => {
    expect(livePreviewKeymap.find((k) => k.key === "Mod-e")?.run).toBe(toggleLivePreview);
  });
});

describe("arrow keys into a rendered block", () => {
  const press = (key: string, marked: string): string => {
    let state = blockState(marked);
    const fake = { get state() { return state; }, dispatch: (spec: object) => (state = state.update(spec).state) } as unknown as EditorView;
    const handled = livePreviewKeymap.find((k) => k.key === key)!.run!(fake);
    return `${handled ? "handled" : "passed"} ${state.selection.main.head}`;
  };

  it("enters the block from the line above and below", () => {
    expect(press("ArrowDown", `intr¦o\n\`\`\`\ncode\n\`\`\`\nafter\n`)).toBe(`handled ${"intro\n".length + 3}`);
    expect(press("ArrowUp", `intro\n\`\`\`\ncode\n\`\`\`\naf¦ter\n`)).toBe(`handled ${"intro\n```\ncode\n".length + 2}`);
  });

  it("leaves other moves to the default keymap", () => {
    expect(press("ArrowDown", "intro\n```\ncode\n```\naf¦ter\n")).toMatch(/^passed/);
    expect(press("ArrowUp", "in¦tro\n```\ncode\n```\nafter\n")).toMatch(/^passed/);
    // Inside the block it is revealed, so moving out is a plain move.
    expect(press("ArrowDown", "intro\n```\ncode\n``¦`\nafter\n")).toMatch(/^passed/);
  });
});

describe("widgets", () => {
  it("are equal by class and key, so the DOM is reused", () => {
    class Other extends TestWidget {}
    expect(new TestWidget("a").eq(new TestWidget("a"))).toBe(true);
    expect(new TestWidget("a").eq(new TestWidget("b"))).toBe(false);
    expect(new TestWidget("a").eq(new Other("a"))).toBe(false);
  });
});

describe("in the editor", () => {
  let destroy: (() => void) | undefined;
  afterEach(() => destroy?.());

  it("hides syntax in the DOM away from the cursor and shows it in source mode", () => {
    const parent = document.createElement("div");
    document.body.append(parent);
    const editor = createEditor({ parent, doc: "# Title\n\nsome **bold** text\n" });
    destroy = () => {
      editor.destroy();
      parent.remove();
    };
    const lines = () => [...parent.querySelectorAll(".cm-line")].map((l) => l.textContent);
    expect(lines()).toEqual(["# Title", "", "some bold text", ""]);
    expect(parent.querySelector(".cm-editor")?.classList.contains("cm-live-preview")).toBe(true);
    editor.view.dispatch({ selection: EditorSelection.cursor(editor.view.state.doc.length) });
    expect(lines()).toEqual(["Title", "", "some bold text", ""]);
    expect(parent.querySelector(".cm-line")?.classList.contains("cm-lp-h1")).toBe(true);
    toggleLivePreview(editor.view);
    expect(lines()).toEqual(["# Title", "", "some **bold** text", ""]);
    expect(parent.querySelector(".cm-editor")?.classList.contains("cm-source-mode")).toBe(true);
  });
});

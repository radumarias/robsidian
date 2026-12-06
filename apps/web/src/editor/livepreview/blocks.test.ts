// P5-09d: the block state field, updated in place, must equal a rebuild from scratch after
// any edit, selection change or longer tree.
import { ensureSyntaxTree, syntaxTree } from "@codemirror/language";
import { EditorSelection, EditorState, type Transaction, type TransactionSpec } from "@codemirror/state";
import { Decoration, type DecorationSet } from "@codemirror/view";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { createEditor } from "../create.ts";
import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { languages } from "@codemirror/language-data";
import { mathSyntax } from "../math/syntax.ts";
import { livePreviewMarkdown } from "./syntax/index.ts";
import { buildBlocks, collectBlocks } from "./build.ts";
import { blockSpans } from "./blocks.ts";
import { blockDecorations, isLivePreview, livePreview, setLivePreview } from "./plugin.ts";
import { registerRenderers, syntaxRenderers, type SyntaxRenderer } from "./registry.ts";
import { defaultRenderers } from "./renderers/index.ts";

/** A block renderer with the `node` rule on nested nodes, to cover what the shipped ones do not. */
const listSpy: SyntaxRenderer = {
  name: "list-spy",
  nodes: ["ListItem", "Task"],
  kind: "block",
  reveal: "node",
  render(node, cx) {
    cx.line(node.from, cx.revealed ? "spy-open" : "spy");
    if (!cx.revealed && node.to > node.from + 1) cx.mark(node.from, node.from + 1, "spy-mark");
  },
};
/** One that looks inside paragraphs. */
const emSpy: SyntaxRenderer = { name: "em-spy", nodes: ["StrongEmphasis"], kind: "block", reveal: "never", scanInline: true, render: (n, cx) => cx.mark(n.from, n.to, "spy-strong") };

function make(doc: string, at = 0): EditorState {
  return EditorState.create({
    doc,
    selection: EditorSelection.cursor(Math.min(at, doc.length)),
    extensions: [
      markdown({ base: markdownLanguage, addKeymap: false, extensions: [...livePreviewMarkdown, mathSyntax], codeLanguages: languages }),
      livePreview(),
      registerRenderers(...defaultRenderers, listSpy, emSpy),
    ],
  });
}

type Entry = { from: number; to: number; value: Decoration };

function entries(set: DecorationSet): Entry[] {
  const out: Entry[] = [];
  for (const it = set.iter(); it.value; it.next()) out.push({ from: it.from, to: it.to, value: it.value });
  return out;
}

/** The same decorations, compared with their own `eq` (widgets are new objects each build). */
function sameSets(a: DecorationSet, b: DecorationSet): string | null {
  const x = entries(a);
  const y = entries(b);
  if (x.length !== y.length) return `${x.length} decorations, expected ${y.length}`;
  const used = new Set<number>();
  for (const e of x) {
    let found = -1;
    for (let k = 0; k < y.length; k++) {
      const f = y[k]!;
      if (!used.has(k) && f.from === e.from && f.to === e.to && f.value.eq(e.value)) {
        found = k;
        break;
      }
    }
    if (found < 0) return `no match for ${e.from}-${e.to} ${JSON.stringify(e.value.spec)}`;
    used.add(found);
  }
  return null;
}

/** What a rebuild from scratch gives for this state. */
function expected(state: EditorState): { set: DecorationSet; spans: string[] } {
  if (!isLivePreview(state)) return { set: Decoration.none, spans: [] };
  const items = collectBlocks(syntaxTree(state), state.facet(syntaxRenderers), state.doc);
  return { set: buildBlocks(state, items), spans: items.map((i) => `${i.node.from}-${i.node.to}`) };
}

function check(state: EditorState, note: string): void {
  const field = state.field(blockDecorations);
  const want = expected(state);
  const diff = sameSets(field.decorations, want.set);
  if (diff) throw new Error(`${note}: ${diff}\n--- doc ---\n${state.doc.toString()}`);
  expect([...blockSpans(field)].map((s) => `${s.from}-${s.to}`), note).toEqual(want.spans);
}

/** A small seeded generator, so a failure can be replayed. */
function rng(seed: number): () => number {
  let s = seed >>> 0 || 1;
  return () => {
    s ^= s << 13;
    s ^= s >>> 17;
    s ^= s << 5;
    return (s >>> 0) / 2 ** 32;
  };
}

const PIECES = [
  "# Heading",
  "Some *emphasis* and **strong** text",
  "```js\nconst x = 1;\n```",
  "```",
  "```mermaid\ngraph TD\nA-->B\n```",
  "| a | b |\n|---|---|\n| 1 | **2** |",
  "> [!note] Title\n> body line",
  "> [!tip]- Folded\n> hidden",
  "> plain quote",
  "- item\n- [ ] task\n  - nested **bold**",
  "1. one\n2. two",
  "$$\nx^2\n$$",
  "![[Some note]]",
  "Setext\n===",
  "---",
  "",
  "text",
  "    indented code",
  "<div>\nhtml\n</div>",
  "  | a | b |\n  |---|---|\n  | 1 | 2 |",
  "   ```\n   code\n   ```",
  "  > [!warning] Indented",
];

function randomDoc(next: () => number, blocks: number): string {
  const out: string[] = [];
  for (let i = 0; i < blocks; i++) out.push(PIECES[Math.floor(next() * PIECES.length)]!);
  return out.join("\n\n");
}

function randomStep(state: EditorState, next: () => number): { spec: TransactionSpec | null; what: string } {
  const len = state.doc.length;
  const pos = Math.floor(next() * (len + 1));
  const roll = next();
  if (roll < 0.3) {
    const piece = PIECES[Math.floor(next() * PIECES.length)]!;
    const text = next() < 0.5 ? `\n${piece}\n` : piece;
    return { spec: { changes: { from: pos, insert: text }, selection: EditorSelection.cursor(pos + text.length) }, what: `insert ${JSON.stringify(text)} at ${pos}` };
  }
  if (roll < 0.5) {
    const to = Math.min(len, pos + Math.floor(next() * 40));
    return { spec: { changes: { from: pos, to } }, what: `delete ${pos}-${to}` };
  }
  if (roll < 0.62) {
    const ch = ["`", ">", "|", "\n", "*", "$", "-", "#", " ", "x", " ", " "][Math.floor(next() * 12)]!;
    return { spec: { changes: { from: pos, insert: ch }, selection: EditorSelection.cursor(pos + 1) }, what: `type ${JSON.stringify(ch)} at ${pos}` };
  }
  if (roll < 0.72) {
    // Two changes at once, far apart.
    const other = Math.floor(next() * (len + 1));
    const [a, b] = pos < other ? [pos, other] : [other, pos];
    return { spec: { changes: [{ from: a, insert: "\n```\n" }, { from: b, insert: "x\n" }] }, what: `two changes at ${a} and ${b}` };
  }
  if (roll < 0.88) {
    const head = Math.floor(next() * (len + 1));
    const anchor = next() < 0.3 ? Math.floor(next() * (len + 1)) : head;
    return { spec: { selection: EditorSelection.single(anchor, head) }, what: `select ${anchor}-${head}` };
  }
  if (roll < 0.97) {
    // The background parse hands over a longer tree, as `forceParsing` and `parseAhead` do.
    ensureSyntaxTree(state, Math.floor(next() * (len + 1)), 50);
    return { spec: {}, what: "longer tree" };
  }
  return { spec: { effects: setLivePreview.of(next() < 0.7) }, what: "mode" };
}

describe("block decorations, updated in place", () => {
  it("equal a rebuild after random edits, selections and longer trees", () => {
    let steps = 0;
    for (let seed = 1; seed <= 40; seed++) {
      const next = rng(seed);
      // Long enough that the first tree is partial (CodeMirror parses 3,000 characters up front).
      let state = make(randomDoc(next, 60 + Math.floor(next() * 200)), 0);
      check(state, `seed ${seed} start`);
      for (let step = 0; step < 60; step++) {
        const { spec, what } = randomStep(state, next);
        if (!spec) continue;
        const tr: Transaction = state.update(spec);
        state = tr.state;
        check(state, `seed ${seed} step ${step}: ${what}`);
        steps++;
      }
    }
    expect(steps).toBeGreaterThan(2000);
  });

  it("keeps the groups before and after an edit", () => {
    const doc = Array.from({ length: 50 }, (_, i) => `\`\`\`\ncode ${i}\n\`\`\``).join("\n\n");
    let state = make(doc, 0);
    ensureSyntaxTree(state, doc.length, 5000);
    state = state.update({}).state;
    const before = state.field(blockDecorations).groups;
    expect(before.length).toBe(50);
    const at = doc.indexOf("code 25");
    state = state.update({ changes: { from: at, insert: "x" } }).state;
    const after = state.field(blockDecorations).groups;
    expect(after.length).toBe(50);
    // Reused before the edit; after it only moved.
    expect(after.slice(0, 24).every((g, i) => g === before[i])).toBe(true);
    expect(after.slice(27).every((g, i) => g.items === before[27 + i]!.items)).toBe(true);
    check(state, "after one edit");
  });

  it("re-renders only the new part of a longer tree", () => {
    const doc = Array.from({ length: 400 }, (_, i) => `| a | b |\n|---|---|\n| ${i} | x |`).join("\n\n");
    let state = make(doc, 0);
    const first = state.field(blockDecorations).groups;
    expect(syntaxTree(state).length).toBeLessThan(doc.length);
    ensureSyntaxTree(state, doc.length, 5000);
    state = state.update({}).state;
    const groups = state.field(blockDecorations).groups;
    expect(groups.length).toBe(400);
    const kept = groups.filter((g) => first.includes(g)).length;
    expect(kept).toBeGreaterThan(first.length - 3);
    check(state, "longer tree");
  });
});

describe("on a 10,000-line note", () => {
  it("a keystroke and a cursor move re-render near them only", () => {
    const parts: string[] = [];
    for (let i = 0; parts.length < 10_000; i++) {
      parts.push(`## Section ${i}`, "", `Paragraph ${i} with *emphasis* and **strong** text.`, "", "> A quote", "", "```js", `const v = ${i};`, "```", "", "| a | b |", "|---|---|", `| ${i} | x |`, "");
    }
    const doc = parts.slice(0, 10_000).join("\n");
    let state = make(doc, 0);
    ensureSyntaxTree(state, doc.length, 60_000);
    state = state.update({}).state;
    const median = (xs: number[]) => xs.sort((a, b) => a - b)[xs.length >> 1]!;
    const full: number[] = [];
    for (let k = 0; k < 9; k++) {
      const t0 = performance.now();
      buildBlocks(state, collectBlocks(syntaxTree(state), state.facet(syntaxRenderers), state.doc));
      full.push(performance.now() - t0);
    }
    const mid = state.doc.line(5000).to;
    const keys: number[] = [];
    for (let k = 0; k < 21; k++) {
      const tr = state.update({ changes: { from: mid + k, insert: "x" }, selection: EditorSelection.cursor(mid + k + 1) });
      const t0 = performance.now();
      state = tr.state; // the whole transaction: CodeMirror's re-parse and every field
      keys.push(performance.now() - t0);
    }
    const before = state.field(blockDecorations).groups;
    const moves: number[] = [];
    for (let k = 0; k < 21; k++) {
      const tr = state.update({ selection: EditorSelection.cursor(state.doc.line(100 + k * 450).from) });
      const t0 = performance.now();
      state = tr.state;
      moves.push(performance.now() - t0);
    }
    const after = state.field(blockDecorations).groups;
    expect(after.filter((g, i) => g !== before[i]).length).toBeLessThan(25);
    check(state, "10,000 lines");
    // LP_BENCH=1 pnpm exec vitest run src/editor/livepreview/blocks.test.ts prints them.
    if ((globalThis as { process?: { env: Record<string, string | undefined> } }).process?.env.LP_BENCH) {
      console.log(`10,000 lines: rebuild ${median(full).toFixed(2)} ms; keystroke ${median(keys).toFixed(2)} ms (max ${Math.max(...keys).toFixed(2)}); cursor move ${median(moves).toFixed(2)} ms`);
    }
    // Loose bound: catches a fall back to rebuilding on every keystroke, not a busy machine.
    expect(median(keys)).toBeLessThan(median(full) * 2 + 20);
  });
});

describe("parsing ahead", () => {
  let destroy: (() => void) | undefined;
  beforeAll(() => {
    // jsdom has no layout; the selection layer measures ranges after each update.
    const rect = { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0, toJSON: () => ({}) };
    Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
    Range.prototype.getBoundingClientRect = () => rect as DOMRect;
  });
  afterEach(() => destroy?.());

  it("parses the whole note in slices and hands the tree to the editor", async () => {
    const parent = document.createElement("div");
    document.body.append(parent);
    const doc = Array.from({ length: 4000 }, (_, i) => `## Heading ${i}\n\n> a *quote* with **bold** and [link](x)\n\n- [ ] task ${i}\n`).join("");
    const editor = createEditor({ parent, doc });
    destroy = () => {
      editor.destroy();
      parent.remove();
    };
    expect(syntaxTree(editor.view.state).length).toBeLessThan(doc.length);
    for (let i = 0; i < 200 && syntaxTree(editor.view.state).length < doc.length; i++) await new Promise((r) => setTimeout(r, 10));
    expect(syntaxTree(editor.view.state).length).toBe(doc.length);
  });
});

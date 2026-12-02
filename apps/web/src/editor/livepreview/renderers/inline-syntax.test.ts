import { ensureSyntaxTree } from "@codemirror/language";
import type { DecorationSet } from "@codemirror/view";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createEditor, type EditorHandle } from "../../create.ts";
import { stateFrom } from "../../testing.ts";
import { buildInline } from "../build.ts";
import { createRegistry } from "../registry.ts";
import { linkAt, linkOpener } from "./links.ts";
import { toggleTask } from "./lists.ts";
import { defaultRenderers } from "./index.ts";

interface Decorated {
  /** The text a reader sees: hidden ranges removed, widgets as `[glyph]`. */
  shown: string;
  /** Mark decorations as `class:text`, in document order. */
  marks: string[];
  /** Line classes, one `line number: classes` entry per decorated line. */
  lines: string[];
}

function label(el: HTMLElement): string {
  return el.textContent || el.className.replace(/cm-lp-/g, "").replace(" checked", "✓");
}

/** Run the default renderers over a document written with `¦` for the cursor and `«»` for a selection. */
function decorate(marked: string): Decorated {
  const state = stateFrom(marked);
  const doc = state.doc.toString();
  const tree = ensureSyntaxTree(state, doc.length, 5000)!;
  const set: DecorationSet = buildInline(state, tree, createRegistry(defaultRenderers), [{ from: 0, to: doc.length }]);
  const cuts: [number, number, string][] = [];
  const marks: [number, string][] = [];
  const lines = new Map<number, string[]>();
  set.between(0, doc.length, (from, to, deco) => {
    const spec = deco.spec as { widget?: { toDOM(): HTMLElement }; class?: string };
    if (spec.widget) cuts.push([from, to, `[${label(spec.widget.toDOM())}]`]);
    else if (from === to && spec.class) {
      const n = state.doc.lineAt(from).number;
      lines.set(n, [...(lines.get(n) ?? []), spec.class]);
    } else if (spec.class) marks.push([from, `${spec.class}:${doc.slice(from, to)}`]);
    else cuts.push([from, to, ""]);
  });
  cuts.sort((a, b) => a[0] - b[0]);
  let shown = "";
  let at = 0;
  for (const [from, to, insert] of cuts) {
    if (from < at) continue;
    shown += doc.slice(at, from) + insert;
    at = to;
  }
  shown += doc.slice(at);
  marks.sort((a, b) => a[0] - b[0]);
  return { shown, marks: marks.map((m) => m[1]), lines: [...lines].map(([n, c]) => `${n}: ${c.join(" ")}`) };
}

const shown = (marked: string) => decorate(marked).shown;

describe("headings", () => {
  it("hides the marks off the line and shows them on it", () => {
    expect(shown("# Title ##\n¦text")).toBe("Title\ntext");
    expect(shown("# Tit¦le ##\ntext")).toBe("# Title ##\ntext");
    expect(decorate("### Three\n¦x").lines).toEqual(["1: cm-lp-heading cm-lp-h3"]);
  });

  it("styles setext headings and shrinks the underline off the heading", () => {
    expect(decorate("Title\n=====\n¦x").lines).toEqual(["1: cm-lp-heading cm-lp-h1", "2: cm-lp-setext-underline"]);
    expect(decorate("Ti¦tle\n-----\nx").lines).toEqual(["1: cm-lp-heading cm-lp-h2"]);
  });
});

describe("emphasis, strikethrough, highlight, code", () => {
  it("hides marks off the element and shows them only for the element under the cursor", () => {
    expect(shown("a **b** ~~c~~ ==d== `e` ¦")).toBe("a b c d e ");
    expect(shown("a **b¦** ~~c~~ ==d== `e`")).toBe("a **b** c d e");
    expect(shown("a **b** ~~c¦~~ ==d== `e`")).toBe("a b ~~c~~ d e");
    expect(shown("a **b** ~~c~~ ==d¦== `e`")).toBe("a b c ==d== e");
    expect(shown("a **b** ~~c~~ ==d== `e¦`")).toBe("a b c d `e`");
  });

  it("marks highlights and inline code, and does not parse inside code", () => {
    expect(decorate("==hi== `a *b*` ¦").marks).toEqual(["cm-lp-highlight:==hi==", "cm-lp-code:`a *b*`"]);
    expect(shown("`a *b*` ¦")).toBe("a *b* ");
  });

  it("needs a word next to the == to open a highlight", () => {
    expect(decorate("a == b == c ¦").marks).toEqual([]);
  });
});

describe("links", () => {
  it("shows the text styled as a link and hides the rest off the cursor", () => {
    const d = decorate("see [the *docs*](https://x.org/a \"t\") now ¦");
    expect(d.shown).toBe("see the docs now ");
    expect(d.marks).toContain("cm-lp-link:the *docs*");
  });

  it("reveals the syntax while the cursor touches the link", () => {
    expect(shown("see [the docs](https://x.org)¦ now")).toBe("see [the docs](https://x.org) now");
    expect(shown("see [the docs](https://x.org) ¦now")).toBe("see the docs now");
    expect(shown("[a](u) [b](v¦)")).toBe("a [b](v)");
  });

  it("leaves reference links and shortcut references alone (wikilinks are in wikilinks.test.ts)", () => {
    expect(shown("[a][r] [b] ¦")).toBe("[a][r] [b] ");
    expect(decorate("[a][r] [b] ¦").marks).toEqual([]);
  });

  it("hides the brackets of an autolink and styles bare URLs", () => {
    expect(shown("<https://a.b> ¦")).toBe("https://a.b ");
    expect(shown("<https://a.b¦>")).toBe("<https://a.b>");
    const d = decorate("go to https://a.b/c and www.d.org ¦");
    expect(d.marks).toEqual(["cm-lp-link:https://a.b/c", "cm-lp-link:www.d.org"]);
  });

  it("finds the URL under a position", () => {
    const state = stateFrom("plain [t](https://x.org/a) <http://y.z> http://bare.io www.w.org [r][ref] [n](notes/a.md) [j](javascript:alert(1))");
    ensureSyntaxTree(state, state.doc.length, 5000);
    const at = (needle: string, off = 1) => linkAt(state, state.doc.toString().indexOf(needle) + off);
    expect(at("[t]")).toBe("https://x.org/a");
    expect(at("https://x.org")).toBe("https://x.org/a");
    expect(at("http://y.z")).toBe("http://y.z");
    expect(at("http://bare.io")).toBe("http://bare.io");
    expect(at("www.w.org")).toBe("https://www.w.org");
    expect(at("[r]")).toBeNull();
    expect(at("[n]")).toBeNull();
    expect(at("[j]")).toBeNull();
    expect(linkAt(state, 2)).toBeNull();
  });
});

describe("lists", () => {
  it("draws bullets by level and shows the marker on the cursor's line", () => {
    expect(shown("- a\n\t- b\n\t\t- c\n¦")).toBe("[•] a\n\t[◦] b\n\t\t[▪] c\n");
    expect(shown("- a\n- ¦b\n- c")).toBe("[•] a\n- b\n[•] c");
    expect(shown("* a\n+ b\n¦")).toBe("[•] a\n[•] b\n");
  });

  it("tints ordered markers and leaves their text", () => {
    const d = decorate("1. a\n10) b\n¦");
    expect(d.shown).toBe("1. a\n10) b\n");
    expect(d.marks).toEqual(["cm-lp-ordered:1.", "cm-lp-ordered:10)"]);
  });

  it("draws task checkboxes without a bullet, keeping them drawn on the cursor's line", () => {
    expect(shown("- [ ] a\n- [x] b\n- [X] c\n¦")).toBe("[checkbox] a\n[checkbox✓] b\n[checkbox✓] c\n");
    expect(shown("- [ ] ¦a")).toBe("- [checkbox] a");
    expect(shown("- [¦ ] a")).toBe("- [ ] a");
    expect(shown("- [ ]¦ a")).toBe("- [checkbox] a");
  });

  it("strikes the text of a done task", () => {
    expect(decorate("- [x] done\n- [ ] open\n¦").marks).toEqual(["cm-lp-task-done: done"]);
  });

  it("keeps other statuses as styled text", () => {
    const d = decorate("- [-] cancelled\n- [>] later\n¦");
    expect(d.shown).toBe("[-] cancelled\n[>] later\n");
    expect(d.marks).toEqual(["cm-lp-task-status:[-]", "cm-lp-task-status:[>]"]);
    expect(shown("- [-¦] a")).toBe("- [-] a");
  });
});

describe("quotes and rules", () => {
  it("adds a bar per line and level, and hides the marks off the line", () => {
    const d = decorate("> a\n> > b\n>\n> c\n¦");
    expect(d.shown).toBe("a\nb\n\nc\n");
    expect(d.lines).toEqual(["1: cm-lp-q1", "2: cm-lp-q1 cm-lp-q2", "3: cm-lp-q1", "4: cm-lp-q1"]);
  });

  it("shows the marks only on the cursor's line", () => {
    expect(shown("> a\n> ¦b\n> c")).toBe("a\n> b\nc");
    expect(shown("> > ¦x")).toBe("> > x");
  });

  it("leaves callouts to the callout renderer", () => {
    const d = decorate("> [!note] Title\n> body\n¦");
    expect(d.shown).toBe("> [!note] Title\n> body\n");
    expect(d.lines).toEqual([]);
  });

  it("draws a horizontal rule and reveals it on the cursor's line, but not front matter", () => {
    expect(shown("a\n\n***\n\n¦")).toBe("a\n\n[hr]\n\n");
    expect(shown("a\n\n--¦-\n")).toBe("a\n\n---\n");
    expect(shown("---\n¦")).toBe("---\n");
  });
});

describe("clicks", () => {
  let editor: EditorHandle | undefined;
  afterEach(() => {
    editor?.destroy();
    editor = undefined;
    vi.restoreAllMocks();
  });

  function open(doc: string): EditorHandle {
    editor = createEditor({ parent: document.body, doc });
    ensureSyntaxTree(editor.view.state, doc.length, 5000);
    // Let the plugin draw with the full tree.
    editor.view.dispatch({ selection: { anchor: doc.length } });
    return editor;
  }

  it("toggles a task by clicking its checkbox, without moving the cursor", () => {
    const e = open("- [ ] a\n- [x] b\n\nend");
    const boxes = [...e.view.dom.querySelectorAll<HTMLElement>(".cm-lp-checkbox")];
    expect(boxes.map((b) => b.getAttribute("aria-checked"))).toEqual(["false", "true"]);
    const cursor = e.view.state.selection.main.head;
    boxes[0]!.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0 }));
    expect(e.getText()).toBe("- [x] a\n- [x] b\n\nend");
    const again = [...e.view.dom.querySelectorAll<HTMLElement>(".cm-lp-checkbox")];
    again[1]!.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0 }));
    expect(e.getText()).toBe("- [x] a\n- [ ] b\n\nend");
    expect(e.view.state.selection.main.head).toBe(cursor);
  });

  it("toggleTask does nothing when the widget is not on a task", () => {
    const e = open("plain\n\nend");
    const stray = document.createElement("span");
    e.view.dom.querySelector(".cm-line")!.appendChild(stray);
    expect(toggleTask(e.view, stray)).toBe(false);
    expect(e.getText()).toBe("plain\n\nend");
  });

  it("opens a link on Mod-click only", () => {
    const opened: string[] = [];
    vi.spyOn(linkOpener, "open").mockImplementation((u) => void opened.push(u));
    const e = open("[a](https://x.org)\n\nend");
    vi.spyOn(e.view, "posAtCoords").mockReturnValue(1);
    const content = e.view.contentDOM;
    content.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0 }));
    expect(opened).toEqual([]);
    const ev = new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0, ctrlKey: true });
    content.dispatchEvent(ev);
    expect(opened).toEqual(["https://x.org"]);
    expect(ev.defaultPrevented).toBe(true);
    content.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0, metaKey: true }));
    expect(opened).toHaveLength(2);
  });
});

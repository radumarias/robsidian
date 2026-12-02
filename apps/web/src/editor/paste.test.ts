import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { undo } from "@codemirror/commands";
import { createEditor } from "./create.ts";
import { hasFormatting, htmlToMarkdown, pasteFilesHandler, pasteSpec } from "./paste.ts";
import { show, stateFrom } from "./testing.ts";

// jsdom has no layout; CodeMirror's measure pass needs these to exist.
beforeAll(() => {
  const rect = { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0, toJSON: () => ({}) };
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => rect as DOMRect;
});

/** Apply the paste spec for `clip` to a marked document. Null means "left to the browser". */
function paste(marked: string, clip: { text?: string; html?: string }): string | null {
  const state = stateFrom(marked);
  const spec = pasteSpec(state, { text: clip.text ?? "", html: clip.html ?? "" });
  return spec ? show(state.update(spec).state) : null;
}

describe("htmlToMarkdown", () => {
  it("converts inline formatting and links", () => {
    expect(htmlToMarkdown("<p>Some <strong>bold</strong>, <em>italic</em>, <del>gone</del> and <code>code</code> with a <a href='https://x.test/a'>link</a>.</p>")).toBe(
      "Some **bold**, *italic*, ~~gone~~ and `code` with a [link](https://x.test/a).",
    );
  });
  it("converts headings, quotes and rules", () => {
    expect(htmlToMarkdown("<h1>One</h1><h3>Three</h3><blockquote><p>quoted</p></blockquote><hr>")).toBe("# One\n\n### Three\n\n> quoted\n\n---");
  });
  it("converts lists with `-` bullets, numbers and nesting", () => {
    expect(htmlToMarkdown("<ul><li>a<ul><li>b</li></ul></li><li>c</li></ul>")).toBe("- a\n  - b\n- c");
    expect(htmlToMarkdown("<ol><li>x</li><li>y</li></ol>")).toBe("1. x\n2. y");
    expect(htmlToMarkdown('<ol start="3"><li>x</li></ol>')).toBe("3. x");
  });
  it("converts task lists", () => {
    expect(htmlToMarkdown('<ul><li><input type="checkbox"> todo</li><li><input type="checkbox" checked> done</li></ul>')).toBe("- [ ] todo\n- [x] done");
  });
  it("converts fenced code", () => {
    expect(htmlToMarkdown("<pre><code>let a = 1;\nlet b = 2;</code></pre>")).toBe("```\nlet a = 1;\nlet b = 2;\n```");
  });
  it("converts tables with a header separator", () => {
    expect(htmlToMarkdown("<table><thead><tr><th>A</th><th>B</th></tr></thead><tbody><tr><td>1</td><td>x | y</td></tr></tbody></table>")).toBe(
      "| A | B |\n| --- | --- |\n| 1 | x \\| y |",
    );
  });
  it("escapes Markdown characters in plain text", () => {
    expect(htmlToMarkdown("<p>2 * 3 * 4</p>")).toBe("2 \\* 3 \\* 4");
  });
  it("drops styles, scripts and the clipboard's fragment markers", () => {
    expect(htmlToMarkdown("<meta charset='utf-8'><style>p{}</style><!--StartFragment--><p>text</p><!--EndFragment--><script>1</script>")).toBe("text");
  });
  it("does not make Google Docs' wrapper bold", () => {
    expect(htmlToMarkdown('<b style="font-weight:normal;" id="docs-internal-guid-1"><span>plain</span> <b>bold</b></b>')).toBe("plain **bold**");
  });
});

describe("hasFormatting", () => {
  it("is false for styled text from a code editor and true for real markup", () => {
    expect(hasFormatting('<div style="color:#ccc"><span style="color:red">let</span> a</div>')).toBe(false);
    expect(hasFormatting("<p>a <b>b</b></p>")).toBe(true);
  });
});

describe("pasteSpec", () => {
  it("turns a URL pasted over a selection into a link", () => {
    expect(paste("see «the docs» now", { text: "https://example.com/docs" })).toBe("see [the docs](https://example.com/docs)¦ now");
  });
  it("links every selection and inserts a plain URL at a bare cursor", () => {
    expect(paste("«a» ¦ «b»", { text: "https://x.test" })).toBe("[a](https://x.test)¦ https://x.test¦ [b](https://x.test)¦");
  });
  it("leaves a URL pasted at a cursor to the browser", () => {
    expect(paste("a ¦", { text: "https://example.com" })).toBeNull();
  });
  it("does not link something that is not a single URL", () => {
    expect(paste("«a»", { text: "see https://example.com" })).toBeNull();
    expect(paste("«a»", { text: "https://example.com and more" })).toBeNull();
  });
  it("does not link inside a code block", () => {
    expect(paste("```\n«a»\n```", { text: "https://example.com" })).toBeNull();
  });
  it("pastes rich HTML as Markdown", () => {
    expect(paste("¦", { text: "Hello world", html: "<p>Hello <strong>world</strong></p>" })).toBe("Hello **world**¦");
  });
  it("replaces the selection with the converted HTML", () => {
    expect(paste("a «b» c", { text: "X", html: "<em>X</em>" })).toBe("a *X*¦ c");
  });
  it("pastes plain text when the HTML carries no formatting", () => {
    expect(paste("¦", { text: "let a = 1", html: '<div style="font-family:monospace">let a = 1</div>' })).toBeNull();
  });
  it("pastes plain text inside a code block", () => {
    expect(paste("```\n¦\n```", { text: "bold", html: "<b>bold</b>" })).toBeNull();
  });
  it("leaves plain text to the browser", () => {
    expect(paste("¦", { text: "just text" })).toBeNull();
  });
});

describe("the paste event", () => {
  const parent = document.createElement("div");
  document.body.append(parent);
  afterEach(() => (parent.innerHTML = ""));

  function firePaste(target: Element, items: Record<string, string>, files: File[] = []): Event {
    const event = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "clipboardData", { value: { getData: (t: string) => items[t] ?? "", files } });
    target.dispatchEvent(event);
    return event;
  }

  it("inserts converted HTML and cancels the default paste", () => {
    const editor = createEditor({ parent });
    const event = firePaste(editor.view.contentDOM, { "text/plain": "hi", "text/html": "<h2>hi</h2>" });
    expect(editor.getText()).toBe("## hi");
    expect(event.defaultPrevented).toBe(true);
    editor.destroy();
  });

  it("leaves plain text to CodeMirror's own paste", () => {
    const editor = createEditor({ parent });
    firePaste(editor.view.contentDOM, { "text/plain": "hi" });
    expect(editor.getText()).toBe("hi");
    editor.destroy();
  });

  it("offers pasted images to a registered handler, and falls through when none takes them", () => {
    const seen: File[][] = [];
    const png = new File(["x"], "a.png", { type: "image/png" });
    const editor = createEditor({ parent, extensions: pasteFilesHandler.of((files) => (seen.push(files), true)) });
    const event = firePaste(editor.view.contentDOM, { "text/plain": "t" }, [png]);
    expect(seen).toEqual([[png]]);
    expect(event.defaultPrevented).toBe(true);
    expect(editor.getText()).toBe("");
    editor.destroy();

    const plain = createEditor({ parent });
    firePaste(plain.view.contentDOM, { "text/plain": "t" }, [png]);
    expect(plain.getText()).toBe("t");
    plain.destroy();
  });
});

describe("base editor", () => {
  it("has no history extension: undo comes from the document source", () => {
    const parent = document.createElement("div");
    const editor = createEditor({ parent, doc: "x" });
    editor.view.dispatch({ changes: { from: 1, insert: "y" } });
    expect(undo(editor.view)).toBe(false);
    expect(editor.getText()).toBe("xy");
    editor.destroy();
  });
});

import { beforeAll, beforeEach, describe, expect, it } from "vitest";
import { redo, undo } from "@codemirror/commands";
import { createEditor } from "./create.ts";
import { clearMemoryDocuments, openDocumentSource, setDocumentSourceFactory, memoryDocumentSource } from "./source.ts";

beforeAll(() => {
  const rect = { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0, toJSON: () => ({}) };
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => rect as DOMRect;
});
beforeEach(() => {
  clearMemoryDocuments();
  setDocumentSourceFactory(memoryDocumentSource);
});

function open(path: string) {
  const source = openDocumentSource(path);
  return createEditor({ parent: document.createElement("div"), doc: source.initialText(), extensions: source.extensions() });
}

describe("in-memory document source", () => {
  it("keeps a note's text per path across editors", () => {
    const a = open("a.md");
    a.view.dispatch({ changes: { from: 0, insert: "hello" } });
    a.destroy();
    expect(open("a.md").getText()).toBe("hello");
    expect(open("b.md").getText()).toBe("");
  });

  it("gives the temporary local undo", () => {
    const editor = open("a.md");
    editor.view.dispatch({ changes: { from: 0, insert: "one" }, userEvent: "input.type" });
    expect(undo(editor.view)).toBe(true);
    expect(editor.getText()).toBe("");
    expect(redo(editor.view)).toBe(true);
    expect(editor.getText()).toBe("one");
  });

  it("can be replaced by another source, as the Yjs binding will", () => {
    setDocumentSourceFactory((path) => ({ path, initialText: () => "from elsewhere", extensions: () => [], dispose: () => {} }));
    expect(open("a.md").getText()).toBe("from elsewhere");
  });
});

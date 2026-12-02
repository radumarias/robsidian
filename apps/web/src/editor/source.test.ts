import { beforeAll, beforeEach, describe, expect, it } from "vitest";
import { redoLocal, undoLocal } from "./yjs/binding.ts";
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

  it("undoes only the editor's own edits, with the Yjs undo manager", () => {
    const editor = open("a.md");
    editor.view.dispatch({ changes: { from: 0, insert: "one" }, userEvent: "input.type" });
    expect(undoLocal(editor.view)).toBe(true);
    expect(editor.getText()).toBe("");
    expect(redoLocal(editor.view)).toBe(true);
    expect(editor.getText()).toBe("one");
  });

  it("shares a note between two panes, each with its own undo", () => {
    const a = open("a.md");
    const b = open("a.md");
    a.view.dispatch({ changes: { from: 0, insert: "from a " }, userEvent: "input.type" });
    b.view.dispatch({ changes: { from: 7, insert: "from b" }, userEvent: "input.type" });
    expect(a.getText()).toBe("from a from b");
    expect(b.getText()).toBe("from a from b");
    undoLocal(a.view);
    expect(a.getText()).toBe("from b");
    expect(b.getText()).toBe("from b");
  });

  it("starts a new undo step when the kind of edit changes", () => {
    const editor = open("a.md");
    editor.view.dispatch({ changes: { from: 0, insert: "typed" }, userEvent: "input.type" });
    editor.view.dispatch({ changes: { from: 5, insert: " pasted" }, userEvent: "input.paste" });
    undoLocal(editor.view);
    expect(editor.getText()).toBe("typed");
  });

  it("can be replaced by another source, as the Yjs binding will", () => {
    setDocumentSourceFactory((path) => ({ path, initialText: () => "from elsewhere", extensions: () => [], dispose: () => {} }));
    expect(open("a.md").getText()).toBe("from elsewhere");
  });
});

import { beforeAll, beforeEach, expect, it } from "vitest";
import { createEditor } from "../editor/create.ts";
import { clearSingleFiles, isDirty, registerSingleFile } from "./files.ts";
import { singleFileSource } from "./source.ts";

beforeAll(() => {
  const rect = { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0, toJSON: () => ({}) };
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => rect as DOMRect;
});
beforeEach(clearSingleFiles);

it("edits mark the file dirty and undoing back to the saved text clears it", () => {
  const f = registerSingleFile("n.md", new TextEncoder().encode("one\r\ntwo"), null);
  const src = singleFileSource(f.path);
  const ed = createEditor({ parent: document.createElement("div"), doc: src.initialText(), extensions: src.extensions() });
  expect(ed.getText()).toBe("one\ntwo");
  ed.view.dispatch({ changes: { from: 0, insert: "x" } });
  expect(isDirty(f.path)).toBe(true);
  ed.view.dispatch({ changes: { from: 0, to: 1, insert: "" } });
  expect(isDirty(f.path)).toBe(false);
});

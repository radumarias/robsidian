import { describe, expect, it } from "vitest";
import { createMemoryStorage } from "../storage/storage.ts";
import { createMemoryJsonFile, createStorageJsonFile } from "../storage/vaultJson.ts";
import { createBookmarksStore } from "./store.ts";

describe("bookmarks store", () => {
  it("writes every change back to the file and a new store reads it", () => {
    const file = createMemoryJsonFile(".obsidian/bookmarks.json");
    const a = createBookmarksStore(file);
    a.getState().toggleFavourite("a.md");
    a.getState().addGroup("G");
    a.getState().move([0], [1]);
    const b = createBookmarksStore(file);
    expect(JSON.parse(file.read() ?? "").items).toEqual([{ type: "group", title: "G", items: [{ type: "file", ctime: expect.any(Number), path: "a.md" }] }]);
    expect(b.getState().doc.root).toEqual(a.getState().doc.root);
  });

  it("leaves an unreadable file alone", () => {
    const file = createMemoryJsonFile("x", "{ not json");
    const s = createBookmarksStore(file);
    expect(s.getState().error).toMatch(/not valid JSON/);
    s.getState().toggleFavourite("a.md");
    expect(file.read()).toBe("{ not json");
  });

  it("does not write when nothing changes", () => {
    const text = '{"items":[]}';
    const file = createMemoryJsonFile("x", text);
    const s = createBookmarksStore(file);
    s.getState().remove([3]);
    expect(file.read()).toBe(text);
  });

  it("works over key-value storage", () => {
    const kv = createMemoryStorage();
    createBookmarksStore(createStorageJsonFile(kv, "p", "k")).getState().toggleFavourite("a.md");
    expect(kv.getItem("k")).toContain('"a.md"');
  });
});

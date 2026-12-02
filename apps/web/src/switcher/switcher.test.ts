import { describe, expect, it } from "vitest";
import { hasExactMatch, searchNotes } from "./search.ts";
import { createSampleNoteSource, notePathFor, type NoteEntry } from "./source.ts";

const notes: NoteEntry[] = [
  { path: "Welcome.md", title: "Welcome" },
  { path: "Projects/Robsidian.md", title: "Robsidian", aliases: ["Rob notes"], headings: ["Quick switcher design"] },
  { path: "Daily/2026-12-02.md", title: "2026-12-02" },
  { path: "Ideas.md", title: "Ideas" },
];

describe("searchNotes", () => {
  it("matches file names, best first", () => {
    expect(searchNotes(notes, "rob").map((r) => r.note.title)[0]).toBe("Robsidian");
    expect(searchNotes(notes, "wlc")[0]?.note.title).toBe("Welcome");
  });
  it("matches on path, alias and heading and says which", () => {
    expect(searchNotes(notes, "daily/2026")[0]).toMatchObject({ matchedOn: "path", note: { title: "2026-12-02" } });
    expect(searchNotes(notes, "rob notes")[0]).toMatchObject({ matchedOn: "alias", text: "Rob notes" });
    expect(searchNotes(notes, "switcher")[0]).toMatchObject({ matchedOn: "heading", note: { title: "Robsidian" } });
  });
  it("lists recent notes first, then by title, with no query", () => {
    expect(searchNotes(notes, "", ["Ideas.md"]).map((r) => r.note.title)).toEqual(["Ideas", "2026-12-02", "Robsidian", "Welcome"]);
  });
  it("returns nothing when nothing matches", () => {
    expect(searchNotes(notes, "qqqq")).toEqual([]);
  });
  it("knows when the typed name is an existing note", () => {
    expect(hasExactMatch(notes, "ideas")).toBe(true);
    expect(hasExactMatch(notes, "Daily/2026-12-02")).toBe(true);
    expect(hasExactMatch(notes, "Idea")).toBe(false);
  });
});

describe("creating a note", () => {
  it("makes a path from what was typed", () => {
    expect(notePathFor("Meeting notes")).toBe("Meeting notes.md");
    expect(notePathFor("a/b: c?")).toBe("a/b c.md");
    expect(notePathFor("x.md")).toBe("x.md");
    expect(notePathFor("  ")).toBeNull();
  });
  it("adds the note to the source, and returns the same one when it exists", () => {
    const source = createSampleNoteSource();
    const made = source.create!("Fresh idea");
    expect(made).toEqual({ path: "Fresh idea.md", title: "Fresh idea" });
    expect((source.list() as NoteEntry[]).some((n) => n.path === "Fresh idea.md")).toBe(true);
    expect(source.create!("fresh idea")).toBe(made);
  });
});

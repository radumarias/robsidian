import { describe, expect, it } from "vitest";
import { fileClass, newNotePath, parseEmbedOptions, parseMarkdownDestination, parseWikiInner, stripProperties, targetKey, titleOf, wikiLabel } from "./parse.ts";

const inner = (s: string) => {
  const r = parseWikiInner(s);
  if (!r) throw new Error(`no link in ${s}`);
  return r;
};

describe("parseWikiInner", () => {
  it("reads every form the core's parser reads", () => {
    expect(inner("a").target).toEqual({ path: "a", heading: null, block: null });
    expect(inner("a|b").alias).toBe("b");
    expect(inner("a|b|c").alias).toBe("b|c");
    expect(inner("a\\|b").target.path).toBe("a");
    expect(inner("a\\|b").alias).toBe("b");
    expect(inner("a#h").target.heading).toBe("h");
    expect(inner("a#h1#h2").target.heading).toBe("h1#h2");
    expect(inner("a#^blk").target.block).toBe("blk");
    expect(inner("#h").target.path).toBe("");
    expect(inner("#^blk").target.block).toBe("blk");
    expect(inner("  spaced  ").target.path).toBe("spaced");
    expect(inner("a|").alias).toBeNull();
    expect(inner("a#").target.heading).toBeNull();
  });

  it("returns null where the core finds no link", () => {
    for (const s of ["", "   ", "|alias", "#", "#^"]) expect(parseWikiInner(s), s).toBeNull();
  });

  it("says where the parts are", () => {
    const r = inner("Note#Head|Shown");
    expect([r.hash, r.pipe, r.targetEnd]).toEqual([4, 9, 9]);
    const t = inner("Note\\|Shown");
    expect([t.pipe, t.targetEnd]).toEqual([5, 4]);
  });
});

describe("wikiLabel", () => {
  it("shows the alias, else the target as Obsidian does", () => {
    expect(wikiLabel(inner("Note"))).toBe("Note");
    expect(wikiLabel(inner("Note|Shown"))).toBe("Shown");
    expect(wikiLabel(inner("Note#Head"))).toBe("Note > Head");
    expect(wikiLabel(inner("Note#^b1"))).toBe("Note > ^b1");
    expect(wikiLabel(inner("#Head"))).toBe("Head");
    expect(wikiLabel(inner("Dir/Note"))).toBe("Dir/Note");
  });
});

describe("fileClass", () => {
  it("tells notes from attachments", () => {
    expect(fileClass("Note")).toBe("note");
    expect(fileClass("Dir/Note.md")).toBe("note");
    expect(fileClass("v1.2 notes")).toBe("note");
    expect(fileClass("a.PNG")).toBe("image");
    expect(fileClass("x/b.jpeg")).toBe("image");
    expect(fileClass("b.pdf")).toBe("pdf");
    expect(fileClass("b.mp3")).toBe("audio");
    expect(fileClass("b.mp4")).toBe("video");
    expect(fileClass("b.zip")).toBe("other");
  });
});

describe("parseEmbedOptions", () => {
  it("reads a width, a width and height, and alt text", () => {
    expect(parseEmbedOptions(null)).toEqual({ width: null, height: null, alt: null });
    expect(parseEmbedOptions("300")).toEqual({ width: 300, height: null, alt: null });
    expect(parseEmbedOptions("300x200")).toEqual({ width: 300, height: 200, alt: null });
    expect(parseEmbedOptions("A cat|120")).toEqual({ width: 120, height: null, alt: "A cat" });
    expect(parseEmbedOptions("A cat")).toEqual({ width: null, height: null, alt: "A cat" });
  });
});

describe("parseMarkdownDestination", () => {
  it("decodes and splits like the core", () => {
    expect(parseMarkdownDestination("My%20Note.md#Some%20Heading")).toEqual({ path: "My Note.md", heading: "Some Heading", block: null });
    expect(parseMarkdownDestination("n.md#^blk")).toEqual({ path: "n.md", heading: null, block: "blk" });
    expect(parseMarkdownDestination("#h")).toEqual({ path: "", heading: "h", block: null });
    expect(parseMarkdownDestination("<a b.md>")?.path).toBe("a b.md");
    expect(parseMarkdownDestination("100%.md")?.path).toBe("100%.md");
  });

  it("leaves external destinations alone", () => {
    for (const u of ["https://x.org", "mailto:a@b.c", "//cdn.x/y", "obsidian://open", "tel:1", ""]) expect(parseMarkdownDestination(u), u).toBeNull();
    expect(parseMarkdownDestination("C:\\x.md")).not.toBeNull();
  });
});

describe("small helpers", () => {
  it("builds a key from every part", () => {
    expect(targetKey({ path: "a", heading: "h", block: null })).not.toBe(targetKey({ path: "a", heading: null, block: "h" }));
  });

  it("strips the properties block of an embedded note", () => {
    expect(stripProperties("---\naliases: [a]\n---\n# Title\n")).toBe("# Title\n");
    expect(stripProperties("---\ntags: x\n---\n\n\nBody")).toBe("Body");
    expect(stripProperties("no props\n---\nrule")).toBe("no props\n---\nrule");
    expect(stripProperties("---\nunclosed")).toBe("---\nunclosed");
  });

  it("makes the path of a note to create", () => {
    expect(newNotePath({ path: "New idea", heading: null, block: null })).toBe("New idea.md");
    expect(newNotePath({ path: "Dir/New.md", heading: null, block: null })).toBe("Dir/New.md");
    expect(newNotePath({ path: "/Top", heading: null, block: null })).toBe("Top.md");
    expect(newNotePath({ path: "../x", heading: null, block: null })).toBeNull();
    expect(newNotePath({ path: "", heading: "h", block: null })).toBeNull();
    expect(newNotePath({ path: ".hidden/x", heading: null, block: null })).toBeNull();
  });

  it("names a tab", () => {
    expect(titleOf("Dir/Note.md")).toBe("Note");
  });
});

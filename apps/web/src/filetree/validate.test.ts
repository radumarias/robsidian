import { describe, expect, it } from "vitest";
import type { TreeEntry } from "./model.ts";
import { canDropInto, checkMove, checkName } from "./validate.ts";

const entries: TreeEntry[] = [
  { path: "Notes", type: "folder" },
  { path: "Notes/Plan.md", type: "file" },
  { path: "Notes/Sub", type: "folder" },
  { path: "Other", type: "folder" },
  { path: "Other/Plan.md", type: "file" },
  { path: "Root.md", type: "file" },
];
const opts = (over: Partial<Parameters<typeof checkName>[1]> = {}) => ({ dir: "Notes", entries, selfPath: null, isNote: true, ...over });

describe("checkName", () => {
  it("accepts an ordinary name", () => {
    expect(checkName("Ideas.md", opts())).toEqual({ error: null, warning: null });
  });
  it.each(["*", '"', "\\", "/", "<", ">", ":", "|", "?"])("rejects %s", (c) => {
    expect(checkName(`a${c}b.md`, opts()).error).toMatch(/cannot contain/);
  });
  it("rejects empty, dot names and a trailing period", () => {
    expect(checkName("  ", opts()).error).toBeTruthy();
    expect(checkName("..", opts()).error).toBeTruthy();
    expect(checkName("a.", opts()).error).toBeTruthy();
  });
  it("warns, not rejects, about link-breaking characters in notes", () => {
    for (const c of ["#", "^", "[", "]"]) {
      const r = checkName(`a${c}b.md`, opts());
      expect(r.error).toBeNull();
      expect(r.warning).toMatch(/break links/);
    }
    expect(checkName("a#b", opts({ isNote: false })).warning).toBeNull();
  });
  it("checks collisions case-insensitively, folders included", () => {
    expect(checkName("plan.md", opts()).error).toMatch(/already exists/);
    expect(checkName("sub", opts({ isNote: false })).error).toMatch(/already exists/);
    expect(checkName("Root.md", opts({ dir: "" })).error).toMatch(/already exists/);
    expect(checkName("Plan.md", opts({ dir: "Notes/Sub" })).error).toBeNull();
  });
  it("lets an entry keep its own name or change only its case", () => {
    expect(checkName("Plan.md", opts({ selfPath: "Notes/Plan.md" })).error).toBeNull();
    expect(checkName("PLAN.md", opts({ selfPath: "Notes/Plan.md" })).error).toBeNull();
  });
});

describe("moves", () => {
  it("never moves a folder into itself or its descendants", () => {
    expect(canDropInto("Notes", "folder", "Notes")).toBe(false);
    expect(canDropInto("Notes", "folder", "Notes/Sub")).toBe(false);
    expect(canDropInto("Notes", "folder", "Other")).toBe(true);
    expect(canDropInto("Notes", "folder", "")).toBe(false); // already at the root
  });
  it("does not move something where it already is", () => {
    expect(canDropInto("Notes/Plan.md", "file", "Notes")).toBe(false);
    expect(canDropInto("Notes/Plan.md", "file", "")).toBe(true);
  });
  it("reports a name taken in the destination", () => {
    expect(checkMove("Notes/Plan.md", "file", "Other", entries)).toMatch(/already exists/);
    expect(checkMove("Notes/Plan.md", "file", "Notes/Sub", entries)).toBeNull();
    expect(checkMove("Notes", "folder", "Notes/Sub", entries)).toMatch(/into itself/);
  });
});

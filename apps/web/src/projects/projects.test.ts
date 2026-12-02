import { describe, expect, it } from "vitest";
import { createMemoryStorage } from "../storage/storage.ts";
import { addEntry, createProject, emptyProjects, inProject, parseProjects, serializeProjects } from "./model.ts";
import { createProjectsStore, selectActiveProject } from "./store.ts";

describe("projects model", () => {
  it("scopes by listed notes and folders, not by prefix lookalikes", () => {
    let d = createProject(emptyProjects(), "Work");
    d = addEntry(d, "project-1", { kind: "folder", path: "/Daily/" });
    d = addEntry(d, "project-1", { kind: "note", path: "Ideas.md" });
    d = addEntry(d, "project-1", { kind: "note", path: "Ideas.md" });
    const p = d.projects[0]!;
    expect(p.entries).toEqual([
      { kind: "folder", path: "Daily" },
      { kind: "note", path: "Ideas.md" },
    ]);
    expect(inProject(p, "Daily/2026-12-02.md")).toBe(true);
    expect(inProject(p, "Daily2/x.md")).toBe(false);
    expect(inProject(p, "Ideas.md")).toBe(true);
    expect(inProject(p, "Welcome.md")).toBe(false);
  });

  it("survives a round trip and bad data", () => {
    const d = createProject(emptyProjects(), "A");
    expect(parseProjects(serializeProjects(d))).toEqual(d);
    expect(parseProjects("garbage")).toEqual(emptyProjects());
  });
});

describe("projects store", () => {
  it("creates, activates, renames, deletes and persists", () => {
    const kv = createMemoryStorage();
    const s = createProjectsStore(kv);
    s.getState().create("One");
    s.getState().create("Two");
    expect(selectActiveProject(s.getState())?.name).toBe("Two");
    s.getState().rename("project-1", "Uno");
    s.getState().setActive("project-1");
    expect(selectActiveProject(createProjectsStore(kv).getState())?.name).toBe("Uno");
    s.getState().remove("project-1");
    expect(selectActiveProject(s.getState())).toBeNull();
    expect(createProjectsStore(kv).getState().projects.map((p) => p.name)).toEqual(["Two"]);
    s.getState().create("   ");
    expect(s.getState().projects).toHaveLength(1);
  });
});

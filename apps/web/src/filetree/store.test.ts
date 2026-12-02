import { beforeEach, describe, expect, it } from "vitest";
import { clearMemoryDocuments } from "../editor/source.ts";
import { listPanes } from "../layout/model.ts";
import { createMemoryStorage } from "../storage/storage.ts";
import { createShellStore } from "../state/shell.ts";
import { MemoryTreeSource } from "./memory.ts";
import { createTreeStore } from "./store.ts";

async function setup() {
  const shell = createShellStore(createMemoryStorage()).store;
  const source = new MemoryTreeSource();
  const tree = createTreeStore(source, shell);
  tree.start();
  await Promise.resolve();
  await Promise.resolve();
  const paths = () => tree.use.getState().entries.map((e) => e.path).sort();
  const tabs = () => listPanes(shell.getState().layout.root).flatMap((p) => p.tabs.map((t) => [t.path, t.title]));
  return { shell, source, tree, paths, tabs };
}

beforeEach(() => clearMemoryDocuments());

describe("tree store", () => {
  it("creates a note, opens it and starts renaming", async () => {
    const { tree, paths, tabs } = await setup();
    await tree.createNote("Projects");
    expect(paths()).toContain("Projects/Untitled.md");
    expect(tabs()).toEqual([["Projects/Untitled.md", "Untitled"]]);
    expect(tree.use.getState().renaming?.path).toBe("Projects/Untitled.md");
    await tree.createNote("Projects");
    expect(paths()).toContain("Projects/Untitled 1.md");
  });

  it("renames, keeps .md, and open tabs follow", async () => {
    const { tree, tabs, paths } = await setup();
    tree.open("Ideas.md");
    expect(await tree.commitRename("Ideas.md", "Thoughts")).toBe(true);
    expect(paths()).toContain("Thoughts.md");
    expect(paths()).not.toContain("Ideas.md");
    expect(tabs()).toEqual([["Thoughts.md", "Thoughts"]]);
  });

  it("refuses a colliding or invalid name and keeps the rename open", async () => {
    const { tree, paths } = await setup();
    tree.startRename("Ideas.md");
    expect(await tree.commitRename("Ideas.md", "welcome")).toBe(false);
    expect(tree.use.getState().notice).toMatch(/already exists/);
    expect(tree.use.getState().renaming?.path).toBe("Ideas.md");
    expect(await tree.commitRename("Ideas.md", "a/b")).toBe(false);
    expect(paths()).toContain("Ideas.md");
  });

  it("moves a folder, and tabs for notes inside it follow", async () => {
    const { tree, shell, tabs, paths } = await setup();
    tree.open("Daily/2026-12-02.md");
    shell.getState().setFolderExpanded("Daily", true);
    expect(await tree.move("Daily", "Projects")).toBe(true);
    expect(paths()).toEqual(["Ideas.md", "Projects", "Projects/Daily", "Projects/Daily/2026-12-02.md", "Projects/Robsidian.md", "Welcome.md"]);
    expect(tabs()).toEqual([["Projects/Daily/2026-12-02.md", "2026-12-02"]]);
    expect(shell.getState().expandedFolders).toContain("Projects/Daily");
    expect(shell.getState().expandedFolders).not.toContain("Daily");
  });

  it("will not move a folder into itself", async () => {
    const { tree, paths } = await setup();
    await tree.createFolder("Projects");
    expect(await tree.move("Projects", "Projects/New folder")).toBe(false);
    expect(paths()).toContain("Projects");
  });

  it("deletes after confirmation, to the trash, and closes tabs inside", async () => {
    const { tree, source, tabs, paths } = await setup();
    tree.open("Daily/2026-12-02.md");
    tree.open("Welcome.md");
    tree.requestDelete("Daily");
    expect(paths()).toContain("Daily"); // nothing happens until confirmed
    await tree.confirmDelete();
    expect(paths()).not.toContain("Daily/2026-12-02.md");
    expect(tabs()).toEqual([["Welcome.md", "Welcome"]]);
    expect(source.trashed.map((e) => e.path)).toContain("Daily/2026-12-02.md");
  });
});

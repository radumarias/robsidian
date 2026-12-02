import { describe, expect, it } from "vitest";
import { findPane, initialLayout, layoutReducer, listPanes, type LayoutAction, type LayoutState } from "./model.ts";
import { sanitizeLayout } from "./sanitize.ts";

const run = (s: LayoutState, ...actions: LayoutAction[]) => actions.reduce(layoutReducer, s);
const open = (path: string): LayoutAction => ({ type: "openTab", path, title: path });

describe("layoutReducer", () => {
  it("opens tabs in the focused pane and activates the new one", () => {
    const s = run(initialLayout(), open("a.md"), open("b.md"));
    const pane = listPanes(s.root)[0]!;
    expect(pane.tabs.map((t) => t.path)).toEqual(["a.md", "b.md"]);
    expect(pane.activeTabId).toBe(pane.tabs[1]!.id);
  });

  it("reuses a tab already open for the same path", () => {
    const s = run(initialLayout(), open("a.md"), open("b.md"), open("a.md"));
    const pane = listPanes(s.root)[0]!;
    expect(pane.tabs).toHaveLength(2);
    expect(pane.activeTabId).toBe(pane.tabs[0]!.id);
  });

  it("closing the active tab activates its neighbour, closing the last leaves none", () => {
    let s = run(initialLayout(), open("a.md"), open("b.md"), open("c.md"));
    const [a, b, c] = listPanes(s.root)[0]!.tabs;
    s = run(s, { type: "activateTab", paneId: "pane-1", tabId: b!.id }, { type: "closeTab", paneId: "pane-1", tabId: b!.id });
    expect(listPanes(s.root)[0]!.activeTabId).toBe(c!.id);
    s = run(s, { type: "closeTab", paneId: "pane-1", tabId: c!.id }, { type: "closeTab", paneId: "pane-1", tabId: a!.id });
    expect(listPanes(s.root)[0]).toMatchObject({ tabs: [], activeTabId: null });
  });

  it("splits a pane, optionally moving the active tab, and focuses the new pane", () => {
    const s = run(initialLayout(), open("a.md"), open("b.md"), {
      type: "splitPane",
      paneId: "pane-1",
      direction: "row",
      moveActiveTab: true,
    });
    expect(s.root.type).toBe("split");
    const panes = listPanes(s.root);
    expect(panes.map((p) => p.tabs.map((t) => t.path))).toEqual([["a.md"], ["b.md"]]);
    expect(s.focusedPaneId).toBe(panes[1]!.id);
    if (s.root.type === "split") expect(s.root.sizes).toEqual([0.5, 0.5]);
  });

  it("opens new tabs in the focused pane after a split", () => {
    const s = run(initialLayout(), open("a.md"), { type: "splitPane", paneId: "pane-1", direction: "column" }, open("b.md"));
    expect(findPane(s.root, s.focusedPaneId)!.tabs.map((t) => t.path)).toEqual(["b.md"]);
  });

  it("opens the active note in the new pane too, as a second tab on the same path", () => {
    const s = run(initialLayout(), open("a.md"), { type: "splitPane", paneId: "pane-1", direction: "row", copyActiveTab: true });
    const panes = listPanes(s.root);
    expect(panes.map((p) => p.tabs.map((t) => t.path))).toEqual([["a.md"], ["a.md"]]);
    expect(panes[0]!.tabs[0]!.id).not.toBe(panes[1]!.tabs[0]!.id);
    expect(s.focusedPaneId).toBe(panes[1]!.id);
    const ids = [...listPanes(s.root).flatMap((p) => [p.id, ...p.tabs.map((t) => t.id)]), s.root.id];
    expect(new Set(ids).size).toBe(ids.length);
  });

  it("resizes with a clamp and keeps the sizes summing to one", () => {
    let s = run(initialLayout(), { type: "splitPane", paneId: "pane-1", direction: "row" });
    const id = s.root.id;
    s = run(s, { type: "resize", splitId: id, index: 0, delta: 0.2 });
    if (s.root.type !== "split") throw new Error("expected split");
    expect(s.root.sizes[0]).toBeCloseTo(0.7);
    expect(s.root.sizes[1]).toBeCloseTo(0.3);
    s = run(s, { type: "resize", splitId: id, index: 0, delta: 5 });
    if (s.root.type !== "split") throw new Error("expected split");
    expect(s.root.sizes[1]).toBeCloseTo(0.1);
    expect(s.root.sizes[0]! + s.root.sizes[1]!).toBeCloseTo(1);
  });

  it("closing a pane collapses the split; the last pane cannot be closed", () => {
    let s = run(initialLayout(), { type: "splitPane", paneId: "pane-1", direction: "row" });
    s = run(s, { type: "closePane", paneId: s.focusedPaneId });
    expect(s.root.type).toBe("pane");
    expect(s.focusedPaneId).toBe("pane-1");
    expect(run(s, { type: "closePane", paneId: "pane-1" })).toBe(s);
  });

  it("ids stay unique across splits and tabs", () => {
    const s = run(initialLayout(), open("a.md"), { type: "splitPane", paneId: "pane-1", direction: "row" }, open("b.md"));
    const ids = [...listPanes(s.root).flatMap((p) => [p.id, ...p.tabs.map((t) => t.id)]), s.root.id];
    expect(new Set(ids).size).toBe(ids.length);
  });
});

describe("sanitizeLayout", () => {
  it("round-trips a valid layout", () => {
    const s = run(initialLayout(), open("a.md"), { type: "splitPane", paneId: "pane-1", direction: "row" }, open("b.md"));
    expect(sanitizeLayout(JSON.parse(JSON.stringify(s)))).toEqual(s);
  });

  it.each([null, 5, "x", {}, { root: { type: "weird", id: "x" } }])("falls back for junk %j", (junk) => {
    expect(sanitizeLayout(junk)).toEqual(initialLayout());
  });

  it("repairs bad sizes, dangling active tab and focus, and advances the id counter", () => {
    const s = sanitizeLayout({
      root: {
        type: "split",
        id: "split-9",
        direction: "row",
        sizes: [-1, "x"],
        children: [
          { type: "pane", id: "pane-1", tabs: [{ id: "tab-7", path: "a.md", title: "a" }], activeTabId: "nope" },
          { type: "pane", id: "pane-2", tabs: [], activeTabId: null },
        ],
      },
      focusedPaneId: "ghost",
      nextId: 1,
    });
    if (s.root.type !== "split") throw new Error("expected split");
    expect(s.root.sizes.reduce((a, b) => a + b, 0)).toBeCloseTo(1);
    expect(listPanes(s.root)[0]!.activeTabId).toBe("tab-7");
    expect(s.focusedPaneId).toBe("pane-1");
    expect(s.nextId).toBe(10);
  });

  it("rejects duplicate ids", () => {
    const dup = { type: "pane", id: "pane-1", tabs: [], activeTabId: null };
    const s = sanitizeLayout({ root: { type: "split", id: "s", direction: "row", sizes: [1, 1], children: [dup, dup] } });
    expect(s).toEqual(initialLayout());
  });
});

describe("tabs follow the file tree", () => {
  it("renames tabs for a file and for everything inside a folder, and retitles them", () => {
    const s = run(initialLayout(), open("A/x.md"), open("A/B/y.md"), open("AB/z.md"), { type: "renamePath", from: "A", to: "C/D" });
    expect(listPanes(s.root)[0]?.tabs.map((t) => [t.path, t.title])).toEqual([["C/D/x.md", "x"], ["C/D/B/y.md", "y"], ["AB/z.md", "AB/z.md"]]);
    const f = run(initialLayout(), open("n.md"), { type: "renamePath", from: "n.md", to: "Dir/m.md" });
    expect(listPanes(f.root)[0]?.tabs[0]).toMatchObject({ path: "Dir/m.md", title: "m" });
  });

  it("closes tabs of a deleted file or folder and activates a neighbour", () => {
    const s = run(initialLayout(), open("A/x.md"), open("keep.md"), open("A/y.md"), { type: "closePath", path: "A" });
    const pane = listPanes(s.root)[0]!;
    expect(pane.tabs.map((t) => t.path)).toEqual(["keep.md"]);
    expect(pane.activeTabId).toBe(pane.tabs[0]?.id);
    const none = run(initialLayout(), open("a.md"), { type: "closePath", path: "a.md" });
    expect(listPanes(none.root)[0]).toMatchObject({ tabs: [], activeTabId: null });
  });
});

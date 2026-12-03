import { describe, expect, it, vi } from "vitest";
import { createBrowserStorage, createMemoryStorage } from "../storage/storage.ts";
import { createShellStore, STORAGE_KEY } from "./shell.ts";

describe("shell store persistence", () => {
  it("persists layout, sidebars and theme, and restores them in a new store", () => {
    const storage = createMemoryStorage();
    const a = createShellStore(storage);
    const { dispatch, setSidebarWidth, toggleSidebar, updateSettings, setActivePanel } = a.store.getState();
    dispatch({ type: "openTab", path: "a.md", title: "a" });
    dispatch({ type: "splitPane", paneId: "pane-1", direction: "row" });
    dispatch({ type: "openTab", path: "b.md", title: "b" });
    dispatch({ type: "resize", splitId: a.store.getState().layout.root.id, index: 0, delta: 0.15 });
    setSidebarWidth("left", 333);
    setActivePanel("left", "search");
    toggleSidebar("right");
    updateSettings({ theme: "dark", palette: "rust", fontSize: 18 });
    a.flush();

    const b = createShellStore(storage);
    const { layout, sidebars, settings } = b.store.getState();
    const before = a.store.getState();
    expect(layout).toEqual(before.layout);
    expect(sidebars).toEqual(before.sidebars);
    expect(sidebars.left).toMatchObject({ width: 333, activePanelId: "search" });
    expect(sidebars.right.collapsed).toBe(false);
    expect(settings).toEqual({ theme: "dark", palette: "rust", fontSize: 18 });
  });

  it("persists the file tree's sort order and falls back to name order for a bad value", () => {
    const storage = createMemoryStorage();
    const a = createShellStore(storage);
    a.store.getState().setTreeSort("modified-new");
    a.flush();
    expect(createShellStore(storage).store.getState().treeSort).toBe("modified-new");
    const bad = createMemoryStorage({ [STORAGE_KEY]: JSON.stringify({ v: 1, treeSort: "sideways" }) });
    expect(createShellStore(bad).store.getState().treeSort).toBe("name-asc");
  });

  it("debounces writes", () => {
    vi.useFakeTimers();
    const storage = createMemoryStorage();
    const set = vi.spyOn(storage, "setItem");
    const { store } = createShellStore(storage, 100);
    store.getState().setSidebarWidth("left", 200);
    store.getState().setSidebarWidth("left", 210);
    expect(set).not.toHaveBeenCalled();
    vi.advanceTimersByTime(100);
    expect(set).toHaveBeenCalledTimes(1);
    vi.useRealTimers();
  });

  it("starts from defaults on corrupt or unknown-version data", () => {
    for (const raw of ["{not json", JSON.stringify({ v: 99 }), "null"]) {
      const { store } = createShellStore(createMemoryStorage({ [STORAGE_KEY]: raw }));
      expect(store.getState().settings.theme).toBe("system");
      expect(store.getState().layout.root.type).toBe("pane");
    }
  });

  it("clamps persisted sidebar width and ignores invalid theme", () => {
    const raw = JSON.stringify({ v: 1, sidebars: { left: { width: 99999 } }, settings: { theme: "neon", fontSize: 500 } });
    const { store } = createShellStore(createMemoryStorage({ [STORAGE_KEY]: raw }));
    expect(store.getState().sidebars.left.width).toBe(600);
    expect(store.getState().settings).toEqual({ theme: "system", palette: "default", fontSize: 24 });
  });
});

describe("palette setting", () => {
  const load = (settings: unknown) =>
    createShellStore(createMemoryStorage({ [STORAGE_KEY]: JSON.stringify({ v: 1, settings }) })).store.getState().settings;

  it("migrates settings stored before palettes existed to the default palette", () => {
    expect(load({ theme: "dark", fontSize: 16 })).toEqual({ theme: "dark", palette: "default", fontSize: 16 });
  });

  it("restores a known palette and falls back to the default for anything else", () => {
    expect(load({ palette: "ocean" }).palette).toBe("ocean");
    for (const bad of ["neon", "", 3, null, {}, ["rust"]]) expect(load({ palette: bad }).palette, JSON.stringify(bad)).toBe("default");
  });

  it("persists the palette next to the theme in the same stored object", () => {
    const storage = createMemoryStorage();
    const { store, flush } = createShellStore(storage);
    store.getState().updateSettings({ palette: "forest" });
    flush();
    expect(JSON.parse(storage.getItem(STORAGE_KEY) ?? "{}").settings).toEqual({ theme: "system", palette: "forest", fontSize: 15 });
    expect(createShellStore(storage).store.getState().settings.palette).toBe("forest");
  });
});

describe("browser storage adapter", () => {
  it("never throws when localStorage throws", () => {
    const boom = () => {
      throw new Error("denied");
    };
    vi.stubGlobal("localStorage", { getItem: boom, setItem: boom, removeItem: boom });
    const s = createBrowserStorage();
    expect(s.getItem("k")).toBeNull();
    expect(() => s.setItem("k", "v")).not.toThrow();
    expect(() => s.removeItem("k")).not.toThrow();
    vi.unstubAllGlobals();
  });

  it("reads and writes through localStorage", () => {
    const s = createBrowserStorage();
    s.setItem("k", "v");
    expect(s.getItem("k")).toBe("v");
    s.removeItem("k");
    expect(s.getItem("k")).toBeNull();
  });
});

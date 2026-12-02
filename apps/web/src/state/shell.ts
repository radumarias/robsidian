import { create } from "zustand";
import { layoutReducer, initialLayout, type LayoutAction, type LayoutState } from "../layout/model.ts";
import { sanitizeLayout } from "../layout/sanitize.ts";
import type { KeyValueStorage } from "../storage/storage.ts";

export type ThemeSetting = "system" | "light" | "dark";
export type SidebarSide = "left" | "right";

export interface SidebarState {
  width: number;
  collapsed: boolean;
  activePanelId: string | null;
}

export interface Settings {
  theme: ThemeSetting;
  fontSize: number;
}

export interface ShellState {
  layout: LayoutState;
  sidebars: Record<SidebarSide, SidebarState>;
  settings: Settings;
  dispatch: (action: LayoutAction) => void;
  setSidebarWidth: (side: SidebarSide, width: number) => void;
  toggleSidebar: (side: SidebarSide) => void;
  setActivePanel: (side: SidebarSide, panelId: string) => void;
  updateSettings: (patch: Partial<Settings>) => void;
}

export const STORAGE_KEY = "robsidian.shell.v1";
export const SIDEBAR_MIN = 160;
export const SIDEBAR_MAX = 600;

const clampWidth = (w: number) => Math.min(SIDEBAR_MAX, Math.max(SIDEBAR_MIN, Math.round(w)));

export const defaultSidebars = (): Record<SidebarSide, SidebarState> => ({
  left: { width: 260, collapsed: false, activePanelId: "files" },
  right: { width: 260, collapsed: true, activePanelId: "outline" },
});

export const defaultSettings = (): Settings => ({ theme: "system", fontSize: 15 });

type Persisted = Pick<ShellState, "layout" | "sidebars" | "settings">;

export function serializeShell(s: Persisted): string {
  return JSON.stringify({ v: 1, layout: s.layout, sidebars: s.sidebars, settings: s.settings });
}

const isObj = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null;

function sidebar(v: unknown, fallback: SidebarState): SidebarState {
  if (!isObj(v)) return fallback;
  return {
    width: typeof v["width"] === "number" ? clampWidth(v["width"]) : fallback.width,
    collapsed: typeof v["collapsed"] === "boolean" ? v["collapsed"] : fallback.collapsed,
    activePanelId: typeof v["activePanelId"] === "string" ? v["activePanelId"] : fallback.activePanelId,
  };
}

export function loadShell(storage: KeyValueStorage): Persisted {
  const fresh: Persisted = { layout: initialLayout(), sidebars: defaultSidebars(), settings: defaultSettings() };
  const raw = storage.getItem(STORAGE_KEY);
  if (!raw) return fresh;
  let data: unknown;
  try {
    data = JSON.parse(raw);
  } catch {
    return fresh;
  }
  if (!isObj(data) || data["v"] !== 1) return fresh;
  const sb = isObj(data["sidebars"]) ? data["sidebars"] : {};
  const st = isObj(data["settings"]) ? data["settings"] : {};
  const theme = st["theme"] === "light" || st["theme"] === "dark" || st["theme"] === "system" ? st["theme"] : "system";
  const fontSize = typeof st["fontSize"] === "number" ? Math.min(24, Math.max(11, st["fontSize"])) : 15;
  return {
    layout: sanitizeLayout(data["layout"]),
    sidebars: { left: sidebar(sb["left"], fresh.sidebars.left), right: sidebar(sb["right"], fresh.sidebars.right) },
    settings: { theme, fontSize },
  };
}

/** Build a shell store persisted into `storage`. Writes are debounced; `flush` writes immediately. */
export function createShellStore(storage: KeyValueStorage, debounceMs = 120) {
  const store = create<ShellState>()((set) => ({
    ...loadShell(storage),
    dispatch: (action) => set((s) => ({ layout: layoutReducer(s.layout, action) })),
    setSidebarWidth: (side, width) =>
      set((s) => ({ sidebars: { ...s.sidebars, [side]: { ...s.sidebars[side], width: clampWidth(width) } } })),
    toggleSidebar: (side) =>
      set((s) => ({ sidebars: { ...s.sidebars, [side]: { ...s.sidebars[side], collapsed: !s.sidebars[side].collapsed } } })),
    setActivePanel: (side, panelId) =>
      set((s) => ({
        sidebars: { ...s.sidebars, [side]: { ...s.sidebars[side], activePanelId: panelId, collapsed: false } },
      })),
    updateSettings: (patch) => set((s) => ({ settings: { ...s.settings, ...patch } })),
  }));

  let timer: ReturnType<typeof setTimeout> | undefined;
  const flush = () => {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
    const { layout, sidebars, settings } = store.getState();
    storage.setItem(STORAGE_KEY, serializeShell({ layout, sidebars, settings }));
  };
  store.subscribe((state, prev) => {
    if (state.layout === prev.layout && state.sidebars === prev.sidebars && state.settings === prev.settings) return;
    if (timer !== undefined) clearTimeout(timer);
    timer = setTimeout(flush, debounceMs);
  });
  return { store, flush };
}

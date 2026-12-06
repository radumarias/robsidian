import { useSyncExternalStore } from "react";
import { create } from "zustand";
import type { SidebarSide } from "./shell.ts";

/**
 * Phone-sized screens (P5-09f): at this width or less the sidebars become drawers over the
 * editor and only the focused pane is shown. Keep in step with the `@media` block of the same
 * width in styles/shell.css.
 */
export const COMPACT_QUERY = "(max-width: 720px)";

const query = typeof window !== "undefined" && typeof window.matchMedia === "function" ? window.matchMedia(COMPACT_QUERY) : null;

function subscribe(onChange: () => void) {
  query?.addEventListener("change", onChange);
  return () => query?.removeEventListener("change", onChange);
}

export const isCompact = () => query?.matches ?? false;

/** True while the window is phone-sized. */
export function useCompact(): boolean {
  return useSyncExternalStore(subscribe, isCompact, () => false);
}

/**
 * Which sidebar is open as a drawer on a phone-sized screen. Not persisted, and apart from the
 * sidebars' collapsed state, so a phone always starts on the editor and a wide window keeps its
 * own layout.
 */
export const useDrawer = create<{ open: SidebarSide | null; show: (side: SidebarSide) => void; toggle: (side: SidebarSide) => void; close: () => void }>()((set) => ({
  open: null,
  show: (side) => set({ open: side }),
  toggle: (side) => set((s) => ({ open: s.open === side ? null : side })),
  close: () => set({ open: null }),
}));

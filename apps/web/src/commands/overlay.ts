import { create } from "zustand";

export type OverlayId = "palette" | "switcher" | "settings" | "templates";

/** Which overlay is open. At most one: opening one closes the other. */
export const useOverlay = create<{ open: OverlayId | null; show: (id: OverlayId) => void; close: () => void }>()((set) => ({
  open: null,
  show: (id) => set({ open: id }),
  close: () => set({ open: null }),
}));

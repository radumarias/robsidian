// Colour palettes: a second, independent choice beside light/dark. The colours themselves live in
// src/styles/theme.css as `:root[data-palette="<id>"]` overrides; this file names the palettes
// and holds the few colours the settings picker paints its swatches with (palettes.test.ts keeps
// them equal to the stylesheet). `default` is the stylesheet's base tokens and sets no attribute.

export const PALETTE_IDS = ["default", "rust", "ocean", "forest", "rose"] as const;
export type PaletteId = (typeof PALETTE_IDS)[number];
export const DEFAULT_PALETTE: PaletteId = "default";

export interface PaletteInfo {
  id: PaletteId;
  name: string;
  /** Preview colours, light and dark variant: the page background and the accent. */
  swatch: { light: { bg: string; accent: string }; dark: { bg: string; accent: string } };
}

export const PALETTES: readonly PaletteInfo[] = [
  { id: "default", name: "Default", swatch: { light: { bg: "#ffffff", accent: "#7c5cd6" }, dark: { bg: "#1e1e1e", accent: "#a78bfa" } } },
  { id: "rust", name: "Rust", swatch: { light: { bg: "#fdfaf6", accent: "#b7410e" }, dark: { bg: "#1d1917", accent: "#f0703c" } } },
  { id: "ocean", name: "Ocean", swatch: { light: { bg: "#f6fafc", accent: "#0b6a86" }, dark: { bg: "#111a21", accent: "#4fc3dc" } } },
  { id: "forest", name: "Forest", swatch: { light: { bg: "#f9fbf6", accent: "#256f3b" }, dark: { bg: "#161c17", accent: "#6bcf8a" } } },
  { id: "rose", name: "Rose", swatch: { light: { bg: "#fffafb", accent: "#b82b57" }, dark: { bg: "#1f1618", accent: "#f4799c" } } },
];

/** A stored value as a palette id; anything unknown (or missing) is the default. */
export function parsePalette(v: unknown): PaletteId {
  return PALETTE_IDS.find((id) => id === v) ?? DEFAULT_PALETTE;
}

export const paletteName = (id: PaletteId): string => PALETTES.find((p) => p.id === id)?.name ?? id;

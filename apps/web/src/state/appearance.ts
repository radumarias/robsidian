import { DEFAULT_PALETTE } from "./palettes.ts";
import type { Settings } from "./shell.ts";

/** Put the appearance settings on the document element, where theme.css reads them. */
export function applyAppearance(root: HTMLElement, { theme, palette, fontSize }: Settings): void {
  if (theme === "system") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", theme);
  if (palette === DEFAULT_PALETTE) root.removeAttribute("data-palette");
  else root.setAttribute("data-palette", palette);
  root.style.setProperty("--font-size", `${fontSize}px`);
}

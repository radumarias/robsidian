import { useOverlay } from "./overlay.ts";
import { matchesHotkey } from "./hotkey.ts";
import { availableCommands, runCommand } from "./registry.ts";

/**
 * One window-level listener runs the hotkey of every app-scoped command. Editor-scoped hotkeys
 * belong to the editor's keymaps, and a key an editor binding already handled arrives with
 * `defaultPrevented` set, so the editor wins (Mod-b is bold in a note, the sidebar elsewhere).
 * Returns the cleanup.
 */
export function installHotkeys(): () => void {
  const onKey = (e: KeyboardEvent) => {
    if (e.defaultPrevented || e.isComposing) return;
    if (useOverlay.getState().open === "settings") return;
    for (const c of availableCommands()) {
      if (!c.hotkey || c.scope === "editor" || !matchesHotkey(e, c.hotkey)) continue;
      e.preventDefault();
      void runCommand(c.id);
      return;
    }
  };
  window.addEventListener("keydown", onKey);
  return () => window.removeEventListener("keydown", onKey);
}

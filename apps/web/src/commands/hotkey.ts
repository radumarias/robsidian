// Hotkey strings use the CodeMirror spelling: modifiers joined to a key with `-`, as in
// `Mod-Shift-o`. `Mod` is Cmd on a Mac and Ctrl elsewhere.

export interface Hotkey {
  mod: boolean;
  shift: boolean;
  alt: boolean;
  /** Lower-cased `KeyboardEvent.key`. */
  key: string;
}

export function parseHotkey(spec: string): Hotkey {
  const parts = spec.split("-");
  // A trailing dash after the modifiers is the minus key.
  let key = parts.pop() ?? "";
  if (key === "" && parts.length > 0 && parts[parts.length - 1] === "") {
    parts.pop();
    key = "-";
  }
  const mods = new Set(parts);
  return { mod: mods.has("Mod"), shift: mods.has("Shift"), alt: mods.has("Alt"), key: key.toLowerCase() };
}

export const isMac = (): boolean => typeof navigator !== "undefined" && /Mac|iPhone|iPad/i.test(navigator.platform ?? "");

/** True when the keyboard event is exactly this hotkey. */
export function matchesHotkey(e: KeyboardEvent, spec: string, mac: boolean = isMac()): boolean {
  const h = parseHotkey(spec);
  const mod = mac ? e.metaKey : e.ctrlKey;
  const stray = mac ? e.ctrlKey : e.metaKey;
  return mod === h.mod && !stray && e.shiftKey === h.shift && e.altKey === h.alt && e.key.toLowerCase() === h.key;
}

const MAC_GLYPH: Record<string, string> = { Mod: "⌘", Shift: "⇧", Alt: "⌥", ArrowUp: "↑", ArrowDown: "↓", ArrowLeft: "←", ArrowRight: "→", Backspace: "⌫", Enter: "↵" };
const PC_NAME: Record<string, string> = { Mod: "Ctrl", ArrowUp: "↑", ArrowDown: "↓", ArrowLeft: "←", ArrowRight: "→" };

/** The hotkey as a person reads it: `Ctrl+Shift+O`, or `⌘⇧O` on a Mac. */
export function formatHotkey(spec: string, mac: boolean = isMac()): string {
  const parts = spec.split("-").filter((p, i, a) => p !== "" || i === a.length - 1);
  const shown = parts.map((p) => {
    const named = mac ? MAC_GLYPH[p] : PC_NAME[p];
    return named ?? (p.length === 1 ? p.toUpperCase() : p);
  });
  return mac ? shown.join("") : shown.join("+");
}

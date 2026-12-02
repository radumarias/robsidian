import type { EditorView } from "@codemirror/view";

// The editor commands act on the editor that last had focus. The palette takes focus while it
// is open, so "the focused editor" would always be none; this keeps the last one.
let active: EditorView | null = null;

export function setActiveEditor(view: EditorView): void {
  active = view;
}

export function clearActiveEditor(view: EditorView): void {
  if (active === view) active = null;
}

export const getActiveEditor = (): EditorView | null => (active?.dom.isConnected ? active : null);

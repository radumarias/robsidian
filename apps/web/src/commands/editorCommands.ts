import { getActiveEditor } from "./activeEditor.ts";
import { registerCommand } from "./registry.ts";

interface EditorCommandSpec {
  id: string;
  name: string;
  hotkey?: string;
}

/** Names and hotkeys of the editor commands. The hotkeys are bound by the editor's keymaps; here they are shown. */
export const EDITOR_COMMANDS: readonly EditorCommandSpec[] = [
  { id: "editor:toggle-bold", name: "Editor: Toggle bold", hotkey: "Mod-b" },
  { id: "editor:toggle-italic", name: "Editor: Toggle italic", hotkey: "Mod-i" },
  { id: "editor:toggle-strikethrough", name: "Editor: Toggle strikethrough" },
  { id: "editor:toggle-inline-code", name: "Editor: Toggle inline code" },
  { id: "editor:insert-link", name: "Editor: Insert link", hotkey: "Mod-k" },
  { id: "editor:toggle-task", name: "Editor: Toggle task", hotkey: "Mod-Enter" },
  { id: "editor:toggle-comment", name: "Editor: Toggle comment", hotkey: "Mod-/" },
  { id: "editor:indent-list", name: "Editor: Indent list item" },
  { id: "editor:outdent-list", name: "Editor: Outdent list item" },
  { id: "editor:toggle-live-preview", name: "Editor: Toggle Live Preview and source mode", hotkey: "Mod-e" },
  { id: "editor:undo", name: "Editor: Undo", hotkey: "Mod-z" },
  { id: "editor:redo", name: "Editor: Redo", hotkey: "Mod-Shift-z" },
  { id: "editor:find", name: "Editor: Find in note", hotkey: "Mod-f" },
  { id: "table:next-cell", name: "Table: Next cell" },
  { id: "table:previous-cell", name: "Table: Previous cell" },
  { id: "table:add-row-below", name: "Table: Add row below", hotkey: "Mod-Alt-ArrowDown" },
  { id: "table:add-row-above", name: "Table: Add row above", hotkey: "Mod-Alt-ArrowUp" },
  { id: "table:delete-row", name: "Table: Delete row", hotkey: "Mod-Alt-Backspace" },
  { id: "table:add-column-right", name: "Table: Add column right", hotkey: "Mod-Alt-ArrowRight" },
  { id: "table:add-column-left", name: "Table: Add column left", hotkey: "Mod-Alt-ArrowLeft" },
  { id: "table:delete-column", name: "Table: Delete column", hotkey: "Mod-Alt-Shift-Backspace" },
  { id: "table:align-left", name: "Table: Align column left", hotkey: "Mod-Alt-l" },
  { id: "table:align-center", name: "Table: Align column center", hotkey: "Mod-Alt-e" },
  { id: "table:align-right", name: "Table: Align column right", hotkey: "Mod-Alt-r" },
  { id: "table:format", name: "Table: Format table", hotkey: "Mod-Alt-f" },
];

/** Run an editor command on the last focused editor, then give it focus back. */
async function runInEditor(id: string): Promise<void> {
  const view = getActiveEditor();
  if (!view) return;
  const { editorCommandImpls } = await import("../editor/commandImpl.ts");
  const impl = editorCommandImpls[id];
  if (!impl) throw new Error(`No implementation for ${id}`);
  view.focus();
  impl(view);
}

export function registerEditorCommands(): void {
  for (const spec of EDITOR_COMMANDS) {
    registerCommand({ ...spec, scope: "editor", when: () => getActiveEditor() !== null, run: () => runInEditor(spec.id) });
  }
}

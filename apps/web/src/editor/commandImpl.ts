// The CodeMirror side of the editor commands (`commands/editorCommands.ts` lists them with
// names and hotkeys). Kept apart so the shell does not load CodeMirror until a note opens.
import { openSearchPanel } from "@codemirror/search";
import type { Command as CmCommand } from "@codemirror/view";
import { indentListLess, indentListMore, insertLink, toggleBold, toggleComment, toggleInlineCode, toggleItalic, toggleStrikethrough, toggleTask } from "./commands.ts";
import { toggleLivePreview } from "./livepreview/plugin.ts";
import { tableCommands } from "./livepreview/tables/commands.ts";
import { redoLocal, undoLocal } from "./yjs/binding.ts";

export const editorCommandImpls: Record<string, CmCommand> = {
  "editor:toggle-bold": toggleBold,
  "editor:toggle-italic": toggleItalic,
  "editor:toggle-strikethrough": toggleStrikethrough,
  "editor:toggle-inline-code": toggleInlineCode,
  "editor:insert-link": insertLink,
  "editor:toggle-task": toggleTask,
  "editor:toggle-comment": toggleComment,
  "editor:indent-list": indentListMore,
  "editor:outdent-list": indentListLess,
  "editor:toggle-live-preview": toggleLivePreview,
  // The editor's own Yjs undo manager (only its own edits), or CodeMirror's history in a
  // single-file tab.
  "editor:undo": undoLocal,
  "editor:redo": redoLocal,
  "editor:find": openSearchPanel,
  ...Object.fromEntries(tableCommands.map((c) => [c.id, c.run as CmCommand])),
};

/** Ids and names of the table commands, so the metadata in `commands/` can be checked against them. */
export const tableCommandIds: readonly { id: string; title: string }[] = tableCommands.map(({ id, title }) => ({ id, title }));

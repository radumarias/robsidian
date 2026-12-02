// The CodeMirror side of the editor commands (`commands/editorCommands.ts` lists them with
// names and hotkeys). Kept apart so the shell does not load CodeMirror until a note opens.
import { redo, undo } from "@codemirror/commands";
import { openSearchPanel } from "@codemirror/search";
import type { Command as CmCommand } from "@codemirror/view";
import { indentListLess, indentListMore, insertLink, toggleBold, toggleComment, toggleInlineCode, toggleItalic, toggleStrikethrough, toggleTask } from "./commands.ts";
import { toggleLivePreview } from "./livepreview/plugin.ts";
import { tableCommands } from "./livepreview/tables/commands.ts";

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
  // Undo and redo follow whatever history the document source installs.
  "editor:undo": undo,
  "editor:redo": redo,
  "editor:find": openSearchPanel,
  ...Object.fromEntries(tableCommands.map((c) => [c.id, c.run as CmCommand])),
};

/** Ids and names of the table commands, so the metadata in `commands/` can be checked against them. */
export const tableCommandIds: readonly { id: string; title: string }[] = tableCommands.map(({ id, title }) => ({ id, title }));

import { deleteMarkupBackward, insertNewlineContinueMarkupCommand } from "@codemirror/lang-markdown";
import type { StateCommand } from "@codemirror/state";
import type { KeyBinding } from "@codemirror/view";
import { indentListLess, indentListMore, insertLink, toggleBold, toggleComment, toggleItalic, toggleTask } from "./commands.ts";

/** Enter: continue a list, task or quote; on an empty item, end it. `nonTightLists: false` stops a second empty item from first turning the list loose, as Obsidian does. */
export const continueMarkup: StateCommand = insertNewlineContinueMarkupCommand({ nonTightLists: false });

/**
 * The Obsidian-style bindings. Install them at a higher precedence than `defaultKeymap`, which
 * binds `Mod-i`, `Mod-/` and `Mod-Enter` to other things.
 */
export const markdownKeymap: readonly KeyBinding[] = [
  { key: "Mod-b", run: toggleBold, preventDefault: true },
  { key: "Mod-i", run: toggleItalic, preventDefault: true },
  { key: "Mod-k", run: insertLink, preventDefault: true },
  { key: "Mod-Enter", run: toggleTask, preventDefault: true },
  { key: "Mod-/", run: toggleComment, preventDefault: true },
  { key: "Tab", run: indentListMore },
  { key: "Shift-Tab", run: indentListLess },
  { key: "Enter", run: continueMarkup },
  { key: "Backspace", run: deleteMarkupBackward },
];

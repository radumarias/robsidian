import { Prec, type Extension } from "@codemirror/state";
import { keymap } from "@codemirror/view";
import { tableKeymap } from "./commands.ts";
import { tableTheme } from "./theme.ts";

export * from "./commands.ts";
export * from "./model.ts";
export { TableWidget } from "./widget.ts";
export { displayWidth } from "./width.ts";

/** The table keys and styles. The renderer itself is `tableRenderer`. */
export const tablesExtension: Extension = [tableTheme, Prec.highest(keymap.of(tableKeymap))];

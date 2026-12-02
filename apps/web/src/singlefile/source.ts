import { history, historyKeymap, redo } from "@codemirror/commands";
import { keymap, EditorView } from "@codemirror/view";
import { Prec } from "@codemirror/state";
import { getSingleFile, isSingleFilePath, saveSingleFile, setText } from "./files.ts";
import type { DocumentSource } from "../editor/source.ts";

/** A `DocumentSource` for a file opened without a vault: its text lives in `files.ts`. */
export function singleFileSource(path: string): DocumentSource {
  return {
    path,
    initialText: () => getSingleFile(path)?.text ?? "",
    extensions: () => [
      EditorView.updateListener.of((u) => {
        if (u.docChanged) setText(path, u.state.doc.toString());
      }),
      Prec.highest(
        keymap.of([
          {
            key: "Mod-s",
            preventDefault: true,
            run: () => {
              void saveSingleFile(path).catch((e) => console.error("Save failed", e));
              return true;
            },
          },
        ]),
      ),
      history(),
      keymap.of([...historyKeymap, { key: "Mod-Shift-z", run: redo, preventDefault: true }]),
    ],
    dispose: () => {},
  };
}

export { isSingleFilePath };

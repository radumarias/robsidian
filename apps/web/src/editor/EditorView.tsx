import { useEffect, useRef } from "react";
import type { EditorViewProps } from "../panels/registry.tsx";
import { clearActiveEditor, setActiveEditor } from "../commands/activeEditor.ts";
import { createEditor } from "./create.ts";
import { linkSupport } from "./links/index.ts";
import { openDocumentSource } from "./source.ts";

/**
 * The editor for a note tab. It only hosts `createEditor`: all editing behavior lives in the
 * CodeMirror extensions, which know nothing about React.
 */
export function EditorView({ path, title }: EditorViewProps) {
  const host = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const parent = host.current;
    if (!parent) return;
    const source = openDocumentSource(path);
    const editor = createEditor({
      parent,
      doc: source.initialText(),
      extensions: [source.extensions(), linkSupport(path)],
      ariaLabel: `Editing ${path}`,
      placeholder: "Start writing",
    });
    const { view } = editor;
    setActiveEditor(view);
    const onFocus = () => setActiveEditor(view);
    view.dom.addEventListener("focusin", onFocus);
    return () => {
      view.dom.removeEventListener("focusin", onFocus);
      clearActiveEditor(view);
      editor.destroy();
      source.dispose();
    };
  }, [path]);

  return (
    <article className="editor-view" aria-label={title}>
      <h1 className="editor-title">{title}</h1>
      <div className="editor-host" ref={host} data-testid="editor" />
    </article>
  );
}

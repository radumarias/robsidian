import type { EditorViewProps } from "../panels/registry.tsx";

/** Placeholder editor. P1-05 replaces this with the CodeMirror view for `path`. */
export function EditorView({ path, title }: EditorViewProps) {
  return (
    <article className="editor-view" aria-label={title}>
      <h1 className="editor-title">{title}</h1>
      <p className="muted">{path}</p>
      <p className="muted">The editor for this note loads here.</p>
    </article>
  );
}

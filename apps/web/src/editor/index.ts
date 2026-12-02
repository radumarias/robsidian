// The note editor. `createEditor` and everything it installs are free of React and can run in a
// webview; `EditorView` is the React host the pane renders for note tabs.
export { baseExtensions, createEditor, type EditorHandle, type EditorOptions } from "./create.ts";
export { EditorView } from "./EditorView.tsx";
export {
  indentListLess,
  indentListMore,
  insertLink,
  toggleBold,
  toggleComment,
  toggleInlineCode,
  toggleItalic,
  toggleStrikethrough,
  toggleTask,
  toggleWrap,
} from "./commands.ts";
export { continueMarkup, markdownKeymap } from "./keymap.ts";
export { htmlToMarkdown, pasteExtension, pasteFilesHandler, pasteSpec, type ClipboardContent } from "./paste.ts";
export {
  clearMemoryDocuments,
  getDocumentSourceFactory,
  memoryDocumentSource,
  openDocumentSource,
  setDocumentSourceFactory,
  type DocumentSource,
  type DocumentSourceFactory,
} from "./source.ts";

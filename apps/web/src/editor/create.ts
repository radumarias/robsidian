import { closeBrackets, closeBracketsKeymap } from "@codemirror/autocomplete";
import { defaultKeymap } from "@codemirror/commands";
import { languages } from "@codemirror/language-data";
import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { indentUnit } from "@codemirror/language";
import { search, searchKeymap } from "@codemirror/search";
import { EditorState, Prec, type Extension } from "@codemirror/state";
import { crosshairCursor, drawSelection, dropCursor, EditorView, keymap, placeholder, rectangularSelection } from "@codemirror/view";
import { mathSyntax } from "./math/syntax.ts";
import { markdownKeymap } from "./keymap.ts";
import { embedExtensions } from "./links/host.ts";
import { linkExtensions } from "./links/index.ts";
import { livePreviewExtensions } from "./livepreview/index.ts";
import { livePreviewMarkdown } from "./livepreview/syntax/index.ts";
import { pasteExtension } from "./paste.ts";
import { editorThemeExtensions } from "./theme.ts";

/** Everything the editor needs except where its text lives. There is deliberately no `history()`: undo comes from the document source. */
export function baseExtensions(): Extension[] {
  return [
    // GFM: tables, task lists, strikethrough, autolinks. The language's own keymap is off; ours
    // is in `markdownKeymap`.
    markdown({ base: markdownLanguage, addKeymap: false, extensions: [...livePreviewMarkdown, mathSyntax], codeLanguages: languages }),
    EditorView.lineWrapping,
    EditorState.allowMultipleSelections.of(true),
    drawSelection(),
    dropCursor(),
    rectangularSelection(),
    crosshairCursor(),
    // `[` then `[` gives `[[]]`, the wikilink pair; `]` types over the closer.
    closeBrackets(),
    EditorState.languageData.of(() => [{ closeBrackets: { brackets: ["(", "[", "{", '"', "`"] } }]),
    // The search panel on Mod-f; Mod-d (select next match) is in `searchKeymap` too.
    search({ top: true }),
    indentUnit.of("\t"),
    EditorState.tabSize.of(4),
    // tabindex: the text is focusable as it is (contenteditable), but axe's scrollable-region rule
    // looks for a tabindex, and a long note on a phone scrolls (P5-09f).
    EditorView.contentAttributes.of({ spellcheck: "true", tabindex: "0" }),
    pasteExtension,
    Prec.high(keymap.of([...markdownKeymap, ...closeBracketsKeymap])),
    keymap.of([...searchKeymap, ...defaultKeymap]),
    editorThemeExtensions,
    // Links: resolution through the core, Mod-click, autocomplete after `[[`. Before Live
    // Preview, whose decorations read what it keeps.
    linkExtensions,
    // Live Preview hides syntax away from the cursor; Mod-e switches to source mode.
    livePreviewExtensions(),
    // An embedded note is shown in a read-only editor made from these.
    embedExtensions.of(() => baseExtensions()),
  ];
}

export interface EditorOptions {
  /** The element the editor is appended to. */
  parent: Element;
  /** Starting text. */
  doc?: string;
  /** Source bindings (sync, undo) and anything else, added after the base set. */
  extensions?: Extension;
  /** Accessible name for the text area. */
  ariaLabel?: string;
  /** Text shown while the note is empty. */
  placeholder?: string;
}

export interface EditorHandle {
  readonly view: EditorView;
  getText(): string;
  focus(): void;
  destroy(): void;
}

/** Create a CodeMirror editor for a Markdown note. No React: this runs the same in a webview. */
export function createEditor({ parent, doc = "", extensions = [], ariaLabel, placeholder: hint }: EditorOptions): EditorHandle {
  const view = new EditorView({
    parent,
    state: EditorState.create({
      doc,
      extensions: [
        baseExtensions(),
        ariaLabel ? EditorView.contentAttributes.of({ "aria-label": ariaLabel }) : [],
        hint ? placeholder(hint) : [],
        extensions,
      ],
    }),
  });
  return {
    view,
    getText: () => view.state.doc.toString(),
    focus: () => view.focus(),
    destroy: () => view.destroy(),
  };
}

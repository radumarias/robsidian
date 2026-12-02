import { EditorSelection, Facet, type EditorState, type TransactionSpec } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import TurndownService from "turndown";
import { inCode, isUrl } from "./commands.ts";

// ---- HTML to Markdown ------------------------------------------------------------------------

let turndown: TurndownService | undefined;

function service(): TurndownService {
  if (turndown) return turndown;
  const td = new TurndownService({
    headingStyle: "atx",
    bulletListMarker: "-",
    codeBlockStyle: "fenced",
    emDelimiter: "*",
    strongDelimiter: "**",
    hr: "---",
    linkStyle: "inlined",
  });
  td.remove(["style", "script", "meta", "title", "link"]);

  td.addRule("strikethrough", { filter: (node) => ["DEL", "S", "STRIKE"].includes(node.nodeName), replacement: (content) => `~~${content}~~` });

  // Google Docs wraps everything in `<b style="font-weight:normal">`, which is not bold.
  td.addRule("notBold", {
    filter: (node) => node.nodeName === "B" && /font-weight:\s*normal/i.test(node.getAttribute("style") ?? ""),
    replacement: (content) => content,
  });

  // `- item`, not turndown's `-   item`, and nested content indented to the item's text.
  td.addRule("listItem", {
    filter: "li",
    replacement: (content, node) => {
      const parent = node.parentElement;
      let prefix = "- ";
      if (parent?.nodeName === "OL") {
        const start = Number.parseInt(parent.getAttribute("start") ?? "1", 10) || 1;
        prefix = `${start + Array.prototype.indexOf.call(parent.children, node)}. `;
      }
      const body = content
        .replace(/^\n+/, "")
        .replace(/\n+$/, "")
        .replace(/^(\[[ x]\])(?=\S)/, "$1 ").replace(/\n/g, `\n${" ".repeat(prefix.length)}`);
      return prefix + body + (node.nextSibling && !body.endsWith("\n") ? "\n" : "");
    },
  });
  td.addRule("taskCheckbox", {
    filter: (node) => node.nodeName === "INPUT" && node.getAttribute("type") === "checkbox",
    replacement: (_content, node) => ((node as HTMLInputElement).checked || node.hasAttribute("checked") ? "[x]" : "[ ]"),
  });

  td.addRule("tableSection", { filter: ["thead", "tbody", "tfoot"], replacement: (content) => content });
  td.addRule("tableCell", {
    filter: ["th", "td"],
    replacement: (content, node) => {
      const cell = content.trim().replace(/\s*\n+\s*/g, " ").replace(/\|/g, "\\|");
      return `${node.previousElementSibling ? " " : "| "}${cell} |`;
    },
  });
  td.addRule("tableRow", {
    filter: "tr",
    replacement: (content, node) => {
      const row = node as HTMLElement;
      const header = row.closest("table")?.querySelector("tr") === row;
      return `${content}\n${header ? `|${" --- |".repeat(row.children.length)}\n` : ""}`;
    },
  });
  td.addRule("table", { filter: "table", replacement: (content) => `\n\n${content.trim()}\n\n` });

  turndown = td;
  return td;
}

/** Convert clipboard HTML to Markdown. */
export function htmlToMarkdown(html: string): string {
  return service().turndown(html).trim();
}

const FORMATTING = "a[href],strong,b,em,i,h1,h2,h3,h4,h5,h6,ul,ol,li,table,pre,code,blockquote,img,del,s,strike,hr";

/**
 * Does the HTML carry formatting worth converting? Code editors and terminals put plain text in
 * styled `<div>` and `<span>`; for those the plain text is the better paste.
 */
export function hasFormatting(html: string): boolean {
  return new DOMParser().parseFromString(html, "text/html").body.querySelector(FORMATTING) !== null;
}

// ---- Paste -----------------------------------------------------------------------------------

export interface ClipboardContent {
  text: string;
  html: string;
}

/**
 * What a paste should do, or null to leave it to CodeMirror's plain-text paste.
 *
 * - A URL pasted over a selection makes `[selection](url)`.
 * - Rich HTML becomes Markdown, except inside code.
 */
export function pasteSpec(state: EditorState, clip: ClipboardContent): TransactionSpec | null {
  const text = clip.text.trim();
  const base = { scrollIntoView: true, userEvent: "input.paste" };

  if (isUrl(text) && state.selection.ranges.some((r) => !r.empty && !inCode(state, r.from))) {
    return {
      ...state.changeByRange((range) => {
        if (range.empty || inCode(state, range.from)) {
          return { changes: { from: range.from, to: range.to, insert: text }, range: EditorSelection.cursor(range.from + text.length) };
        }
        const label = state.sliceDoc(range.from, range.to);
        const insert = `[${label}](${text})`;
        return { changes: { from: range.from, to: range.to, insert }, range: EditorSelection.cursor(range.from + insert.length) };
      }),
      ...base,
    };
  }

  if (clip.html && !inCode(state, state.selection.main.from) && hasFormatting(clip.html)) {
    const markdown = htmlToMarkdown(clip.html);
    if (markdown) return { ...state.replaceSelection(markdown), ...base };
  }
  return null;
}

/**
 * Hook for pasted files. P1-08 and later rows add a handler (save the image into the vault and
 * insert an embed) with `pasteFilesHandler.of(fn)`. A handler returns true when it took the
 * files; until one does, pasting an image does nothing special.
 */
export const pasteFilesHandler = Facet.define<(files: File[], view: EditorView) => boolean>();

export const pasteExtension = EditorView.domEventHandlers({
  paste(event, view) {
    const data = event.clipboardData;
    if (!data) return false;
    const files = Array.from(data.files).filter((f) => f.type.startsWith("image/"));
    if (files.length) {
      for (const handle of view.state.facet(pasteFilesHandler)) {
        if (handle(files, view)) {
          event.preventDefault();
          return true;
        }
      }
    }
    const spec = pasteSpec(view.state, { text: data.getData("text/plain"), html: data.getData("text/html") });
    if (!spec) return false;
    event.preventDefault();
    view.dispatch(spec);
    return true;
  },
});

import { EditorView, WidgetType } from "@codemirror/view";
import type { SyntaxRenderer } from "../registry.ts";
import { LivePreviewWidget } from "../widget.ts";

/**
 * Obsidian callouts: a blockquote whose first line is `> [!type]`, `> [!type]+ Title` or
 * `> [!type]- Title`. `+` is foldable and open, `-` foldable and closed.
 *
 * Fold state lives in the document, in the `+` / `-` character: clicking the chevron
 * rewrites that one character. (Obsidian keeps the click state in the view only; writing it
 * back makes the state survive reload and sync, and the note stays valid Obsidian Markdown.)
 */

export type CalloutType =
  | "note"
  | "abstract"
  | "info"
  | "todo"
  | "tip"
  | "success"
  | "question"
  | "warning"
  | "failure"
  | "danger"
  | "bug"
  | "example"
  | "quote";

const ALIASES: Record<string, CalloutType> = {
  note: "note",
  abstract: "abstract",
  summary: "abstract",
  tldr: "abstract",
  info: "info",
  todo: "todo",
  tip: "tip",
  hint: "tip",
  important: "tip",
  success: "success",
  check: "success",
  done: "success",
  question: "question",
  help: "question",
  faq: "question",
  warning: "warning",
  caution: "warning",
  attention: "warning",
  failure: "failure",
  fail: "failure",
  missing: "failure",
  danger: "danger",
  error: "danger",
  bug: "bug",
  example: "example",
  quote: "quote",
  cite: "quote",
};

/** Canonical type for a callout name; unknown names look like a note, as in Obsidian. */
export function calloutType(name: string): CalloutType {
  return ALIASES[name.toLowerCase()] ?? "note";
}

export interface CalloutHead {
  /** The name as written, lower-cased. */
  name: string;
  type: CalloutType;
  fold: "+" | "-" | "";
  /** The title as written, or the capitalised name when none is given. */
  title: string;
  /** Offset of the fold character in the document, or -1. */
  foldAt: number;
}

const HEAD = /^>[ \t]?\[!([A-Za-z0-9_-]+)\]([+-]?)[ \t]*(.*)$/;

/** Parse a callout's first line, starting at the blockquote's `>`. Null when it is not a callout. */
export function parseCalloutHead(text: string, from: number): CalloutHead | null {
  const m = HEAD.exec(text);
  if (!m) return null;
  const name = (m[1] ?? "").toLowerCase();
  const fold = (m[2] ?? "") as "+" | "-" | "";
  const title = (m[3] ?? "").trim() || name.charAt(0).toUpperCase() + name.slice(1);
  const foldAt = fold ? from + text.indexOf("]") + 1 : -1;
  return { name, type: calloutType(name), fold, title, foldAt };
}

const S = (inner: string) =>
  `<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${inner}</svg>`;

const ICONS: Record<CalloutType, string> = {
  note: S('<path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"/>'),
  abstract: S('<rect x="8" y="2" width="8" height="4" rx="1"/><path d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2"/><path d="M9 12h6M9 16h6"/>'),
  info: S('<circle cx="12" cy="12" r="10"/><path d="M12 16v-4M12 8h.01"/>'),
  todo: S('<circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/>'),
  tip: S('<path d="M8.5 14.5A2.5 2.5 0 0 0 11 12c0-1.4-.5-2-1-3-1.1-2.1-.2-4 2-6 .5 2.5 2 4.9 4 6.5 2 1.6 3 3.5 3 5.5a7 7 0 1 1-14 0c0-1.2.4-2.4 1-3 .5.5 1 2.5 2.5 2.5Z"/>'),
  success: S('<path d="M20 6 9 17l-5-5"/>'),
  question: S('<circle cx="12" cy="12" r="10"/><path d="M9.1 9a3 3 0 0 1 5.8 1c0 2-3 3-3 3M12 17h.01"/>'),
  warning: S('<path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0Z"/><path d="M12 9v4M12 17h.01"/>'),
  failure: S('<path d="M18 6 6 18M6 6l12 12"/>'),
  danger: S('<path d="M13 2 3 14h9l-1 8 10-12h-9l1-8Z"/>'),
  bug: S('<rect x="8" y="6" width="8" height="14" rx="4"/><path d="M19 7l-3 2M5 7l3 2M19 19l-3-2M5 19l3-2M20 13h-4M4 13h4M10 4l1 2M14 4l-1 2"/>'),
  example: S('<path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01"/>'),
  quote: S('<path d="M3 21c3 0 7-1 7-8V5c0-1.3-1-2-2-2H4c-1 0-2 .7-2 2v6c0 1 1 2 2 2h4M15 21c3 0 7-1 7-8V5c0-1.3-1-2-2-2h-4c-1 0-2 .7-2 2v6c0 1 1 2 2 2h4"/>'),
};

const CHEVRON = S('<path d="m6 9 6 6 6-6"/>');

/** The title row: icon, title and, for foldable callouts, a chevron button. */
export class CalloutTitleWidget extends LivePreviewWidget {
  constructor(
    readonly type: CalloutType,
    readonly title: string,
    readonly fold: "+" | "-" | "",
  ) {
    super();
  }

  get key(): string {
    return `${this.type}|${this.fold}|${this.title}`;
  }

  toDOM(view: EditorView): HTMLElement {
    const root = document.createElement("span");
    root.className = "cm-lp-callout-title";
    const icon = document.createElement("span");
    icon.className = "cm-lp-callout-icon";
    icon.innerHTML = ICONS[this.type];
    const text = document.createElement("span");
    text.className = "cm-lp-callout-title-text";
    text.textContent = this.title;
    root.append(icon, text);
    if (this.fold) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "cm-lp-callout-fold";
      button.setAttribute("aria-label", this.fold === "-" ? "Expand callout" : "Collapse callout");
      button.setAttribute("aria-expanded", String(this.fold === "+"));
      button.innerHTML = CHEVRON;
      button.addEventListener("mousedown", (e) => e.preventDefault());
      button.addEventListener("click", (e) => {
        e.preventDefault();
        toggleFold(view, view.posAtDOM(root));
      });
      root.append(button);
    }
    return root;
  }

  ignoreEvent(event: Event): boolean {
    return (event.target as Element | null)?.closest?.("button") != null;
  }
}

/** Flip `+` and `-` on the callout whose first line is at `pos`. Returns whether it changed the document. */
export function toggleFold(view: EditorView, pos: number): boolean {
  const line = view.state.doc.lineAt(pos);
  const head = parseCalloutHead(line.text.slice(Math.max(0, line.text.indexOf(">"))), line.from + Math.max(0, line.text.indexOf(">")));
  if (!head || !head.fold) return false;
  view.dispatch({ changes: { from: head.foldAt, to: head.foldAt + 1, insert: head.fold === "+" ? "-" : "+" } });
  return true;
}

/** Zero-size stand-in for a folded callout's body. */
class FoldedBodyWidget extends WidgetType {
  eq(other: WidgetType): boolean {
    return other instanceof FoldedBodyWidget;
  }
  toDOM(): HTMLElement {
    const el = document.createElement("span");
    el.className = "cm-lp-callout-folded-body";
    return el;
  }
}
const foldedBody = new FoldedBodyWidget();

export const calloutRenderer: SyntaxRenderer = {
  name: "callout",
  nodes: ["Blockquote"],
  kind: "block",
  reveal: "lines",
  render(ref, cx) {
    const doc = cx.state.doc;
    const firstLine = doc.lineAt(ref.from);
    const head = parseCalloutHead(doc.sliceString(ref.from, firstLine.to), ref.from);
    if (!head) return;
    const lastLine = doc.lineAt(ref.to);
    const folded = head.fold === "-" && !cx.revealed;
    const base = `cm-lp-callout cm-lp-callout-${head.type}`;
    cx.line(firstLine.from, `${base} cm-lp-callout-first${folded || firstLine.number === lastLine.number ? " cm-lp-callout-last" : ""}`);
    if (folded) {
      if (lastLine.number > firstLine.number) cx.replace(firstLine.to, lastLine.to, foldedBody);
    } else {
      for (let n = firstLine.number + 1; n <= lastLine.number; n++) {
        cx.line(doc.line(n).from, `${base}${n === lastLine.number ? " cm-lp-callout-last" : ""}`);
      }
    }
    if (cx.revealed) {
      cx.mark(ref.from, firstLine.to, "cm-lp-callout-raw");
      return;
    }
    cx.replace(ref.from, firstLine.to, new CalloutTitleWidget(head.type, head.title, head.fold));
    if (folded) return;
    // Continuation lines carry their `>` inside the paragraph node, so read them from the text.
    const prefix = ref.from - firstLine.from;
    for (let n = firstLine.number + 1; n <= lastLine.number; n++) {
      const line = doc.line(n);
      const m = /^>[ \t]?/.exec(line.text.slice(prefix));
      if (m) cx.hide(line.from + prefix, line.from + prefix + m[0].length);
    }
  },
};

const COLORS: Record<CalloutType, string> = {
  note: "8, 109, 221",
  abstract: "0, 176, 255",
  info: "8, 109, 221",
  todo: "8, 109, 221",
  tip: "0, 191, 188",
  success: "8, 176, 80",
  question: "224, 144, 0",
  warning: "224, 144, 0",
  failure: "233, 49, 71",
  danger: "233, 49, 71",
  bug: "233, 49, 71",
  example: "120, 82, 238",
  quote: "158, 158, 158",
};

const typeRules: Record<string, Record<string, string>> = {};
for (const [type, rgb] of Object.entries(COLORS)) typeRules[`.cm-lp-callout-${type}`] = { "--lp-callout": rgb };

export const calloutTheme = EditorView.baseTheme({
  ...typeRules,
  ".cm-lp-callout": {
    backgroundColor: "rgba(var(--lp-callout), 0.1)",
    borderLeft: "3px solid rgb(var(--lp-callout))",
    padding: "0 14px",
  },
  ".cm-lp-callout-first": { borderTopRightRadius: "6px", paddingTop: "6px", fontWeight: "600" },
  ".cm-lp-callout-last": { borderBottomRightRadius: "6px", paddingBottom: "6px" },
  ".cm-lp-callout-first.cm-lp-callout-last": { paddingBottom: "6px" },
  ".cm-lp-callout-raw": { color: "var(--text-muted)", fontWeight: "400" },
  ".cm-lp-callout-title": {
    display: "inline-flex",
    width: "100%",
    verticalAlign: "top",
    alignItems: "center",
    gap: "8px",
    color: "rgb(var(--lp-callout))",
  },
  ".cm-lp-callout-icon": { display: "inline-flex" },
  ".cm-lp-callout-title-text": { flex: "1" },
  ".cm-lp-callout-fold": {
    display: "inline-flex",
    padding: "2px",
    color: "inherit",
    background: "transparent",
    border: "none",
    borderRadius: "4px",
    cursor: "pointer",
    "&:hover": { backgroundColor: "var(--bg-hover)" },
    "& svg": { transition: "transform 0.15s" },
  },
  ".cm-lp-callout-fold[aria-expanded=false] svg": { transform: "rotate(-90deg)" },
});

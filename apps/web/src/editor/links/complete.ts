// Autocomplete after `[[` and `![[`. The core ranks and words the entries (`suggestLinks`); this
// file finds what was typed, asks, and writes the chosen link into the text.
import { autocompletion, type Completion, type CompletionContext, type CompletionResult } from "@codemirror/autocomplete";
import { syntaxTree } from "@codemirror/language";
import { EditorView } from "@codemirror/view";
import type { EditorState, Extension } from "@codemirror/state";
import type { LinkSuggestion } from "../../core/protocol.gen.ts";
import { linkContext } from "./host.ts";

/** How many entries one request asks for. */
const LIMIT = 50;

export interface LinkQuery {
  /** Just after the `[[`. */
  from: number;
  /** The cursor. */
  to: number;
  /** What was typed since the brackets. */
  query: string;
  embed: boolean;
}

/**
 * Whether `pos` is inside an unfinished link, and what was typed in it. Not when the brackets
 * are escaped or in code, when the link is already closed before `pos`, or once a `|` has
 * started the alias (nothing to suggest then).
 */
export function linkQueryAt(state: EditorState, pos: number): LinkQuery | null {
  const line = state.doc.lineAt(pos);
  const before = line.text.slice(0, pos - line.from);
  const open = before.lastIndexOf("[[");
  if (open < 0 || before[open - 1] === "\\") return null;
  const query = before.slice(open + 2);
  if (query.includes("]") || query.includes("|")) return null;
  for (let node = syntaxTree(state).resolveInner(pos, -1); node.parent; node = node.parent) {
    if (node.name === "InlineCode" || node.name === "CodeText" || node.name === "FencedCode" || node.name === "CodeBlock") return null;
  }
  return { from: line.from + open + 2, to: pos, query, embed: open > 0 && before[open - 1] === "!" };
}

/**
 * Replace what was typed with the link text, and close the link: when `]]` follows at once,
 * the cursor goes past it; when a `]]` follows later in the line, it is left to close this
 * link; otherwise `]]` is added.
 */
export function insertLink(view: EditorView, insert: string, from: number, to: number): void {
  const doc = view.state.doc;
  const line = doc.lineAt(to);
  const rest = line.text.slice(to - line.from);
  const next = rest.indexOf("[[");
  const close = rest.indexOf("]]");
  const closed = close >= 0 && (next < 0 || close < next);
  const adjacent = rest.startsWith("]]");
  const text = closed ? insert : `${insert}]]`;
  const cursor = from + insert.length + (adjacent ? 2 : closed ? 0 : 2);
  view.dispatch({ changes: { from, to, insert: text }, selection: { anchor: cursor }, scrollIntoView: true, userEvent: "input.complete" });
}

function option(s: LinkSuggestion): Completion {
  const detail =
    s.kind === "note" ? s.path
    : s.kind === "alias" ? `alias of ${s.path}`
    : s.kind === "heading" ? `H${s.level ?? ""} ${s.path}`
    : (s.detail ?? s.path);
  return {
    label: s.label,
    detail,
    type: s.kind,
    apply: (view, _completion, from, to) => insertLink(view, s.insert, from, to),
  };
}

export async function linkCompletionSource(context: CompletionContext): Promise<CompletionResult | null> {
  const ctx = context.state.facet(linkContext);
  const host = ctx?.host();
  if (!ctx || !host) return null;
  const q = linkQueryAt(context.state, context.pos);
  if (!q) return null;
  const abort = new AbortController();
  context.addEventListener("abort", () => abort.abort());
  let list: LinkSuggestion[];
  try {
    list = await host.suggest(ctx.path, q.query, LIMIT, abort.signal);
  } catch {
    return null;
  }
  if (context.aborted) return null;
  // The core has ranked them: CodeMirror must not filter or sort again.
  return { from: q.from, options: list.map(option), filter: false };
}

const popupTheme = EditorView.baseTheme({
  ".cm-tooltip.cm-tooltip-autocomplete > ul": { fontFamily: "var(--font-ui)", maxHeight: "16em" },
  ".cm-tooltip.cm-tooltip-autocomplete > ul > li": { padding: "2px 8px", display: "flex", gap: "0.75em", alignItems: "baseline" },
  ".cm-tooltip.cm-tooltip-autocomplete > ul > li[aria-selected]": { backgroundColor: "var(--accent-soft)", color: "var(--text)" },
  ".cm-tooltip.cm-tooltip-autocomplete .cm-completionDetail": { color: "var(--text-muted)", fontStyle: "normal", fontSize: "0.85em", marginLeft: "auto", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", maxWidth: "20em" },
});

/** The popup after `[[`. */
export const linkCompletion: Extension = [autocompletion({ override: [linkCompletionSource], icons: false, activateOnTyping: true }), popupTheme];

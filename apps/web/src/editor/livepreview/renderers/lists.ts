import type { SyntaxNode } from "@lezer/common";
import { EditorView } from "@codemirror/view";
import type { SyntaxRenderer } from "../registry.ts";
import { LivePreviewWidget } from "../widget.ts";
import { depthOf, skipSpaces } from "./util.ts";

// ---- Bullets ---------------------------------------------------------------------------------

const BULLETS = ["•", "◦", "▪"];

/** A bullet drawn in place of `-`, `*` or `+`. The glyph depends on the nesting level. */
class BulletWidget extends LivePreviewWidget {
  constructor(readonly key: string) {
    super();
  }
  toDOM(): HTMLElement {
    const el = document.createElement("span");
    el.className = "cm-lp-bullet";
    el.textContent = this.key;
    el.setAttribute("aria-hidden", "true");
    return el;
  }
}

/** The status character of a custom task (`[-]`, `[>]`) at the start of an item's text, if it has one. */
const CUSTOM_STATUS = /^\[([^\]\s])\](?=\s|$)/;

function customStatus(item: SyntaxNode, text: (from: number, to: number) => string): { from: number; to: number } | null {
  const first = item.firstChild?.nextSibling;
  if (!first || first.name !== "Paragraph") return null;
  const m = CUSTOM_STATUS.exec(text(first.from, Math.min(first.to, first.from + 4)));
  if (!m || m[1] === "x" || m[1] === "X") return null;
  return { from: first.from, to: first.from + 3 };
}

/**
 * List markers. A bullet marker (`-`, `*`, `+`) is drawn as a bullet and an ordered marker
 * (`1.`, `1)`) is tinted; on the line the cursor is on, the marker is shown as typed. An item
 * with a checkbox has no bullet at all while the cursor is elsewhere.
 */
export const listMarkRenderer: SyntaxRenderer = {
  name: "list-mark",
  nodes: ["ListMark"],
  reveal: "lines",
  render(ref, cx) {
    const item = ref.node.parent;
    if (!item || item.name !== "ListItem") return;
    if (item.parent?.name === "OrderedList") {
      cx.mark(ref.from, ref.to, "cm-lp-ordered");
      return;
    }
    if (cx.revealed) {
      cx.mark(ref.from, ref.to, "cm-lp-list-mark");
      return;
    }
    const hasCheckbox = item.getChild("Task") !== null || customStatus(item, (a, b) => cx.state.sliceDoc(a, b)) !== null;
    if (hasCheckbox) {
      cx.hide(ref.from, skipSpaces(cx.state.doc, ref.to, ref.to + 1));
      return;
    }
    const level = Math.min(depthOf(item, "ListItem"), BULLETS.length - 1);
    cx.replace(ref.from, ref.to, new BulletWidget(BULLETS[level] as string));
  },
};

// ---- Task checkboxes -------------------------------------------------------------------------

/**
 * The checkbox drawn in place of `[ ]` and `[x]`. A click flips the character in the
 * document, so the change goes through the same path as typing: undo, sync and saving see it.
 */
class CheckboxWidget extends LivePreviewWidget {
  constructor(readonly checked: boolean) {
    super();
  }
  get key(): string {
    return this.checked ? "x" : " ";
  }
  toDOM(view: EditorView): HTMLElement {
    const el = document.createElement("span");
    el.className = this.checked ? "cm-lp-checkbox cm-lp-checked" : "cm-lp-checkbox";
    el.setAttribute("role", "checkbox");
    el.setAttribute("aria-checked", String(this.checked));
    el.setAttribute("aria-label", "Task");
    // Without this the click moves the cursor into the marker and reveals it.
    el.addEventListener("mousedown", (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      toggleTask(view, el);
    });
    return el;
  }
  // Clicks are ours: the editor does not turn them into selections.
  ignoreEvent(): boolean {
    return true;
  }
}

/** Flip the checkbox drawn by `dom`: `[ ]` becomes `[x]`, `[x]` and `[X]` become `[ ]`. */
export function toggleTask(view: EditorView, dom: HTMLElement): boolean {
  const pos = view.posAtDOM(dom);
  const line = view.state.doc.lineAt(pos);
  const text = line.text;
  // The widget replaces the three characters of the marker, so `pos` is at its `[`.
  const at = pos - line.from;
  const found = /^\[([ xX])\]/.exec(text.slice(at, at + 3)) ? at : text.indexOf("[", Math.max(0, at - 1));
  const m = /^\[([ xX])\]/.exec(text.slice(found, found + 3));
  if (!m) return false;
  const from = line.from + found + 1;
  view.dispatch({ changes: { from, to: from + 1, insert: m[1] === " " ? "x" : " " }, userEvent: "input.toggle.task" });
  return true;
}

/**
 * `[ ]` and `[x]` after a list marker, drawn as a checkbox that stays drawn when the cursor
 * is on the line. It shows as typed only while the cursor is between the brackets. A done
 * task's text is struck through and muted.
 */
export const taskMarkerRenderer: SyntaxRenderer = {
  name: "task-marker",
  nodes: ["TaskMarker"],
  reveal: "never",
  render(ref, cx) {
    const status = cx.state.sliceDoc(ref.from + 1, ref.from + 2);
    const checked = status === "x" || status === "X";
    if (cx.touches(ref.from + 1, ref.to - 1)) {
      cx.mark(ref.from, ref.to, "cm-lp-task-source");
    } else {
      cx.replace(ref.from, ref.to, new CheckboxWidget(checked));
    }
    const task = ref.node.parent;
    if (checked && task) cx.mark(ref.to, task.to, "cm-lp-task-done");
  },
};

/** Other statuses (`[-]`, `[>]`, `[?]`): not a toggle, but styled as a status tag instead of a link. */
export const customTaskRenderer: SyntaxRenderer = {
  name: "task-status",
  nodes: ["ListItem"],
  reveal: "never",
  render(ref, cx) {
    if (ref.node.getChild("Task")) return;
    const status = customStatus(ref.node, (a, b) => cx.state.sliceDoc(a, b));
    if (status) cx.mark(status.from, status.to, "cm-lp-task-status");
  },
};

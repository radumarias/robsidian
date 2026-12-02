import type { EditorView } from "@codemirror/view";

/**
 * A click on a rendered widget puts the cursor at the start of its source, which reveals the
 * source under the reveal rule. CodeMirror leaves clicks inside widgets to the widget.
 */
export function placeCursorOnClick(dom: HTMLElement, view: EditorView): void {
  dom.addEventListener("mousedown", (event) => {
    if (event.button !== 0 || (event.target as Element | null)?.closest("a")) return;
    event.preventDefault();
    view.focus();
    view.dispatch({ selection: { anchor: view.posAtDOM(dom) }, scrollIntoView: true, userEvent: "select.pointer" });
  });
}

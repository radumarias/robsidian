import { WidgetType } from "@codemirror/view";

/**
 * Base for Live Preview widgets. Two widgets of the same class with the same `key` are
 * equal, so CodeMirror keeps the existing DOM instead of calling `toDOM` again when the
 * decorations are rebuilt, which happens on every cursor move and scroll step. Put
 * everything the DOM depends on in `key`: the source text of the node is usually enough.
 *
 * Block widgets should also set `estimatedHeight`, so that the height map is close before
 * the widget is first drawn and scrolling past it does not jump.
 */
export abstract class LivePreviewWidget extends WidgetType {
  abstract readonly key: string;

  eq(other: WidgetType): boolean {
    return other.constructor === this.constructor && (other as LivePreviewWidget).key === this.key;
  }
}

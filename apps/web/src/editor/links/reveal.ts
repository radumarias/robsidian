import type { EditorView } from "@codemirror/view";
import type { LinkTarget } from "../../core/protocol.gen.ts";
import { linkContext } from "./host.ts";

/** Put the cursor at the heading or block a link names in this editor's own note. */
export async function revealInEditor(view: EditorView, target: Pick<LinkTarget, "heading" | "block">): Promise<void> {
  const ctx = view.state.facet(linkContext);
  const host = ctx?.host();
  if (!ctx || !host || (!target.heading && !target.block)) return;
  const [answer] = await host.resolve(ctx.path, [{ path: "", heading: target.heading, block: target.block }]).catch(() => []);
  const range = answer?.range;
  if (!range) return;
  const anchor = Math.min(range.start, view.state.doc.length);
  view.dispatch({ selection: { anchor }, scrollIntoView: true, userEvent: "select" });
}

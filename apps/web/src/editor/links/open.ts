// Following a link: Ctrl or Cmd with a click, as for Markdown links to the web (a plain click
// only puts the cursor in the link, which shows its text). A link to a note opens it; a link to
// a note that is not there makes it, as Obsidian does.
import { EditorView } from "@codemirror/view";
import { linkAt, type LinkNode } from "./nodes.ts";
import { fileClass, newNotePath } from "./parse.ts";
import { linkContext } from "./host.ts";
import { revealInEditor } from "./reveal.ts";
import { resolutionOf } from "./state.ts";

/** What a click on a link does. Returns after the note is open or made. */
export async function followLink(view: EditorView, link: LinkNode): Promise<void> {
  const ctx = view.state.facet(linkContext);
  const host = ctx?.host();
  if (!ctx || !host) return;
  let answer = resolutionOf(view.state, link.target);
  if (!answer) answer = (await host.resolve(ctx.path, [link.target]).catch(() => []))[0];
  if (!answer) return;
  const { resolution } = answer;
  if (resolution.state === "resolved") {
    // Only notes open: a picture or a PDF has no tab to open in yet.
    if (fileClass(resolution.path) !== "note") return;
    if (resolution.path === ctx.path) await revealInEditor(view, link.target);
    else host.open(resolution.path, { heading: link.target.heading, block: link.target.block });
    return;
  }
  // An embed of a missing picture is not a note to make.
  if (link.kind === "embed" && fileClass(link.target.path) !== "note") return;
  const path = newNotePath(link.target);
  if (path) await host.create(path).catch(() => undefined);
}

/** Mod-click on a wikilink, an embed or a Markdown link to a note. */
export const linkClick = EditorView.domEventHandlers({
  mousedown(event, view) {
    if (event.button !== 0 || !(event.ctrlKey || event.metaKey)) return false;
    if (!view.state.facet(linkContext)?.host()) return false;
    const pos = view.posAtCoords({ x: event.clientX, y: event.clientY });
    if (pos === null) return false;
    const link = linkAt(view.state, pos);
    if (!link) return false;
    event.preventDefault();
    void followLink(view, link);
    return true;
  },
});

// Links in the editor (row P1-06c): resolution through the core, following a link, and the
// autocomplete after `[[`. The renderers that draw them are in `../livepreview/renderers/`.
import type { Extension } from "@codemirror/state";
import { linkCompletion } from "./complete.ts";
import { getLinkHost, linkContext, type LinkHost } from "./host.ts";
import { linkClick } from "./open.ts";
import { linkResolver } from "./state.ts";

export { getLinkHost, setLinkHost, embedExtensions, linkContext, MAX_EMBED_CHAIN, TEST_HOST_GLOBAL, type LinkContext, type LinkHost, type OpenOptions, type VaultChange } from "./host.ts";
export { insertLink, linkQueryAt, type LinkQuery } from "./complete.ts";
export { followLink } from "./open.ts";
export { revealInEditor } from "./reveal.ts";
export { linkAt, linkNode, collectTargets, type LinkNode } from "./nodes.ts";
export { isUnresolved, resolutionOf, resolutions, setResolutions } from "./state.ts";

/** Resolution, Mod-click and autocomplete. They do nothing in an editor with no `linkContext`. */
export const linkExtensions: Extension = [linkResolver, linkClick, linkCompletion];

/** Tells an editor which note it shows, so that its links resolve from there. */
export function linkSupport(path: string, host: () => LinkHost | null = getLinkHost): Extension {
  return linkContext.of({ path, host, chain: [path] });
}

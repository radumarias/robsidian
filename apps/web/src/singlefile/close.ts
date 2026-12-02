import { listPanes, type LayoutState } from "../layout/model.ts";
import { forgetSingleFile, isDirty, isSingleFilePath, getSingleFile, warnUnsaved } from "./files.ts";

/**
 * True when closing the tabs at `paths` may go ahead: no unsaved single file among them, or
 * the person agreed to discard. A discarded or clean file is forgotten once no other tab shows it.
 */
export function confirmClose(layout: LayoutState, paneId: string, tabIds: string[]): boolean {
  const pane = listPanes(layout.root).find((p) => p.id === paneId);
  const closing = pane?.tabs.filter((t) => tabIds.includes(t.id) && isSingleFilePath(t.path)) ?? [];
  const stillOpen = (path: string) =>
    listPanes(layout.root).some((p) => p.tabs.some((t) => t.path === path && !(p.id === paneId && tabIds.includes(t.id))));
  const leaving = closing.filter((t) => !stillOpen(t.path));
  for (const t of leaving) {
    if (isDirty(t.path) && !warnUnsaved(getSingleFile(t.path)?.name ?? t.title)) return false;
  }
  for (const t of leaving) forgetSingleFile(t.path);
  return true;
}

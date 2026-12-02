import { useSyncExternalStore } from "react";
import { isDirty, subscribeFiles } from "./files.ts";

/** True while the single file at `path` has unsaved edits. */
export function useDirty(path: string): boolean {
  return useSyncExternalStore(subscribeFiles, () => isDirty(path));
}

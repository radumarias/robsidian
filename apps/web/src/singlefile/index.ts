import { getDocumentSourceFactory, setDocumentSourceFactory } from "../editor/source.ts";
import { isSingleFilePath } from "./files.ts";
import { singleFileSource } from "./source.ts";

let installed = false;

/** Route `file:<name>` tabs to single-file sources; every other path keeps the current factory. */
export function installSingleFileSource(): void {
  if (installed) return;
  installed = true;
  const previous = getDocumentSourceFactory();
  setDocumentSourceFactory((path) => (isSingleFilePath(path) ? singleFileSource(path) : previous(path)));
}

export { anyDirty, forgetSingleFile, isDirty, isSingleFilePath, saveSingleFile, subscribeFiles, warnUnsaved } from "./files.ts";
export { installDropTarget, openFileDialog, setOpenErrorHandler } from "./open.ts";

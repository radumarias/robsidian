/** Tab path of the "Paste a note" view. Not a vault path: no note can have a colon here. */
export const PASTE_NOTE_PATH = "robsidian:paste-note";

/** View tabs use a `robsidian:` path; note tabs use vault-relative paths. */
export const isViewPath = (path: string): boolean => path.startsWith("robsidian:");

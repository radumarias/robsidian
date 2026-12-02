// Where the quick switcher gets its notes. Today the file tree's vault source; later the core's index
// (P1-04b) plugs in through `setNoteSource` and brings aliases and headings with it.
import { vaultSource } from "../filetree/instance.ts";
import { ancestors, isNote } from "../filetree/model.ts";
import type { VaultTreeSource } from "../filetree/source.ts";
import { inProject } from "../projects/model.ts";
import { selectActiveProject } from "../projects/store.ts";
import { useProjects } from "../state/vaultData.ts";

export interface NoteEntry {
  /** Vault-relative path, such as `Daily/2026-12-02.md`. */
  path: string;
  title: string;
  /** Alternative names from the note's `aliases` property. */
  aliases?: readonly string[];
  /** Heading texts, so a heading can find its note. */
  headings?: readonly string[];
}

export interface NoteSource {
  list(): NoteEntry[] | Promise<NoteEntry[]>;
  /**
   * Make a note named by what was typed (Shift-Enter in the switcher) and return its entry,
   * which the switcher then opens. Leave it out and the switcher does not offer to create.
   */
  create?(name: string): NoteEntry | Promise<NoteEntry>;
}

/** `Meeting notes` becomes `Meeting notes.md`; `a/b` keeps its folder; characters Obsidian forbids are dropped. */
export function notePathFor(name: string): string | null {
  const cleaned = name
    .replace(/[\\:*?"<>|#^[\]]/g, "")
    .split("/")
    .map((s) => s.trim())
    .filter(Boolean)
    .join("/");
  if (!cleaned) return null;
  return /\.md$/i.test(cleaned) ? cleaned : `${cleaned}.md`;
}

export const titleFor = (path: string): string => (path.split("/").pop() ?? path).replace(/\.md$/i, "");

/**
 * The notes of the file tree's vault source (the ones the Files panel shows), limited to the
 * active project. `list` reads the vault each time, so it is always current; `create` makes a
 * real note (and any missing folders) through the same source, so it appears in the tree.
 */
export function createVaultNoteSource(vault: VaultTreeSource = vaultSource): NoteSource {
  const entryFor = (path: string): NoteEntry => ({ path, title: titleFor(path) });
  return {
    async list() {
      const project = selectActiveProject(useProjects.getState());
      const entries = await vault.load();
      return entries
        .filter((e) => e.type === "file" && isNote(e.path))
        .filter((e) => !project || inProject(project, e.path))
        .map((e) => entryFor(e.path));
    },
    async create(name) {
      const path = notePathFor(name);
      if (!path) throw new Error("A note needs a name");
      const entries = await vault.load();
      const lower = path.toLowerCase();
      const existing = entries.find((e) => e.type === "file" && e.path.toLowerCase() === lower);
      if (existing) return entryFor(existing.path);
      for (const dir of ancestors(path)) {
        if (!entries.some((e) => e.path.toLowerCase() === dir.toLowerCase())) await vault.createFolder(dir);
      }
      await vault.createNote(path);
      return entryFor(path);
    },
  };
}

let source: NoteSource = createVaultNoteSource();

export function setNoteSource(next: NoteSource): void {
  source = next;
}
export const getNoteSource = (): NoteSource => source;

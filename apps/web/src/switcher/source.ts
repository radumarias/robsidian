// Where the quick switcher gets its notes. Today the sample vault; later the core's index
// (P1-04b) plugs in through `setNoteSource` and brings aliases and headings with it.
import { SAMPLE_FILES } from "../panels/registry.tsx";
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

/** The sample vault plus notes made this session, limited to the active project. */
export function createSampleNoteSource(): NoteSource {
  const created: NoteEntry[] = [];
  return {
    list() {
      const project = selectActiveProject(useProjects.getState());
      const all = [...SAMPLE_FILES, ...created];
      return all.filter((n) => !project || inProject(project, n.path));
    },
    create(name) {
      const path = notePathFor(name);
      if (!path) throw new Error("A note needs a name");
      const existing = [...SAMPLE_FILES, ...created].find((n) => n.path.toLowerCase() === path.toLowerCase());
      if (existing) return existing;
      const entry = { path, title: titleFor(path) };
      created.push(entry);
      return entry;
    },
  };
}

let source: NoteSource = createSampleNoteSource();

export function setNoteSource(next: NoteSource): void {
  source = next;
}
export const getNoteSource = (): NoteSource => source;

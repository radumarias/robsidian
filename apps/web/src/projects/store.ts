import { create } from "zustand";
import type { KeyValueStorage } from "../storage/storage.ts";
import * as m from "./model.ts";

/** Projects are app UI state, not vault files: they live in the app's storage, never in `.obsidian`. */
export const PROJECTS_STORAGE_KEY = "robsidian.projects.v1";

export interface ProjectsState extends m.ProjectsData {
  create: (name: string) => void;
  rename: (id: string, name: string) => void;
  remove: (id: string) => void;
  addEntry: (id: string, entry: m.ProjectEntry) => void;
  removeEntry: (id: string, entry: m.ProjectEntry) => void;
  /** `null` clears the active project. */
  setActive: (id: string | null) => void;
}

export function createProjectsStore(storage: KeyValueStorage) {
  return create<ProjectsState>()((set, get) => {
    const apply = (fn: (d: m.ProjectsData) => m.ProjectsData) => {
      const { projects, activeId, nextId } = get();
      const next = fn({ projects, activeId, nextId });
      set(next);
      storage.setItem(PROJECTS_STORAGE_KEY, m.serializeProjects(next));
    };
    return {
      ...m.parseProjects(storage.getItem(PROJECTS_STORAGE_KEY)),
      create: (name) =>
        apply((d) => {
          const made = m.createProject(d, name);
          // A new project becomes the active one: it is what the user is about to fill.
          return made === d ? d : m.setActive(made, `project-${d.nextId}`);
        }),
      rename: (id, name) => apply((d) => m.renameProject(d, id, name)),
      remove: (id) => apply((d) => m.deleteProject(d, id)),
      addEntry: (id, e) => apply((d) => m.addEntry(d, id, e)),
      removeEntry: (id, e) => apply((d) => m.removeEntry(d, id, e)),
      setActive: (id) => apply((d) => m.setActive(d, id)),
    };
  });
}

/** What other panels read: `null` when no project is active (everything is in scope). */
export function selectActiveProject(s: m.ProjectsData): m.Project | null {
  return s.projects.find((p) => p.id === s.activeId) ?? null;
}

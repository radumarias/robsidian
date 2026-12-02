import { useCallback } from "react";
import { BOOKMARKS_FILE_PATH, BOOKMARKS_STORAGE_KEY, createBookmarksStore } from "../bookmarks/store.ts";
import { inProject, type Project } from "../projects/model.ts";
import { createProjectsStore, selectActiveProject } from "../projects/store.ts";
import { createBrowserStorage } from "../storage/storage.ts";
import { createStorageJsonFile } from "../storage/vaultJson.ts";

const storage = createBrowserStorage();

/** Bookmarks over `.obsidian/bookmarks.json`; localStorage stands in until the core serves vault files. */
export const useBookmarks = createBookmarksStore(createStorageJsonFile(storage, BOOKMARKS_FILE_PATH, BOOKMARKS_STORAGE_KEY));
export const useProjects = createProjectsStore(storage);

/** The active project, or `null`. */
export function useActiveProject(): Project | null {
  return useProjects(selectActiveProject);
}

/**
 * The project filter other panels read: `inScope(path)` is true for every note when no
 * project is active, and only for the project's notes and folders otherwise.
 */
export function useProjectFilter(): { project: Project | null; inScope: (notePath: string) => boolean } {
  const project = useActiveProject();
  const inScope = useCallback((p: string) => (project ? inProject(project, p) : true), [project]);
  return { project, inScope };
}

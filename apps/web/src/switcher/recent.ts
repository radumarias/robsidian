import { createBrowserStorage } from "../storage/storage.ts";

export const RECENT_NOTES_KEY = "robsidian.switcher.recent.v1";
const MAX = 30;
const storage = createBrowserStorage();

export function recentNotes(): string[] {
  try {
    const parsed: unknown = JSON.parse(storage.getItem(RECENT_NOTES_KEY) ?? "[]");
    return Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

export function rememberNote(path: string): void {
  storage.setItem(RECENT_NOTES_KEY, JSON.stringify([path, ...recentNotes().filter((p) => p !== path)].slice(0, MAX)));
}

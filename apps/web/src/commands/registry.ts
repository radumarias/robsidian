// The command registry: every action in the app is a command, so it has one name, one hotkey and
// one way to run, and the command palette can reach all of them.
import { createBrowserStorage, type KeyValueStorage } from "../storage/storage.ts";

export interface Command {
  /** Stable id, such as `app:open-file` or `editor:toggle-bold`. */
  id: string;
  /** What the palette shows. */
  name: string;
  /** Hotkey in CodeMirror spelling (`Mod-Shift-o`), shown next to the name. */
  hotkey?: string;
  run: () => void | Promise<void>;
  /** The command is offered only while this is true. Default: always. */
  when?: () => boolean;
  /**
   * Who handles `hotkey`. `app` (default): the window-level dispatcher. `editor`: a CodeMirror
   * keymap, so the dispatcher leaves it alone and the hotkey is for display.
   */
  scope?: "app" | "editor";
  /** Leave it out of the recent list: for the commands that open the palette itself. */
  noRecent?: boolean;
}

const commands = new Map<string, Command>();
const listeners = new Set<() => void>();
const emit = () => listeners.forEach((l) => l());

/** Register a command, replacing one with the same id. Returns a function that removes it. */
export function registerCommand(command: Command): () => void {
  commands.set(command.id, command);
  emit();
  return () => {
    if (commands.get(command.id) === command) {
      commands.delete(command.id);
      emit();
    }
  };
}

export const getCommand = (id: string): Command | undefined => commands.get(id);

/** Every registered command, available or not. */
export const allCommands = (): Command[] => [...commands.values()];

export const isAvailable = (c: Command): boolean => {
  try {
    return c.when ? c.when() : true;
  } catch {
    return false;
  }
};

/** The commands that can run right now. */
export const availableCommands = (): Command[] => allCommands().filter(isAvailable);

export function subscribeCommands(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

// ---- Recent commands ---------------------------------------------------------------------------

export const RECENT_KEY = "robsidian.commands.recent.v1";
const RECENT_MAX = 20;

let storage: KeyValueStorage = createBrowserStorage();
let recent: string[] | null = null;

/** Where recent commands persist. Tests pass a memory storage. */
export function setRecentStorage(s: KeyValueStorage): void {
  storage = s;
  recent = null;
}

/** Command ids, most recent first. */
export function recentCommandIds(): string[] {
  if (recent) return recent;
  try {
    const parsed: unknown = JSON.parse(storage.getItem(RECENT_KEY) ?? "[]");
    recent = Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === "string").slice(0, RECENT_MAX) : [];
  } catch {
    recent = [];
  }
  return recent;
}

function remember(id: string): void {
  recent = [id, ...recentCommandIds().filter((x) => x !== id)].slice(0, RECENT_MAX);
  storage.setItem(RECENT_KEY, JSON.stringify(recent));
}

/** Run a command by id and record it as recent. Resolves false when it is unknown or unavailable. */
export async function runCommand(id: string): Promise<boolean> {
  const c = commands.get(id);
  if (!c || !isAvailable(c)) return false;
  if (!c.noRecent) remember(id);
  await c.run();
  return true;
}

// The settings of daily notes and templates, in the vault's `.obsidian/` folder where Obsidian
// keeps them, so a vault opened in either app behaves the same.
import { DEFAULT_DATE_FORMAT, DEFAULT_TIME_FORMAT } from "./template.ts";

export const DAILY_NOTES_FILE = ".obsidian/daily-notes.json";
export const TEMPLATES_FILE = ".obsidian/templates.json";

export interface DailyNotesSettings {
  /** Folder new daily notes go in; empty is the vault root. */
  folder: string;
  /** Moment format of the note's name; may hold `/` to nest folders. */
  format: string;
  /** Path of the template note, with or without `.md`; empty is no template. */
  template: string;
}

export interface TemplatesSettings {
  folder: string;
  dateFormat: string;
  timeFormat: string;
}

export const DEFAULT_DAILY_NOTES: DailyNotesSettings = { folder: "", format: DEFAULT_DATE_FORMAT, template: "" };
export const DEFAULT_TEMPLATES: TemplatesSettings = { folder: "", dateFormat: DEFAULT_DATE_FORMAT, timeFormat: DEFAULT_TIME_FORMAT };

const str = (v: unknown): string | undefined => (typeof v === "string" ? v : undefined);
const trimSlashes = (s: string) => s.trim().replace(/^\/+|\/+$/g, "");

function parseObject(text: string | null): Record<string, unknown> {
  if (!text) return {};
  try {
    const v: unknown = JSON.parse(text);
    return v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {};
  } catch {
    return {};
  }
}

/** Read the settings file's text; missing or damaged fields take their defaults. */
export function parseDailyNotes(text: string | null): DailyNotesSettings {
  const o = parseObject(text);
  return {
    folder: trimSlashes(str(o.folder) ?? ""),
    format: str(o.format)?.trim() || DEFAULT_DAILY_NOTES.format,
    template: trimSlashes(str(o.template) ?? ""),
  };
}

export function parseTemplates(text: string | null): TemplatesSettings {
  const o = parseObject(text);
  return {
    folder: trimSlashes(str(o.folder) ?? ""),
    dateFormat: str(o.dateFormat)?.trim() || DEFAULT_TEMPLATES.dateFormat,
    timeFormat: str(o.timeFormat)?.trim() || DEFAULT_TEMPLATES.timeFormat,
  };
}

/**
 * The file's new text. Keys this app does not know are kept, so Obsidian's (or a plugin's)
 * other settings survive an edit here.
 */
export function mergeSettings(existing: string | null, changes: object): string {
  return `${JSON.stringify({ ...parseObject(existing), ...changes }, null, 2)}\n`;
}

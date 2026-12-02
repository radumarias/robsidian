// Daily notes and templates over the vault's files. `VaultFiles` is the part of the core they
// need, so the logic runs in tests without a worker.
import { formatMoment } from "./moment.ts";
import { DAILY_NOTES_FILE, parseDailyNotes, parseTemplates, TEMPLATES_FILE, type DailyNotesSettings, type TemplatesSettings } from "./settings.ts";
import { applyTemplate } from "./template.ts";

export interface VaultFiles {
  /** The file's text, or `null` when there is no such file. */
  readText(path: string): Promise<string | null>;
  /** Write a file, replacing one that is there. Missing folders are made. */
  writeText(path: string, text: string): Promise<void>;
  /** Make a note that does not exist yet, with its folders. */
  createNote(path: string, text: string): Promise<void>;
  /** The paths of the notes under a folder, at any depth. */
  listNotes(folder: string): Promise<string[]>;
  exists(path: string): Promise<boolean>;
}

export const noteName = (path: string): string => (path.split("/").pop() ?? path).replace(/\.md$/i, "");
const withMd = (p: string) => (/\.md$/i.test(p) ? p : `${p}.md`);
const join = (folder: string, name: string) => (folder ? `${folder}/${name}` : name);

/** The path of the daily note for a day. */
export function dailyNotePath(settings: DailyNotesSettings, day: Date): string {
  return withMd(join(settings.folder, formatMoment(day, settings.format)));
}

/** `day` moved by a number of calendar days (stays at the same local time of day). */
export function addDays(day: Date, days: number): Date {
  const d = new Date(day);
  d.setDate(d.getDate() + days);
  return d;
}

export const loadDailySettings = async (files: VaultFiles) => parseDailyNotes(await files.readText(DAILY_NOTES_FILE));
export const loadTemplateSettings = async (files: VaultFiles) => parseTemplates(await files.readText(TEMPLATES_FILE));

/** The text of a note from its template (empty when no template is set or it is missing). */
async function dailyText(files: VaultFiles, daily: DailyNotesSettings, templates: TemplatesSettings, day: Date, now: Date, title: string): Promise<string> {
  if (!daily.template) return "";
  const raw = await files.readText(withMd(daily.template));
  if (raw === null) return "";
  return applyTemplate(raw, { title, date: day, now, dateFormat: templates.dateFormat, timeFormat: templates.timeFormat });
}

/** The daily note for `day`: made from the template when it is not there yet. Returns its path. */
export async function ensureDailyNote(files: VaultFiles, day: Date, now: Date = new Date()): Promise<string> {
  const daily = await loadDailySettings(files);
  const path = dailyNotePath(daily, day);
  if (await files.exists(path)) return path;
  const templates = await loadTemplateSettings(files);
  await files.createNote(path, await dailyText(files, daily, templates, day, now, noteName(path)));
  return path;
}

/** The notes that can be inserted: those under the templates folder (the whole vault if none is set). */
export async function listTemplates(files: VaultFiles): Promise<string[]> {
  const { folder } = await loadTemplateSettings(files);
  return (await files.listNotes(folder)).sort((a, b) => a.localeCompare(b));
}

/** A template's text with its variables filled in for the note it goes into. */
export async function renderTemplate(files: VaultFiles, templatePath: string, title: string, now: Date = new Date()): Promise<string> {
  const templates = await loadTemplateSettings(files);
  const raw = await files.readText(templatePath);
  if (raw === null) throw new Error(`The template "${templatePath}" is gone.`);
  return applyTemplate(raw, { title, date: now, now, dateFormat: templates.dateFormat, timeFormat: templates.timeFormat });
}

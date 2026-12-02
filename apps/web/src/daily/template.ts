import { formatMoment } from "./moment.ts";

export const DEFAULT_DATE_FORMAT = "YYYY-MM-DD";
export const DEFAULT_TIME_FORMAT = "HH:mm";

export interface TemplateContext {
  /** The note's name, for `{{title}}`. */
  title: string;
  /** The day `{{date}}` stands for: the daily note's day, or today. */
  date: Date;
  /** The moment `{{time}}` stands for: now. */
  now: Date;
  dateFormat?: string;
  timeFormat?: string;
}

const VARIABLE = /\{\{\s*(title|date|time)\s*(?::([^}]*?))?\s*\}\}/gi;

/**
 * Fill in the variables of Obsidian's Templates plugin: `{{title}}`, `{{date}}`, `{{time}}`,
 * `{{date:FORMAT}}` and `{{time:FORMAT}}`. Anything else in `{{ }}` is left alone.
 */
export function applyTemplate(text: string, ctx: TemplateContext): string {
  const dateFormat = ctx.dateFormat || DEFAULT_DATE_FORMAT;
  const timeFormat = ctx.timeFormat || DEFAULT_TIME_FORMAT;
  return text.replace(VARIABLE, (match, name: string, format: string | undefined) => {
    switch (name.toLowerCase()) {
      case "title":
        return format === undefined ? ctx.title : match;
      case "date":
        return formatMoment(ctx.date, format?.trim() || dateFormat);
      default:
        return formatMoment(ctx.now, format?.trim() || timeFormat);
    }
  });
}

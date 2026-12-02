import { useEffect, useState } from "react";
import { getCore } from "../core/index.ts";
import { coreVaultFiles } from "../daily/coreFiles.ts";
import { loadDailySettings, loadTemplateSettings } from "../daily/notes.ts";
import {
  DAILY_NOTES_FILE,
  DEFAULT_DAILY_NOTES,
  DEFAULT_TEMPLATES,
  mergeSettings,
  TEMPLATES_FILE,
  type DailyNotesSettings as Daily,
  type TemplatesSettings as Templates,
} from "../daily/settings.ts";

/**
 * The daily notes and templates settings of the open vault, kept in `.obsidian/daily-notes.json`
 * and `.obsidian/templates.json` as Obsidian keeps them. A field is saved when it loses focus.
 */
export function DailyNotesSettings() {
  const [daily, setDaily] = useState<Daily>(DEFAULT_DAILY_NOTES);
  const [templates, setTemplates] = useState<Templates>(DEFAULT_TEMPLATES);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const files = coreVaultFiles(getCore());
    let live = true;
    Promise.all([loadDailySettings(files), loadTemplateSettings(files)])
      .then(([d, t]) => {
        if (!live) return;
        setDaily(d);
        setTemplates(t);
        setLoaded(true);
      })
      .catch((e) => live && setError(String(e)));
    return () => {
      live = false;
    };
  }, []);

  const save = async (path: string, values: object) => {
    const files = coreVaultFiles(getCore());
    try {
      await files.writeText(path, mergeSettings(await files.readText(path), values));
      setError(null);
    } catch (e) {
      setError(`Could not save: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const text = (label: string, name: string, value: string, set: (v: string) => void, commit: () => void, hint?: string) => (
    <label className="field">
      <span>{label}</span>
      <input type="text" name={name} aria-label={label} value={value} placeholder={hint} disabled={!loaded} onChange={(e) => set(e.target.value)} onBlur={commit} />
    </label>
  );

  return (
    <div data-testid="daily-settings">
    <fieldset className="settings-group">
      <legend>Daily notes</legend>
      {text("Daily note folder", "daily-folder", daily.folder, (folder) => setDaily({ ...daily, folder }), () => void save(DAILY_NOTES_FILE, daily), "Vault root")}
      {text("Daily note date format", "daily-format", daily.format, (format) => setDaily({ ...daily, format }), () => void save(DAILY_NOTES_FILE, daily), "YYYY-MM-DD")}
      {text("Daily note template", "daily-template", daily.template, (template) => setDaily({ ...daily, template }), () => void save(DAILY_NOTES_FILE, daily), "Templates/Daily")}
    </fieldset>
    <fieldset className="settings-group">
      <legend>Templates</legend>
      {text("Template folder", "templates-folder", templates.folder, (folder) => setTemplates({ ...templates, folder }), () => void save(TEMPLATES_FILE, templates), "Whole vault")}
      {text("Template date format", "templates-date", templates.dateFormat, (dateFormat) => setTemplates({ ...templates, dateFormat }), () => void save(TEMPLATES_FILE, templates), "YYYY-MM-DD")}
      {text("Template time format", "templates-time", templates.timeFormat, (timeFormat) => setTemplates({ ...templates, timeFormat }), () => void save(TEMPLATES_FILE, templates), "HH:mm")}
    </fieldset>
    {error && <p role="alert">{error}</p>}
    </div>
  );
}

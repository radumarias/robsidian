import { describe, expect, it } from "vitest";
import { addDays, dailyNotePath, ensureDailyNote, listTemplates, renderTemplate, type VaultFiles } from "./notes.ts";
import { DEFAULT_DAILY_NOTES, mergeSettings, parseDailyNotes, parseTemplates } from "./settings.ts";
import { applyTemplate } from "./template.ts";

const day = new Date(2026, 11, 2, 9, 30);
const now = new Date(2026, 11, 2, 15, 4);

describe("applyTemplate", () => {
  const ctx = { title: "2026-12-02", date: day, now };
  it("fills title, date and time with the default formats", () => {
    expect(applyTemplate("# {{title}}\n{{date}} {{time}}", ctx)).toBe("# 2026-12-02\n2026-12-02 15:04");
  });
  it("takes formats from the variable and from the settings", () => {
    expect(applyTemplate("{{date:dddd, MMMM Do}} / {{time:h:mm A}}", ctx)).toBe("Wednesday, December 2nd / 3:04 PM");
    expect(applyTemplate("{{date}} {{time}}", { ...ctx, dateFormat: "DD.MM.YYYY", timeFormat: "HH[h]mm" })).toBe("02.12.2026 15h04");
  });
  it("allows spaces and leaves other variables alone", () => {
    expect(applyTemplate("{{ date : YYYY }} {{foo}} {{title:x}}", ctx)).toBe("2026 {{foo}} {{title:x}}");
  });
});

describe("settings", () => {
  it("defaults missing and damaged files", () => {
    expect(parseDailyNotes(null)).toEqual(DEFAULT_DAILY_NOTES);
    expect(parseDailyNotes("not json")).toEqual(DEFAULT_DAILY_NOTES);
    expect(parseTemplates("{}")).toEqual({ folder: "", dateFormat: "YYYY-MM-DD", timeFormat: "HH:mm" });
  });
  it("reads Obsidian's files", () => {
    expect(parseDailyNotes('{"folder":"Daily/","format":"YYYY/MM/DD","template":"Templates/Daily"}')).toEqual({ folder: "Daily", format: "YYYY/MM/DD", template: "Templates/Daily" });
  });
  it("keeps keys it does not know when writing", () => {
    const text = mergeSettings('{"autorun":true,"folder":"a"}', { folder: "b" });
    expect(JSON.parse(text)).toEqual({ autorun: true, folder: "b" });
  });
});

function memory(initial: Record<string, string>): VaultFiles & { files: Map<string, string> } {
  const files = new Map(Object.entries(initial));
  return {
    files,
    readText: async (p) => files.get(p) ?? null,
    writeText: async (p, t) => void files.set(p, t),
    createNote: async (p, t) => void files.set(p, t),
    exists: async (p) => files.has(p),
    listNotes: async (f) => [...files.keys()].filter((p) => p.endsWith(".md") && (!f || p.startsWith(`${f}/`))),
  };
}

describe("daily notes", () => {
  const vault = () =>
    memory({
      ".obsidian/daily-notes.json": '{"folder":"Journal","format":"YYYY/MM/DD","template":"Templates/Daily"}',
      ".obsidian/templates.json": '{"folder":"Templates","dateFormat":"dddd D MMMM"}',
      "Templates/Daily.md": "# {{title}}\n{{date}} at {{time:HH:mm}}\n{{date:YYYY-MM-DD}}",
      "Templates/Meeting.md": "Meeting {{date}}",
      "Other.md": "x",
    });

  it("builds the path from folder and format", () => {
    expect(dailyNotePath({ ...DEFAULT_DAILY_NOTES, folder: "Journal" }, day)).toBe("Journal/2026-12-02.md");
    expect(dailyNotePath({ folder: "", format: "YYYY/MM/DD", template: "" }, day)).toBe("2026/12/02.md");
  });
  it("creates the note from the template, with the date filled in", async () => {
    const v = vault();
    expect(await ensureDailyNote(v, day, now)).toBe("Journal/2026/12/02.md");
    expect(v.files.get("Journal/2026/12/02.md")).toBe("# 02\nWednesday 2 December at 15:04\n2026-12-02");
  });
  it("does not touch a note that exists", async () => {
    const v = vault();
    v.files.set("Journal/2026/12/02.md", "mine");
    await ensureDailyNote(v, day, now);
    expect(v.files.get("Journal/2026/12/02.md")).toBe("mine");
  });
  it("makes an empty note with no template", async () => {
    const v = memory({});
    expect(await ensureDailyNote(v, day, now)).toBe("2026-12-02.md");
    expect(v.files.get("2026-12-02.md")).toBe("");
  });
  it("moves by days across month ends", () => {
    expect(dailyNotePath(DEFAULT_DAILY_NOTES, addDays(new Date(2026, 11, 1), -1))).toBe("2026-11-30.md");
    expect(dailyNotePath(DEFAULT_DAILY_NOTES, addDays(new Date(2026, 11, 31), 1))).toBe("2027-01-01.md");
  });
  it("lists the templates folder and renders one", async () => {
    const v = vault();
    expect(await listTemplates(v)).toEqual(["Templates/Daily.md", "Templates/Meeting.md"]);
    expect(await renderTemplate(v, "Templates/Meeting.md", "Plan", now)).toBe("Meeting Wednesday 2 December");
  });
});

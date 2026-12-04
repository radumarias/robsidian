import type { PropertyKind, PropertyOp, PropertyValue } from "../core/protocol.gen.ts";

/** The types the panel offers for a property, in the order of Obsidian's menu. `object` is shown, never chosen. */
export const EDITABLE_KINDS: readonly Exclude<PropertyKind, "object">[] = ["text", "list", "number", "checkbox", "date", "datetime"];

const LABELS: Record<PropertyKind, string> = {
  text: "Text",
  list: "List",
  number: "Number",
  checkbox: "Checkbox",
  date: "Date",
  datetime: "Date & time",
  object: "Object",
};

export const kindLabel = (kind: PropertyKind): string => LABELS[kind];

/** The `type` of the `<input>` that edits a value of `kind`; `null` for a list (several inputs) or an object (none). */
export function inputType(kind: PropertyKind): "text" | "number" | "checkbox" | "date" | "datetime-local" | null {
  switch (kind) {
    case "text":
      return "text";
    case "number":
      return "number";
    case "checkbox":
      return "checkbox";
    case "date":
      return "date";
    case "datetime":
      return "datetime-local";
    default:
      return null;
  }
}

/** What a value looks like in its input: text for everything but a checkbox, which is a boolean. */
export function draftOf(kind: PropertyKind, value: PropertyValue): string | boolean {
  if (kind === "checkbox") return value === true;
  if (value === null) return "";
  if (typeof value === "string") return kind === "datetime" ? value.slice(0, 16) : value;
  return String(value);
}

/** The items of a list value, as text. A single value is a list of one; an empty value has none. */
export function listItems(value: PropertyValue): string[] {
  if (Array.isArray(value)) return value.map((v) => (v === null ? "" : typeof v === "object" ? JSON.stringify(v) : String(v)));
  if (value === null || value === "") return [];
  return [String(value)];
}

const DATE = /^\d{4}-\d{2}-\d{2}$/;
const DATETIME = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(:\d{2})?$/;

export type Parsed = { ok: true; value: PropertyValue } | { ok: false; error: string };

/** The value a draft stands for in a property of `kind`, or why it is not one. An empty input is an empty value. */
export function parseDraft(kind: PropertyKind, draft: string | boolean | string[]): Parsed {
  if (kind === "list") {
    const items = (Array.isArray(draft) ? draft : [String(draft)]).map((s) => s.trim()).filter((s) => s !== "");
    return { ok: true, value: items };
  }
  if (kind === "checkbox") return { ok: true, value: draft === true || draft === "true" };
  const text = Array.isArray(draft) ? draft.join(", ") : String(draft);
  if (kind === "object") return { ok: false, error: "A nested value cannot be edited here." };
  if (text.trim() === "") return { ok: true, value: null };
  switch (kind) {
    case "number": {
      const n = Number(text);
      return Number.isFinite(n) ? { ok: true, value: n } : { ok: false, error: "Enter a number." };
    }
    case "date":
      return DATE.test(text.trim()) ? { ok: true, value: text.trim() } : { ok: false, error: "Enter a date as YYYY-MM-DD." };
    case "datetime":
      return DATETIME.test(text.trim()) ? { ok: true, value: text.trim() } : { ok: false, error: "Enter a date and time as YYYY-MM-DDTHH:MM." };
    default:
      return { ok: true, value: text };
  }
}

/** Why `name` cannot be a property name now, or `null`. `current` is the name being renamed, which may stay. */
export function nameError(name: string, existing: readonly string[], current?: string): string | null {
  if (name.trim() === "") return "A property needs a name.";
  if (name !== name.trim()) return "A name cannot start or end with a space.";
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f]/.test(name)) return "A name cannot hold a line break.";
  if (name !== current && existing.includes(name)) return "A property with this name exists.";
  return null;
}

/** The value a new property of `kind` starts with. `now` is the current time. */
export function initialValue(kind: PropertyKind, now: Date): PropertyValue {
  const iso = now.toISOString();
  switch (kind) {
    case "list":
      return [];
    case "number":
      return 0;
    case "checkbox":
      return false;
    case "date":
      return iso.slice(0, 10);
    case "datetime":
      return iso.slice(0, 16);
    default:
      return null;
  }
}

/** Two values are the same when their JSON is: a commit of an unchanged value is not sent. */
export function sameValue(a: PropertyValue, b: PropertyValue): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

export const setOp = (name: string, value: PropertyValue): PropertyOp => ({ type: "set", name, value });
export const renameOp = (from: string, to: string): PropertyOp => ({ type: "rename", from, to });
export const deleteOp = (name: string): PropertyOp => ({ type: "delete", name });
export const typeOp = (name: string, kind: PropertyKind): PropertyOp => ({ type: "setType", name, kind });

// The task views' pure logic (row P5-03b): filter and group the core's task rows. The rows come
// from the index through the `taskRows` request; nothing here touches the core.
import type { TaskRow } from "../core/protocol.gen.ts";

export type StatusFilter = "all" | "todo" | "done";
export type DueOp = "any" | "before" | "after" | "on" | "none";
export type PriorityFilter = "any" | TaskRow["fields"]["priority"];
export type GroupBy = "note" | "due";

export interface TaskFilter {
  status: StatusFilter;
  dueOp: DueOp;
  /** `YYYY-MM-DD`; ignored for `any` and `none`. */
  dueDate: string;
  priority: PriorityFilter;
  /** A tag with or without `#`; `a` also matches `a/b`. */
  tag: string;
  /** A part of the note's path, any case. */
  path: string;
  /** Words in the description, or a query in the vault search language. */
  text: string;
}

export const EMPTY_FILTER: TaskFilter = { status: "all", dueOp: "any", dueDate: "", priority: "any", tag: "", path: "", text: "" };

const OPERATOR = /(?:^|[\s(-])(?:file|path|content|tag|line|section|block|task|task-todo|task-done|match-case|ignore-case|\[[^\]]*\]):|["()]|\sOR\s/;

/** How the free text is applied: as words in the description, or as a query run by the core. */
export type TextMode = { kind: "none" } | { kind: "words"; words: string[]; query: string } | { kind: "query"; query: string };

export function textMode(text: string): TextMode {
  const t = text.trim();
  if (t === "") return { kind: "none" };
  if (OPERATOR.test(t)) return { kind: "query", query: t };
  return { kind: "words", words: t.toLowerCase().split(/\s+/), query: `task:(${t})` };
}

const normTag = (t: string) => t.trim().replace(/^#/, "").toLowerCase();

/** A task's status for the filter: in progress counts as to do; cancelled is neither. */
function statusOk(row: TaskRow, f: StatusFilter): boolean {
  if (f === "all") return true;
  const t = row.statusType;
  return f === "done" ? t === "done" : t === "todo" || t === "inProgress";
}

function dueOk(row: TaskRow, op: DueOp, date: string): boolean {
  const due = row.fields.due;
  if (op === "any") return true;
  if (op === "none") return due === null;
  if (due === null || !/^\d{4}-\d{2}-\d{2}$/.test(date)) return false;
  return op === "before" ? due < date : op === "after" ? due > date : due === date;
}

function tagOk(row: TaskRow, tag: string): boolean {
  const want = normTag(tag);
  if (want === "") return true;
  return row.fields.tags.some((t) => {
    const have = t.toLowerCase();
    return have === want || have.startsWith(`${want}/`);
  });
}

/**
 * The rows that pass the filter, in their order. `notes` is the set of note paths the core's
 * query matched when the text is a query (`null` otherwise); words apply to the description.
 */
export function filterTasks(rows: readonly TaskRow[], f: TaskFilter, notes: ReadonlySet<string> | null = null): TaskRow[] {
  const mode = textMode(f.text);
  const path = f.path.trim().toLowerCase();
  return rows.filter((r) => {
    if (!statusOk(r, f.status) || !dueOk(r, f.dueOp, f.dueDate)) return false;
    if (f.priority !== "any" && r.fields.priority !== f.priority) return false;
    if (!tagOk(r, f.tag)) return false;
    if (path !== "" && !r.path.toLowerCase().includes(path)) return false;
    if (notes !== null && !notes.has(r.path)) return false;
    if (mode.kind === "words") {
      const d = r.fields.description.toLowerCase();
      return mode.words.every((w) => d.includes(w));
    }
    return true;
  });
}

export interface TaskGroup {
  key: string;
  title: string;
  rows: TaskRow[];
}

export const NO_DUE = "No due date";

/** Group by note (path order) or by due date (ascending, undated last). Rows keep their order inside a group. */
export function groupTasks(rows: readonly TaskRow[], by: GroupBy): TaskGroup[] {
  const groups = new Map<string, TaskGroup>();
  for (const r of rows) {
    const key = by === "note" ? r.path : (r.fields.due ?? "");
    const title = by === "note" ? r.path : (r.fields.due ?? NO_DUE);
    const g = groups.get(key) ?? { key, title, rows: [] };
    g.rows.push(r);
    groups.set(key, g);
  }
  const list = [...groups.values()];
  if (by === "due") list.sort((a, b) => (a.key === "" ? 1 : b.key === "" ? -1 : a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
  else list.sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
  return list;
}

/** The status character a click on the checkbox sets. */
export const toggledStatus = (row: TaskRow): string => (row.statusType === "done" ? " " : "x");

export const PRIORITY_LABEL: Record<string, string> = { highest: "Highest", high: "High", medium: "Medium", normal: "Normal", low: "Low", lowest: "Lowest" };

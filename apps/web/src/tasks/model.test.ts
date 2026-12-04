import { describe, expect, it } from "vitest";
import type { TaskRow } from "../core/protocol.gen.ts";
import { EMPTY_FILTER, filterTasks, groupTasks, textMode, toggledStatus, type TaskFilter } from "./model.ts";

const row = (path: string, line: number, description: string, over: { due?: string; status?: string; type?: TaskRow["statusType"]; priority?: TaskRow["fields"]["priority"]; tags?: string[] } = {}): TaskRow =>
  ({
    id: path,
    path,
    task: { status: over.status ?? " ", checked: over.type === "done", text: description, depth: 0, span: { start: 0, end: 1, line } },
    statusType: over.type ?? "todo",
    fields: { description, tags: over.tags ?? [], priority: over.priority ?? "normal", due: over.due ?? null },
  }) as unknown as TaskRow;

const rows = [
  row("a.md", 3, "call Ana", { due: "2026-12-10", priority: "high", tags: ["work"] }),
  row("a.md", 4, "pay rent", { due: "2026-12-01", type: "done", status: "x" }),
  row("b/c.md", 1, "write Report", { tags: ["work/q4"] }),
  row("b/c.md", 2, "later", { due: "2027-01-01", type: "inProgress", status: "/" }),
  row("b/c.md", 3, "dropped", { type: "cancelled", status: "-" }),
];
const f = (over: Partial<TaskFilter>): string[] => filterTasks(rows, { ...EMPTY_FILTER, ...over }).map((r) => r.fields.description);

describe("filterTasks", () => {
  it("filters by status", () => {
    expect(f({ status: "todo" })).toEqual(["call Ana", "write Report", "later"]);
    expect(f({ status: "done" })).toEqual(["pay rent"]);
    expect(f({})).toHaveLength(5);
  });
  it("filters by due before, on, after and none", () => {
    expect(f({ dueOp: "before", dueDate: "2026-12-10" })).toEqual(["pay rent"]);
    expect(f({ dueOp: "on", dueDate: "2026-12-10" })).toEqual(["call Ana"]);
    expect(f({ dueOp: "after", dueDate: "2026-12-10" })).toEqual(["later"]);
    expect(f({ dueOp: "none" })).toEqual(["write Report", "dropped"]);
    expect(f({ dueOp: "before", dueDate: "" })).toEqual([]);
  });
  it("filters by priority, tag (with children) and path", () => {
    expect(f({ priority: "high" })).toEqual(["call Ana"]);
    expect(f({ tag: "#work" })).toEqual(["call Ana", "write Report"]);
    expect(f({ tag: "work/q4" })).toEqual(["write Report"]);
    expect(f({ path: "B/C" })).toEqual(["write Report", "later", "dropped"]);
  });
  it("matches words in the description, any case", () => {
    expect(f({ text: "report WRITE" })).toEqual(["write Report"]);
  });
  it("restricts to the notes a query matched", () => {
    expect(filterTasks(rows, { ...EMPTY_FILTER, text: "path:b" }, new Set(["b/c.md"]))).toHaveLength(3);
  });
  it("combines filters", () => {
    expect(f({ status: "todo", dueOp: "after", dueDate: "2026-12-01", tag: "work" })).toEqual(["call Ana"]);
  });
});

describe("textMode", () => {
  it("tells words from a query", () => {
    expect(textMode("  ")).toEqual({ kind: "none" });
    expect(textMode("call ana")).toEqual({ kind: "words", words: ["call", "ana"], query: "task:(call ana)" });
    expect(textMode("path:Projects")).toEqual({ kind: "query", query: "path:Projects" });
    expect(textMode("a OR b").kind).toBe("query");
    expect(textMode("tag:#x task-todo:y").kind).toBe("query");
  });
});

describe("groupTasks", () => {
  it("groups by note in path order", () => {
    expect(groupTasks(rows, "note").map((g) => [g.title, g.rows.length])).toEqual([["a.md", 2], ["b/c.md", 3]]);
  });
  it("groups by due date, undated last", () => {
    expect(groupTasks(rows, "due").map((g) => g.title)).toEqual(["2026-12-01", "2026-12-10", "2027-01-01", "No due date"]);
  });
});

describe("toggledStatus", () => {
  it("completes open tasks and reopens done ones", () => {
    expect(toggledStatus(rows[0]!)).toBe("x");
    expect(toggledStatus(rows[1]!)).toBe(" ");
    expect(toggledStatus(rows[3]!)).toBe("x");
  });
});

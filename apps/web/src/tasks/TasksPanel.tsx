import { useEffect, useMemo, useState } from "react";
import { getCore } from "../core/index.ts";
import type { TaskRow } from "../core/protocol.gen.ts";
import { openNote } from "../panels/reveal.ts";
import { useIndexQuery } from "../panels/useIndexQuery.ts";
import {
  EMPTY_FILTER,
  PRIORITY_LABEL,
  filterTasks,
  groupTasks,
  textMode,
  toggledStatus,
  type DueOp,
  type GroupBy,
  type PriorityFilter,
  type StatusFilter,
  type TaskFilter,
} from "./model.ts";

interface Loaded {
  rows: TaskRow[];
  /** The notes the core's query matched, when the free text is a query. */
  notes: Set<string> | null;
  /** An invalid query. */
  error: string | null;
}

/**
 * Tasks across the vault, from the index (row P5-03b). Filters narrow them; the free text is
 * words in the description or, with an operator, a query of the vault search language run by the
 * core. A checkbox writes the change to the note as an ordinary edit; a click on the text opens
 * the note at the task's line.
 */
export function TasksPanel() {
  const [filter, setFilter] = useState<TaskFilter>(EMPTY_FILTER);
  const [group, setGroup] = useState<GroupBy>("note");
  const [notice, setNotice] = useState<string | null>(null);
  // The text is applied once typing pauses.
  const [applied, setApplied] = useState("");
  useEffect(() => {
    const t = setTimeout(() => setApplied(filter.text), 150);
    return () => clearTimeout(t);
  }, [filter.text]);

  const mode = textMode(applied);
  const query = mode.kind === "none" ? "" : mode.query;
  const state = useIndexQuery<Loaded>(
    async ({ client }) => {
      const rows = await client.taskRows();
      if (query === "") return { rows, notes: null, error: null };
      const reply = await client.query({ query, matchCase: false, order: "path", limit: 500 });
      if (reply.type === "invalid") return { rows, notes: null, error: reply.errors.map((e) => e.message).join("; ") };
      return { rows, notes: new Set(reply.hits.map((h) => h.path)), error: null };
    },
    { needsNote: false },
    [query],
  );
  const data = state.status === "ready" || (state.status === "loading" && state.data) ? state.data : null;

  const shown = useMemo(() => (data ? filterTasks(data.rows, { ...filter, text: applied }, data.notes) : []), [data, filter, applied]);
  const groups = useMemo(() => groupTasks(shown, group), [shown, group]);
  const set = <K extends keyof TaskFilter>(k: K, v: TaskFilter[K]) => setFilter((f) => ({ ...f, [k]: v }));

  const toggle = (row: TaskRow) => {
    setNotice(null);
    void (async () => {
      try {
        await getCore().taskSetStatus(row.id, row.task.span.line, row.task.text, toggledStatus(row));
      } catch (e) {
        setNotice(e instanceof Error ? e.message : String(e));
      }
    })();
  };

  return (
    <div className="tasks-panel" data-testid="tasks-panel">
      <input
        type="search"
        className="search-input"
        aria-label="Filter tasks by text or query"
        placeholder="Text, or a query such as path:Projects"
        value={filter.text}
        spellCheck={false}
        autoComplete="off"
        onChange={(e) => set("text", e.target.value)}
      />
      <div className="tasks-filters">
        <label>
          Status
          <select aria-label="Task status" value={filter.status} onChange={(e) => set("status", e.target.value as StatusFilter)}>
            <option value="all">All</option>
            <option value="todo">To do</option>
            <option value="done">Done</option>
          </select>
        </label>
        <label>
          Due
          <select aria-label="Due filter" value={filter.dueOp} onChange={(e) => set("dueOp", e.target.value as DueOp)}>
            <option value="any">Any</option>
            <option value="before">Before</option>
            <option value="on">On</option>
            <option value="after">After</option>
            <option value="none">No date</option>
          </select>
        </label>
        {(filter.dueOp === "before" || filter.dueOp === "on" || filter.dueOp === "after") && (
          <input type="date" aria-label="Due date" value={filter.dueDate} onChange={(e) => set("dueDate", e.target.value)} />
        )}
        <label>
          Priority
          <select aria-label="Task priority" value={filter.priority} onChange={(e) => set("priority", e.target.value as PriorityFilter)}>
            <option value="any">Any</option>
            {["highest", "high", "medium", "normal", "low", "lowest"].map((p) => (
              <option key={p} value={p}>
                {PRIORITY_LABEL[p]}
              </option>
            ))}
          </select>
        </label>
        <input type="text" aria-label="Task tag" placeholder="#tag" value={filter.tag} spellCheck={false} onChange={(e) => set("tag", e.target.value)} />
        <input type="text" aria-label="Task path" placeholder="path" value={filter.path} spellCheck={false} onChange={(e) => set("path", e.target.value)} />
        <label>
          Group
          <select aria-label="Group tasks by" value={group} onChange={(e) => setGroup(e.target.value as GroupBy)}>
            <option value="note">Note</option>
            <option value="due">Due date</option>
          </select>
        </label>
      </div>
      <p className="search-status muted" role="status" data-testid="tasks-count">
        {state.status === "no-vault" ? "Open a vault." : data ? `${shown.length} ${shown.length === 1 ? "task" : "tasks"}` : "Loading…"}
      </p>
      {(notice ?? data?.error ?? (state.status === "error" ? state.message : null)) && (
        <p role="alert" className="search-error">
          {notice ?? data?.error ?? (state.status === "error" ? state.message : null)}
        </p>
      )}
      <div className="tasks-list" data-answered={applied} data-testid="tasks-list">
        {groups.map((g) => (
          <section key={g.key} className="tasks-group" aria-label={g.title} data-group={g.key}>
            <h3 className="tasks-group-title">{g.title}</h3>
            <ul>
              {g.rows.map((r) => (
                <li key={`${r.path}:${r.task.span.line}`} className="task-row" data-testid="task-row" data-path={r.path} data-line={r.task.span.line} data-status={r.statusType}>
                  <input type="checkbox" checked={r.statusType === "done"} aria-label={`Toggle ${r.fields.description}`} onChange={() => toggle(r)} />
                  <button type="button" className="task-text" onClick={() => openNote(r.path, r.task.span.start)}>
                    {r.fields.description}
                  </button>
                  <span className="task-meta muted">
                    {r.fields.due && <span data-field="due">{r.fields.due}</span>}
                    {r.fields.priority !== "normal" && <span data-field="priority">{PRIORITY_LABEL[r.fields.priority]}</span>}
                    {group === "due" && <span data-field="path">{r.path}</span>}
                  </span>
                </li>
              ))}
            </ul>
          </section>
        ))}
      </div>
    </div>
  );
}

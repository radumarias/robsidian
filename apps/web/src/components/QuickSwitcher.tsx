import { useEffect, useMemo, useState } from "react";
import { useOverlay } from "../commands/overlay.ts";
import { useShell } from "../state/index.ts";
import { recentNotes, rememberNote } from "../switcher/recent.ts";
import { hasExactMatch, searchNotes, type NoteResult } from "../switcher/search.ts";
import { getNoteSource, type NoteEntry } from "../switcher/source.ts";
import { Highlight, Picker } from "./Picker.tsx";

type Row = { kind: "note"; result: NoteResult } | { kind: "create"; name: string };

/**
 * The most notes the list shows. Rendering every match of a short query in a 5,000-note vault
 * took 150 to 380 ms a keystroke (P1-16b, docs/design/performance.md); a longer query narrows it.
 */
const MAX_ROWS = 100;

/** Mod-o: jump to a note by name, path, alias or heading; Shift-Enter makes a note of what was typed. */
export function QuickSwitcher() {
  const close = useOverlay((s) => s.close);
  const [query, setQuery] = useState("");
  const [notes, setNotes] = useState<NoteEntry[]>([]);
  const source = getNoteSource();
  const canCreate = source.create !== undefined;

  useEffect(() => {
    let live = true;
    void Promise.resolve(source.list()).then((n) => live && setNotes(n));
    return () => {
      live = false;
    };
  }, [source]);

  const rows = useMemo<Row[]>(() => {
    const found: Row[] = searchNotes(notes, query, recentNotes(), MAX_ROWS).map((result) => ({ kind: "note", result }));
    const name = query.trim();
    if (canCreate && name && !hasExactMatch(notes, name)) found.push({ kind: "create", name });
    return found;
  }, [notes, query, canCreate]);

  const open = (note: NoteEntry) => {
    rememberNote(note.path);
    useShell.getState().dispatch({ type: "openTab", path: note.path, title: note.title });
  };
  const create = (name: string) => {
    Promise.resolve(source.create?.(name))
      .then((entry) => entry && open(entry))
      .catch((e) => console.error("Cannot create note", e));
  };

  return (
    <Picker<Row>
      label="Quick switcher"
      placeholder="Find or create a note…"
      testId="switcher"
      query={query}
      onQuery={setQuery}
      items={rows}
      itemKey={(r) => (r.kind === "note" ? r.result.note.path : "\0create")}
      onClose={close}
      onChoose={(row, shift) => {
        close();
        const name = query.trim();
        if (shift && canCreate && name) create(name);
        else if (row?.kind === "note") open(row.result.note);
        else if (row?.kind === "create") create(row.name);
      }}
      empty="No notes"
      render={(r) =>
        r.kind === "create" ? (
          <span className="picker-name" data-testid="switcher-create">
            Create note “{r.name}”
          </span>
        ) : (
          <NoteRow r={r.result} />
        )
      }
      footer={canCreate ? "↑↓ to move · Enter to open · Shift+Enter to create · Esc to close" : "↑↓ to move · Enter to open · Esc to close"}
    />
  );
}

function NoteRow({ r }: { r: NoteResult }) {
  const { note, matchedOn } = r;
  return (
    <>
      <span className="picker-name" data-path={note.path}>
        {matchedOn === "title" ? <Highlight text={note.title} positions={r.positions} /> : note.title}
        {matchedOn === "alias" && (
          <span className="picker-via">
            {" "}
            alias: <Highlight text={r.text} positions={r.positions} />
          </span>
        )}
        {matchedOn === "heading" && (
          <span className="picker-via">
            {" "}
            # <Highlight text={r.text} positions={r.positions} />
          </span>
        )}
      </span>
      <span className="picker-path muted">{matchedOn === "path" ? <Highlight text={r.text} positions={r.positions} /> : note.path}</span>
    </>
  );
}

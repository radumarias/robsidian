import { useState } from "react";
import { getCore } from "../core/index.ts";
import type { FileId, NoteProperties, PropertyEntry, PropertyKind, PropertyOp } from "../core/protocol.gen.ts";
import { useIndexQuery } from "./useIndexQuery.ts";
import {
  EDITABLE_KINDS,
  deleteOp,
  draftOf,
  initialValue,
  inputType,
  kindLabel,
  listItems,
  nameError,
  parseDraft,
  renameOp,
  sameValue,
  setOp,
  typeOp,
} from "./propertiesModel.ts";

type Run = (op: PropertyOp) => Promise<boolean>;

/** The value editor of one property: an input of its type, or one input per item for a list. */
function ValueEditor({ entry, run, fail }: { entry: PropertyEntry; run: Run; fail: (message: string | null) => void }) {
  const { name, kind, value } = entry;
  const [draft, setDraft] = useState<string | boolean>(draftOf(kind, value));
  const [items, setItems] = useState<string[]>(listItems(value));

  const commit = (next: string | boolean | string[]) => {
    const parsed = parseDraft(kind, next);
    if (!parsed.ok) return fail(`${name}: ${parsed.error}`);
    fail(null);
    if (!sameValue(parsed.value, value)) void run(setOp(name, parsed.value));
  };

  if (kind === "object") return <code className="prop-object">{JSON.stringify(value)}</code>;
  if (kind === "list") {
    const change = (next: string[]) => {
      setItems(next);
      commit(next);
    };
    return (
      <ul className="prop-list" aria-label={`${name} items`}>
        {items.map((item, i) => (
          <li key={i} className="prop-item">
            <input
              className="prop-input"
              aria-label={`${name} item ${i + 1}`}
              value={item}
              onChange={(e) => setItems(items.map((x, j) => (j === i ? e.target.value : x)))}
              onBlur={() => commit(items)}
              onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
            />
            <button type="button" className="icon-btn" aria-label={`Remove ${name} item ${i + 1}`} onClick={() => change(items.filter((_, j) => j !== i))}>
              ×
            </button>
          </li>
        ))}
        <li>
          <button type="button" className="prop-add-item" onClick={() => setItems([...items, ""])}>
            + Add item
          </button>
        </li>
      </ul>
    );
  }
  const type = inputType(kind);
  if (type === "checkbox") {
    return (
      <input
        type="checkbox"
        aria-label={name}
        checked={draft === true}
        onChange={(e) => {
          setDraft(e.target.checked);
          commit(e.target.checked);
        }}
      />
    );
  }
  return (
    <input
      className="prop-input"
      type={type ?? "text"}
      aria-label={name}
      value={String(draft)}
      onChange={(e) => {
        setDraft(e.target.value);
        // A picker has no blur to wait for.
        if (type === "date" || type === "datetime-local") commit(e.target.value);
      }}
      onBlur={() => type !== "date" && type !== "datetime-local" && commit(String(draft))}
      onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
    />
  );
}

function Row({ entry, names, run, fail }: { entry: PropertyEntry; names: string[]; run: Run; fail: (m: string | null) => void }) {
  const [name, setName] = useState(entry.name);
  const rename = () => {
    if (name === entry.name) return fail(null);
    const error = nameError(name, names, entry.name);
    if (error) {
      setName(entry.name);
      return fail(error);
    }
    fail(null);
    void run(renameOp(entry.name, name));
  };
  return (
    <li className="prop-row" data-testid="property" data-name={entry.name} data-kind={entry.kind}>
      <div className="prop-head">
        <input
          className="prop-name"
          aria-label={`Name of ${entry.name}`}
          value={name}
          onChange={(e) => setName(e.target.value)}
          onBlur={rename}
          onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
        />
        {entry.kind === "object" ? (
          <span className="prop-kind muted">{kindLabel("object")}</span>
        ) : (
          <select className="prop-kind" aria-label={`Type of ${entry.name}`} value={entry.kind} onChange={(e) => void run(typeOp(entry.name, e.target.value as PropertyKind))}>
            {EDITABLE_KINDS.map((k) => (
              <option key={k} value={k}>
                {kindLabel(k)}
              </option>
            ))}
          </select>
        )}
        <button type="button" className="icon-btn" aria-label={`Delete ${entry.name}`} onClick={() => void run(deleteOp(entry.name))}>
          ×
        </button>
      </div>
      <ValueEditor entry={entry} run={run} fail={fail} />
    </li>
  );
}

function AddProperty({ names, run, fail }: { names: string[]; run: Run; fail: (m: string | null) => void }) {
  const [name, setName] = useState("");
  const [kind, setKind] = useState<PropertyKind>("text");
  const add = async () => {
    const error = nameError(name, names);
    if (error) return fail(error);
    fail(null);
    if (await run(setOp(name, initialValue(kind, new Date())))) setName("");
  };
  return (
    <form
      className="prop-add"
      onSubmit={(e) => {
        e.preventDefault();
        void add();
      }}
    >
      <input className="prop-name" aria-label="New property name" placeholder="Property name" value={name} onChange={(e) => setName(e.target.value)} />
      <select className="prop-kind" aria-label="New property type" value={kind} onChange={(e) => setKind(e.target.value as PropertyKind)}>
        {EDITABLE_KINDS.map((k) => (
          <option key={k} value={k}>
            {kindLabel(k)}
          </option>
        ))}
      </select>
      <button type="submit" className="prop-add-btn">
        Add property
      </button>
    </form>
  );
}

/**
 * The properties of the open note (row P5-05): a typed input for each frontmatter property, with
 * add, rename, change of type and delete. Every change is one `propertyEdit`, which the core makes
 * as a minimal edit of the frontmatter's lines; the panel reads the note again when the index
 * changes, so edits made in the editor show here too.
 */
export function PropertiesPanel() {
  const state = useIndexQuery<{ id: FileId; props: NoteProperties }>(
    async ({ client, id }) => ({ id: id as FileId, props: await client.properties(id as FileId) }),
    { needsNote: true },
  );
  const [error, setError] = useState<string | null>(null);

  const current = state.status === "ready" || state.status === "loading" ? state.data : null;
  const run: Run = async (op) => {
    try {
      if (current === null) return false;
      await getCore().propertyEdit(current.id, op);
      setError(null);
      return true;
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      return false;
    }
  };

  const data = current?.props ?? null;
  const names = data?.properties.map((p) => p.name) ?? [];
  return (
    <div className="ix-panel prop-panel" data-testid="panel-properties">
      {state.status === "no-vault" && <p className="muted ix-note">Open a vault to see this.</p>}
      {state.status === "no-note" && <p className="muted ix-note">Open a note to see its properties.</p>}
      {state.status === "error" && (
        <p role="alert" className="ix-note ix-error">
          {state.message}
        </p>
      )}
      {state.status === "loading" && data === null && <p className="muted ix-note">Loading…</p>}
      {data?.error && (
        <p role="alert" className="ix-note ix-error">
          The properties are not valid YAML, so they cannot be edited here: {data.error}
        </p>
      )}
      {data && !data.error && (
        <>
          {data.properties.length === 0 && <p className="muted ix-note">This note has no properties.</p>}
          <ul className="prop-rows" aria-label="Properties">
            {data.properties.map((entry) => (
              <Row key={`${entry.name}\u0000${entry.kind}\u0000${JSON.stringify(entry.value)}`} entry={entry} names={names} run={run} fail={setError} />
            ))}
          </ul>
          <AddProperty names={names} run={run} fail={setError} />
        </>
      )}
      {error && (
        <p role="alert" className="ix-note ix-error" data-testid="property-error">
          {error}
        </p>
      )}
    </div>
  );
}

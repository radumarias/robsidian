import { useState, type DragEvent } from "react";
import { itemLabel, openablePath, type BookmarkItem, type ItemPath } from "../bookmarks/model.ts";
import { useBookmarks } from "../state/vaultData.ts";
import { useShell } from "../state/index.ts";

const key = (p: ItemPath) => p.join(".");
const noteTitle = (path: string) => (path.split("/").pop() ?? path).replace(/\.md$/i, "");

type Drop = { key: string; where: "before" | "after" | "into" };

export function BookmarksPanel() {
  const doc = useBookmarks((s) => s.doc);
  const error = useBookmarks((s) => s.error);
  const addGroup = useBookmarks((s) => s.addGroup);
  const move = useBookmarks((s) => s.move);
  const [name, setName] = useState("");
  const [drag, setDrag] = useState<ItemPath | null>(null);
  const [drop, setDrop] = useState<Drop | null>(null);
  const items = doc.root["items"] as BookmarkItem[];

  const end = () => {
    setDrag(null);
    setDrop(null);
  };

  return (
    <div className="bm-panel">
      {error && (
        <p role="alert" className="bm-error">
          {error}. Edits are paused so the file is not overwritten.
        </p>
      )}
      <form
        className="bm-new"
        onSubmit={(e) => {
          e.preventDefault();
          if (name.trim()) addGroup(name.trim());
          setName("");
        }}
      >
        <input aria-label="New group name" placeholder="New group" value={name} onChange={(e) => setName(e.target.value)} />
        <button type="submit" className="btn" disabled={!name.trim()}>
          Add group
        </button>
      </form>
      {items.length === 0 && <p className="muted bm-empty">No bookmarks yet. Star a note to add one.</p>}
      <ul className="bm-list" role="tree" aria-label="Bookmarks">
        <BookmarkList items={items} parent={[]} drag={drag} setDrag={setDrag} drop={drop} setDrop={setDrop} end={end} />
      </ul>
      {drag && (
        <div
          className={`bm-end${drop?.key === "end" ? " bm-drop-before" : ""}`}
          data-testid="bm-end"
          onDragOver={(e) => {
            e.preventDefault();
            setDrop({ key: "end", where: "before" });
          }}
          onDrop={(e) => {
            e.preventDefault();
            move(drag, [], undefined);
            end();
          }}
        >
          Drop here to move to the end
        </div>
      )}
    </div>
  );
}

interface ListProps {
  items: readonly BookmarkItem[];
  parent: ItemPath;
  drag: ItemPath | null;
  setDrag: (p: ItemPath | null) => void;
  drop: Drop | null;
  setDrop: (d: Drop | null) => void;
  end: () => void;
}

function BookmarkList(props: ListProps) {
  return (
    <>
      {props.items.map((item, i) => (
        <BookmarkRow key={i} item={item} path={[...props.parent, i]} {...props} />
      ))}
    </>
  );
}

function BookmarkRow({ item, path, parent, drag, setDrag, drop, setDrop, end }: ListProps & { item: BookmarkItem; path: ItemPath }) {
  const dispatch = useShell((s) => s.dispatch);
  const move = useBookmarks((s) => s.move);
  const remove = useBookmarks((s) => s.remove);
  const rename = useBookmarks((s) => s.rename);
  const [open, setOpen] = useState(true);
  const [editing, setEditing] = useState(false);
  const k = key(path);
  const isGroup = item.type === "group";
  const label = itemLabel(item);
  const target = openablePath(item);
  const children = isGroup && Array.isArray(item["items"]) ? (item["items"] as BookmarkItem[]) : [];

  const where = (e: DragEvent<HTMLElement>): Drop["where"] => {
    const r = e.currentTarget.getBoundingClientRect();
    const y = (e.clientY - r.top) / r.height;
    if (isGroup) return y < 0.25 ? "before" : y > 0.75 ? "after" : "into";
    return y < 0.5 ? "before" : "after";
  };

  const onDrop = (e: DragEvent<HTMLElement>) => {
    e.preventDefault();
    e.stopPropagation();
    if (!drag) return;
    const w = where(e);
    const idx = path[path.length - 1] ?? 0;
    if (w === "into") move(drag, path, undefined);
    else move(drag, parent, w === "before" ? idx : idx + 1);
    end();
  };

  const commit = (value: string) => {
    setEditing(false);
    if (isGroup && value.trim() === "") return; // a group keeps a name
    rename(path, value.trim());
  };

  return (
    <li role="treeitem" aria-expanded={isGroup ? open : undefined} aria-selected={false} className="bm-item">
      <div
        className={`bm-row${drop?.key === k ? ` bm-drop-${drop.where}` : ""}`}
        data-testid="bm-row"
        data-path={k}
        draggable={!editing}
        onDragStart={(e) => {
          e.dataTransfer.effectAllowed = "move";
          e.dataTransfer.setData("text/plain", label);
          setDrag(path);
        }}
        onDragEnd={end}
        onDragOver={(e) => {
          if (!drag) return;
          e.preventDefault();
          e.stopPropagation();
          setDrop({ key: k, where: where(e) });
        }}
        onDrop={onDrop}
      >
        {isGroup && (
          <button type="button" className="icon-btn" aria-label={`${open ? "Collapse" : "Expand"} ${label}`} onClick={() => setOpen(!open)}>
            {open ? "▾" : "▸"}
          </button>
        )}
        {editing ? (
          <input
            className="bm-edit"
            aria-label={`Rename ${label}`}
            autoFocus
            defaultValue={isGroup ? label : typeof item["title"] === "string" ? item["title"] : ""}
            onBlur={(e) => commit(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") commit(e.currentTarget.value);
              else if (e.key === "Escape") setEditing(false);
            }}
          />
        ) : (
          <button
            type="button"
            className="bm-label"
            title={itemKindTitle(item)}
            onClick={() => (target ? dispatch({ type: "openTab", path: target, title: noteTitle(target) }) : isGroup && setOpen(!open))}
          >
            <span className="bm-kind" aria-hidden="true">
              {kindGlyph(item.type)}
            </span>
            {label}
          </button>
        )}
        <span className="bm-actions">
          <button type="button" className="icon-btn" aria-label={`Rename ${label}`} title="Rename" onClick={() => setEditing(true)}>
            ✎
          </button>
          <button type="button" className="icon-btn" aria-label={`Remove ${label}`} title="Remove bookmark" onClick={() => remove(path)}>
            ×
          </button>
        </span>
      </div>
      {isGroup && open && (
        <ul role="group" className="bm-list bm-children">
          <BookmarkList items={children} parent={path} drag={drag} setDrag={setDrag} drop={drop} setDrop={setDrop} end={end} />
        </ul>
      )}
    </li>
  );
}

function kindGlyph(type: string): string {
  switch (type) {
    case "group":
      return "▤";
    case "folder":
      return "▭";
    case "search":
      return "⌕";
    case "heading":
      return "#";
    case "block":
      return "^";
    default:
      return "▫";
  }
}

const itemKindTitle = (item: BookmarkItem) => (item.type === "file" ? undefined : `Bookmark type: ${item.type}`);

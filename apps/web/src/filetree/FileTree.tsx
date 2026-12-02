import { useEffect, useMemo, useRef, useState, type DragEvent, type KeyboardEvent } from "react";
import { exportOpenVault } from "../export/index.ts";
import { useVaultSession } from "../vault/instance.ts";
import { useShell } from "../state/index.ts";
import { useBookmarks, useProjectFilter } from "../state/vaultData.ts";
import { isBookmarked } from "../bookmarks/model.ts";
import { StarButton } from "../panels/StarButton.tsx";
import { findPane, listPanes } from "../layout/model.ts";
import { fileIconKind, buildTree, isNote, parentOf, visibleRows, type EntryType, type FileIconKind, type Row } from "./model.ts";
import type { TreeStore } from "./store.ts";
import { canDropInto, checkName } from "./validate.ts";
import { useRowWindow } from "./virtual.ts";

const ICONS: Record<FileIconKind | "folder", string> = {
  folder: "▤",
  note: "≡",
  image: "▣",
  pdf: "P",
  audio: "♪",
  video: "▶",
  canvas: "◫",
  other: "·",
};

const DRAG_TYPE = "application/x-robsidian-path";

const displayName = (row: Row): string =>
  row.node.type === "file" && isNote(row.node.name) ? row.node.name.replace(/\.md$/i, "") : row.node.name;

/** Path of the note in the focused pane's active tab, if any. */
function useActivePath(): string | null {
  return useShell((s) => {
    const pane = findPane(s.layout.root, s.layout.focusedPaneId) ?? listPanes(s.layout.root)[0];
    return pane?.tabs.find((t) => t.id === pane.activeTabId)?.path ?? null;
  });
}

interface MenuState {
  x: number;
  y: number;
  /** The row the menu is for; null for the empty area (the vault root). */
  path: string | null;
}

export function FileTree({ store }: { store: TreeStore }) {
  const entries = store.use((s) => s.entries);
  const { notice, focusPath, renaming, deleting, revealTick } = store.use();
  const vaultOpen = useVaultSession((s) => s.phase.phase === "open");
  const expandedList = useShell((s) => s.expandedFolders);
  const setExpanded = useShell((s) => s.setFolderExpanded);
  const activePath = useActivePath();
  const { project, inScope } = useProjectFilter();
  const toggleFavourite = useBookmarks((s) => s.toggleFavourite);
  const bookmarks = useBookmarks((s) => s.doc);
  const [menu, setMenu] = useState<MenuState | null>(null);
  const [dropTarget, setDropTarget] = useState<string | null>(null);
  const dragging = useRef<{ path: string; type: EntryType } | null>(null);
  const treeRef = useRef<HTMLDivElement>(null);

  const expanded = useMemo(() => new Set(expandedList), [expandedList]);
  // Built once per change of the entries or of what is expanded, not on every render (a
  // 5,000-note vault re-sorted its tree on each hover of a drop target).
  const tree = useMemo(() => buildTree(entries), [entries]);
  const rows = useMemo(() => visibleRows(tree, expanded, inScope), [tree, expanded, inScope]);
  const rowAt = (path: string | null) => rows.findIndex((r) => r.node.path === path);
  // Roving tabindex: the focused row, else the active note, else the first row.
  const tabStop = rowAt(focusPath) >= 0 ? focusPath : rowAt(activePath) >= 0 ? activePath : (rows[0]?.node.path ?? null);
  // A long tree renders only the rows near the view (P1-16b).
  const win = useRowWindow(treeRef, rows.length);
  const rowElement = (path: string) => treeRef.current?.querySelector<HTMLElement>(`[data-path="${CSS.escape(path)}"]`) ?? null;
  /** A row to focus or show once it is rendered: it was outside the rendered window. */
  const pending = useRef<{ path: string; focus: boolean } | null>(null);

  const focusRow = (path: string) => {
    store.focus(path);
    const el = rowElement(path);
    if (el) return el.focus();
    pending.current = { path, focus: true };
    win.scrollToRow(rowAt(path));
  };

  useEffect(() => {
    const want = pending.current;
    if (!want) return;
    const el = rowElement(want.path);
    if (!el) return;
    pending.current = null;
    el.scrollIntoView?.({ block: "nearest" });
    if (want.focus) el.focus();
  });

  // Scroll a revealed or newly made row into view.
  useEffect(() => {
    if (revealTick === 0 || !focusPath) return;
    const el = rowElement(focusPath);
    if (el) el.scrollIntoView?.({ block: "nearest" });
    else {
      pending.current = { path: focusPath, focus: false };
      win.scrollToRow(rowAt(focusPath));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [revealTick]);

  // Give focus back to the row when an inline rename or a dialog closes, on the next frame
  // (a rename's row can be replaced by the one at the new path in between). The frame is
  // cancelled if a rename or a dialog opens again first, and it only takes back a focus that
  // was lost with the input or the dialog: a late frame used to focus the row after F2 had
  // opened the next rename, whose input then lost focus and committed itself unchanged.
  const wasBusy = useRef(false);
  const busy = renaming !== null || deleting !== null;
  useEffect(() => {
    const was = wasBusy.current;
    wasBusy.current = busy;
    if (!was || busy) return;
    const frame = requestAnimationFrame(() => {
      const active = document.activeElement;
      if (active && active !== document.body) return;
      const path = store.use.getState().focusPath;
      if (path) rowElement(path)?.focus();
    });
    return () => cancelAnimationFrame(frame);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [busy]);

  const dirForNew = (path: string | null): string => {
    if (path === null) return "";
    return store.typeOf(path) === "folder" ? path : parentOf(path);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const target = (e.target as HTMLElement).closest<HTMLElement>("[data-path]");
    if (!target || (e.target as HTMLElement).tagName === "INPUT") return;
    const path = target.dataset["path"] ?? "";
    const i = rowAt(path);
    const row = rows[i];
    if (!row) return;
    const isFolder = row.node.type === "folder";
    const open = expanded.has(path);
    const go = (j: number) => {
      const next = rows[Math.max(0, Math.min(rows.length - 1, j))];
      if (next) focusRow(next.node.path);
    };
    switch (e.key) {
      case "ArrowDown":
        go(i + 1);
        break;
      case "ArrowUp":
        go(i - 1);
        break;
      case "Home":
        go(0);
        break;
      case "End":
        go(rows.length - 1);
        break;
      case "ArrowRight":
        if (isFolder && !open) setExpanded(path, true);
        else if (isFolder && rows[i + 1] && rows[i + 1]!.depth > row.depth) go(i + 1);
        break;
      case "ArrowLeft":
        if (isFolder && open) setExpanded(path, false);
        else {
          const parent = rowAt(parentOf(path));
          if (parent >= 0) go(parent);
        }
        break;
      case "Enter":
      case " ":
        if (isFolder) setExpanded(path, !open);
        else store.open(path);
        break;
      case "F2":
        store.startRename(path);
        break;
      case "Delete":
        store.requestDelete(path);
        break;
      case "Backspace":
        if (!e.metaKey) return;
        store.requestDelete(path);
        break;
      case "ContextMenu":
      case "F10": {
        if (e.key === "F10" && !e.shiftKey) return;
        const r = target.getBoundingClientRect();
        setMenu({ x: r.left + 24, y: r.bottom, path });
        break;
      }
      default:
        return;
    }
    e.preventDefault();
  };

  // Drag and drop. A drop on a folder moves into it; a drop on empty space moves to the vault root.
  const startDrag = (e: DragEvent, row: Row) => {
    dragging.current = { path: row.node.path, type: row.node.type };
    e.dataTransfer.setData(DRAG_TYPE, row.node.path);
    e.dataTransfer.effectAllowed = "move";
  };
  const over = (e: DragEvent, dest: string) => {
    const d = dragging.current;
    e.stopPropagation();
    if (!d || !canDropInto(d.path, d.type, dest)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "move";
    if (dropTarget !== dest) setDropTarget(dest);
  };
  const drop = (e: DragEvent, dest: string) => {
    e.stopPropagation();
    const d = dragging.current;
    dragging.current = null;
    setDropTarget(null);
    if (!d || !canDropInto(d.path, d.type, dest)) return;
    e.preventDefault();
    void store.move(d.path, dest);
  };

  const runMenu = (action: () => void) => {
    setMenu(null);
    action();
  };

  return (
    <div className="filetree">
      <div className="tree-toolbar" role="toolbar" aria-label="File tree actions">
        <button type="button" className="icon-btn" title="New note" aria-label="New note" onClick={() => void store.createNote(dirForNew(focusPath))}>
          +
        </button>
        <button type="button" className="icon-btn" title="New folder" aria-label="New folder" onClick={() => void store.createFolder(dirForNew(focusPath))}>
          {"▤"}
        </button>
        <button type="button" className="icon-btn" title="Export vault as zip" aria-label="Export vault as zip" disabled={!vaultOpen} onClick={() => void exportOpenVault()}>
          {"⇩"}
        </button>
      </div>
      {project && (
        <p className="muted proj-scope" data-testid="project-scope">
          Project: {project.name}
        </p>
      )}
      <div
        ref={treeRef}
        role="tree"
        aria-label="Files"
        className={`tree${dropTarget === "" ? " tree-drop" : ""}`}
        onKeyDown={onKeyDown}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY, path: null });
        }}
        onDragOver={(e) => over(e, "")}
        onDragLeave={(e) => {
          if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDropTarget(null);
        }}
        onDrop={(e) => drop(e, "")}
        onDragEnd={() => {
          dragging.current = null;
          setDropTarget(null);
        }}
      >
        {win.start > 0 && <div role="none" aria-hidden="true" style={{ height: win.start * win.rowHeight }} />}
        {rows.slice(win.start, win.end).map((row) => {
          const { node, depth } = row;
          const isFolder = node.type === "folder";
          const open = expanded.has(node.path);
          const isActive = !isFolder && node.path === activePath;
          const isRenaming = renaming?.path === node.path;
          return (
            <div
              key={node.path}
              role="treeitem"
              aria-level={depth + 1}
              aria-expanded={isFolder ? open : undefined}
              aria-selected={isActive}
              aria-label={displayName(row)}
              data-path={node.path}
              data-type={node.type}
              data-icon={isFolder ? "folder" : fileIconKind(node.name)}
              tabIndex={node.path === tabStop ? 0 : -1}
              draggable={!isRenaming}
              className={`tree-row${isActive ? " tree-active" : ""}${dropTarget === node.path ? " tree-drop" : ""}${focusPath === node.path ? " tree-focus" : ""}`}
              style={{ paddingLeft: 6 + depth * 14 }}
              onFocus={(e) => {
                if (e.target === e.currentTarget) store.focus(node.path);
              }}
              onClick={() => {
                if (isRenaming) return;
                store.focus(node.path);
                if (isFolder) setExpanded(node.path, !open);
                else store.open(node.path);
              }}
              onContextMenu={(e) => {
                e.preventDefault();
                e.stopPropagation();
                store.focus(node.path);
                setMenu({ x: e.clientX, y: e.clientY, path: node.path });
              }}
              onDragStart={(e) => startDrag(e, row)}
              onDragOver={(e) => (isFolder ? over(e, node.path) : e.stopPropagation())}
              onDrop={(e) => (isFolder ? drop(e, node.path) : e.stopPropagation())}
            >
              <span className="tree-twisty" aria-hidden="true">
                {isFolder ? (open ? "▾" : "▸") : ""}
              </span>
              <span className="tree-icon" aria-hidden="true">
                {ICONS[isFolder ? "folder" : fileIconKind(node.name)]}
              </span>
              {isRenaming ? (
                <RenameInput store={store} row={row} />
              ) : (
                <span className="tree-name">{displayName(row)}</span>
              )}
              {!isFolder && isNote(node.name) && !isRenaming && (
                <StarButton path={node.path} title={displayName(row)} className="icon-btn tree-star" />
              )}
            </div>
          );
        })}
        {win.end < rows.length && <div role="none" aria-hidden="true" style={{ height: (rows.length - win.end) * win.rowHeight }} />}
        {rows.length === 0 && store.use.getState().ready && (
          <p className="muted tree-empty">{project ? "Nothing in this project yet." : "No notes yet."}</p>
        )}
      </div>
      {notice && (
        <div className="tree-notice" role="alert">
          <span>{notice}</span>
          <button type="button" className="icon-btn" aria-label="Dismiss" onClick={store.dismissNotice}>
            {"×"}
          </button>
        </div>
      )}
      {menu && (
        <ContextMenu
          menu={menu}
          onClose={() => setMenu(null)}
          items={[
            { label: "New note", run: () => void store.createNote(dirForNew(menu.path)) },
            { label: "New folder", run: () => void store.createFolder(dirForNew(menu.path)) },
            ...(menu.path === null
              ? []
              : [
                  { label: "Rename", run: () => store.startRename(menu.path!) },
                  { label: "Delete", run: () => store.requestDelete(menu.path!) },
                  ...(store.typeOf(menu.path) === "file" && isNote(menu.path)
                    ? [{ label: isBookmarked(bookmarks, menu.path) ? "Remove bookmark" : "Bookmark", run: () => toggleFavourite(menu.path!) }]
                    : []),
                  { label: "Copy path", run: () => copyText(menu.path!) },
                  { label: "Reveal in file tree", run: () => store.reveal(menu.path!) },
                ]),
          ].map((it) => ({ ...it, run: () => runMenu(it.run) }))}
        />
      )}
      {deleting && <DeleteDialog store={store} path={deleting.path} type={deleting.type} />}
    </div>
  );
}

function copyText(text: string): void {
  try {
    void navigator.clipboard?.writeText(text).catch(() => {});
  } catch {
    /* clipboard unavailable */
  }
}

function RenameInput({ store, row }: { store: TreeStore; row: Row }) {
  const { node } = row;
  const note = node.type === "file" && isNote(node.name);
  const initial = displayName(row);
  const [value, setValue] = useState(initial);
  const ref = useRef<HTMLInputElement>(null);
  const done = useRef(false);
  const entries = store.use((s) => s.entries);
  const finalName = note && !/\.md$/i.test(value.trim()) ? `${value.trim()}.md` : value.trim();
  const check = checkName(finalName, { dir: parentOf(node.path), entries, selfPath: node.path, isNote: note });

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.focus();
    el.setSelectionRange(0, initial.length);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const commit = async () => {
    if (done.current) return;
    if (check.error) return;
    done.current = true;
    await store.commitRename(node.path, value);
  };
  const cancel = () => {
    done.current = true;
    store.cancelRename();
  };

  return (
    <span className="tree-rename">
      <input
        ref={ref}
        className="tree-input"
        aria-label={`Rename ${initial}`}
        aria-invalid={check.error ? true : undefined}
        aria-describedby={check.error || check.warning ? `${node.path}-hint` : undefined}
        value={value}
        spellCheck={false}
        onChange={(e) => setValue(e.target.value)}
        onClick={(e) => e.stopPropagation()}
        onDoubleClick={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === "Enter") {
            e.preventDefault();
            void commit();
          } else if (e.key === "Escape") {
            e.preventDefault();
            cancel();
          }
        }}
        onBlur={() => {
          if (done.current) return;
          if (check.error) cancel();
          else void commit();
        }}
      />
      {(check.error || check.warning) && (
        <span id={`${node.path}-hint`} role="status" className={`tree-hint${check.error ? " tree-hint-error" : ""}`}>
          {check.error ?? check.warning}
        </span>
      )}
    </span>
  );
}

function ContextMenu({ menu, items, onClose }: { menu: MenuState; items: Array<{ label: string; run: () => void }>; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    ref.current?.querySelector<HTMLElement>("button")?.focus();
    const away = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) onClose();
    };
    window.addEventListener("mousedown", away);
    window.addEventListener("blur", onClose);
    return () => {
      window.removeEventListener("mousedown", away);
      window.removeEventListener("blur", onClose);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const move = (dir: 1 | -1) => {
    const btns = [...(ref.current?.querySelectorAll<HTMLElement>("button") ?? [])];
    const i = btns.indexOf(document.activeElement as HTMLElement);
    btns[(i + dir + btns.length) % btns.length]?.focus();
  };
  return (
    <div
      ref={ref}
      role="menu"
      aria-label="File actions"
      className="tree-menu"
      style={{ left: menu.x, top: menu.y }}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          onClose();
        } else if (e.key === "ArrowDown") {
          e.preventDefault();
          move(1);
        } else if (e.key === "ArrowUp") {
          e.preventDefault();
          move(-1);
        }
      }}
    >
      {items.map((it) => (
        <button key={it.label} type="button" role="menuitem" className="tree-menu-item" onClick={it.run}>
          {it.label}
        </button>
      ))}
    </div>
  );
}

function DeleteDialog({ store, path, type }: { store: TreeStore; path: string; type: EntryType }) {
  const entries = store.use((s) => s.entries);
  const cancelRef = useRef<HTMLButtonElement>(null);
  useEffect(() => cancelRef.current?.focus(), []);
  const inside = type === "folder" ? entries.filter((e) => e.path.startsWith(`${path}/`)).length : 0;
  const name = path.slice(path.lastIndexOf("/") + 1);
  return (
    <div className="tree-dialog-backdrop">
      <div
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="tree-del-title"
        className="tree-dialog"
        onKeyDown={(e) => {
          if (e.key === "Escape") store.cancelDelete();
        }}
      >
        <h2 id="tree-del-title">Delete {type === "folder" ? "folder" : "file"}?</h2>
        <p>
          &ldquo;{name}&rdquo;{inside > 0 ? ` and the ${inside} ${inside === 1 ? "item" : "items"} in it` : ""} will be moved to the trash.
        </p>
        <div className="tree-dialog-actions">
          <button type="button" className="btn" ref={cancelRef} onClick={store.cancelDelete}>
            Cancel
          </button>
          <button type="button" className="btn btn-danger" onClick={() => void store.confirmDelete()}>
            Delete
          </button>
        </div>
      </div>
    </div>
  );
}

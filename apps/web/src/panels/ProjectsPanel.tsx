import { useEffect, useRef, useState, type ReactNode } from "react";
import { findPane } from "../layout/model.ts";
import type { Project, ProjectEntry } from "../projects/model.ts";
import { useShell } from "../state/index.ts";
import { useProjects } from "../state/vaultData.ts";
import { isViewPath } from "../views/paths.ts";
import { openNote as openNoteTab } from "./reveal.ts";

/** Line icons (24 box, round caps), drawn here like the file tree's: no icon package. */
function Icon({ size = 16, children }: { size?: number; children: ReactNode }) {
  return (
    <svg className="proj-svg" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" focusable="false">
      {children}
    </svg>
  );
}
const PlusIcon = () => (
  <Icon size={18}>
    <path d="M12 5v14M5 12h14" />
  </Icon>
);
const MoreIcon = () => (
  <Icon size={18}>
    <circle cx="5" cy="12" r="1" />
    <circle cx="12" cy="12" r="1" />
    <circle cx="19" cy="12" r="1" />
  </Icon>
);
const CloseIcon = () => (
  <Icon size={14}>
    <path d="M18 6 6 18M6 6l12 12" />
  </Icon>
);
const AllNotesIcon = () => (
  <Icon>
    <rect x="4" y="3" width="16" height="18" rx="2" />
    <path d="M8 8h8M8 12h8M8 16h5" />
  </Icon>
);
const FolderIcon = ({ size }: { size?: number }) => (
  <Icon {...(size ? { size } : {})}>
    <path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.7-.9l-.8-1.2A2 2 0 0 0 7.9 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2z" />
  </Icon>
);
const NoteIcon = ({ size }: { size?: number }) => (
  <Icon {...(size ? { size } : {})}>
    <path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z" />
    <path d="M14 3v5h5" />
  </Icon>
);

interface MenuState {
  id: string;
  x: number;
  y: number;
  trigger: HTMLElement;
}

export function ProjectsPanel() {
  const projects = useProjects((s) => s.projects);
  const activeId = useProjects((s) => s.activeId);
  const create = useProjects((s) => s.create);
  const setActive = useProjects((s) => s.setActive);
  const [creating, setCreating] = useState(false);
  const [menu, setMenu] = useState<MenuState | null>(null);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [addingFolder, setAddingFolder] = useState<string | null>(null);
  const [confirming, setConfirming] = useState<string | null>(null);
  const activePath = useShell((s) => {
    const pane = findPane(s.layout.root, s.layout.focusedPaneId);
    return pane?.tabs.find((t) => t.id === pane.activeTabId)?.path;
  });
  const openNote = activePath && !isViewPath(activePath) ? activePath : undefined;
  const menuProject = menu ? projects.find((p) => p.id === menu.id) : undefined;

  return (
    <div className="proj-panel">
      <div className="proj-header">
        <span className="proj-title" aria-hidden="true">
          Projects
        </span>
        <button type="button" className="icon-btn tree-tool" title="New project" aria-label="New project" onClick={() => setCreating(true)}>
          <PlusIcon />
        </button>
      </div>
      {creating && (
        <NameInput
          label="New project name"
          placeholder="Project name"
          onCommit={(name) => {
            setCreating(false);
            create(name);
          }}
          onCancel={() => setCreating(false)}
        />
      )}
      <ul className="proj-list" aria-label="Projects">
        <li>
          <div className={`proj-row${activeId === null ? " proj-row-active" : ""}`} data-testid="all-notes" data-active={activeId === null}>
            <button type="button" className="proj-main" aria-pressed={activeId === null} onClick={() => setActive(null)}>
              <AllNotesIcon />
              <span className="proj-name">All notes</span>
            </button>
          </div>
        </li>
        {projects.map((p) => {
          const active = p.id === activeId;
          return (
            <li key={p.id}>
              <div className={`proj-row${active ? " proj-row-active" : ""}`} data-testid="project" data-active={active}>
                {renaming === p.id ? (
                  <NameInput
                    label={`Rename project ${p.name}`}
                    initial={p.name}
                    onCommit={(name) => {
                      setRenaming(null);
                      useProjects.getState().rename(p.id, name);
                    }}
                    onCancel={() => setRenaming(null)}
                  />
                ) : (
                  <>
                    <button type="button" className="proj-main" aria-pressed={active} aria-label={`Project ${p.name}`} onClick={() => setActive(p.id)}>
                      <FolderIcon />
                      <span className="proj-name">{p.name}</span>
                    </button>
                    <button
                      type="button"
                      className={`icon-btn proj-more${menu?.id === p.id ? " proj-more-on" : ""}`}
                      title="Project actions"
                      aria-label={`Actions for project ${p.name}`}
                      aria-haspopup="menu"
                      aria-expanded={menu?.id === p.id}
                      onMouseDown={(e) => e.nativeEvent.stopPropagation()}
                      onClick={(e) => {
                        const trigger = e.currentTarget;
                        const r = trigger.getBoundingClientRect();
                        setMenu(menu?.id === p.id ? null : { id: p.id, x: Math.max(8, r.right - 180), y: r.bottom + 4, trigger });
                      }}
                    >
                      <MoreIcon />
                    </button>
                  </>
                )}
              </div>
              {confirming === p.id && (
                <div className="proj-confirm" role="alertdialog" aria-label={`Delete project ${p.name}`}>
                  <span>
                    Delete &ldquo;{p.name}&rdquo;? Its notes stay in the vault.
                  </span>
                  <span className="proj-confirm-actions">
                    <button type="button" className="btn" autoFocus onClick={() => setConfirming(null)}>
                      Cancel
                    </button>
                    <button
                      type="button"
                      className="btn btn-danger"
                      onClick={() => {
                        setConfirming(null);
                        useProjects.getState().remove(p.id);
                      }}
                    >
                      Delete
                    </button>
                  </span>
                </div>
              )}
              {addingFolder === p.id && (
                <div className="proj-entry-input">
                  <NameInput
                    label={`Folder to add to ${p.name}`}
                    placeholder="Folder, e.g. Daily"
                    onCommit={(folder) => {
                      setAddingFolder(null);
                      useProjects.getState().addEntry(p.id, { kind: "folder", path: folder });
                    }}
                    onCancel={() => setAddingFolder(null)}
                  />
                </div>
              )}
              {active && <Entries project={p} />}
            </li>
          );
        })}
      </ul>
      {projects.length === 0 && !creating && <p className="muted bm-empty">No projects yet. Use + to make one: it pins folders and notes as a scope.</p>}
      {menu && menuProject && (
        <ProjectMenu
          menu={menu}
          onClose={() => {
            menu.trigger.focus();
            setMenu(null);
          }}
          onDismiss={() => setMenu(null)}
          items={[
            { label: "Rename", run: () => setRenaming(menu.id) },
            { label: "Add folder…", run: () => setAddingFolder(menu.id) },
            { label: "Add open note", disabled: !openNote, run: () => openNote && useProjects.getState().addEntry(menu.id, { kind: "note", path: openNote }) },
            { label: "Delete", danger: true, run: () => setConfirming(menu.id) },
          ]}
        />
      )}
    </div>
  );
}

const entryLabel = (e: ProjectEntry) => `${e.kind === "folder" ? "Folder" : "Note"} ${e.path || "/"}`;
const entryText = (e: ProjectEntry) => (e.kind === "folder" ? e.path || "Whole vault" : e.path.replace(/\.md$/i, ""));

/** Open a note entry in a tab; show a folder entry in the Files panel, expanded with its parents. */
function openEntry(e: ProjectEntry): void {
  if (e.kind === "note") {
    openNoteTab(e.path);
    return;
  }
  const shell = useShell.getState();
  const parts = e.path.split("/").filter(Boolean);
  shell.expandFolders(parts.map((_, i) => parts.slice(0, i + 1).join("/")));
  const side = shell.sidebars.right.activePanelId === "projects" && !shell.sidebars.right.collapsed ? "right" : "left";
  shell.setActivePanel(side, "files");
}

function Entries({ project }: { project: Project }) {
  const removeEntry = useProjects((s) => s.removeEntry);
  if (project.entries.length === 0) return <p className="muted proj-hint">No folders or notes yet. Use &ldquo;&hellip;&rdquo; to add some.</p>;
  return (
    <ul className="proj-entries" aria-label={`${project.name} contents`}>
      {project.entries.map((e) => (
        <li key={`${e.kind}:${e.path}`} className="proj-entry" data-testid="project-entry">
          <span className="proj-entry-icon" aria-hidden="true">
            {e.kind === "folder" ? <FolderIcon size={14} /> : <NoteIcon size={14} />}
          </span>
          <button type="button" className="proj-entry-open" title={e.path || "/"} aria-label={e.kind === "folder" ? `Show folder ${e.path || "/"} in Files` : `Open note ${e.path}`} onClick={() => openEntry(e)}>
            <span className="proj-name">{entryText(e)}</span>
          </button>
          <button type="button" className="icon-btn proj-remove" aria-label={`Remove ${entryLabel(e)} from ${project.name}`} title="Remove" onClick={() => removeEntry(project.id, e)}>
            <CloseIcon />
          </button>
        </li>
      ))}
    </ul>
  );
}

/** A one-line text field: Enter commits, Escape cancels, and leaving it commits what is typed (an empty name cancels). */
function NameInput({ label, placeholder, initial = "", onCommit, onCancel }: { label: string; placeholder?: string; initial?: string; onCommit: (v: string) => void; onCancel: () => void }) {
  const done = useRef(false);
  const finish = (v: string) => {
    if (done.current) return;
    done.current = true;
    if (v.trim()) onCommit(v);
    else onCancel();
  };
  return (
    <input
      className="proj-input"
      aria-label={label}
      placeholder={placeholder}
      defaultValue={initial}
      autoFocus
      spellCheck={false}
      onFocus={(e) => e.currentTarget.select()}
      onBlur={(e) => finish(e.target.value)}
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          finish(e.currentTarget.value);
        } else if (e.key === "Escape") {
          e.preventDefault();
          if (!done.current) {
            done.current = true;
            onCancel();
          }
        }
      }}
    />
  );
}

function ProjectMenu({
  menu,
  items,
  onClose,
  onDismiss,
}: {
  menu: MenuState;
  items: Array<{ label: string; run: () => void; danger?: boolean; disabled?: boolean }>;
  onClose: () => void;
  onDismiss: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    ref.current?.querySelector<HTMLElement>("button:not(:disabled)")?.focus();
    const away = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) onDismiss();
    };
    window.addEventListener("mousedown", away);
    window.addEventListener("blur", onDismiss);
    return () => {
      window.removeEventListener("mousedown", away);
      window.removeEventListener("blur", onDismiss);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const move = (dir: 1 | -1) => {
    const btns = [...(ref.current?.querySelectorAll<HTMLElement>("button:not(:disabled)") ?? [])];
    const i = btns.indexOf(document.activeElement as HTMLElement);
    btns[(i + dir + btns.length) % btns.length]?.focus();
  };
  return (
    <div
      ref={ref}
      role="menu"
      aria-label="Project actions"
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
        } else if (e.key === "Tab") {
          onDismiss();
        }
      }}
    >
      {items.map((it) => (
        <button
          key={it.label}
          type="button"
          role="menuitem"
          disabled={it.disabled}
          className={`tree-menu-item${it.danger ? " tree-menu-danger" : ""}`}
          onClick={() => {
            onDismiss();
            it.run();
          }}
        >
          {it.label}
        </button>
      ))}
    </div>
  );
}

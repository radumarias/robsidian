import { useState } from "react";
import { findPane } from "../layout/model.ts";
import type { Project, ProjectEntry } from "../projects/model.ts";
import { useShell } from "../state/index.ts";
import { useProjects } from "../state/vaultData.ts";
import { isViewPath } from "../views/paths.ts";

export function ProjectsPanel() {
  const projects = useProjects((s) => s.projects);
  const activeId = useProjects((s) => s.activeId);
  const create = useProjects((s) => s.create);
  const setActive = useProjects((s) => s.setActive);
  const [name, setName] = useState("");

  return (
    <div className="proj-panel">
      <form
        className="bm-new"
        onSubmit={(e) => {
          e.preventDefault();
          create(name);
          setName("");
        }}
      >
        <input aria-label="New project name" placeholder="New project" value={name} onChange={(e) => setName(e.target.value)} />
        <button type="submit" className="btn" disabled={!name.trim()}>
          Create project
        </button>
      </form>
      {activeId && (
        <button type="button" className="btn" onClick={() => setActive(null)}>
          Show the whole vault
        </button>
      )}
      {projects.length === 0 && <p className="muted bm-empty">No projects yet. A project pins folders and notes as a scope.</p>}
      <ul className="proj-list" aria-label="Projects">
        {projects.map((p) => (
          <ProjectCard key={p.id} project={p} active={p.id === activeId} />
        ))}
      </ul>
    </div>
  );
}

function ProjectCard({ project, active }: { project: Project; active: boolean }) {
  const { rename, remove, addEntry, removeEntry, setActive } = useProjects.getState();
  const activePath = useShell((s) => {
    const pane = findPane(s.layout.root, s.layout.focusedPaneId);
    return pane?.tabs.find((t) => t.id === pane.activeTabId)?.path;
  });
  const [editing, setEditing] = useState(false);
  const [folder, setFolder] = useState("");
  const note = activePath && !isViewPath(activePath) ? activePath : undefined;

  const commit = (value: string) => {
    setEditing(false);
    rename(project.id, value);
  };
  const entryLabel = (e: ProjectEntry) => `${e.kind === "folder" ? "Folder" : "Note"} ${e.path || "/"}`;

  return (
    <li className={`proj-card${active ? " proj-active" : ""}`} data-testid="project" data-active={active}>
      <div className="proj-head">
        {editing ? (
          <input
            className="bm-edit"
            aria-label={`Rename project ${project.name}`}
            autoFocus
            defaultValue={project.name}
            onBlur={(e) => commit(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") commit(e.currentTarget.value);
              else if (e.key === "Escape") setEditing(false);
            }}
          />
        ) : (
          <strong className="proj-name">{project.name}</strong>
        )}
        <span className="bm-actions bm-actions-on">
          <button
            type="button"
            className="btn"
            aria-pressed={active}
            aria-label={`${active ? "Deactivate" : "Activate"} project ${project.name}`}
            onClick={() => setActive(active ? null : project.id)}
          >
            {active ? "Active" : "Activate"}
          </button>
          <button type="button" className="icon-btn" aria-label={`Rename project ${project.name}`} title="Rename" onClick={() => setEditing(true)}>
            ✎
          </button>
          <button type="button" className="icon-btn" aria-label={`Delete project ${project.name}`} title="Delete" onClick={() => remove(project.id)}>
            ×
          </button>
        </span>
      </div>
      <ul className="proj-entries" aria-label={`${project.name} contents`}>
        {project.entries.map((e) => (
          <li key={`${e.kind}:${e.path}`}>
            <span>{entryLabel(e)}</span>
            <button type="button" className="icon-btn" aria-label={`Remove ${entryLabel(e)} from ${project.name}`} onClick={() => removeEntry(project.id, e)}>
              ×
            </button>
          </li>
        ))}
      </ul>
      <form
        className="bm-new"
        onSubmit={(e) => {
          e.preventDefault();
          addEntry(project.id, { kind: "folder", path: folder });
          setFolder("");
        }}
      >
        <input aria-label={`Folder to add to ${project.name}`} placeholder="Folder, e.g. Daily" value={folder} onChange={(e) => setFolder(e.target.value)} />
        <button type="submit" className="btn" disabled={!folder.trim()}>
          Add folder
        </button>
      </form>
      <button
        type="button"
        className="btn"
        disabled={!note}
        onClick={() => note && addEntry(project.id, { kind: "note", path: note })}
      >
        Add open note to {project.name}
      </button>
    </li>
  );
}

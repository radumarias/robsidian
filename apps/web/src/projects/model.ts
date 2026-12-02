/** Projects: named sets of folders and notes that scope the workspace. Robsidian-specific; never written to `.obsidian`. */

export interface ProjectEntry {
  kind: "folder" | "note";
  /** Vault-relative path; folders have no trailing slash. */
  path: string;
}

export interface Project {
  id: string;
  name: string;
  entries: ProjectEntry[];
}

export interface ProjectsData {
  projects: Project[];
  activeId: string | null;
  nextId: number;
}

export const emptyProjects = (): ProjectsData => ({ projects: [], activeId: null, nextId: 1 });

const isObj = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null;

export const normalizePath = (p: string): string => p.trim().replace(/^\/+|\/+$/g, "");

export function parseProjects(text: string | null): ProjectsData {
  if (!text) return emptyProjects();
  let data: unknown;
  try {
    data = JSON.parse(text);
  } catch {
    return emptyProjects();
  }
  if (!isObj(data) || data["v"] !== 1 || !Array.isArray(data["projects"])) return emptyProjects();
  const projects: Project[] = [];
  for (const p of data["projects"] as unknown[]) {
    if (!isObj(p) || typeof p["id"] !== "string" || typeof p["name"] !== "string") continue;
    const entries = (Array.isArray(p["entries"]) ? (p["entries"] as unknown[]) : []).flatMap((e): ProjectEntry[] =>
      isObj(e) && (e["kind"] === "folder" || e["kind"] === "note") && typeof e["path"] === "string"
        ? [{ kind: e["kind"], path: e["path"] }]
        : [],
    );
    projects.push({ id: p["id"], name: p["name"], entries });
  }
  const activeId = typeof data["activeId"] === "string" && projects.some((p) => p.id === data["activeId"]) ? data["activeId"] : null;
  const nextId = typeof data["nextId"] === "number" ? data["nextId"] : projects.length + 1;
  return { projects, activeId, nextId };
}

export const serializeProjects = (d: ProjectsData): string => JSON.stringify({ v: 1, ...d });

/** Does `notePath` belong to the project: listed as a note, or inside a listed folder (a folder "" is the whole vault)? */
export function inProject(project: Project, notePath: string): boolean {
  return project.entries.some((e) =>
    e.kind === "note" ? e.path === notePath : e.path === "" || notePath === e.path || notePath.startsWith(`${e.path}/`),
  );
}

export function createProject(d: ProjectsData, name: string): ProjectsData {
  const n = name.trim();
  if (!n) return d;
  const id = `project-${d.nextId}`;
  return { ...d, projects: [...d.projects, { id, name: n, entries: [] }], nextId: d.nextId + 1 };
}

const mapProject = (d: ProjectsData, id: string, fn: (p: Project) => Project): ProjectsData => ({
  ...d,
  projects: d.projects.map((p) => (p.id === id ? fn(p) : p)),
});

export function renameProject(d: ProjectsData, id: string, name: string): ProjectsData {
  const n = name.trim();
  return n ? mapProject(d, id, (p) => ({ ...p, name: n })) : d;
}

export function deleteProject(d: ProjectsData, id: string): ProjectsData {
  return { ...d, projects: d.projects.filter((p) => p.id !== id), activeId: d.activeId === id ? null : d.activeId };
}

export function addEntry(d: ProjectsData, id: string, entry: ProjectEntry): ProjectsData {
  const path = normalizePath(entry.path);
  if (entry.kind === "note" && !path) return d;
  return mapProject(d, id, (p) =>
    p.entries.some((e) => e.kind === entry.kind && e.path === path) ? p : { ...p, entries: [...p.entries, { kind: entry.kind, path }] },
  );
}

export function removeEntry(d: ProjectsData, id: string, entry: ProjectEntry): ProjectsData {
  return mapProject(d, id, (p) => ({ ...p, entries: p.entries.filter((e) => !(e.kind === entry.kind && e.path === entry.path)) }));
}

export function setActive(d: ProjectsData, id: string | null): ProjectsData {
  return id === null || d.projects.some((p) => p.id === id) ? { ...d, activeId: id } : d;
}

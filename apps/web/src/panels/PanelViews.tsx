import { useShell } from "../state/index.ts";
import { useProjectFilter } from "../state/vaultData.ts";
import { StarButton } from "./StarButton.tsx";
import { SAMPLE_FILES } from "./registry.tsx";

export function Placeholder({ owner, what }: { owner: string; what: string }) {
  return (
    <div className="panel-empty">
      <p>{what}</p>
      <p className="muted">Provided by {owner}.</p>
    </div>
  );
}

export function FilesPanel() {
  const dispatch = useShell((s) => s.dispatch);
  const { project, inScope } = useProjectFilter();
  const files = SAMPLE_FILES.filter((f) => inScope(f.path));
  return (
    <>
      {project && (
        <p className="muted proj-scope" data-testid="project-scope">
          Project: {project.name}
        </p>
      )}
      <ul className="file-list" aria-label="Notes">
        {files.map((f) => (
          <li key={f.path} className="file-row">
            <button type="button" className="file-item" onClick={() => dispatch({ type: "openTab", path: f.path, title: f.title })}>
              {f.path}
            </button>
            <StarButton path={f.path} title={f.title} />
          </li>
        ))}
      </ul>
    </>
  );
}

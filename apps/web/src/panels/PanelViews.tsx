import { useShell } from "../state/index.ts";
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
  return (
    <ul className="file-list" aria-label="Notes">
      {SAMPLE_FILES.map((f) => (
        <li key={f.path}>
          <button type="button" className="file-item" onClick={() => dispatch({ type: "openTab", path: f.path, title: f.title })}>
            {f.path}
          </button>
        </li>
      ))}
    </ul>
  );
}

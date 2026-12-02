import { FileTree, fileTree } from "../filetree/index.ts";

export function Placeholder({ owner, what }: { owner: string; what: string }) {
  return (
    <div className="panel-empty">
      <p>{what}</p>
      <p className="muted">Provided by {owner}.</p>
    </div>
  );
}

export function FilesPanel() {
  return <FileTree store={fileTree} />;
}

import { BookmarksPanel } from "./BookmarksPanel.tsx";
import { ProjectsPanel } from "./ProjectsPanel.tsx";
import { LockMask } from "./LockMask.tsx";
import { AliasesPanel, BacklinksPanel, OutgoingLinksPanel, OutlinePanel, TagsPanel } from "./IndexPanels.tsx";
import { PropertiesPanel } from "./PropertiesPanel.tsx";
import { MindmapPanel } from "./MindmapPanel.tsx";
import { GraphPanel } from "../graph/GraphPanel.tsx";
import { FilesPanel } from "./PanelViews.tsx";
import { ReviewPanel } from "../review/ReviewPanel.tsx";
import { PASTE_NOTE_PATH } from "../views/paths.ts";
import { TasksPanel } from "../tasks/TasksPanel.tsx";
import { SearchPanel } from "./SearchPanel.tsx";
import { PastePanel } from "./PastePanel.tsx";
import { PasteNoteView } from "../views/PasteNoteView.tsx";
import { registerPanel, registerView } from "./registry.tsx";

/** Register the placeholder panels. Later rows register their real panels the same way. */
export function registerBuiltinPanels(): void {
  registerView({ path: PASTE_NOTE_PATH, title: "Paste a note", render: () => <PasteNoteView /> });
  registerPanel({ id: "paste", title: "Paste a note", icon: "P", side: "left", render: () => <PastePanel /> });
  registerPanel({ id: "files", title: "Files", icon: "F", side: "left", render: () => <FilesPanel /> });
  // Bookmarks and projects are kept for the whole browser, not per vault: hidden while a vault is locked.
  registerPanel({ id: "bookmarks", title: "Bookmarks", icon: "★", side: "left", render: () => <LockMask><BookmarksPanel /></LockMask> });
  registerPanel({ id: "projects", title: "Projects", icon: "◆", side: "left", render: () => <LockMask><ProjectsPanel /></LockMask> });
  registerPanel({
    id: "search",
    title: "Search",
    icon: "S",
    side: "left",
    render: () => <SearchPanel />,
  });
  // Tasks across the vault (P5-03b).
  registerPanel({ id: "tasks", title: "Tasks", icon: "✓", side: "left", render: () => <TasksPanel /> });
  // The index panels (P1-10) live in the right sidebar, beside the note they describe.
  registerPanel({ id: "outline", title: "Outline", icon: "O", side: "right", render: () => <OutlinePanel /> });
  registerPanel({ id: "mindmap", title: "Mindmap", icon: "M", side: "right", render: () => <MindmapPanel /> });
  registerPanel({ id: "backlinks", title: "Backlinks", icon: "B", side: "right", render: () => <BacklinksPanel /> });
  registerPanel({ id: "outgoing", title: "Outgoing links", icon: "→", side: "right", render: () => <OutgoingLinksPanel /> });
  registerPanel({ id: "tags", title: "Tags", icon: "#", side: "right", render: () => <TagsPanel /> });
  registerPanel({ id: "graph", title: "Graph", icon: "◎", side: "right", render: () => <GraphPanel /> });
  // Edits the agent proposed for the active note (P3-09): reviewed here, written only when accepted.
  registerPanel({ id: "review", title: "Review edits", icon: "R", side: "right", render: () => <ReviewPanel /> });
  // The typed properties editor for the active note (P5-05).
  registerPanel({ id: "properties", title: "Properties", icon: "≡", side: "right", render: () => <PropertiesPanel /> });
  registerPanel({ id: "aliases", title: "Aliases", icon: "@", side: "right", render: () => <AliasesPanel /> });
}

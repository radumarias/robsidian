import { BookmarksPanel } from "./BookmarksPanel.tsx";
import { ProjectsPanel } from "./ProjectsPanel.tsx";
import { FilesPanel, Placeholder } from "./PanelViews.tsx";
import { PASTE_NOTE_PATH } from "../views/paths.ts";
import { PastePanel } from "./PastePanel.tsx";
import { PasteNoteView } from "../views/PasteNoteView.tsx";
import { registerPanel, registerView } from "./registry.tsx";

/** Register the placeholder panels. Later rows register their real panels the same way. */
export function registerBuiltinPanels(): void {
  registerView({ path: PASTE_NOTE_PATH, title: "Paste a note", render: () => <PasteNoteView /> });
  registerPanel({ id: "paste", title: "Paste a note", icon: "P", side: "left", render: () => <PastePanel /> });
  registerPanel({ id: "files", title: "Files", icon: "F", side: "left", render: () => <FilesPanel /> });
  registerPanel({ id: "bookmarks", title: "Bookmarks", icon: "★", side: "left", render: () => <BookmarksPanel /> });
  registerPanel({ id: "projects", title: "Projects", icon: "◆", side: "left", render: () => <ProjectsPanel /> });
  registerPanel({
    id: "search",
    title: "Search",
    icon: "S",
    side: "left",
    render: () => <Placeholder owner="P1-12" what="Search results appear here." />,
  });
  registerPanel({
    id: "tags",
    title: "Tags",
    icon: "#",
    side: "left",
    render: () => <Placeholder owner="P1-10" what="Tags and aliases appear here." />,
  });
  registerPanel({
    id: "outline",
    title: "Outline",
    icon: "O",
    side: "right",
    render: () => <Placeholder owner="P1-10" what="The note outline appears here." />,
  });
  registerPanel({
    id: "backlinks",
    title: "Backlinks",
    icon: "B",
    side: "right",
    render: () => <Placeholder owner="P1-10" what="Backlinks appear here." />,
  });
}

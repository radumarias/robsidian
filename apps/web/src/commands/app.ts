// The app's own commands: everything a button, menu or global hotkey does. A new action in the
// shell gets a command here, so it shows in the command palette with its hotkey.
import { isBookmarked } from "../bookmarks/model.ts";
import { exportOpenVault } from "../export/index.ts";
import { fileTree } from "../filetree/instance.ts";
import { parentOf } from "../filetree/model.ts";
import { findPane } from "../layout/model.ts";
import { panelsFor } from "../panels/registry.tsx";
import { search } from "../search/instance.ts";
import { saveSingleFile, isSingleFilePath, openFileDialog } from "../singlefile/index.ts";
import { confirmClose } from "../singlefile/close.ts";
import { useShell } from "../state/index.ts";
import { PALETTES } from "../state/palettes.ts";
import type { ThemeSetting } from "../state/shell.ts";
import { useBookmarks, useProjects } from "../state/vaultData.ts";
import { vaultSession } from "../vault/instance.ts";
import { isViewPath, PASTE_NOTE_PATH } from "../views/paths.ts";
import { registerDailyNoteCommands } from "../daily/commands.ts";
import { getActiveEditor } from "./activeEditor.ts";
import { registerEditorCommands } from "./editorCommands.ts";
import { useOverlay } from "./overlay.ts";
import { registerCommand } from "./registry.ts";

const NEXT_THEME: Record<ThemeSetting, ThemeSetting> = { system: "light", light: "dark", dark: "system" };

/** The focused pane and its active tab. */
function activeTab() {
  const { layout } = useShell.getState();
  const pane = findPane(layout.root, layout.focusedPaneId);
  const tab = pane?.tabs.find((t) => t.id === pane.activeTabId);
  return pane && tab ? { pane, tab } : undefined;
}

/** The note in the active tab, if it is a note and not a view. */
const activeNotePath = (): string | undefined => {
  const t = activeTab();
  return t && !isViewPath(t.tab.path) ? t.tab.path : undefined;
};

const paneCount = (): number => {
  const count = (n: ReturnType<typeof useShell.getState>["layout"]["root"]): number => (n.type === "pane" ? 1 : n.children.reduce((a, c) => a + count(c), 0));
  return count(useShell.getState().layout.root);
};

function askName(message: string): string | null {
  const v = window.prompt(message);
  return v && v.trim() ? v.trim() : null;
}

function registerTabAndPaneCommands(): void {
  const dispatch = (a: Parameters<ReturnType<typeof useShell.getState>["dispatch"]>[0]) => useShell.getState().dispatch(a);
  const focusedId = () => useShell.getState().layout.focusedPaneId;
  registerCommand({
    id: "vault:switch",
    name: "Vault: Switch vault…",
    when: () => vaultSession.use.getState().phase.phase === "open",
    run: () => vaultSession.close(),
  });
  registerCommand({
    id: "vault:lock",
    name: "Vault: Lock vault",
    // Only a vault with a lock (P1-18) that this tab unlocked.
    when: () => vaultSession.use.getState().phase.phase === "open" && vaultSession.use.getState().unlocked,
    run: () => vaultSession.lock(),
  });
  registerCommand({ id: "app:split-right", name: "Pane: Split right", run: () => dispatch({ type: "splitPane", paneId: focusedId(), direction: "row" }) });
  registerCommand({ id: "app:split-down", name: "Pane: Split down", run: () => dispatch({ type: "splitPane", paneId: focusedId(), direction: "column" }) });
  registerCommand({
    id: "app:open-in-split-right",
    name: "Pane: Open this note in a split to the right",
    run: () => dispatch({ type: "splitPane", paneId: focusedId(), direction: "row", copyActiveTab: true }),
  });
  registerCommand({
    id: "app:close-pane",
    name: "Pane: Close pane",
    when: () => paneCount() > 1,
    run: () => {
      const pane = findPane(useShell.getState().layout.root, focusedId());
      if (pane && confirmClose(useShell.getState().layout, pane.id, pane.tabs.map((t) => t.id))) dispatch({ type: "closePane", paneId: pane.id });
    },
  });
  registerCommand({
    id: "app:close-tab",
    name: "Tab: Close tab",
    when: () => activeTab() !== undefined,
    run: () => {
      const a = activeTab();
      if (a && confirmClose(useShell.getState().layout, a.pane.id, [a.tab.id])) dispatch({ type: "closeTab", paneId: a.pane.id, tabId: a.tab.id });
    },
  });
  const step = (by: number) => () => {
    const a = activeTab();
    if (!a) return;
    const i = a.pane.tabs.findIndex((t) => t.id === a.tab.id);
    const next = a.pane.tabs[(i + by + a.pane.tabs.length) % a.pane.tabs.length];
    if (next) dispatch({ type: "activateTab", paneId: a.pane.id, tabId: next.id });
  };
  registerCommand({ id: "app:next-tab", name: "Tab: Go to next tab", when: () => (activeTab()?.pane.tabs.length ?? 0) > 1, run: step(1) });
  registerCommand({ id: "app:previous-tab", name: "Tab: Go to previous tab", when: () => (activeTab()?.pane.tabs.length ?? 0) > 1, run: step(-1) });
}

function registerBookmarkCommands(): void {
  registerCommand({
    id: "app:bookmark-note",
    name: "Bookmarks: Bookmark this note",
    when: () => {
      const p = activeNotePath();
      return p !== undefined && !isBookmarked(useBookmarks.getState().doc, p);
    },
    run: () => {
      const p = activeNotePath();
      if (p) useBookmarks.getState().toggleFavourite(p);
    },
  });
  registerCommand({
    id: "app:unbookmark-note",
    name: "Bookmarks: Remove bookmark from this note",
    when: () => {
      const p = activeNotePath();
      return p !== undefined && isBookmarked(useBookmarks.getState().doc, p);
    },
    run: () => {
      const p = activeNotePath();
      if (p) useBookmarks.getState().toggleFavourite(p);
    },
  });
  registerCommand({
    id: "app:new-bookmark-group",
    name: "Bookmarks: New group…",
    run: () => {
      const name = askName("Name of the new bookmark group");
      if (name) useBookmarks.getState().addGroup(name);
    },
  });
}

/** The entry the file tree commands act on: the row with focus, else the open note. */
function treeTarget(): string | undefined {
  const focus = fileTree.use.getState().focusPath;
  if (focus !== null && fileTree.typeOf(focus)) return focus;
  return activeNotePath();
}

/** The folder a new note or folder goes in, next to the target. */
function treeDirForNew(): string {
  const t = treeTarget();
  if (t === undefined) return "";
  return fileTree.typeOf(t) === "folder" ? t : parentOf(t);
}

/** Bring the Files panel into view, so inline rename and the delete confirmation can be seen. */
function showFilesPanel(): void {
  const shell = useShell.getState();
  shell.setActivePanel("left", "files");
  if (shell.sidebars.left.collapsed) shell.toggleSidebar("left");
}

function registerFileTreeCommands(): void {
  registerCommand({ id: "files:new-note", name: "Files: New note", run: () => { showFilesPanel(); return fileTree.createNote(treeDirForNew()); } });
  registerCommand({ id: "files:new-folder", name: "Files: New folder", run: () => { showFilesPanel(); return fileTree.createFolder(treeDirForNew()); } });
  registerCommand({
    id: "files:rename",
    name: "Files: Rename",
    when: () => treeTarget() !== undefined,
    run: () => {
      const t = treeTarget();
      if (t === undefined) return;
      showFilesPanel();
      fileTree.startRename(t);
    },
  });
  registerCommand({
    id: "files:delete",
    name: "Files: Delete",
    when: () => treeTarget() !== undefined,
    run: () => {
      const t = treeTarget();
      if (t === undefined) return;
      showFilesPanel();
      fileTree.requestDelete(t);
    },
  });
  registerCommand({
    id: "files:reveal",
    name: "Files: Reveal open note in file tree",
    when: () => activeNotePath() !== undefined,
    run: () => {
      const p = activeNotePath();
      if (!p) return;
      showFilesPanel();
      fileTree.reveal(p);
    },
  });
}

/** Bring the Search panel into view and put the cursor in its input. */
function showSearchPanel(): void {
  const shell = useShell.getState();
  shell.setActivePanel("left", "search");
  if (shell.sidebars.left.collapsed) shell.toggleSidebar("left");
  search.requestFocus();
}

function registerSearchCommands(): void {
  registerCommand({ id: "search:focus", name: "Search: Focus search", hotkey: "Mod-Shift-f", run: showSearchPanel });
  registerCommand({
    id: "search:selection",
    name: "Search: Search for selection",
    when: () => selectedText() !== "",
    run: () => {
      const text = selectedText();
      if (text === "") return;
      showSearchPanel();
      search.search(text);
    },
  });
}

/** The selected text of the editor that last had focus, on one line. */
function selectedText(): string {
  const view = getActiveEditor();
  if (!view) return "";
  const { from, to } = view.state.selection.main;
  return from === to ? "" : view.state.sliceDoc(from, Math.min(to, from + 200)).replace(/\s+/g, " ").trim();
}

let stopProjectSync: (() => void) | null = null;

function registerProjectCommands(): void {
  const active = () => {
    const { projects, activeId } = useProjects.getState();
    return projects.find((p) => p.id === activeId);
  };
  registerCommand({
    id: "app:new-project",
    name: "Projects: New project…",
    run: () => {
      const name = askName("Name of the new project");
      if (name) useProjects.getState().create(name);
    },
  });
  registerCommand({ id: "app:project-show-all", name: "Projects: Show the whole vault", when: () => active() !== undefined, run: () => useProjects.getState().setActive(null) });
  registerCommand({
    id: "app:project-add-note",
    name: "Projects: Add open note to active project",
    when: () => active() !== undefined && activeNotePath() !== undefined,
    run: () => {
      const p = active();
      const path = activeNotePath();
      if (p && path) useProjects.getState().addEntry(p.id, { kind: "note", path });
    },
  });
  registerCommand({
    id: "app:project-rename",
    name: "Projects: Rename active project…",
    when: () => active() !== undefined,
    run: () => {
      const p = active();
      const name = p && window.prompt("New name for the project", p.name);
      if (p && name && name.trim()) useProjects.getState().rename(p.id, name.trim());
    },
  });
  registerCommand({
    id: "app:project-delete",
    name: "Projects: Delete active project",
    when: () => active() !== undefined,
    run: () => {
      const p = active();
      if (p && window.confirm(`Delete the project "${p.name}"? Its notes are not deleted.`)) useProjects.getState().remove(p.id);
    },
  });

  // One "Activate project" command per project, kept in step with the store.
  let registered: (() => void)[] = [];
  const sync = () => {
    registered.forEach((off) => off());
    registered = useProjects.getState().projects.map((p) =>
      registerCommand({ id: `app:project-activate:${p.id}`, name: `Projects: Activate ${p.name}`, run: () => useProjects.getState().setActive(p.id) }),
    );
  };
  sync();
  stopProjectSync?.();
  stopProjectSync = useProjects.subscribe((s, prev) => {
    if (s.projects !== prev.projects) sync();
  });
}

/** "Show panel: Files" and the like, for every registered panel. Call again after registering more panels. */
export function registerPanelCommands(): void {
  for (const side of ["left", "right"] as const) {
    for (const panel of panelsFor(side)) {
      registerCommand({
        id: `app:show-panel:${panel.id}`,
        name: `Sidebar: Show ${panel.title}`,
        run: () => useShell.getState().setActivePanel(side, panel.id),
      });
    }
  }
}

let registered = false;

/** Register every command. Safe to call twice. */
export function registerAppCommands(): void {
  if (registered) return;
  registered = true;
  const show = useOverlay.getState().show;

  registerCommand({ id: "app:command-palette", name: "Open command palette", hotkey: "Mod-p", noRecent: true, run: () => show("palette") });
  registerCommand({ id: "app:quick-switcher", name: "Open quick switcher", hotkey: "Mod-o", noRecent: true, run: () => show("switcher") });
  registerCommand({ id: "app:open-file", name: "File: Open file…", hotkey: "Mod-Shift-o", run: () => openFileDialog() });
  registerCommand({
    id: "vault:export-zip",
    name: "Vault: Export as zip",
    when: () => vaultSession.use.getState().phase.phase === "open",
    run: () => exportOpenVault(),
  });
  registerCommand({
    id: "app:save-file",
    name: "File: Save file",
    hotkey: "Mod-s",
    when: () => {
      const t = activeTab();
      return t !== undefined && isSingleFilePath(t.tab.path);
    },
    run: async () => {
      const t = activeTab();
      if (!t) return;
      try {
        await saveSingleFile(t.tab.path);
      } catch (e) {
        console.error("Save failed", e);
      }
    },
  });
  registerCommand({ id: "app:toggle-left-sidebar", name: "Sidebar: Toggle left sidebar", hotkey: "Mod-b", run: () => useShell.getState().toggleSidebar("left") });
  registerCommand({ id: "app:toggle-right-sidebar", name: "Sidebar: Toggle right sidebar", run: () => useShell.getState().toggleSidebar("right") });
  registerCommand({ id: "app:open-settings", name: "Open settings", hotkey: "Mod-,", run: () => show("settings") });
  registerCommand({
    id: "app:cycle-theme",
    name: "Settings: Cycle theme (system, light, dark)",
    run: () => useShell.getState().updateSettings({ theme: NEXT_THEME[useShell.getState().settings.theme] }),
  });
  for (const p of PALETTES) {
    registerCommand({
      id: `app:palette:${p.id}`,
      name: `Theme: Use ${p.name} colours`,
      run: () => useShell.getState().updateSettings({ palette: p.id }),
    });
  }
  registerCommand({
    id: "app:open-paste-note",
    name: "View: Open Paste a note",
    run: () => useShell.getState().dispatch({ type: "openTab", path: PASTE_NOTE_PATH, title: "Paste a note" }),
  });
  registerTabAndPaneCommands();
  registerBookmarkCommands();
  registerProjectCommands();
  registerFileTreeCommands();
  registerSearchCommands();
  registerEditorCommands();
  registerDailyNoteCommands();
  registerPanelCommands();
}

import { useEffect, useState } from "react";
import { registerBuiltinPanels } from "../panels/builtin.tsx";
import { useShell } from "../state/index.ts";
import type { ThemeSetting } from "../state/shell.ts";
import { anyDirty, installDropTarget, installSingleFileSource, openFileDialog } from "../singlefile/index.ts";
import { installFileTree } from "../filetree/index.ts";
import { listPanes } from "../layout/model.ts";
import { isSingleFilePath } from "../singlefile/files.ts";
import { PaneTree } from "./PaneTree.tsx";
import { SettingsDialog } from "./SettingsDialog.tsx";
import { Sidebar } from "./Sidebar.tsx";

registerBuiltinPanels();
installSingleFileSource();
installFileTree();

const NEXT_THEME: Record<ThemeSetting, ThemeSetting> = { system: "light", light: "dark", dark: "system" };

function useApplySettings() {
  const { theme, fontSize } = useShell((s) => s.settings);
  useEffect(() => {
    const root = document.documentElement;
    if (theme === "system") root.removeAttribute("data-theme");
    else root.setAttribute("data-theme", theme);
    root.style.setProperty("--font-size", `${fontSize}px`);
  }, [theme, fontSize]);
}

export function Shell() {
  useApplySettings();
  const [settingsOpen, setSettingsOpen] = useState(false);
  const theme = useShell((s) => s.settings.theme);
  const update = useShell((s) => s.updateSettings);
  const toggle = useShell((s) => s.toggleSidebar);

  // Single files do not survive a reload, so tabs restored for them would be empty.
  useEffect(() => {
    const { layout, dispatch } = useShell.getState();
    for (const pane of listPanes(layout.root))
      for (const tab of pane.tabs) if (isSingleFilePath(tab.path)) dispatch({ type: "closeTab", paneId: pane.id, tabId: tab.id });
  }, []);

  useEffect(() => {
    const stop = installDropTarget();
    const warn = (e: BeforeUnloadEvent) => {
      if (anyDirty()) e.preventDefault();
    };
    window.addEventListener("beforeunload", warn);
    return () => {
      stop();
      window.removeEventListener("beforeunload", warn);
    };
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase() === "b") {
        e.preventDefault();
        toggle("left");
      } else if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase() === "o") {
        e.preventDefault();
        void openFileDialog();
      } else if ((e.ctrlKey || e.metaKey) && e.key === ",") {
        e.preventDefault();
        setSettingsOpen(true);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [toggle]);

  return (
    <div className="shell">
      <header className="titlebar">
        <span className="app-name">Robsidian</span>
        <div className="titlebar-actions">
          <button type="button" className="btn" title="Open file… (Ctrl+O)" data-testid="open-file" onClick={() => void openFileDialog()}>
            Open file…
          </button>
          <button
            type="button"
            className="icon-btn"
            aria-label={`Theme: ${theme}. Switch theme`}
            title={`Theme: ${theme}`}
            data-testid="theme-toggle"
            onClick={() => update({ theme: NEXT_THEME[theme] })}
          >
            {theme === "dark" ? "☾" : theme === "light" ? "☀" : "◐"}
          </button>
          <button type="button" className="icon-btn" aria-label="Settings" title="Settings (Ctrl+,)" onClick={() => setSettingsOpen(true)}>
            ⚙
          </button>
        </div>
      </header>
      <div className="workspace">
        <Sidebar side="left" />
        <main className="main">
          <PaneTree />
        </main>
        <Sidebar side="right" />
      </div>
      {settingsOpen && <SettingsDialog onClose={() => setSettingsOpen(false)} />}
    </div>
  );
}

import { useEffect } from "react";
import { registerAppCommands, installHotkeys, runCommand, useOverlay, formatHotkey } from "../commands/index.ts";
import { registerBuiltinPanels } from "../panels/builtin.tsx";
import { useShell } from "../state/index.ts";
import { anyDirty, installDropTarget, installSingleFileSource } from "../singlefile/index.ts";
import { installFileTree } from "../filetree/index.ts";
import { installScratchVault, wantsScratchVault } from "../editor/yjs/scratchVault.ts";
import { listPanes } from "../layout/model.ts";
import { isSingleFilePath } from "../singlefile/files.ts";
import { PaneTree } from "./PaneTree.tsx";
import { SettingsDialog } from "./SettingsDialog.tsx";
import { Sidebar } from "./Sidebar.tsx";
import { CommandPalette } from "./CommandPalette.tsx";
import { QuickSwitcher } from "./QuickSwitcher.tsx";

registerBuiltinPanels();
installSingleFileSource();
registerAppCommands();
installFileTree();
// TEMPORARY until the vault picker (P1-01c): `?scratch-vault` binds notes to the core.
if (wantsScratchVault()) void installScratchVault();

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
  const overlay = useOverlay((s) => s.open);
  const closeOverlay = useOverlay((s) => s.close);
  const theme = useShell((s) => s.settings.theme);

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

  useEffect(() => installHotkeys(), []);

  return (
    <div className="shell">
      <header className="titlebar">
        <span className="app-name">Robsidian</span>
        <div className="titlebar-actions">
          <button type="button" className="btn" title={`Open file… (${formatHotkey("Mod-Shift-o")})`} data-testid="open-file" onClick={() => void runCommand("app:open-file")}>
            Open file…
          </button>
          <button
            type="button"
            className="icon-btn"
            aria-label={`Theme: ${theme}. Switch theme`}
            title={`Theme: ${theme}`}
            data-testid="theme-toggle"
            onClick={() => void runCommand("app:cycle-theme")}
          >
            {theme === "dark" ? "☾" : theme === "light" ? "☀" : "◐"}
          </button>
          <button type="button" className="icon-btn" aria-label="Settings" title={`Settings (${formatHotkey("Mod-,")})`} onClick={() => void runCommand("app:open-settings")}>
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
      {overlay === "settings" && <SettingsDialog onClose={closeOverlay} />}
      {overlay === "palette" && <CommandPalette />}
      {overlay === "switcher" && <QuickSwitcher />}
    </div>
  );
}

import { useEffect } from "react";
import { registerAppCommands, installHotkeys, runCommand, useOverlay, formatHotkey } from "../commands/index.ts";
import { registerBuiltinPanels } from "../panels/builtin.tsx";
import { useShell } from "../state/index.ts";
import { applyAppearance } from "../state/appearance.ts";
import { anyDirty, installDropTarget, installSingleFileSource } from "../singlefile/index.ts";
import { installFileTree } from "../filetree/index.ts";
import { listPanes } from "../layout/model.ts";
import { isSingleFilePath } from "../singlefile/files.ts";
import { ErrorReportNotice } from "../errors/ErrorReports.tsx";
import { PaneTree } from "./PaneTree.tsx";
import { SettingsDialog } from "./SettingsDialog.tsx";
import { Sidebar } from "./Sidebar.tsx";
import { CommandPalette } from "./CommandPalette.tsx";
import { QuickSwitcher } from "./QuickSwitcher.tsx";
import { TemplatePicker } from "./TemplatePicker.tsx";
import { useVaultSession } from "../vault/instance.ts";

registerBuiltinPanels();
installSingleFileSource();
registerAppCommands();
installFileTree();

function useApplySettings() {
  const settings = useShell((s) => s.settings);
  useEffect(() => applyAppearance(document.documentElement, settings), [settings]);
}

export function Shell() {
  useApplySettings();
  const overlay = useOverlay((s) => s.open);
  const closeOverlay = useOverlay((s) => s.close);
  const theme = useShell((s) => s.settings.theme);
  const vault = useVaultSession((s) => s.phase);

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
          {vault.phase === "open" ? (
            <button type="button" className="btn vault-switch" title="Switch vault" data-testid="switch-vault" onClick={() => void runCommand("vault:switch")}>
              {vault.info.name || "Vault"}
            </button>
          ) : (
            <span className="vault-switch" title="The sample vault is kept in memory: nothing is saved." data-testid="sample-vault">
              Sample vault
            </span>
          )}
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
      <ErrorReportNotice onView={() => void runCommand("app:open-settings")} />
      {overlay === "settings" && <SettingsDialog onClose={closeOverlay} />}
      {overlay === "palette" && <CommandPalette />}
      {overlay === "switcher" && <QuickSwitcher />}
      {overlay === "templates" && <TemplatePicker />}
    </div>
  );
}

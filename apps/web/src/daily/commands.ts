import { getActiveEditor } from "../commands/activeEditor.ts";
import { useOverlay } from "../commands/overlay.ts";
import { registerCommand } from "../commands/registry.ts";
import { getCore } from "../core/index.ts";
import { useShell } from "../state/index.ts";
import { vaultSession } from "../vault/instance.ts";
import { isViewPath } from "../views/paths.ts";
import { coreVaultFiles } from "./coreFiles.ts";
import { addDays, ensureDailyNote, noteName, renderTemplate } from "./notes.ts";

const vaultOpen = () => vaultSession.use.getState().phase.phase === "open";
const files = () => coreVaultFiles(getCore());

/** Open the daily note of today moved by `offset` days, making it from the template if needed. */
export async function openDailyNote(offset: number): Promise<string> {
  const path = await ensureDailyNote(files(), addDays(new Date(), offset));
  useShell.getState().dispatch({ type: "openTab", path, title: noteName(path) });
  return path;
}

/** The title `{{title}}` takes when a template goes into the open note. */
function activeTitle(): string {
  const { layout } = useShell.getState();
  const find = (n: typeof layout.root): string | undefined => {
    if (n.type === "pane") {
      if (n.id !== layout.focusedPaneId) return undefined;
      const tab = n.tabs.find((t) => t.id === n.activeTabId);
      return tab && !isViewPath(tab.path) ? noteName(tab.path) : undefined;
    }
    for (const c of n.children) {
      const t = find(c);
      if (t !== undefined) return t;
    }
    return undefined;
  };
  return find(layout.root) ?? "";
}

/** Put the template's text, variables filled in, at the cursor of the editor that last had focus. */
export async function insertTemplate(templatePath: string): Promise<void> {
  const view = getActiveEditor();
  if (!view) return;
  const text = await renderTemplate(files(), templatePath, activeTitle());
  view.dispatch(view.state.replaceSelection(text), { scrollIntoView: true, userEvent: "input.paste" });
  view.focus();
}

export function registerDailyNoteCommands(): void {
  const day = (id: string, name: string, offset: number) =>
    registerCommand({
      id,
      name,
      when: vaultOpen,
      run: () =>
        openDailyNote(offset).then(
          () => undefined,
          (e) => console.error("Cannot open the daily note", e),
        ),
    });
  day("daily:open-today", "Daily notes: Open today's daily note", 0);
  day("daily:open-yesterday", "Daily notes: Open yesterday's daily note", -1);
  day("daily:open-tomorrow", "Daily notes: Open tomorrow's daily note", 1);
  registerCommand({
    id: "templates:insert",
    name: "Templates: Insert template…",
    when: () => vaultOpen() && getActiveEditor() !== null,
    run: () => useOverlay.getState().show("templates"),
  });
}

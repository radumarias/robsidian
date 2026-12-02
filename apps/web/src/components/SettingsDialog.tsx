import { useEffect, useRef } from "react";
import { useVaultSession } from "../vault/instance.ts";
import { DailyNotesSettings } from "./DailyNotesSettings.tsx";
import { useShell } from "../state/index.ts";
import type { ThemeSetting } from "../state/shell.ts";

export function SettingsDialog({ onClose }: { onClose: () => void }) {
  const settings = useShell((s) => s.settings);
  const update = useShell((s) => s.updateSettings);
  const ref = useRef<HTMLDialogElement>(null);
  const vaultOpen = useVaultSession((s) => s.phase.phase === "open");

  useEffect(() => {
    const d = ref.current;
    if (d && !d.open) d.showModal();
  }, []);

  return (
    <dialog ref={ref} className="settings" aria-labelledby="settings-title" onClose={onClose} onCancel={onClose}>
      <h2 id="settings-title">Settings</h2>
      <label className="field">
        <span>Theme</span>
        <select value={settings.theme} onChange={(e) => update({ theme: e.target.value as ThemeSetting })}>
          <option value="system">Follow system</option>
          <option value="light">Light</option>
          <option value="dark">Dark</option>
        </select>
      </label>
      <label className="field">
        <span>Font size ({settings.fontSize}px)</span>
        <input type="range" min={11} max={24} value={settings.fontSize} onChange={(e) => update({ fontSize: Number(e.target.value) })} />
      </label>
      {vaultOpen && <DailyNotesSettings />}
      <div className="dialog-actions">
        <button type="button" onClick={() => ref.current?.close()}>
          Close
        </button>
      </div>
    </dialog>
  );
}

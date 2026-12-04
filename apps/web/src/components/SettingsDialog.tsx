import { useEffect, useRef } from "react";
import { useVaultSession } from "../vault/instance.ts";
import { ErrorReportsSection } from "../errors/ErrorReports.tsx";
import { DailyNotesSettings } from "./DailyNotesSettings.tsx";
import { useShell } from "../state/index.ts";
import { PALETTES } from "../state/palettes.ts";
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
      <fieldset className="palette-picker">
        <legend>Colours</legend>
        <div className="palette-options">
          {PALETTES.map((p) => (
            <label key={p.id} className="palette-option" data-palette-option={p.id}>
              <input type="radio" name="palette" value={p.id} checked={settings.palette === p.id} onChange={() => update({ palette: p.id })} />
              <span
                className="palette-swatch"
                aria-hidden="true"
                style={{ background: `linear-gradient(135deg, ${p.swatch.light.bg} 50%, ${p.swatch.dark.bg} 50%)` }}
              >
                <i style={{ background: p.swatch.light.accent }} />
                <i style={{ background: p.swatch.dark.accent }} />
              </span>
              <span className="palette-name">{p.name}</span>
            </label>
          ))}
        </div>
      </fieldset>
      <label className="field">
        <span>Font size ({settings.fontSize}px)</span>
        <input type="range" min={11} max={24} value={settings.fontSize} onChange={(e) => update({ fontSize: Number(e.target.value) })} />
      </label>
      {vaultOpen && <DailyNotesSettings />}
      <ErrorReportsSection />
      <div className="dialog-actions">
        <button type="button" onClick={() => ref.current?.close()}>
          Close
        </button>
      </div>
    </dialog>
  );
}

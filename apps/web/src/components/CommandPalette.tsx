import { useMemo, useState } from "react";
import { formatHotkey } from "../commands/hotkey.ts";
import { useOverlay } from "../commands/overlay.ts";
import { runCommand } from "../commands/registry.ts";
import { searchCommands, type CommandResult } from "../commands/search.ts";
import { errorReports } from "../errors/report.ts";
import { Highlight, Picker } from "./Picker.tsx";

/** Mod-p: every command that can run now, fuzzy-filtered, recent ones first. */
export function CommandPalette() {
  const close = useOverlay((s) => s.close);
  const [query, setQuery] = useState("");
  // The list is computed when the palette opens and as the query changes, so `when` is current.
  const items = useMemo(() => searchCommands(query), [query]);

  return (
    <Picker<CommandResult>
      label="Command palette"
      placeholder="Run a command…"
      testId="palette"
      query={query}
      onQuery={setQuery}
      items={items}
      itemKey={(r) => r.command.id}
      onClose={close}
      onChoose={(r) => {
        close();
        if (r) void runCommand(r.command.id).catch((e) => {
          errorReports.record(e);
          console.error(`Command ${r.command.id} failed`);
        });
      }}
      empty="No matching commands"
      render={(r) => (
        <>
          <span className="picker-name" data-command-id={r.command.id}>
            <Highlight text={r.command.name} positions={r.positions} />
          </span>
          {r.command.hotkey && <kbd className="picker-key">{formatHotkey(r.command.hotkey)}</kbd>}
        </>
      )}
      footer="↑↓ to move · Enter to run · Esc to close"
    />
  );
}

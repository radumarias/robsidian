import { useEffect, useMemo, useState } from "react";
import { useOverlay } from "../commands/overlay.ts";
import { fuzzyMatch } from "../commands/fuzzy.ts";
import { getCore } from "../core/index.ts";
import { coreVaultFiles } from "../daily/coreFiles.ts";
import { insertTemplate } from "../daily/commands.ts";
import { listTemplates, noteName } from "../daily/notes.ts";
import { Highlight, Picker } from "./Picker.tsx";

/** "Templates: Insert template": pick a note from the templates folder to put at the cursor. */
export function TemplatePicker() {
  const close = useOverlay((s) => s.close);
  const [query, setQuery] = useState("");
  const [paths, setPaths] = useState<string[] | null>(null);

  useEffect(() => {
    let live = true;
    listTemplates(coreVaultFiles(getCore()))
      .then((p) => live && setPaths(p))
      .catch((e) => {
        console.error("Cannot list templates", e);
        if (live) setPaths([]);
      });
    return () => {
      live = false;
    };
  }, []);

  const items = useMemo(() => {
    const out: { path: string; positions: number[] }[] = [];
    for (const path of paths ?? []) {
      const m = fuzzyMatch(query, noteName(path));
      if (m) out.push({ path, positions: m.positions });
    }
    return out;
  }, [paths, query]);

  return (
    <Picker<{ path: string; positions: number[] }>
      label="Insert template"
      placeholder="Pick a template…"
      testId="template-picker"
      query={query}
      onQuery={setQuery}
      items={items}
      itemKey={(i) => i.path}
      onClose={close}
      onChoose={(item) => {
        close();
        if (item) void insertTemplate(item.path).catch((e) => console.error("Cannot insert the template", e));
      }}
      empty={paths === null ? "Loading…" : "No templates. Set the templates folder in Settings."}
      render={(i) => (
        <>
          <span className="picker-name" data-path={i.path}>
            <Highlight text={noteName(i.path)} positions={i.positions} />
          </span>
          <span className="picker-path muted">{i.path}</span>
        </>
      )}
      footer="↑↓ to move · Enter to insert · Esc to close"
    />
  );
}

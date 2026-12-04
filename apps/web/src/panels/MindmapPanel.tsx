import { useEffect, useRef, useState } from "react";
import { renderDiagram, sanitizeSvg } from "../editor/livepreview/renderers/mermaid.ts";
import type { FileId, Heading } from "../core/protocol.gen.ts";
import { noteName } from "./indexModel.ts";
import { mindmapSource } from "./mindmapModel.ts";
import { useActiveNotePath, useIndexQuery } from "./useIndexQuery.ts";

/** How long the outline must stay unchanged before the mindmap is drawn again. */
const REDRAW_MS = 300;

/** `value`, after it has not changed for `ms`. */
function useSettled<T>(value: T, ms: number): T {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const t = setTimeout(() => setSettled(value), ms);
    return () => clearTimeout(t);
  }, [value, ms]);
  return settled;
}

/**
 * A mindmap of the active note, drawn with Pele from its outline. It reads the same query as the
 * outline panel, so it follows the same triggers (the index changing, another note becoming active),
 * and draws again once the outline has settled. Nothing leaves the device.
 */
export function MindmapPanel() {
  const state = useIndexQuery<Heading[]>(({ client, id }) => client.outline(id as FileId), { needsNote: true });
  const path = useActiveNotePath();
  const headings = state.status === "ready" || state.status === "loading" ? state.data : null;
  const source = path && headings ? mindmapSource(noteName(path), headings) : null;
  const settled = useSettled(source, REDRAW_MS);
  const host = useRef<HTMLDivElement>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let current = true;
    if (settled === null) {
      host.current?.replaceChildren();
      return;
    }
    renderDiagram(settled).then(
      (markup) => {
        if (!current || !host.current) return;
        host.current.replaceChildren(sanitizeSvg(markup));
        setError(null);
      },
      (e: unknown) => current && setError(e instanceof Error ? e.message : String(e)),
    );
    return () => {
      current = false;
    };
  }, [settled]);

  let message: string | null = null;
  if (state.status === "no-vault") message = "Open a vault to see this.";
  else if (state.status === "no-note") message = "Open a note to see its mindmap.";
  else if (state.status === "error") message = state.message;
  else if (headings === null) message = "Loading…";
  else if (headings.length === 0) message = "No headings to draw.";

  return (
    <div className="ix-panel" data-testid="panel-mindmap">
      {message && (
        <p className={state.status === "error" ? "ix-note ix-error" : "muted ix-note"} role={state.status === "error" ? "alert" : undefined}>
          {message}
        </p>
      )}
      {error && (
        <p role="alert" className="ix-note ix-error">
          {error}
        </p>
      )}
      <div ref={host} className="mindmap-host" data-testid="mindmap" />
    </div>
  );
}

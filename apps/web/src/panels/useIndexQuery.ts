import { useEffect, useRef, useState } from "react";
import type { CoreClient } from "../core/client.ts";
import { getCore } from "../core/index.ts";
import type { FileId } from "../core/protocol.gen.ts";
import { findPane } from "../layout/model.ts";
import { isSingleFilePath } from "../singlefile/files.ts";
import { useShell } from "../state/index.ts";
import { useVaultSession } from "../vault/index.ts";
import { isViewPath } from "../views/paths.ts";

/** The path of the note in the focused pane's active tab; `null` for a view, a single file or no tab. */
export function useActiveNotePath(): string | null {
  return useShell((s) => {
    const pane = findPane(s.layout.root, s.layout.focusedPaneId);
    const tab = pane?.tabs.find((t) => t.id === pane.activeTabId);
    return tab && !isViewPath(tab.path) && !isSingleFilePath(tab.path) ? tab.path : null;
  });
}

export interface QueryEnv {
  client: CoreClient;
  path: string | null;
  /** The active note's id; `null` when the panel does not ask about a note. */
  id: FileId | null;
}

export type QueryState<T> =
  | { status: "no-vault" }
  | { status: "no-note" }
  | { status: "loading"; data: T | null }
  | { status: "error"; message: string }
  | { status: "ready"; data: T };

export interface QueryOptions {
  /** The query is about the active note. */
  needsNote: boolean;
  /** Look the active note's id up when there is one, without needing one (`env.id` may be null). */
  withNote?: boolean;
  /** Part of the panel the person has not opened yet is not asked for. */
  enabled?: boolean;
}

/**
 * Runs an index query for a panel and runs it again when the core says the index changed
 * (`IndexUpdated`) or the active note changes. No polling: the only triggers are those two,
 * and the dependencies `deps` the panel names (a selected tag, say). A newer run supersedes an
 * older one, so a slow answer never overwrites a fresh one.
 */
export function useIndexQuery<T>(load: (env: QueryEnv) => Promise<T>, options: QueryOptions, deps: readonly unknown[] = []): QueryState<T> {
  const open = useVaultSession((s) => s.phase.phase === "open");
  const path = useActiveNotePath();
  const [tick, setTick] = useState(0);
  const [result, setResult] = useState<{ key: string; state: QueryState<T> } | null>(null);
  const loadRef = useRef(load);
  useEffect(() => {
    loadRef.current = load;
  });
  const enabled = open && (options.enabled ?? true) && (!options.needsNote || path !== null);
  const wantsId = options.needsNote || options.withNote === true;
  const key = `${wantsId ? path : ""}\u0000${JSON.stringify(deps)}`;

  useEffect(() => {
    if (!open) return;
    return getCore().onEvent((_sub, event) => {
      if (event.type === "indexUpdated" || event.type === "fileIdReplaced") setTick((t) => t + 1);
    });
  }, [open]);

  useEffect(() => {
    if (!enabled) return;
    let current = true;
    const client = getCore();
    void (async () => {
      try {
        let id: FileId | null = null;
        if (wantsId && path !== null) id = (await client.request<"idForPath">({ type: "idForPath", path })).value;
        const data = await loadRef.current({ client, path, id });
        if (current) setResult({ key, state: { status: "ready", data } });
      } catch (e) {
        if (current) setResult({ key, state: { status: "error", message: e instanceof Error ? e.message : String(e) } });
      }
    })();
    return () => {
      current = false;
    };
    // `key` carries the path and `deps`; `tick` is the index changing.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [enabled, key, tick]);

  if (!open) return { status: "no-vault" };
  if (options.needsNote && path === null) return { status: "no-note" };
  if (!enabled) return { status: "loading", data: null };
  if (result?.key === key) return result.state;
  return { status: "loading", data: null };
}

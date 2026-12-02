// The search panel's state: the query, the results and the selected row. It asks the core
// (`CoreClient.search`), debounces typing, drops answers to superseded queries, and runs the
// current query again when the core says the index changed.
import { create } from "zustand";
import type { CoreClient } from "../core/client.ts";
import type { SearchHit } from "../core/protocol.gen.ts";
import { debounce, groupByFile, hasTerms, moveSelection, type ResultGroup } from "./model.ts";

export type SearchStatus = "idle" | "loading" | "done" | "error";

export interface SearchState {
  query: string;
  status: SearchStatus;
  hits: SearchHit[];
  groups: ResultGroup[];
  error: string | null;
  /** The query the hits answer (empty before the first answer). */
  answered: string;
  /** Index into `groups`, -1 for none. */
  selected: number;
  /** A command asked for the input to take focus; the panel clears it when it has. */
  focusPending: boolean;
}

export const SEARCH_LIMIT = 100;
export const SEARCH_DEBOUNCE_MS = 200;

type Client = Pick<CoreClient, "search" | "onEvent">;

const initial = (): SearchState => ({ query: "", status: "idle", hits: [], groups: [], error: null, answered: "", selected: -1, focusPending: false });

const messageOf = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function createSearchStore(client: () => Client, debounceMs = SEARCH_DEBOUNCE_MS) {
  const use = create<SearchState>()(() => initial());
  const set = use.setState;
  let seq = 0;
  let abort: AbortController | null = null;

  const runNow = async (): Promise<void> => {
    const { query } = use.getState();
    abort?.abort();
    abort = null;
    const mine = ++seq;
    if (!hasTerms(query)) {
      set({ status: "idle", hits: [], groups: [], error: null, answered: query, selected: -1 });
      return;
    }
    set({ status: "loading", error: null });
    const ctl = new AbortController();
    abort = ctl;
    try {
      const hits = await client().search(query, SEARCH_LIMIT, { signal: ctl.signal });
      if (mine !== seq) return;
      const groups = groupByFile(hits);
      // Keep the selection on the same note when results are refreshed in place.
      const prev = use.getState();
      const kept = prev.selected >= 0 ? groups.findIndex((g) => g.path === prev.groups[prev.selected]?.path) : -1;
      set({ status: "done", hits, groups, selected: kept, error: null, answered: query });
    } catch (e) {
      if (mine !== seq) return;
      set({ status: "error", error: messageOf(e), hits: [], groups: [], selected: -1, answered: query });
    }
  };

  const debounced = debounce(() => void runNow(), debounceMs);
  const refreshSoon = debounce(() => void runNow(), 100);
  let stopEvents: (() => void) | null = null;

  return {
    use,
    /** Typing: the query changes now, the search runs once typing pauses. */
    setQuery(query: string): void {
      set({ query });
      if (!hasTerms(query)) {
        debounced.cancel();
        void runNow();
      } else debounced.call();
    },
    /** A command or Enter: search now. */
    search(query: string): void {
      debounced.cancel();
      set({ query });
      void runNow();
    },
    /** Run the current query again (the index changed, or the panel came back). */
    refresh(): void {
      if (hasTerms(use.getState().query)) refreshSoon.call();
    },
    /** Re-run on `IndexUpdated` (and `Lagged`, which means events were lost). Returns the unsubscribe. */
    attach(): () => void {
      stopEvents?.();
      stopEvents = client().onEvent((_sub, event) => {
        if (event.type === "indexUpdated" || event.type === "lagged") this.refresh();
      });
      const stop = stopEvents;
      return () => {
        stop();
        if (stopEvents === stop) stopEvents = null;
      };
    },
    move(by: number): void {
      const { selected, groups } = use.getState();
      set({ selected: moveSelection(selected, by, groups.length) });
    },
    select(index: number): void {
      set({ selected: index });
    },
    requestFocus(): void {
      set({ focusPending: true });
    },
    focusDone(): void {
      if (use.getState().focusPending) set({ focusPending: false });
    },
    /** Forget everything: another vault is open. */
    reset(): void {
      debounced.cancel();
      refreshSoon.cancel();
      abort?.abort();
      seq++;
      set(initial());
    },
  };
}

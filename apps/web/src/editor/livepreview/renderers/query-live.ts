import type { QueryError, QueryRequest, SearchHit } from "../../../core/protocol.gen.ts";
import type { LinkHost } from "../../links/host.ts";

/** The most notes a block lists. The core's own cap is 500. */
export const QUERY_BLOCK_LIMIT = 200;
/** How long the vault must be quiet before a block asks again. */
export const QUERY_BLOCK_DEBOUNCE_MS = 250;

/** What a `query` block shows. */
export type QueryView =
  | { kind: "hits"; hits: readonly Pick<SearchHit, "id" | "path" | "title">[]; truncated: boolean }
  | { kind: "invalid"; errors: readonly Pick<QueryError, "message" | "span">[] }
  | { kind: "error"; message: string };

/** The request a block makes: the block's text is the query, in path order (as Obsidian lists by name). */
export function blockRequest(source: string): QueryRequest {
  return { query: source.trim(), matchCase: false, order: "path", limit: QUERY_BLOCK_LIMIT };
}

/** Equal views draw the same DOM, so a re-run that finds nothing new redraws nothing. */
export function viewKey(view: QueryView): string {
  switch (view.kind) {
    case "hits":
      return `hits|${view.truncated}|${view.hits.map((h) => `${h.path}\u0000${h.title}`).join("\u0001")}`;
    case "invalid":
      return `invalid|${view.errors.map((e) => `${e.span.start}:${e.message}`).join("\u0001")}`;
    case "error":
      return `error|${view.message}`;
  }
}

/**
 * One `query` block's connection to the core: runs the query now, and again when the vault
 * changes (a note created, edited, renamed or deleted; the host's `subscribe`), once the vault
 * has been quiet for `debounceMs`. A newer run supersedes an older one, so a slow answer never
 * overwrites a fresh one, and `render` is called only when the view differs from the last.
 */
export class LiveQuery {
  private stop: (() => void) | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private abort: AbortController | null = null;
  private seq = 0;
  private last: string | null = null;
  private dead = false;

  constructor(
    private readonly host: Pick<LinkHost, "query" | "subscribe">,
    private readonly source: string,
    private readonly render: (view: QueryView) => void,
    private readonly debounceMs: number = QUERY_BLOCK_DEBOUNCE_MS,
  ) {}

  /** Run now and follow the vault. */
  start(): void {
    this.stop = this.host.subscribe(() => this.schedule());
    void this.run();
  }

  /** Ask again once the vault is quiet. */
  schedule(): void {
    if (this.dead) return;
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.run();
    }, this.debounceMs);
  }

  dispose(): void {
    this.dead = true;
    this.stop?.();
    this.stop = null;
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
    this.abort?.abort();
  }

  private async run(): Promise<void> {
    const mine = ++this.seq;
    this.abort?.abort();
    const abort = (this.abort = new AbortController());
    let view: QueryView;
    try {
      const reply = await this.host.query(blockRequest(this.source), abort.signal);
      view = reply.type === "hits" ? { kind: "hits", hits: reply.hits, truncated: reply.truncated } : { kind: "invalid", errors: reply.errors };
    } catch (e) {
      view = { kind: "error", message: e instanceof Error ? e.message : String(e) };
    }
    if (this.dead || mine !== this.seq) return;
    const key = viewKey(view);
    if (key === this.last) return;
    this.last = key;
    this.render(view);
  }
}

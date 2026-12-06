/** Typed client for the core's worker protocol (docs/design/worker-protocol.md). */
import {
  PROTOCOL_VERSION,
  REQUESTS,
  type ClientMessage,
  type AliasRef,
  type CoreError,
  type DocEvent,
  type Epoch,
  type Event as CoreEvent,
  type FileId,
  type FileRef,
  type GraphOptions,
  type Heading,
  type KanbanBoard,
  type EditRequest,
  type KanbanOp,
  type NoteProperties,
  type PropertyOp,
  type LinkRef,
  type LinkSuggestion,
  type LinkTarget,
  type Mention,
  type ProposalId,
  type ProposedEdit,
  type QueryReply,
  type QueryRequest,
  type ReplyFor,
  type Request,
  type RequestId,
  type ResolvedTarget,
  type Role,
  type SearchHit,
  type ServerMessage,
  type SessionId,
  type SubscriptionId,
  type TagCount,
  type TaskRef,
  type TaskRow,
  type VaultGraph,
  type VaultPath,
} from "./protocol.gen.ts";

/** The part of a `Worker` the client uses, so a test can pass a mock. */
export interface WorkerLike {
  postMessage(message: ClientMessage): void;
  addEventListener(type: "message", listener: (event: MessageEvent<unknown>) => void): void;
  addEventListener(type: "error", listener: (event: ErrorEvent) => void): void;
  terminate(): void;
}

export type CoreStatus =
  | { state: "starting" }
  | { state: "ready"; coreVersion: string; protocolVersion: number; epoch: Epoch; role: Role }
  | { state: "reloadRequired"; protocolVersion: number }
  | { state: "failed"; message: string };

/** A request that ended in `outcome.status = "err"`, or that could not be answered at all. */
export class CoreRequestError extends Error {
  readonly error: CoreError;
  constructor(error: CoreError) {
    super(`${error.kind}/${error.code}: ${error.message}`);
    this.name = "CoreRequestError";
    this.error = error;
  }
  get kind(): CoreError["kind"] {
    return this.error.kind;
  }
  get code(): CoreError["code"] {
    return this.error.code;
  }
  get retryable(): boolean {
    return this.error.retryable;
  }
}

const KINDS: ReadonlySet<string> = new Set([
  "notFound", "alreadyExists", "invalid", "conflict", "unsupported", "denied", "closed",
  "busy", "interrupted", "cancelled", "storage", "corrupt", "internal",
]);

/** An error made by the client itself (no worker, a crash). Always `internal`/`other`. */
export function internalError(message: string, detail: string | null = null): CoreError {
  return { kind: "internal", code: "other", message, retryable: false, fileId: null, path: null, detail } as CoreError;
}

/** A client treats an error kind it does not know as `internal` (worker-protocol.md). */
export function normalizeError(error: CoreError): CoreError {
  return KINDS.has((error as { kind: string }).kind) ? error : { ...error, kind: "internal" } as CoreError;
}

type RequestOf<T extends Request["type"]> = Extract<Request, { type: T }>;

interface Pending {
  type: Request["type"];
  resolve: (reply: never) => void;
  reject: (error: CoreRequestError) => void;
}

export interface RequestOptions {
  /** Aborting sends `cancel`. The request's own reply still settles the promise. */
  signal?: AbortSignal;
}

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null;

export class CoreClient {
  private readonly worker: WorkerLike;
  private readonly pending = new Map<RequestId, Pending>();
  private readonly statusListeners = new Set<() => void>();
  private readonly eventListeners = new Set<(sub: SubscriptionId, event: CoreEvent) => void>();
  private readonly docListeners = new Set<(session: SessionId, event: DocEvent) => void>();
  private readonly epochListeners = new Set<(epoch: Epoch) => void>();
  private waiting: Array<() => void> = [];
  private nextId = 1;
  private current: CoreStatus = { state: "starting" };

  constructor(worker: WorkerLike) {
    this.worker = worker;
    worker.addEventListener("message", (e) => this.onMessage(e.data));
    worker.addEventListener("error", (e) => this.fail(e.message || "the core worker failed to load"));
    this.hello();
  }

  /** The handshake state. Stable between changes, so it works with `useSyncExternalStore`. */
  get status(): CoreStatus {
    return this.current;
  }

  /** Calls `listener` whenever `status` changes. Returns the unsubscribe function. */
  subscribeStatus = (listener: () => void): (() => void) => {
    this.statusListeners.add(listener);
    return () => void this.statusListeners.delete(listener);
  };

  /** Vault events of every subscription. Messages for unknown subscriptions are still passed on. */
  onEvent(listener: (sub: SubscriptionId, event: CoreEvent) => void): () => void {
    this.eventListeners.add(listener);
    return () => void this.eventListeners.delete(listener);
  }

  /** Document events of every session. */
  onDoc(listener: (session: SessionId, event: DocEvent) => void): () => void {
    this.docListeners.add(listener);
    return () => void this.docListeners.delete(listener);
  }

  /** A new core instance took over. The client has already said `hello` again. */
  onEpoch(listener: (epoch: Epoch) => void): () => void {
    this.epochListeners.add(listener);
    return () => void this.epochListeners.delete(listener);
  }

  /** Resolves when the core has answered `hello`, rejects when it never will. */
  whenReady(): Promise<void> {
    const s = this.current;
    if (s.state === "ready") return Promise.resolve();
    if (s.state !== "starting") return Promise.reject(new CoreRequestError(this.statusError(s)));
    return new Promise((resolve, reject) => {
      this.waiting.push(() => {
        const now = this.current;
        if (now.state === "ready") resolve();
        else reject(new CoreRequestError(this.statusError(now)));
      });
    });
  }

  /**
   * Sends one request and resolves with the reply the request type names (`ReplyFor<T>`).
   * Requests wait for `ready` first. An error outcome rejects with a `CoreRequestError`.
   */
  async request<T extends Request["type"]>(request: RequestOf<T>, options: RequestOptions = {}): Promise<ReplyFor<T>> {
    await this.whenReady();
    const { signal } = options;
    if (signal?.aborted) throw new CoreRequestError({ ...internalError("cancelled before it was sent"), kind: "cancelled", code: "cancelled" } as CoreError);
    const id = this.freeId();
    return new Promise<ReplyFor<T>>((resolve, reject) => {
      this.pending.set(id, { type: request.type, resolve: resolve as (reply: never) => void, reject });
      this.worker.postMessage({ type: "request", id, request });
      signal?.addEventListener(
        "abort",
        () => {
          if (this.pending.has(id)) this.worker.postMessage({ type: "cancel", id });
        },
        { once: true },
      );
    });
  }

  // Index queries (docs/design/index.md, "Queries"). Each waits for the vault's first index
  // build and returns the reply's value. Positions are UTF-16 code units, as the editor counts.

  /** Links, embeds and property links in other notes that resolve to `id`. */
  async backlinks(id: FileId, options?: RequestOptions): Promise<LinkRef[]> {
    return (await this.request<"backlinks">({ type: "backlinks", id }, options)).value;
  }

  /** Every link of a note, resolved or not, in document order (property links last). */
  async outgoingLinks(id: FileId, options?: RequestOptions): Promise<LinkRef[]> {
    return (await this.request<"outgoingLinks">({ type: "outgoingLinks", id }, options)).value;
  }

  /** Links that resolve to no file: of one note, or of the whole vault when `id` is null. */
  async unresolvedLinks(id: FileId | null = null, options?: RequestOptions): Promise<LinkRef[]> {
    return (await this.request<"unresolvedLinks">({ type: "unresolvedLinks", id }, options)).value;
  }

  /** Where other notes write this note's name or an alias as plain text, outside links. */
  async unlinkedMentions(id: FileId, options?: RequestOptions): Promise<Mention[]> {
    return (await this.request<"unlinkedMentions">({ type: "unlinkedMentions", id }, options)).value;
  }

  /** Every tag with its count; a nested tag counts under its parents. */
  async tags(options?: RequestOptions): Promise<TagCount[]> {
    return (await this.request<"tags">({ type: "tags" }, options)).value;
  }

  /** The notes that use `tag` (with or without `#`) or a tag nested under it. */
  async filesWithTag(tag: string, options?: RequestOptions): Promise<FileRef[]> {
    return (await this.request<"filesWithTag">({ type: "filesWithTag", tag }, options)).value;
  }

  /** The aliases of one note, or of every note when `id` is null. */
  async aliases(id: FileId | null = null, options?: RequestOptions): Promise<AliasRef[]> {
    return (await this.request<"aliases">({ type: "aliases", id }, options)).value;
  }

  /** A note's headings in document order. */
  async outline(id: FileId, options?: RequestOptions): Promise<Heading[]> {
    return (await this.request<"outline">({ type: "outline", id }, options)).value;
  }

  /** The tasks of one note, or of every note when `id` is null. */
  async tasks(id: FileId | null = null, options?: RequestOptions): Promise<TaskRef[]> {
    return (await this.request<"tasks">({ type: "tasks", id }, options)).value;
  }

  /** Full-text search: words that must all match as the start of a word, and "quoted phrases". */
  /** Every task of the vault with its parsed fields (row P5-03b). */
  async taskRows(options?: RequestOptions): Promise<TaskRow[]> {
    return (await this.request<"taskRows">({ type: "taskRows" }, options)).value;
  }

  /**
   * Sets one task line's status character as a normal edit of the note. Rejects with
   * `conflict`/`taskChanged` when the line is no longer that task.
   */
  async taskSetStatus(id: FileId, line: number, text: string, status: string, options?: RequestOptions): Promise<TaskRow[]> {
    return (await this.request<"taskSetStatus">({ type: "taskSetStatus", id, line, text, status }, options)).value;
  }

  async search(query: string, limit = 50, options?: RequestOptions): Promise<SearchHit[]> {
    return (await this.request<"search">({ type: "search", query, limit }, options)).value;
  }

  /** A query of the search language: Obsidian's operators, regexes, OR, - and groups (row P5-01c). The hits, or the errors of a bad query. */
  async query(query: QueryRequest, options?: RequestOptions): Promise<QueryReply> {
    return (await this.request<"query">({ type: "query", request: query }, options)).value;
  }

  /** The vault as a graph: files and the links between them, shaped by `options` (row P5-06). */
  async graph(options: GraphOptions, request?: RequestOptions): Promise<VaultGraph> {
    return (await this.request<"graph">({ type: "graph", options }, request)).value;
  }

  /** A note read as a Kanban board (row P5-04b); `null` when it has no `kanban-plugin` frontmatter. */
  async kanbanBoard(id: FileId, request?: RequestOptions): Promise<KanbanBoard | null> {
    return (await this.request<"kanbanBoard">({ type: "kanbanBoard", id }, request)).value;
  }

  /**
   * One edit of a note's board. The core makes it on the note's Yjs document, like any local
   * edit, and answers with the board after it. `rev` is the board's `rev` the edit was made against;
   * a changed note rejects with `conflict`/`boardChanged`.
   */
  async kanbanEdit(id: FileId, rev: string, op: KanbanOp, request?: RequestOptions): Promise<KanbanBoard> {
    const board = (await this.request<"kanbanEdit">({ type: "kanbanEdit", id, rev, op }, request)).value;
    if (board === null) throw new CoreRequestError(internalError("kanbanEdit answered with no board"));
    return board;
  }

  /** A note's properties with their types (row P5-05). */
  async properties(id: FileId, request?: RequestOptions): Promise<NoteProperties> {
    return (await this.request<"properties">({ type: "properties", id }, request)).value;
  }

  /**
   * One edit of a note's properties. The core rewrites only the frontmatter lines it needs, on the
   * note's Yjs document like any local edit, and answers with the properties after it. A bad edit
   * rejects with `invalid`/`badPropertyEdit`.
   */
  async propertyEdit(id: FileId, op: PropertyOp, request?: RequestOptions): Promise<NoteProperties> {
    return (await this.request<"propertyEdit">({ type: "propertyEdit", id, op }, request)).value;
  }

  // Review of agent edits (row P3-09, docs/design/agent-tools.md).

  /**
   * Proposes an edit of a note, with the checks of the agent's tool. The agent loop proposes in
   * the core directly; this is for the app's own tools and tests. The note is unchanged until
   * `acceptEdit`.
   */
  async proposeEdit(id: FileId, edit: EditRequest, request?: RequestOptions): Promise<ProposedEdit> {
    return (await this.request<"proposeEdit">({ type: "proposeEdit", id, request: edit }, request)).value;
  }

  /**
   * Proposes a new note (row P3-06b). Nothing is created until `acceptEdit`; the reply has `change`
   * `create` and no hunks.
   */
  async proposeCreate(path: VaultPath, text: string, summary: string | null = null, request?: RequestOptions): Promise<ProposedEdit> {
    return (await this.request<"proposeCreate">({ type: "proposeCreate", path, text, summary }, request)).value;
  }

  /** Proposes moving a note (row P3-06b). The note stays until `acceptEdit`; `change` is `move`. */
  async proposeMove(id: FileId, to: VaultPath, summary: string | null = null, request?: RequestOptions): Promise<ProposedEdit> {
    return (await this.request<"proposeMove">({ type: "proposeMove", id, to, summary }, request)).value;
  }

  /** One proposal, with its stale hunks worked out against the note as it is. */
  async proposal(id: ProposalId, request?: RequestOptions): Promise<ProposedEdit> {
    return (await this.request<"proposal">({ type: "proposal", id }, request)).value;
  }

  /** The proposals of one note, or of the whole vault when `file` is `null`, oldest first. */
  async proposals(file: FileId | null, request?: RequestOptions): Promise<ProposedEdit[]> {
    return (await this.request<"proposals">({ type: "proposals", file }, request)).value;
  }

  /**
   * Accepts the hunks of a proposal in `hunks`, or every open one when `hunks` is `null`. All or
   * nothing: a note that changed where a chosen hunk applies rejects with `conflict`/`proposalStale`
   * and the stale hunks' indexes in `detail`.
   */
  async acceptEdit(id: ProposalId, hunks: number[] | null, request?: RequestOptions): Promise<ProposedEdit> {
    return (await this.request<"acceptEdit">({ type: "acceptEdit", id, hunks }, request)).value;
  }

  /** Rejects every open hunk of a proposal and closes it. The note is not touched. */
  async rejectEdit(id: ProposalId, request?: RequestOptions): Promise<ProposedEdit> {
    return (await this.request<"rejectEdit">({ type: "rejectEdit", id }, request)).value;
  }

  // The editor's link queries (docs/design/live-preview.md, "Wikilinks and embeds").

  /** Where link targets written in note `from` point, and the part of the note a heading or block link names. */
  async resolveLinks(from: FileId, targets: LinkTarget[], options?: RequestOptions): Promise<ResolvedTarget[]> {
    return (await this.request<"resolveLinks">({ type: "resolveLinks", from, targets }, options)).value;
  }

  /** What to offer after `[[`, for the text typed since the brackets, best first. */
  async suggestLinks(from: FileId, query: string, limit = 50, options?: RequestOptions): Promise<LinkSuggestion[]> {
    return (await this.request<"suggestLinks">({ type: "suggestLinks", from, query, limit }, options)).value;
  }

  /** Number of requests that have no reply yet. */
  get pendingCount(): number {
    return this.pending.size;
  }

  /** Stops the worker and fails every pending request. */
  close(): void {
    this.worker.terminate();
    this.fail("the core was closed");
  }

  private hello(): void {
    this.worker.postMessage({ type: "hello", protocolVersion: PROTOCOL_VERSION });
  }

  private freeId(): RequestId {
    for (;;) {
      const id = this.nextId;
      this.nextId = this.nextId >= 0xffff_ffff ? 1 : this.nextId + 1;
      if (!this.pending.has(id)) return id;
    }
  }

  private setStatus(status: CoreStatus): void {
    this.current = status;
    const waiting = this.waiting;
    if (status.state !== "starting") this.waiting = [];
    for (const wake of status.state !== "starting" ? waiting : []) wake();
    for (const l of [...this.statusListeners]) l();
  }

  private statusError(s: CoreStatus): CoreError {
    if (s.state === "reloadRequired") return { ...internalError("the app and the core speak different protocol versions; reload the page"), kind: "unsupported" } as CoreError;
    return internalError(s.state === "failed" ? s.message : "the core is not ready");
  }

  private fail(message: string): void {
    this.setStatus({ state: "failed", message });
    for (const [id, p] of [...this.pending]) {
      this.pending.delete(id);
      p.reject(new CoreRequestError({ ...internalError(message), kind: "interrupted", code: "other", retryable: true } as CoreError));
    }
  }

  private onMessage(data: unknown): void {
    if (!isObject(data) || typeof data["type"] !== "string") return;
    const message = data as unknown as ServerMessage;
    switch (message.type) {
      case "ready":
        this.setStatus({
          state: "ready",
          coreVersion: message.coreVersion,
          protocolVersion: message.protocolVersion,
          epoch: message.epoch,
          role: message.role,
        });
        break;
      case "epoch":
        this.hello();
        for (const l of [...this.epochListeners]) l(message.epoch);
        break;
      case "reloadRequired":
        this.setStatus({ state: "reloadRequired", protocolVersion: message.protocolVersion });
        break;
      case "reply":
        this.onReply(message);
        break;
      case "event":
        for (const l of [...this.eventListeners]) l(message.sub, message.event);
        break;
      case "doc":
        for (const l of [...this.docListeners]) l(message.session, message.event);
        break;
      case "fatal":
        this.fail("the core crashed");
        break;
      default:
        // An unknown ServerMessage type is ignored (worker-protocol.md, "Envelope").
        break;
    }
  }

  private onReply(message: Extract<ServerMessage, { type: "reply" }>): void {
    const p = this.pending.get(message.id);
    if (!p) return;
    this.pending.delete(message.id);
    const { outcome } = message;
    if (outcome.status === "err") {
      p.reject(new CoreRequestError(normalizeError(outcome.error)));
      return;
    }
    const expected = REQUESTS[p.type].reply;
    if (outcome.value.type !== expected) {
      p.reject(new CoreRequestError(internalError(`expected a ${expected} reply to ${p.type}, got ${outcome.value.type}`)));
      return;
    }
    p.resolve(outcome.value as never);
  }
}

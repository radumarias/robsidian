/** Typed client for the core's worker protocol (docs/design/worker-protocol.md). */
import {
  PROTOCOL_VERSION,
  REQUESTS,
  type ClientMessage,
  type CoreError,
  type DocEvent,
  type Epoch,
  type Event as CoreEvent,
  type FileEntry,
  type ReplyFor,
  type Request,
  type RequestId,
  type Role,
  type ServerMessage,
  type SessionId,
  type SubscriptionId,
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
  private readonly devPending = new Map<number, { resolve: (value: unknown) => void; reject: (error: Error) => void }>();
  private nextDevId = 1;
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

  /**
   * TEMPORARY, for development and the end-to-end tests (`DevRequest` in `host.ts`): opens an
   * in-memory vault in the worker with `notes` (`[path, text]` pairs) and resolves with their
   * entries. Goes once `openVault` with the `memory` spec and `createNote` are wired (P1-01c).
   */
  async openScratchVault(notes: [string, string][]): Promise<FileEntry[]> {
    await this.whenReady();
    const id = this.nextDevId++;
    return new Promise<FileEntry[]>((resolve, reject) => {
      this.devPending.set(id, { resolve: resolve as (value: unknown) => void, reject });
      this.worker.postMessage({ type: "dev", id, op: "openScratchVault", notes } as unknown as ClientMessage);
    });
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
      case "devReply" as ServerMessage["type"]: {
        const reply = data as unknown as { id: number; ok: boolean; value: unknown };
        const pending = this.devPending.get(reply.id);
        this.devPending.delete(reply.id);
        if (reply.ok) pending?.resolve(reply.value);
        else pending?.reject(new Error(String(reply.value)));
        break;
      }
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

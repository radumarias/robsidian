import { describe, expect, it, vi } from "vitest";
import { CoreClient, CoreRequestError, normalizeError, type WorkerLike } from "./client.ts";
import { PROTOCOL_VERSION, type ClientMessage, type CoreError, type FileId, type NoteMetadata, type ServerMessage } from "./protocol.gen.ts";

class MockWorker implements WorkerLike {
  sent: ClientMessage[] = [];
  terminated = false;
  private message: Array<(e: MessageEvent<unknown>) => void> = [];
  private error: Array<(e: ErrorEvent) => void> = [];
  postMessage(m: ClientMessage) {
    this.sent.push(m);
  }
  addEventListener(type: "message" | "error", listener: never) {
    (type === "message" ? this.message : this.error).push(listener);
  }
  terminate() {
    this.terminated = true;
  }
  /** What the core posts to the page. */
  emit(m: ServerMessage | { type: string }) {
    for (const l of this.message) l({ data: m } as MessageEvent<unknown>);
  }
  crash(message: string) {
    for (const l of this.error) l({ message } as ErrorEvent);
  }
}

const ready: ServerMessage = { type: "ready", protocolVersion: PROTOCOL_VERSION, coreVersion: "9.9.9", epoch: "0123456789abcdef", role: "leader" };
const tick = () => new Promise((r) => setTimeout(r, 0));
const meta = { frontmatter: null, title: null, aliases: [], frontmatterTags: [], tags: [], links: [], embeds: [], propertyLinks: [], headings: [], blockIds: [], callouts: [], tasks: [] } as NoteMetadata;
const parse = { type: "parseMarkdown", text: "# Hi" } as const;

function started() {
  const worker = new MockWorker();
  const client = new CoreClient(worker);
  worker.emit(ready);
  return { worker, client };
}

describe("CoreClient", () => {
  it("says hello first and exposes the ready state", () => {
    const worker = new MockWorker();
    const client = new CoreClient(worker);
    expect(worker.sent).toEqual([{ type: "hello", protocolVersion: PROTOCOL_VERSION }]);
    expect(client.status).toEqual({ state: "starting" });
    const seen = vi.fn();
    client.subscribeStatus(seen);
    worker.emit(ready);
    expect(seen).toHaveBeenCalledTimes(1);
    expect(client.status).toEqual({ state: "ready", coreVersion: "9.9.9", protocolVersion: 1, epoch: "0123456789abcdef", role: "leader" });
  });

  it("holds requests until ready, then sends them with fresh ids", async () => {
    const worker = new MockWorker();
    const client = new CoreClient(worker);
    const a = client.request<"parseMarkdown">(parse);
    await tick();
    expect(worker.sent).toHaveLength(1); // only the hello
    worker.emit(ready);
    await tick();
    const b = client.request<"parseMarkdown">(parse);
    await tick();
    const ids = worker.sent.filter((m) => m.type === "request").map((m) => (m as { id: number }).id);
    expect(ids).toEqual([1, 2]);
    worker.emit({ type: "reply", id: 2, outcome: { status: "ok", value: { type: "noteMetadata", value: meta } } });
    worker.emit({ type: "reply", id: 1, outcome: { status: "ok", value: { type: "noteMetadata", value: meta } } });
    await expect(Promise.all([a, b])).resolves.toHaveLength(2); // replies may overtake each other
    expect(client.pendingCount).toBe(0);
  });

  it("resolves with the reply the request type names", async () => {
    const { worker, client } = started();
    const p = client.request<"parseMarkdown">(parse);
    await tick();
    worker.emit({ type: "reply", id: 1, outcome: { status: "ok", value: { type: "noteMetadata", value: meta } } });
    const reply = await p;
    expect(reply.type).toBe("noteMetadata");
    expect(reply.value).toBe(meta);
  });

  it("sends the index queries and returns the reply's value", async () => {
    const { worker, client } = started();
    const id = "0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44" as FileId;
    const ask = async <T>(call: Promise<T>, request: object, reply: { type: string; value: unknown }): Promise<T> => {
      await tick();
      const sent = worker.sent.filter((m) => m.type === "request").at(-1) as { id: number; request: object };
      expect(sent.request).toEqual(request);
      worker.emit({ type: "reply", id: sent.id, outcome: { status: "ok", value: reply } } as ServerMessage);
      return call;
    };
    const tag = { name: "a/b", count: 2, notes: 1 };
    await expect(ask(client.tags(), { type: "tags" }, { type: "tagCounts", value: [tag] })).resolves.toEqual([tag]);
    await expect(ask(client.backlinks(id), { type: "backlinks", id }, { type: "linkRefs", value: [] })).resolves.toEqual([]);
    await expect(ask(client.outgoingLinks(id), { type: "outgoingLinks", id }, { type: "linkRefs", value: [] })).resolves.toEqual([]);
    await expect(ask(client.unresolvedLinks(), { type: "unresolvedLinks", id: null }, { type: "linkRefs", value: [] })).resolves.toEqual([]);
    await expect(ask(client.unlinkedMentions(id), { type: "unlinkedMentions", id }, { type: "mentions", value: [] })).resolves.toEqual([]);
    await expect(ask(client.filesWithTag("#a"), { type: "filesWithTag", tag: "#a" }, { type: "fileRefs", value: [] })).resolves.toEqual([]);
    await expect(ask(client.aliases(id), { type: "aliases", id }, { type: "aliasRefs", value: [] })).resolves.toEqual([]);
    await expect(ask(client.outline(id), { type: "outline", id }, { type: "headings", value: [] })).resolves.toEqual([]);
    await expect(ask(client.tasks(), { type: "tasks", id: null }, { type: "taskRefs", value: [] })).resolves.toEqual([]);
    await expect(ask(client.search("grace"), { type: "search", query: "grace", limit: 50 }, { type: "searchHits", value: [] })).resolves.toEqual([]);
    const query = { query: "tag:#a -line:x", matchCase: false, order: "path" as const, limit: 20 };
    const hits = { type: "hits" as const, hits: [], truncated: false };
    await expect(ask(client.query(query), { type: "query", request: query }, { type: "queryResult", value: hits })).resolves.toEqual(hits);
    const options = { showOrphans: true, showUnresolved: true, showAttachments: false, tag: null };
    await expect(ask(client.graph(options), { type: "graph", options }, { type: "graph", value: { nodes: [], edges: [] } })).resolves.toEqual({ nodes: [], edges: [] });
    const board = { rev: "abc", lanes: [], archived: 0 };
    await expect(ask(client.kanbanBoard(id), { type: "kanbanBoard", id }, { type: "kanbanBoard", value: null })).resolves.toBeNull();
    const op = { type: "setChecked", lane: 0, card: 1, checked: true } as const;
    await expect(ask(client.kanbanEdit(id, "abc", op), { type: "kanbanEdit", id, rev: "abc", op }, { type: "kanbanBoard", value: board })).resolves.toEqual(board);
    const props = { hasFrontmatter: false, error: null, properties: [] };
    await expect(ask(client.properties(id), { type: "properties", id }, { type: "noteProperties", value: props })).resolves.toEqual(props);
    const pop = { type: "delete", name: "a" } as const;
    await expect(ask(client.propertyEdit(id, pop), { type: "propertyEdit", id, op: pop }, { type: "noteProperties", value: props })).resolves.toEqual(props);
    const pid = "6f1c0b9f-6a2e-4d0e-9a51-2c7f3e8b1d44";
    const edit = { id: pid, fileId: id, path: "A.md", created: 1, summary: null, hunks: [], closed: false, change: { type: "edit" } as const };
    const change = { edits: [{ old: "a", new: "b" }], append: null, summary: null };
    await expect(ask(client.proposeEdit(id, change), { type: "proposeEdit", id, request: change }, { type: "proposedEdit", value: edit })).resolves.toEqual(edit);
    const made = { ...edit, path: "B.md", change: { type: "create", text: "x\n", state: "open" } as const };
    await expect(ask(client.proposeCreate("B.md", "x\n", "why"), { type: "proposeCreate", path: "B.md", text: "x\n", summary: "why" }, { type: "proposedEdit", value: made })).resolves.toEqual(made);
    const moved = { ...edit, change: { type: "move", from: "A.md", to: "C/A.md", state: "open" } as const };
    await expect(ask(client.proposeMove(id, "C/A.md"), { type: "proposeMove", id, to: "C/A.md", summary: null }, { type: "proposedEdit", value: moved })).resolves.toEqual(moved);
    await expect(ask(client.proposal(pid), { type: "proposal", id: pid }, { type: "proposedEdit", value: edit })).resolves.toEqual(edit);
    await expect(ask(client.proposals(null), { type: "proposals", file: null }, { type: "proposedEdits", value: [edit] })).resolves.toEqual([edit]);
    await expect(ask(client.acceptEdit(pid, [0, 2]), { type: "acceptEdit", id: pid, hunks: [0, 2] }, { type: "proposedEdit", value: edit })).resolves.toEqual(edit);
    await expect(ask(client.acceptEdit(pid, null), { type: "acceptEdit", id: pid, hunks: null }, { type: "proposedEdit", value: edit })).resolves.toEqual(edit);
    await expect(ask(client.rejectEdit(pid), { type: "rejectEdit", id: pid }, { type: "proposedEdit", value: edit })).resolves.toEqual(edit);
    const target = { path: "Note", heading: null, block: null };
    await expect(ask(client.resolveLinks(id, [target]), { type: "resolveLinks", from: id, targets: [target] }, { type: "resolvedTargets", value: [] })).resolves.toEqual([]);
    await expect(ask(client.suggestLinks(id, "Pl"), { type: "suggestLinks", from: id, query: "Pl", limit: 50 }, { type: "linkSuggestions", value: [] })).resolves.toEqual([]);
  });

  it("rejects an error outcome with a CoreRequestError", async () => {
    const { worker, client } = started();
    const p = client.request<"vaultInfo">({ type: "vaultInfo" });
    await tick();
    const error = { kind: "unsupported", code: "capability", message: "not yet", retryable: false, fileId: null, path: null, detail: null } as CoreError;
    worker.emit({ type: "reply", id: 1, outcome: { status: "err", error } });
    const caught = await p.catch((e: unknown) => e);
    expect(caught).toBeInstanceOf(CoreRequestError);
    expect(caught).toMatchObject({ kind: "unsupported", code: "capability", retryable: false, error });
  });

  it("treats an unknown error kind as internal and a mismatched reply as an error", async () => {
    expect(normalizeError({ kind: "brandNew", code: "other", message: "?", retryable: false } as unknown as CoreError).kind).toBe("internal");
    const { worker, client } = started();
    const p = client.request<"parseMarkdown">(parse);
    await tick();
    worker.emit({ type: "reply", id: 1, outcome: { status: "ok", value: { type: "unit" } } });
    await expect(p).rejects.toMatchObject({ kind: "internal" });
  });

  it("ignores replies it does not know and message types it does not know", async () => {
    const { worker, client } = started();
    worker.emit({ type: "reply", id: 99, outcome: { status: "ok", value: { type: "unit" } } });
    worker.emit({ type: "somethingNew" });
    worker.emit(null as never);
    expect(client.status.state).toBe("ready");
  });

  it("passes events and doc messages to listeners until they unsubscribe", () => {
    const { worker, client } = started();
    const events = vi.fn();
    const off = client.onEvent(events);
    worker.emit({ type: "event", sub: 3, event: { type: "vaultState", state: "ready" } as never });
    off();
    worker.emit({ type: "event", sub: 3, event: { type: "vaultState", state: "ready" } as never });
    expect(events).toHaveBeenCalledTimes(1);
    expect(events.mock.calls[0]?.[0]).toBe(3);
  });

  it("says hello again after an epoch and tells listeners", () => {
    const { worker, client } = started();
    const epochs = vi.fn();
    client.onEpoch(epochs);
    worker.emit({ type: "epoch", epoch: "ffffffffffffffff" });
    expect(worker.sent.filter((m) => m.type === "hello")).toHaveLength(2);
    expect(epochs).toHaveBeenCalledWith("ffffffffffffffff");
  });

  it("sends cancel when the signal aborts", async () => {
    const { worker, client } = started();
    const controller = new AbortController();
    void client.request<"parseMarkdown">(parse, { signal: controller.signal });
    await tick();
    controller.abort();
    expect(worker.sent.at(-1)).toEqual({ type: "cancel", id: 1 });
  });

  it("fails pending requests when the core crashes or the worker errors", async () => {
    const { worker, client } = started();
    const p = client.request<"parseMarkdown">(parse);
    await tick();
    worker.emit({ type: "fatal", message: "panicked" });
    await expect(p).rejects.toMatchObject({ kind: "interrupted", retryable: true });
    expect(client.status).toEqual({ state: "failed", message: "the core crashed" });
    await expect(client.request<"parseMarkdown">(parse)).rejects.toBeInstanceOf(CoreRequestError);

    const w2 = new MockWorker();
    const c2 = new CoreClient(w2);
    w2.crash("could not load the module");
    expect(c2.status).toEqual({ state: "failed", message: "could not load the module" });
    await expect(c2.whenReady()).rejects.toBeInstanceOf(CoreRequestError);
  });

  it("reports reloadRequired and rejects requests", async () => {
    const worker = new MockWorker();
    const client = new CoreClient(worker);
    worker.emit({ type: "reloadRequired", protocolVersion: 7 });
    expect(client.status).toEqual({ state: "reloadRequired", protocolVersion: 7 });
    await expect(client.request<"parseMarkdown">(parse)).rejects.toMatchObject({ kind: "unsupported" });
  });

  it("close terminates the worker", () => {
    const { worker, client } = started();
    client.close();
    expect(worker.terminated).toBe(true);
  });
});

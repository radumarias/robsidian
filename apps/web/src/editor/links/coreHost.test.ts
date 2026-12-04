import { describe, expect, it, vi } from "vitest";
import { CoreRequestError } from "../../core/client.ts";
import type { CoreError, Event as CoreEvent, FileId, Request } from "../../core/protocol.gen.ts";
import { coreLinkHost, type CoreHostDeps } from "./coreHost.ts";
import { takeReveal, type VaultChange } from "./host.ts";

const id = (n: number) => n as unknown as FileId;

function setup() {
  const requests: Request[] = [];
  const listeners = new Set<(sub: never, event: CoreEvent) => void>();
  const client = {
    request: vi.fn((request: Request) => {
      requests.push(request);
      switch (request.type) {
        case "idForPath":
          return Promise.resolve({ type: "maybeFileId", value: request.path === "Home.md" ? id(1) : null });
        case "resolveLinks":
          return Promise.resolve({ type: "resolvedTargets", value: [{ resolution: { state: "unresolved" }, range: null }] });
        case "suggestLinks":
          return Promise.resolve({ type: "linkSuggestions", value: [] });
        case "readText":
          return Promise.resolve({ type: "text", value: "hello" });
        case "query":
          return Promise.resolve({ type: "queryResult", value: { type: "hits", hits: [], truncated: false } });
        case "readBytes":
          return Promise.resolve({ type: "bytes", value: new Uint8Array([1]) });
        default:
          return Promise.reject(new Error(`unexpected ${request.type}`));
      }
    }),
    onEvent: (l: (sub: never, event: CoreEvent) => void) => {
      listeners.add(l);
      return () => void listeners.delete(l);
    },
  };
  const opened: [string, string][] = [];
  const created: string[] = [];
  const deps: CoreHostDeps = {
    client: client as unknown as CoreHostDeps["client"],
    openNote: (p, t) => void opened.push([p, t]),
    createNote: (p) => {
      created.push(p);
      return Promise.resolve();
    },
  };
  return { host: coreLinkHost(deps), requests, opened, created, deps, emit: (e: CoreEvent) => listeners.forEach((l) => l(0 as never, e)) };
}

describe("coreLinkHost", () => {
  it("asks the core by file id, and finds the id once", async () => {
    const { host, requests } = setup();
    const target = { path: "Note", heading: null, block: null };
    await host.resolve("Home.md", [target]);
    await host.suggest("Home.md", "Pl", 20);
    expect(requests.map((r) => r.type)).toEqual(["idForPath", "resolveLinks", "suggestLinks"]);
    expect(requests[1]).toEqual({ type: "resolveLinks", from: id(1), targets: [target] });
    expect(requests[2]).toEqual({ type: "suggestLinks", from: id(1), query: "Pl", limit: 20 });
  });

  it("runs a query through the core's query request", async () => {
    const { host, requests } = setup();
    const request = { query: "tag:#x", matchCase: false, order: "path" as const, limit: 10 };
    await expect(host.query(request)).resolves.toEqual({ type: "hits", hits: [], truncated: false });
    expect(requests).toEqual([{ type: "query", request }]);
  });

  it("fails for a note the vault does not have", async () => {
    const { host } = setup();
    await expect(host.resolve("Nope.md", [])).rejects.toThrow(/not in the vault/);
  });

  it("reads text and bytes", async () => {
    const { host } = setup();
    expect(await host.readText(id(2))).toBe("hello");
    expect(Array.from(await host.readBytes(id(2)))).toEqual([1]);
  });

  it("opens a note as a tab with its title, and remembers the heading to scroll to", () => {
    const { host, opened } = setup();
    host.open("Dir/Plan.md", { heading: "Goals" });
    expect(opened).toEqual([["Dir/Plan.md", "Plan"]]);
    expect(takeReveal("Dir/Plan.md")).toEqual({ path: "Dir/Plan.md", heading: "Goals", block: null });
    host.open("Dir/Plan.md");
    expect(takeReveal("Dir/Plan.md")).toBeNull();
  });

  it("makes a note through the tree and opens it; a name taken in the meantime just opens", async () => {
    const { host, opened, created, deps } = setup();
    expect(await host.create("New.md")).toBe("New.md");
    expect(created).toEqual(["New.md"]);
    expect(opened).toEqual([["New.md", "New"]]);
    deps.createNote = () => Promise.reject(Object.assign(new Error("taken"), { code: "nameCollision" }));
    await host.create("Taken.md");
    expect(opened.at(-1)).toEqual(["Taken.md", "Taken"]);
    deps.createNote = () => Promise.reject(new Error("disk full"));
    await expect(host.create("Bad.md")).rejects.toThrow("disk full");
  });

  it("reports vault changes: files as structure, index updates as ids", () => {
    const { host, emit } = setup();
    const seen: VaultChange[] = [];
    const stop = host.subscribe((c) => void seen.push(c));
    emit({ type: "entryDeleted", id: id(3), path: "a.md" as never, origin: { type: "local" } as never });
    emit({ type: "indexUpdated", ids: [id(4)], all: false });
    emit({ type: "warning", error: {} as CoreError });
    expect(seen).toEqual([
      { structure: true, ids: [], all: false },
      { structure: false, ids: [id(4)], all: false },
    ]);
    stop();
    emit({ type: "indexUpdated", ids: [], all: true });
    expect(seen).toHaveLength(2);
  });

  it("reads a CoreRequestError by kind", () => {
    expect(new CoreRequestError({ kind: "alreadyExists", code: "other", message: "", retryable: false, fileId: null, path: null, detail: null } as CoreError).kind).toBe("alreadyExists");
  });
});

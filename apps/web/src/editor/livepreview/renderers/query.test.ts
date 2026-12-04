import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { ensureSyntaxTree } from "@codemirror/language";
import { EditorSelection, EditorState } from "@codemirror/state";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { QueryReply, QueryRequest } from "../../../core/protocol.gen.ts";
import { linkContext, type LinkHost, type VaultChange } from "../../links/host.ts";
import { buildBlocks, collectBlocks } from "../build.ts";
import { createRegistry } from "../registry.ts";
import { codeBlockRenderer } from "./codeblocks.ts";
import { draw, queryBlockSource, queryRenderer } from "./query.ts";
import { blockRequest, LiveQuery, viewKey, type QueryView } from "./query-live.ts";

const hit = (path: string, title = path.replace(/^.*\//, "").replace(/\.md$/, "")) => ({ id: 1 as never, path: path as never, title, snippet: {} as never });
const hits = (...paths: string[]): QueryReply => ({ type: "hits", hits: paths.map((p) => hit(p)), truncated: false });

function fakeHost(answer: (r: QueryRequest) => QueryReply | Promise<QueryReply>) {
  const listeners = new Set<(c: VaultChange) => void>();
  const calls: QueryRequest[] = [];
  const host = {
    query: (request: QueryRequest) => {
      calls.push(request);
      return Promise.resolve(answer(request));
    },
    subscribe: (l: (c: VaultChange) => void) => {
      listeners.add(l);
      return () => void listeners.delete(l);
    },
    open: vi.fn(),
  };
  return { host, calls, listeners, emit: () => listeners.forEach((l) => l({ structure: false, ids: [], all: true })) };
}

describe("LiveQuery", () => {
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => void vi.useRealTimers());

  it("asks at once in path order, then again once the vault is quiet", async () => {
    let reply = hits("A.md");
    const f = fakeHost(() => reply);
    const seen: QueryView[] = [];
    const live = new LiveQuery(f.host, "  tag:#x \n", (v) => void seen.push(v), 100);
    live.start();
    await vi.advanceTimersByTimeAsync(0);
    expect(f.calls).toEqual([{ query: "tag:#x", matchCase: false, order: "path", limit: 200 }]);
    expect(seen).toHaveLength(1);
    reply = hits("A.md", "B.md");
    f.emit();
    await vi.advanceTimersByTimeAsync(60);
    f.emit();
    await vi.advanceTimersByTimeAsync(60);
    expect(f.calls).toHaveLength(1); // the second event pushed the run back
    await vi.advanceTimersByTimeAsync(60);
    expect(f.calls).toHaveLength(2);
    expect(seen).toHaveLength(2);
    expect(seen[1]).toMatchObject({ kind: "hits", hits: [{ path: "A.md" }, { path: "B.md" }] });
    live.dispose();
  });

  it("draws nothing again when the answer is the same", async () => {
    const f = fakeHost(() => hits("A.md"));
    const seen: QueryView[] = [];
    const live = new LiveQuery(f.host, "x", (v) => void seen.push(v), 10);
    live.start();
    await vi.advanceTimersByTimeAsync(0);
    f.emit();
    await vi.advanceTimersByTimeAsync(20);
    expect(f.calls).toHaveLength(2);
    expect(seen).toHaveLength(1);
    live.dispose();
  });

  it("never lets a slow older answer overwrite a newer one", async () => {
    const resolvers: ((r: QueryReply) => void)[] = [];
    const f = fakeHost(() => new Promise<QueryReply>((r) => resolvers.push(r)));
    const seen: QueryView[] = [];
    const live = new LiveQuery(f.host, "x", (v) => void seen.push(v), 10);
    live.start();
    await vi.advanceTimersByTimeAsync(0);
    f.emit();
    await vi.advanceTimersByTimeAsync(20);
    expect(resolvers).toHaveLength(2);
    resolvers[1]!(hits("New.md"));
    await vi.advanceTimersByTimeAsync(0);
    resolvers[0]!(hits("Old.md"));
    await vi.advanceTimersByTimeAsync(0);
    expect(seen).toHaveLength(1);
    expect(seen[0]).toMatchObject({ kind: "hits", hits: [{ path: "New.md" }] });
    live.dispose();
  });

  it("reports a bad query and a failed request without throwing, and stops on dispose", async () => {
    let fail = false;
    const f = fakeHost(() => {
      if (fail) throw new Error("worker gone");
      return { type: "invalid", errors: [{ kind: "unclosedQuote", span: { start: 0, end: 1, line: 1 }, message: 'a " has no closing "' }] };
    });
    const seen: QueryView[] = [];
    const live = new LiveQuery(f.host, '"x', (v) => void seen.push(v), 10);
    live.start();
    await vi.advanceTimersByTimeAsync(0);
    expect(seen[0]).toMatchObject({ kind: "invalid", errors: [{ message: 'a " has no closing "' }] });
    fail = true;
    f.emit();
    await vi.advanceTimersByTimeAsync(20);
    expect(seen[1]).toEqual({ kind: "error", message: "worker gone" });
    live.dispose();
    expect(f.listeners.size).toBe(0);
    f.emit();
    await vi.advanceTimersByTimeAsync(50);
    expect(f.calls).toHaveLength(2);
  });

  it("builds the request and a key per view", () => {
    expect(blockRequest(" a b ")).toEqual({ query: "a b", matchCase: false, order: "path", limit: 200 });
    expect(viewKey({ kind: "hits", hits: [hit("A.md")], truncated: false })).not.toBe(viewKey({ kind: "hits", hits: [hit("A.md")], truncated: true }));
  });
});

describe("draw", () => {
  const host = { open: vi.fn() };
  it("lists the notes as links, as text, and opens one on click", () => {
    const dom = document.createElement("div");
    draw(dom, { kind: "hits", hits: [hit("Projects/Alpha.md"), hit("<b>x</b>.md", "<b>x</b>")], truncated: false }, host);
    expect(dom.dataset["state"]).toBe("ready");
    expect(dom.querySelector(".cm-lp-query-count")?.textContent).toBe("2 notes");
    expect([...dom.querySelectorAll("a")].map((a) => a.textContent)).toEqual(["Alpha", "<b>x</b>"]);
    expect(dom.querySelector("b")).toBeNull();
    dom.querySelector("a")!.click();
    expect(host.open).toHaveBeenCalledWith("Projects/Alpha.md");
  });
  it("says so when nothing matches, and shows errors inline", () => {
    const dom = document.createElement("div");
    draw(dom, { kind: "hits", hits: [], truncated: false }, host);
    expect(dom.textContent).toContain("No results");
    draw(dom, { kind: "invalid", errors: [{ message: "bad one", span: { start: 0, end: 1, line: 1 } }] }, host);
    expect(dom.dataset["state"]).toBe("invalid");
    expect(dom.textContent).toContain("bad one");
  });
});

describe("query block renderer", () => {
  const noteHost = { query: () => Promise.resolve(hits()), subscribe: () => () => undefined } as unknown as LinkHost;
  function count(doc: string, opts: { cursor?: number; host?: boolean } = {}) {
    const state = EditorState.create({
      doc,
      selection: opts.cursor === undefined ? undefined : EditorSelection.single(opts.cursor),
      extensions: [markdown({ base: markdownLanguage }), ...(opts.host === false ? [] : [linkContext.of({ path: "Home.md", host: () => noteHost, chain: ["Home.md"] })])],
    });
    const registry = createRegistry([queryRenderer, codeBlockRenderer]);
    const tree = ensureSyntaxTree(state, doc.length, 5000)!;
    const set = buildBlocks(state, collectBlocks(tree, registry));
    let widgets = 0;
    let lines = 0;
    set.between(0, doc.length, (_f, _t, deco) => {
      const spec = deco.spec as { widget?: unknown; class?: string };
      if (spec.widget && (spec.widget as { source?: string }).source !== undefined) widgets++;
      else if (spec.class?.includes("cm-lp-code")) lines++;
    });
    return { widgets, lines };
  }

  it("draws a closed query block as a widget, and keeps other code as code", () => {
    const doc = "a\n\n```query\ntag:#x\n```\n\n```js\nlet x\n```\n";
    const r = count(doc);
    expect(r.widgets).toBe(1);
    expect(r.lines).toBeGreaterThan(0);
  });
  it("shows the source (as code) while the cursor is in the block", () => {
    const doc = "```query\ntag:#x\n```\n";
    expect(count(doc, { cursor: 12 }).widgets).toBe(0);
    expect(count(doc, { cursor: 12 }).lines).toBeGreaterThan(0);
  });
  it("leaves an unclosed, empty or host-less block as code", () => {
    expect(count("```query\ntag:#x\n").widgets).toBe(0);
    expect(count("```query\n\n```\n").widgets).toBe(0);
    expect(count("```query\ntag:#x\n```\n", { host: false }).widgets).toBe(0);
  });
  it("reads the text and the language case-insensitively", () => {
    const state = EditorState.create({
      doc: "```Query\npath:A\nand B\n```",
      extensions: [markdown({ base: markdownLanguage }), linkContext.of({ path: "Home.md", host: () => noteHost, chain: ["Home.md"] })],
    });
    const node = ensureSyntaxTree(state, state.doc.length, 5000)!.topNode.firstChild!;
    expect(queryBlockSource(state, node)).toBe("path:A\nand B");
  });
});

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Event as CoreEvent, SearchHit } from "../core/protocol.gen.ts";
import { debounce, findFirstMatch, groupByFile, hasTerms, moveSelection, queryTerms, snippetSegments } from "./model.ts";
import { createSearchStore } from "./store.ts";

const hit = (path: string, text = "x", marks: { start: number; end: number }[] = []): SearchHit =>
  ({ id: path as never, path, title: path.replace(/\.md$/, ""), snippet: { text, marks } }) as SearchHit;

describe("groupByFile", () => {
  it("keeps the order of the best hit and merges hits of one file", () => {
    const groups = groupByFile([hit("b.md", "1"), hit("a.md", "2"), hit("b.md", "3")]);
    expect(groups.map((g) => g.path)).toEqual(["b.md", "a.md"]);
    expect(groups[0]?.snippets.map((s) => s.text)).toEqual(["1", "3"]);
  });
});

describe("snippetSegments", () => {
  it("cuts the text at the marks", () => {
    expect(snippetSegments({ text: "a Grace b", marks: [{ start: 2, end: 7 }] })).toEqual([
      { text: "a ", mark: false },
      { text: "Grace", mark: true },
      { text: " b", mark: false },
    ]);
  });
  it("counts UTF-16 units, so an astral character before a mark does not shift it", () => {
    const text = "😀 café";
    const start = text.indexOf("café");
    expect(snippetSegments({ text, marks: [{ start, end: start + 4 }] }).find((s) => s.mark)?.text).toBe("café");
  });
  it("never loses text for bad marks and keeps markup as text", () => {
    const text = "<b>hi</b>";
    const segs = snippetSegments({ text, marks: [{ start: 5, end: 99 }, { start: 1, end: 2 }, { start: 3, end: 3 }] });
    expect(segs.map((s) => s.text).join("")).toBe(text.slice(0, 5) + text.slice(5));
    expect(segs.some((s) => s.text.includes("<b>"))).toBe(true);
  });
  it("is one plain segment with no marks, none for no text", () => {
    expect(snippetSegments({ text: "plain", marks: [] })).toEqual([{ text: "plain", mark: false }]);
    expect(snippetSegments({ text: "", marks: [] })).toEqual([]);
  });
});

describe("queryTerms and findFirstMatch", () => {
  it("reads words and phrases", () => {
    expect(queryTerms('grace "deep work" ノート')).toEqual({ words: ["grace", "ノート"], phrases: [["deep", "work"]] });
    expect(hasTerms(' - & "" ')).toBe(false);
    expect(hasTerms("")).toBe(false);
  });
  it("finds a word prefix at a word start, ignoring case and accents", () => {
    const text = "Disgraceful. Then Grace.";
    expect(findFirstMatch(text, "gra")).toEqual({ from: 18, to: 21 });
    expect(findFirstMatch("Un café noir", "CAFE")).toEqual({ from: 3, to: 7 });
  });
  it("finds a phrase across whitespace and the earliest of several terms", () => {
    expect(findFirstMatch("a Deep\n  work b", '"deep work"')).toEqual({ from: 2, to: 13 });
    expect(findFirstMatch("zeta alpha", "alpha zeta")).toEqual({ from: 0, to: 4 });
  });
  it("finds CJK anywhere and answers null for no match", () => {
    expect(findFirstMatch("これは日本語のノート", "ノート")).toEqual({ from: 7, to: 10 });
    expect(findFirstMatch("nothing", "grace")).toBeNull();
  });
});

describe("moveSelection", () => {
  it("wraps and starts at the ends", () => {
    expect(moveSelection(-1, 1, 3)).toBe(0);
    expect(moveSelection(-1, -1, 3)).toBe(2);
    expect(moveSelection(2, 1, 3)).toBe(0);
    expect(moveSelection(0, -1, 3)).toBe(2);
    expect(moveSelection(0, 1, 0)).toBe(-1);
  });
});

describe("debounce", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());
  it("runs once with the last arguments after the pause", () => {
    const fn = vi.fn();
    const d = debounce(fn, 200);
    d.call("a");
    vi.advanceTimersByTime(150);
    d.call("b");
    vi.advanceTimersByTime(150);
    expect(fn).not.toHaveBeenCalled();
    vi.advanceTimersByTime(60);
    expect(fn).toHaveBeenCalledOnce();
    expect(fn).toHaveBeenCalledWith("b");
  });
  it("can be flushed or cancelled", () => {
    const fn = vi.fn();
    const d = debounce(fn, 200);
    d.call(1);
    d.flush();
    expect(fn).toHaveBeenCalledWith(1);
    d.call(2);
    d.cancel();
    vi.advanceTimersByTime(500);
    expect(fn).toHaveBeenCalledOnce();
  });
});

describe("search store", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  function setup(answer: (q: string) => Promise<SearchHit[]> = async () => [hit("a.md")]) {
    const search = vi.fn((q: string) => answer(q));
    let listener: ((sub: never, e: CoreEvent) => void) | null = null;
    const store = createSearchStore(() => ({ search, onEvent: (l: never) => ((listener = l), () => (listener = null)) }) as never);
    return { store, search, emit: (e: CoreEvent) => listener?.(0 as never, e) };
  }

  it("searches once after typing pauses, and not for a query with no words", async () => {
    const { store, search } = setup();
    store.setQuery("g");
    store.setQuery("gr");
    store.setQuery("gra");
    await vi.advanceTimersByTimeAsync(199);
    expect(search).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(2);
    expect(search).toHaveBeenCalledOnce();
    expect(search.mock.calls[0]?.[0]).toBe("gra");
    expect(store.use.getState().status).toBe("done");
    expect(store.use.getState().groups.map((g) => g.path)).toEqual(["a.md"]);
    store.setQuery(" - ");
    await vi.advanceTimersByTimeAsync(500);
    expect(search).toHaveBeenCalledOnce();
    expect(store.use.getState().status).toBe("idle");
    expect(store.use.getState().groups).toEqual([]);
  });

  it("ignores the answer to a superseded query", async () => {
    const resolvers: Record<string, (h: SearchHit[]) => void> = {};
    const { store } = setup((q) => new Promise((r) => (resolvers[q] = r)));
    store.search("one");
    store.search("two");
    resolvers["two"]?.([hit("two.md")]);
    await vi.advanceTimersByTimeAsync(0);
    resolvers["one"]?.([hit("one.md")]);
    await vi.advanceTimersByTimeAsync(0);
    expect(store.use.getState().groups.map((g) => g.path)).toEqual(["two.md"]);
  });

  it("shows an error and recovers on the next query", async () => {
    let fail = true;
    const { store } = setup(async () => {
      if (fail) throw new Error("boom");
      return [];
    });
    store.search("x");
    await vi.advanceTimersByTimeAsync(0);
    expect(store.use.getState()).toMatchObject({ status: "error", error: "boom" });
    fail = false;
    store.search("x");
    await vi.advanceTimersByTimeAsync(0);
    expect(store.use.getState()).toMatchObject({ status: "done", groups: [] });
  });

  it("re-runs on indexUpdated, keeps the selected note, and stops when detached", async () => {
    const { store, search, emit } = setup();
    const stop = store.attach();
    store.search("x");
    await vi.advanceTimersByTimeAsync(0);
    store.select(0);
    emit({ type: "indexUpdated", ids: [], all: true } as CoreEvent);
    await vi.advanceTimersByTimeAsync(150);
    expect(search).toHaveBeenCalledTimes(2);
    expect(store.use.getState().selected).toBe(0);
    emit({ type: "warning" } as unknown as CoreEvent);
    await vi.advanceTimersByTimeAsync(150);
    expect(search).toHaveBeenCalledTimes(2);
    stop();
    emit({ type: "indexUpdated", ids: [], all: true } as CoreEvent);
    await vi.advanceTimersByTimeAsync(150);
    expect(search).toHaveBeenCalledTimes(2);
  });

  it("moves the selection and resets", async () => {
    const { store } = setup(async () => [hit("a.md"), hit("b.md")]);
    store.search("x");
    await vi.advanceTimersByTimeAsync(0);
    store.move(1);
    store.move(1);
    store.move(1);
    expect(store.use.getState().selected).toBe(0);
    store.reset();
    expect(store.use.getState()).toMatchObject({ query: "", status: "idle", groups: [], selected: -1 });
  });
});

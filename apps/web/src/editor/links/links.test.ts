import { CompletionContext } from "@codemirror/autocomplete";
import { EditorSelection, EditorState } from "@codemirror/state";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import type { FileId, LinkSuggestion, LinkTarget, ResolvedTarget } from "../../core/protocol.gen.ts";
import { createEditor, type EditorHandle } from "../create.ts";
import { stateFrom } from "../testing.ts";
import { linkCompletionSource, insertLink, linkQueryAt } from "./complete.ts";
import { linkContext, requestReveal, type LinkHost, type VaultChange } from "./host.ts";
import { linkAt } from "./nodes.ts";
import { followLink } from "./open.ts";
import { linkSupport } from "./index.ts";
import { resolutionOf, resolutions } from "./state.ts";

const id = (n: number) => n as unknown as FileId;
const resolved = (path: string, fid = 1, range: ResolvedTarget["range"] = null): ResolvedTarget => ({
  resolution: { state: "resolved", id: id(fid), path: path as never, fragment: "none" },
  range,
});
const unresolved: ResolvedTarget = { resolution: { state: "unresolved" }, range: null };

interface MockHost extends LinkHost {
  calls: { resolve: LinkTarget[][]; suggest: string[]; open: unknown[]; create: string[] };
  emit(change: VaultChange): void;
}

/** A host over a table of notes by lower-case name. */
function mockHost(notes: Record<string, string> = {}): MockHost {
  const listeners = new Set<(c: VaultChange) => void>();
  const calls: MockHost["calls"] = { resolve: [], suggest: [], open: [], create: [] };
  return {
    calls,
    resolve: (_from, targets) => {
      calls.resolve.push(targets);
      return Promise.resolve(
        targets.map((t) => {
          const path = notes[t.path.toLowerCase()];
          return path ? resolved(path, 5, t.heading ? { start: 2, end: 9, line: 1 } : null) : unresolved;
        }),
      );
    },
    suggest: (_from, query) => {
      calls.suggest.push(query);
      const list: LinkSuggestion[] = [
        { kind: "note", id: id(1), path: "Notes/Plan.md" as never, label: "Plan", insert: "Plan", level: null, detail: null },
        { kind: "alias", id: id(1), path: "Notes/Plan.md" as never, label: "Roadmap", insert: "Plan|Roadmap", level: null, detail: null },
      ];
      return Promise.resolve(list);
    },
    readText: () => Promise.resolve(""),
    readBytes: () => Promise.resolve(new Uint8Array()),
    query: () => Promise.resolve({ type: "hits", hits: [], truncated: false }),
    open: (path, options) => void calls.open.push([path, options?.heading ?? null, options?.block ?? null]),
    create: (path) => {
      calls.create.push(path);
      return Promise.resolve(path);
    },
    subscribe: (l) => {
      listeners.add(l);
      return () => void listeners.delete(l);
    },
    emit: (c) => listeners.forEach((l) => l(c)),
  };
}

beforeAll(() => {
  const rect = { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0, toJSON: () => ({}) };
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => rect as DOMRect;
});

const editors: EditorHandle[] = [];
afterEach(() => {
  for (const e of editors.splice(0)) e.destroy();
  document.body.innerHTML = "";
});

function open(doc: string, host: MockHost | null, path = "Home.md"): EditorHandle {
  const parent = document.createElement("div");
  document.body.append(parent);
  const e = createEditor({ parent, doc, extensions: linkSupport(path, () => host) });
  editors.push(e);
  return e;
}

describe("linkQueryAt", () => {
  const at = (marked: string) => {
    const s = stateFrom(marked);
    return linkQueryAt(s, s.selection.main.head);
  };

  it("finds what was typed after the brackets", () => {
    expect(at("see [[¦")).toMatchObject({ from: 6, to: 6, query: "", embed: false });
    expect(at("see [[Pla¦")).toMatchObject({ query: "Pla", embed: false });
    expect(at("see ![[Pla¦]]")).toMatchObject({ query: "Pla", embed: true });
    expect(at("[[Plan#He¦")).toMatchObject({ query: "Plan#He" });
    expect(at("[[a]] and [[b¦")).toMatchObject({ from: 12, query: "b" });
  });

  it("is not there once the link is closed or an alias is being typed", () => {
    expect(at("[[a]] b¦")).toBeNull();
    expect(at("[[a|b¦")).toBeNull();
    expect(at("[a¦")).toBeNull();
    expect(at("no brackets¦")).toBeNull();
    expect(at("line one [[\nline two¦")).toBeNull();
  });

  it("ignores escaped brackets and code", () => {
    expect(at("\\[[a¦")).toBeNull();
    expect(at("`[[a¦`")).toBeNull();
    expect(at("```\n[[a¦\n```")).toBeNull();
  });
});

describe("insertLink", () => {
  const run = (marked: string, insert: string) => {
    const e = open(marked.replace("¦", ""), null);
    const pos = marked.indexOf("¦");
    e.view.dispatch({ selection: EditorSelection.cursor(pos) });
    const q = linkQueryAt(e.view.state, pos)!;
    insertLink(e.view, insert, q.from, q.to);
    const sel = e.view.state.selection.main.head;
    const text = e.getText();
    return `${text.slice(0, sel)}¦${text.slice(sel)}`;
  };

  it("writes the link and puts the cursor after it", () => {
    expect(run("see [[Pl¦", "Plan")).toBe("see [[Plan]]¦");
    expect(run("see [[¦", "Notes/Plan#Goals")).toBe("see [[Notes/Plan#Goals]]¦");
  });

  it("goes past the closing brackets the editor already added", () => {
    expect(run("see [[Pl¦]] now", "Plan")).toBe("see [[Plan]]¦ now");
    expect(run("![[im¦]]", "pic.png")).toBe("![[pic.png]]¦");
  });

  it("leaves a later closing pair to close this link", () => {
    expect(run("a [[Pl¦n]] b", "Plan")).toBe("a [[Plan¦n]] b");
    expect(run("a [[Pl¦ b [[c]]", "Plan")).toBe("a [[Plan]]¦ b [[c]]");
  });
});

describe("the completion source", () => {
  it("asks the core with what was typed and keeps its order", async () => {
    const host = mockHost();
    const e = open("see [[Pl", host);
    const state = e.view.state;
    const result = await linkCompletionSource(new CompletionContext(state, state.doc.length, true));
    expect(host.calls.suggest).toEqual(["Pl"]);
    expect(result?.from).toBe(6);
    expect(result?.filter).toBe(false);
    expect(result?.options.map((o) => [o.label, o.type])).toEqual([["Plan", "note"], ["Roadmap", "alias"]]);
  });

  it("offers nothing outside a link, or without a host", async () => {
    const host = mockHost();
    const e = open("plain text", host);
    expect(await linkCompletionSource(new CompletionContext(e.view.state, 5, true))).toBeNull();
    const f = open("[[a", null);
    expect(await linkCompletionSource(new CompletionContext(f.view.state, 3, true))).toBeNull();
    expect(host.calls.suggest).toEqual([]);
  });

  it("applies the chosen entry through insertLink", async () => {
    const host = mockHost();
    const e = open("x [[Ro]]", host);
    e.view.dispatch({ selection: { anchor: 6 } });
    const result = await linkCompletionSource(new CompletionContext(e.view.state, 6, true));
    const alias = result!.options[1]!;
    (alias.apply as (v: unknown, c: unknown, f: number, t: number) => void)(e.view, alias, result!.from, 6);
    expect(e.getText()).toBe("x [[Plan|Roadmap]]");
    expect(e.view.state.selection.main.head).toBe(18);
  });
});

describe("resolving the links of a note", () => {
  it("asks the core once for every new target and keeps the answers in the state", async () => {
    const host = mockHost({ here: "Here.md" });
    const e = open("[[Here]] [[Gone]] [Md](Here.md) [web](https://x.org)", host);
    await vi.waitFor(() => expect(e.view.state.field(resolutions).map.size).toBe(3));
    expect(host.calls.resolve).toHaveLength(1);
    expect(host.calls.resolve[0]!.map((t) => t.path)).toEqual(["Here", "Gone", "Here.md"]);
    expect(resolutionOf(e.view.state, { path: "Gone", heading: null, block: null })?.resolution.state).toBe("unresolved");
    expect(e.view.dom.querySelectorAll(".cm-lp-unresolved").length).toBeGreaterThan(0);
  });

  it("asks again only about links added by an edit", async () => {
    const host = mockHost({ here: "Here.md", other: "Other.md" });
    const e = open("[[Here]]\n\nend", host);
    await vi.waitFor(() => expect(e.view.state.field(resolutions).map.size).toBe(1));
    e.view.dispatch({ changes: { from: 8, insert: " [[Other]]" } });
    await vi.waitFor(() => expect(e.view.state.field(resolutions).map.size).toBe(2));
    expect(host.calls.resolve.map((c) => c.map((t) => t.path))).toEqual([["Here"], ["Other"]]);
  });

  it("asks about everything again when the vault's files change", async () => {
    const notes: Record<string, string> = {};
    const host = mockHost(notes);
    const e = open("[[Later]]", host);
    await vi.waitFor(() => expect(resolutionOf(e.view.state, { path: "Later", heading: null, block: null })?.resolution.state).toBe("unresolved"));
    notes["later"] = "Later.md";
    host.emit({ structure: true, ids: [], all: false });
    await vi.waitFor(() => expect(resolutionOf(e.view.state, { path: "Later", heading: null, block: null })?.resolution.state).toBe("resolved"));
    expect(e.view.dom.querySelectorAll(".cm-lp-unresolved")).toHaveLength(0);
  });

  it("does nothing without a host", async () => {
    const e = open("[[Here]]", null);
    await new Promise((r) => setTimeout(r, 50));
    expect(e.view.state.field(resolutions).map.size).toBe(0);
  });

  it("scrolls to the heading a link from another note asked for", async () => {
    const host = mockHost({ "": "Home.md" });
    const e = open("# Top\n\n## Goals\n\ntext", host, "Home.md");
    await new Promise((r) => setTimeout(r, 30));
    requestReveal({ path: "Home.md", heading: "Goals", block: null });
    await vi.waitFor(() => expect(e.view.state.selection.main.head).toBe(2));
    expect(host.calls.resolve.at(-1)).toEqual([{ path: "", heading: "Goals", block: null }]);
    // And an editor that opens later takes a reveal nobody was there to take.
    requestReveal({ path: "Later.md", heading: "Goals", block: null });
    const later = open("# Top\n\n## Goals\n\ntext", host, "Later.md");
    await vi.waitFor(() => expect(later.view.state.selection.main.head).toBe(2));
  });

  it("leaves a reveal to the editor of the note, not to a copy embedded in another", async () => {
    const host = mockHost({ "": "Home.md" });
    const parent = document.createElement("div");
    document.body.append(parent);
    const copy = createEditor({ parent, doc: "# Top\n\n## Goals\n\ntext", extensions: linkContext.of({ path: "Home.md", host: () => host, chain: ["Other.md", "Home.md"] }) });
    editors.push(copy);
    await new Promise((r) => setTimeout(r, 30));
    requestReveal({ path: "Home.md", heading: "Goals", block: null });
    await new Promise((r) => setTimeout(r, 100));
    expect(copy.view.state.selection.main.head).toBe(0);
    const e = open("# Top\n\n## Goals\n\ntext", host, "Home.md");
    await vi.waitFor(() => expect(e.view.state.selection.main.head).toBe(2));
  });
});

describe("following a link", () => {
  const follow = async (doc: string, at: number, host: MockHost) => {
    const e = open(doc, host);
    const link = linkAt(e.view.state, at)!;
    await followLink(e.view, link);
  };

  it("opens the note a link resolves to, with its heading or block", async () => {
    const host = mockHost({ plan: "Notes/Plan.md" });
    await follow("[[Plan#Goals]]", 3, host);
    expect(host.calls.open).toEqual([["Notes/Plan.md", "Goals", null]]);
  });

  it("makes the note when it is not there, at the path the link gives", async () => {
    const host = mockHost();
    await follow("[[Ideas/New thing]]", 3, host);
    await follow("[x](Plain.md)", 2, host);
    expect(host.calls.create).toEqual(["Ideas/New thing.md", "Plain.md"]);
    expect(host.calls.open).toEqual([]);
  });

  it("does not make a note for a missing picture, and opens no picture", async () => {
    const host = mockHost({ "pic.png": "pic.png" });
    await follow("![[gone.png]]", 4, host);
    await follow("![[pic.png]]", 4, host);
    expect(host.calls.create).toEqual([]);
    expect(host.calls.open).toEqual([]);
  });

  it("does not make a note for a heading of nowhere", async () => {
    const host = mockHost();
    await follow("[[#Head]]", 3, host);
    // The core resolves `#Head` to this very note; this mock says unresolved, and there is no path to make.
    expect(host.calls.create).toEqual([]);
  });

  it("finds the link under a position, and only there", () => {
    const state = stateFrom("a [[b]] c [d](e.md) f [g](https://x.org)");
    expect(linkAt(state, 4)?.target.path).toBe("b");
    expect(linkAt(state, 0)).toBeNull();
    expect(linkAt(state, 14)?.target.path).toBe("e.md");
    expect(linkAt(state, 30)).toBeNull();
  });
});

describe("an embedded note", () => {
  it("is shown in a read-only editor with its own links, and cleaned up with its widget", async () => {
    const host = mockHost({ other: "Other.md" });
    host.readText = (fid) => Promise.resolve(fid === id(5) ? "---\naliases: [x]\n---\n# Other title\n\nBody with [[Home]]." : "");
    const e = open("Before\n\n![[Other]]\n\nAfter", host);
    await vi.waitFor(() => expect(e.view.dom.querySelector(".cm-lp-embed-body .cm-editor")).not.toBeNull());
    const nested = e.view.dom.querySelector(".cm-lp-embed-body .cm-content") as HTMLElement;
    expect(nested.textContent).toContain("Other title");
    expect(nested.textContent).not.toContain("aliases");
    expect(nested.getAttribute("contenteditable")).toBe("false");
    // The nested note's own links are resolved from it, with the chain known.
    await vi.waitFor(() => expect(host.calls.resolve.some((c) => c.some((t) => t.path === "Home"))).toBe(true));
    // Moving the cursor into the paragraph shows the text and drops the widget.
    e.view.dispatch({ selection: { anchor: 10 } });
    expect(e.view.dom.querySelector(".cm-lp-embed-body")).toBeNull();
  });

  it("shows only the part a heading link names", async () => {
    const host = mockHost({ other: "Other.md" });
    host.readText = () => Promise.resolve("# A\n\none\n\n## B\n\ntwo");
    // The mock answers a heading target with the range 2..9 of the text.
    const e = open("![[Other#A]]\n\nend", host);
    e.view.dispatch({ selection: { anchor: 15 } });
    await vi.waitFor(() => expect(e.view.dom.querySelector(".cm-lp-embed-body .cm-content")).not.toBeNull());
    const nested = e.view.dom.querySelector(".cm-lp-embed-body .cm-content") as HTMLElement;
    expect(nested.textContent).toBe("A\n\none".replace("\n\n", ""));
  });

  it("loads an image's bytes into an object URL and revokes it when the widget goes", async () => {
    const create = vi.fn(() => "blob:test");
    const revoke = vi.fn();
    vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: create, revokeObjectURL: revoke }));
    const host = mockHost({ "pic.png": "Media/pic.png" });
    host.readBytes = () => Promise.resolve(new Uint8Array([1, 2, 3]));
    const e = open("![[pic.png|120x80]]\n\nend", host);
    e.view.dispatch({ selection: { anchor: 22 } });
    await vi.waitFor(() => expect(create).toHaveBeenCalled());
    const img = e.view.dom.querySelector("img") as HTMLImageElement;
    expect(img.getAttribute("src")).toBe("blob:test");
    expect([img.style.width, img.style.height]).toEqual(["120px", "80px"]);
    e.view.dispatch({ selection: { anchor: 3 } });
    expect(e.view.dom.querySelector("img")).toBeNull();
    expect(revoke).toHaveBeenCalledWith("blob:test");
    vi.unstubAllGlobals();
  });
});

// Keep the type import used where the helper above builds states.
void EditorState;

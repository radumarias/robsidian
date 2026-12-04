import { describe, expect, it } from "vitest";
import type { GraphEdge, GraphNode, VaultGraph } from "../core/protocol.gen.ts";
import tableText from "../../../../fixtures/vaults/expected-links.json?raw";
import { buildLayout, DEFAULT_OPTIONS, hitTest, neighboursOf, nodeAtPath, nodeKey, sameGraph, simulate, summary, toGraph, zoomAt } from "./model.ts";

const note = (path: string): GraphNode => ({ kind: "note", id: path, path, label: path.replace(/\.md$/, "") }) as GraphNode;
const ghost = (label: string): GraphNode => ({ kind: "unresolved", id: null, path: null, label });
const edge = (source: number, target: number, links = 1, embeds = 0): GraphEdge => ({ source, target, links, embeds });

// a -> b (2 links, 1 embed), b -> a, a -> Ghost, c alone
const graph: VaultGraph = { nodes: [note("a.md"), note("b.md"), note("c.md"), ghost("Ghost")], edges: [edge(0, 1, 2, 1), edge(0, 3), edge(1, 0)] };

describe("buildLayout", () => {
  it("makes one node per core node and one link per linked pair", () => {
    const l = buildLayout(graph);
    expect(l.nodes.map((n) => [n.label, n.kind, n.degree])).toEqual([["a", "note", 2], ["b", "note", 1], ["c", "note", 0], ["Ghost", "unresolved", 1]]);
    // a->b and b->a are one link of weight 2 + 1 + 1, an embed among them.
    expect(l.links).toEqual([{ source: 0, target: 1, weight: 4, embed: true }, { source: 0, target: 3, weight: 1, embed: false }]);
    expect(neighboursOf(l, 0)).toEqual(new Set([1, 3]));
    expect(neighboursOf(l, 2)).toEqual(new Set());
  });

  it("finds the node of a path, and none for null or an unknown path", () => {
    const l = buildLayout(graph);
    expect(nodeAtPath(l, "b.md")?.index).toBe(1);
    expect(nodeAtPath(l, null)).toBeUndefined();
    expect(nodeAtPath(l, "zzz.md")).toBeUndefined();
  });

  it("keeps the place of a node that was on screen", () => {
    const first = buildLayout(graph);
    const a = first.nodes[0]!;
    a.x = 10;
    a.y = -20;
    const again = buildLayout(graph, new Map(first.nodes.map((n) => [nodeKey(n), { x: n.x, y: n.y }])));
    expect([again.nodes[0]!.x, again.nodes[0]!.y]).toEqual([10, -20]);
    expect(again.nodes.every((n) => !Number.isNaN(n.x))).toBe(false);
  });

  it("is empty for an empty graph", () => {
    expect(buildLayout({ nodes: [], edges: [] })).toEqual({ nodes: [], links: [] });
    expect(summary({ nodes: [], edges: [] })).toBe("0 notes, 0 links");
  });
});

describe("sameGraph", () => {
  it("tells a changed picture from an untouched one", () => {
    expect(sameGraph(graph, structuredClone(graph))).toBe(true);
    expect(sameGraph(graph, { ...graph, edges: [edge(0, 1, 2, 1), edge(0, 3), edge(1, 0, 2)] })).toBe(false);
    expect(sameGraph(graph, { ...graph, nodes: [...graph.nodes.slice(0, 3), ghost("Other")] })).toBe(false);
    expect(sameGraph(graph, { ...graph, nodes: graph.nodes.slice(0, 3) })).toBe(false);
  });
});

describe("layout", () => {
  it("places every node at a finite point and pulls linked nodes together", () => {
    const l = buildLayout(graph);
    const sim = simulate(l);
    sim.tick(200);
    expect(l.nodes.every((n) => Number.isFinite(n.x) && Number.isFinite(n.y))).toBe(true);
    const d = (i: number, j: number) => Math.hypot(l.nodes[i]!.x - l.nodes[j]!.x, l.nodes[i]!.y - l.nodes[j]!.y);
    expect(d(0, 1)).toBeLessThan(80);
    expect(d(0, 1)).toBeGreaterThan(l.nodes[0]!.r + l.nodes[1]!.r);
  });

  it("is the same every time", () => {
    const run = () => {
      const l = buildLayout(graph);
      simulate(l).tick(50);
      return l.nodes.map((n) => [n.x, n.y]);
    };
    expect(run()).toEqual(run());
  });
});

describe("geometry", () => {
  it("maps screen points to the graph and zooms around the pointer", () => {
    const t = { x: 100, y: 50, k: 2 };
    expect(toGraph(t, 120, 90)).toEqual({ x: 10, y: 20 });
    const z = zoomAt(t, 2, 120, 90);
    expect(z.k).toBe(4);
    expect(toGraph(z, 120, 90)).toEqual({ x: 10, y: 20 });
    expect(zoomAt({ x: 0, y: 0, k: 8 }, 2, 0, 0).k).toBe(8);
    expect(zoomAt({ x: 0, y: 0, k: 0.1 }, 0.5, 0, 0).k).toBe(0.1);
  });

  it("hits the nearest node within its radius and a little more", () => {
    const l = buildLayout(graph);
    l.nodes.forEach((n, i) => {
      n.x = i * 50;
      n.y = 0;
    });
    expect(hitTest(l.nodes, 50, 2)?.index).toBe(1);
    expect(hitTest(l.nodes, 75, 0)).toBeUndefined();
  });
});

describe("summary", () => {
  it("counts what is shown", () => {
    expect(summary(graph)).toBe("3 notes, 1 unresolved, 3 links");
    expect(summary({ nodes: [note("a.md"), { ...note("p.png"), kind: "attachment" }], edges: [edge(0, 1)] })).toBe("1 note, 1 attachment, 1 link");
  });
  it("has the core's defaults", () => {
    expect(DEFAULT_OPTIONS).toEqual({ showOrphans: true, showUnresolved: true, showAttachments: false, tag: null });
  });
});

describe("the fixture's link table", () => {
  // Every resolved, non-self link of expected-links.json is an edge of the layout: the core's
  // test checks the graph against the table; this checks the mapping keeps all of it.
  it("keeps each linked pair as a layout link", () => {
    const table = JSON.parse(tableText) as {
      notes: Record<string, { link: string; to: string | null }[]>;
    };
    const paths = new Set<string>();
    const edges = new Map<string, GraphEdge>();
    for (const [from, rows] of Object.entries(table.notes)) {
      paths.add(from);
      for (const r of rows) {
        if (r.to === null || r.to === from) continue;
        paths.add(r.to);
      }
    }
    const nodes = [...paths].sort().map(note);
    const at = new Map(nodes.map((n, i) => [n.path, i]));
    for (const [from, rows] of Object.entries(table.notes)) {
      for (const r of rows) {
        if (r.to === null || r.to === from) continue;
        const key = `${from}>${r.to}`;
        const e = edges.get(key) ?? edge(at.get(from)!, at.get(r.to)!, 0);
        e.links += 1;
        edges.set(key, e);
      }
    }
    const l = buildLayout({ nodes, edges: [...edges.values()] });
    const pairs = new Set([...edges.values()].map((e) => [Math.min(e.source, e.target), Math.max(e.source, e.target)].join(":")));
    expect(new Set(l.links.map((k) => `${k.source}:${k.target}`))).toEqual(pairs);
    expect(l.links.reduce((s, k) => s + k.weight, 0)).toBe([...edges.values()].reduce((s, e) => s + e.links, 0));
    expect(l.links.length).toBeGreaterThan(50);
  });
});

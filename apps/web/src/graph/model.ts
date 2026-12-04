// View-model of the graph panel (P5-06): the core's `VaultGraph` as a layout, and the pure
// geometry the canvas needs. No React and no core here, so it is tested on its own
// (`model.test.ts`). The layout is d3-force, run on this device only.
import { forceCenter, forceCollide, forceLink, forceManyBody, forceSimulation, type Simulation, type SimulationNodeDatum } from "d3-force";
import type { GraphNodeKind, GraphOptions, VaultGraph } from "../core/protocol.gen.ts";

/** Obsidian's defaults: orphans and unresolved links shown, attachments hidden. */
export const DEFAULT_OPTIONS: GraphOptions = { showOrphans: true, showUnresolved: true, showAttachments: false, tag: null };

export interface SimNode extends SimulationNodeDatum {
  /** The node's index in the core's graph. */
  index: number;
  kind: GraphNodeKind;
  /** The vault path; null for an unresolved target. */
  path: string | null;
  label: string;
  /** Notes it is linked with, either way. */
  degree: number;
  /** Radius in graph units. */
  r: number;
  x: number;
  y: number;
}

export interface SimLink {
  source: number;
  target: number;
  /** Links and embeds, both ways, summed. */
  weight: number;
  /** True when some link of the pair is an embed. */
  embed: boolean;
}

export interface Layout {
  nodes: SimNode[];
  links: SimLink[];
}

/** A node's identity across rebuilds: a file by path, an unresolved target by its label. */
export const nodeKey = (n: { kind: GraphNodeKind; path: string | null; label: string }): string => (n.path ?? `?${n.label.toLowerCase()}`);

const radius = (degree: number): number => Math.min(14, 3.5 + Math.sqrt(degree) * 1.6);

/**
 * The layout input for `graph`: one node per core node, one link per linked pair (an edge each
 * way is one link). A node that was on screen before keeps its place (`previous`, by `nodeKey`),
 * so a refresh after an edit does not throw the picture away.
 */
export function buildLayout(graph: VaultGraph, previous?: ReadonlyMap<string, { x: number; y: number }>): Layout {
  const pairs = new Map<string, SimLink>();
  const neighbours: Set<number>[] = graph.nodes.map(() => new Set<number>());
  for (const e of graph.edges) {
    const [a, b] = e.source < e.target ? [e.source, e.target] : [e.target, e.source];
    const key = `${a}:${b}`;
    const link = pairs.get(key) ?? { source: a, target: b, weight: 0, embed: false };
    link.weight += e.links + e.embeds;
    link.embed ||= e.embeds > 0;
    pairs.set(key, link);
    neighbours[e.source]?.add(e.target);
    neighbours[e.target]?.add(e.source);
  }
  const nodes = graph.nodes.map((n, index): SimNode => {
    const degree = neighbours[index]?.size ?? 0;
    const was = previous?.get(nodeKey({ kind: n.kind, path: n.path, label: n.label }));
    // Without a place d3 puts the node on a spiral by its index: the same every time.
    const place = was ? { x: was.x, y: was.y } : { x: Number.NaN, y: Number.NaN };
    return { index, kind: n.kind, path: n.path, label: n.label, degree, r: radius(degree), ...place };
  });
  return { nodes, links: [...pairs.values()] };
}

/** The force simulation of a layout, stopped: the caller steps it with `tick`. */
export function simulate(layout: Layout): Simulation<SimNode, undefined> {
  const sim = forceSimulation<SimNode>(layout.nodes)
    .force("charge", forceManyBody<SimNode>().strength(-60).distanceMax(400))
    .force(
      "link",
      forceLink<SimNode, SimLink>(layout.links)
        .id((n) => n.index)
        .distance(34)
        .strength(0.5),
    )
    .force("collide", forceCollide<SimNode>((n) => n.r + 1.5))
    .force("center", forceCenter(0, 0))
    .stop();
  // Nodes that kept their place start from a calm graph, the rest from a hot one.
  sim.alpha(layout.nodes.some((n) => Number.isNaN(n.x)) ? 1 : 0.3);
  return sim;
}

/** Whether two answers draw the same picture (an edit that touches no link changes nothing here). */
export function sameGraph(a: VaultGraph, b: VaultGraph): boolean {
  return (
    a.nodes.length === b.nodes.length &&
    a.edges.length === b.edges.length &&
    a.nodes.every((n, i) => {
      const m = b.nodes[i]!;
      return n.kind === m.kind && n.path === m.path && n.label === m.label;
    }) &&
    a.edges.every((e, i) => {
      const f = b.edges[i]!;
      return e.source === f.source && e.target === f.target && e.links === f.links && e.embeds === f.embeds;
    })
  );
}

/** The indexes of the nodes linked with `index`. */
export function neighboursOf(layout: Layout, index: number): Set<number> {
  const out = new Set<number>();
  for (const l of layout.links) {
    if (l.source === index) out.add(l.target);
    else if (l.target === index) out.add(l.source);
  }
  return out;
}

/** The node of the file at `path`, if the graph has it. */
export const nodeAtPath = (layout: Layout, path: string | null): SimNode | undefined => (path === null ? undefined : layout.nodes.find((n) => n.path === path));

/** The view: graph point = (screen point - (x, y)) / k. */
export interface Transform {
  x: number;
  y: number;
  k: number;
}

export const toGraph = (t: Transform, sx: number, sy: number): { x: number; y: number } => ({ x: (sx - t.x) / t.k, y: (sy - t.y) / t.k });

/** The topmost (last drawn, so the smallest index) node under a graph point, with `slop` units to spare. */
export function hitTest(nodes: readonly SimNode[], gx: number, gy: number, slop = 3): SimNode | undefined {
  let best: SimNode | undefined;
  let bestD = Infinity;
  for (const n of nodes) {
    const d = Math.hypot(n.x - gx, n.y - gy);
    if (d <= n.r + slop && d < bestD) {
      best = n;
      bestD = d;
    }
  }
  return best;
}

/** `t` zoomed by `factor` around the screen point (sx, sy), kept between 0.1 and 8. */
export function zoomAt(t: Transform, factor: number, sx: number, sy: number): Transform {
  const k = Math.min(8, Math.max(0.1, t.k * factor));
  const g = toGraph(t, sx, sy);
  return { k, x: sx - g.x * k, y: sy - g.y * k };
}

/** What the panel says under the picture. */
export function summary(graph: VaultGraph): string {
  const count = (kind: GraphNodeKind) => graph.nodes.filter((n) => n.kind === kind).length;
  const notes = count("note");
  const parts = [`${notes} ${notes === 1 ? "note" : "notes"}`];
  const attachments = count("attachment");
  if (attachments > 0) parts.push(`${attachments} ${attachments === 1 ? "attachment" : "attachments"}`);
  const unresolved = count("unresolved");
  if (unresolved > 0) parts.push(`${unresolved} unresolved`);
  parts.push(`${graph.edges.length} ${graph.edges.length === 1 ? "link" : "links"}`);
  return parts.join(", ");
}

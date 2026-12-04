import { useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import type { GraphOptions, VaultGraph } from "../core/protocol.gen.ts";
import { openNote } from "../panels/reveal.ts";
import { useActiveNotePath, useIndexQuery } from "../panels/useIndexQuery.ts";
import {
  buildLayout,
  DEFAULT_OPTIONS,
  hitTest,
  neighboursOf,
  nodeAtPath,
  nodeKey,
  sameGraph,
  simulate,
  summary,
  toGraph,
  zoomAt,
  type Layout,
  type SimNode,
  type Transform,
} from "./model.ts";

/** Theme colours, read from the page's CSS variables each frame so a theme change shows at once. */
function palette(el: HTMLElement) {
  const css = getComputedStyle(el);
  const v = (name: string, fallback: string) => css.getPropertyValue(name).trim() || fallback;
  return { text: v("--text", "#2e3338"), muted: v("--text-muted", "#6b7078"), border: v("--border", "#dcdce0"), accent: v("--accent", "#7c5cd6"), bg: v("--bg-primary", "#ffffff") };
}

interface Scene {
  layout: Layout;
  sim: ReturnType<typeof simulate>;
  transform: Transform;
  hover: number | null;
  current: number | null;
  width: number;
  height: number;
  /** A frame is already asked for. */
  queued: boolean;
}

/**
 * The vault graph, drawn on a canvas with a force layout (d3-force). The note in the focused
 * tab is highlighted with the notes it links to and from; click a note to open it. Wheel
 * zooms, drag pans. Everything is computed on this device from the core's index.
 */
export function GraphPanel() {
  const [options, setOptions] = useState<GraphOptions>(DEFAULT_OPTIONS);
  const [tagText, setTagText] = useState("");
  const state = useIndexQuery<VaultGraph>(({ client }) => client.graph(options), { needsNote: false }, [options]);
  const graph = state.status === "ready" || (state.status === "loading" && state.data) ? state.data : null;
  const currentPath = useActiveNotePath();

  const wrap = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const scene = useRef<Scene | null>(null);
  const drawn = useRef<VaultGraph | null>(null);
  const drag = useRef<{ x: number; y: number; t: Transform; moved: boolean } | null>(null);
  const [tooltip, setTooltip] = useState<string | null>(null);

  const draw = useRef<() => void>(() => {});
  const frame = () => {
    const s = scene.current;
    if (!s || s.queued) return;
    s.queued = true;
    requestAnimationFrame(() => {
      s.queued = false;
      if (scene.current !== s) return;
      if (s.sim.alpha() > s.sim.alphaMin()) {
        s.sim.tick(s.layout.nodes.length > 1500 ? 2 : 1);
        frame();
      }
      draw.current();
    });
  };

  const paint = () => {
    const el = canvas.current;
    const s = scene.current;
    const ctx = el?.getContext("2d");
    if (!el || !s || !ctx) return;
    const dpr = window.devicePixelRatio || 1;
    const c = palette(el);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, s.width, s.height);
    const { x, y, k } = s.transform;
    ctx.translate(x, y);
    ctx.scale(k, k);
    const focus = s.hover ?? s.current;
    const near = focus === null ? null : neighboursOf(s.layout, focus);
    const nodes = s.layout.nodes;
    ctx.lineWidth = 1 / k;
    for (const l of s.layout.links) {
      const a = nodes[l.source];
      const b = nodes[l.target];
      if (!a || !b) continue;
      const lit = focus !== null && (l.source === focus || l.target === focus);
      ctx.strokeStyle = lit ? c.accent : c.border;
      ctx.globalAlpha = lit ? 1 : focus === null ? 0.8 : 0.35;
      ctx.setLineDash(l.embed ? [3 / k, 3 / k] : []);
      ctx.beginPath();
      ctx.moveTo(a.x, a.y);
      ctx.lineTo(b.x, b.y);
      ctx.stroke();
    }
    ctx.setLineDash([]);
    ctx.font = `${11 / k}px system-ui, sans-serif`;
    ctx.textAlign = "center";
    for (const n of nodes) {
      const isCurrent = n.index === s.current;
      const isFocus = n.index === focus;
      const lit = isCurrent || isFocus || (near?.has(n.index) ?? false);
      ctx.globalAlpha = focus === null || lit ? 1 : 0.35;
      ctx.beginPath();
      ctx.arc(n.x, n.y, n.r, 0, Math.PI * 2);
      if (n.kind === "unresolved") {
        ctx.strokeStyle = c.muted;
        ctx.lineWidth = 1.5 / k;
        ctx.stroke();
      } else {
        ctx.fillStyle = isCurrent || isFocus ? c.accent : n.kind === "attachment" ? c.border : c.muted;
        ctx.fill();
      }
      if (isCurrent) {
        ctx.strokeStyle = c.accent;
        ctx.lineWidth = 2 / k;
        ctx.beginPath();
        ctx.arc(n.x, n.y, n.r + 3 / k, 0, Math.PI * 2);
        ctx.stroke();
      }
      if (isCurrent || isFocus || (lit && focus !== null) || k >= 1.6) {
        ctx.fillStyle = c.text;
        ctx.fillText(n.label, n.x, n.y + n.r + 11 / k);
      }
    }
    ctx.globalAlpha = 1;
  };
  // `paint` is new every render; the frame loop and the handlers call the latest through the ref.
  useEffect(() => {
    draw.current = paint;
  });

  // A new graph: lay it out again, starting from where the nodes were.
  useEffect(() => {
    if (!graph || (drawn.current && sameGraph(drawn.current, graph))) return;
    drawn.current = graph;
    const prev = new Map<string, { x: number; y: number }>();
    for (const n of scene.current?.layout.nodes ?? []) prev.set(nodeKey(n), { x: n.x, y: n.y });
    const layout = buildLayout(graph, prev);
    const old = scene.current;
    const box = wrap.current?.getBoundingClientRect();
    const width = box?.width ?? 300;
    const height = box?.height ?? 300;
    scene.current = {
      layout,
      sim: simulate(layout),
      transform: old?.transform ?? { x: width / 2, y: height / 2, k: 1 },
      hover: null,
      current: nodeAtPath(layout, currentPath)?.index ?? null,
      width,
      height,
      queued: false,
    };
    old?.sim.stop();
    frame();
    // The current note changes in its own effect below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [graph]);

  useEffect(() => {
    const s = scene.current;
    if (!s) return;
    s.current = nodeAtPath(s.layout, currentPath)?.index ?? null;
    frame();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [currentPath, graph]);

  // Keep the canvas as big as its box, sharp on dense screens.
  useEffect(() => {
    const el = wrap.current;
    const cv = canvas.current;
    if (!el || !cv) return;
    const fit = () => {
      const { width, height } = el.getBoundingClientRect();
      const dpr = window.devicePixelRatio || 1;
      cv.width = Math.max(1, Math.round(width * dpr));
      cv.height = Math.max(1, Math.round(height * dpr));
      const s = scene.current;
      if (s) {
        s.width = width;
        s.height = height;
      }
      frame();
    };
    fit();
    const ro = new ResizeObserver(fit);
    ro.observe(el);
    return () => ro.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Wheel zooms around the pointer. A native listener, because React's is passive and the sidebar
  // would scroll as well.
  useEffect(() => {
    const cv = canvas.current;
    if (!cv) return;
    const onWheel = (e: WheelEvent) => {
      const s = scene.current;
      if (!s) return;
      e.preventDefault();
      const box = cv.getBoundingClientRect();
      s.transform = zoomAt(s.transform, Math.exp(-e.deltaY * 0.0015), e.clientX - box.left, e.clientY - box.top);
      draw.current();
    };
    cv.addEventListener("wheel", onWheel, { passive: false });
    return () => cv.removeEventListener("wheel", onWheel);
  }, []);

  useEffect(
    () => () => {
      scene.current?.sim.stop();
      scene.current = null;
      drawn.current = null;
    },
    [],
  );

  const nodeAt = (e: { clientX: number; clientY: number }): SimNode | undefined => {
    const s = scene.current;
    const box = canvas.current?.getBoundingClientRect();
    if (!s || !box) return undefined;
    const g = toGraph(s.transform, e.clientX - box.left, e.clientY - box.top);
    return hitTest(s.layout.nodes, g.x, g.y, 4 / s.transform.k);
  };

  const onPointerDown = (e: ReactPointerEvent<HTMLCanvasElement>) => {
    const s = scene.current;
    if (!s) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = { x: e.clientX, y: e.clientY, t: s.transform, moved: false };
  };
  const onPointerMove = (e: ReactPointerEvent<HTMLCanvasElement>) => {
    const s = scene.current;
    const d = drag.current;
    if (!s) return;
    if (d) {
      const dx = e.clientX - d.x;
      const dy = e.clientY - d.y;
      if (Math.hypot(dx, dy) > 4) d.moved = true;
      if (d.moved) {
        s.transform = { ...d.t, x: d.t.x + dx, y: d.t.y + dy };
        draw.current();
      }
      return;
    }
    const n = nodeAt(e);
    const hover = n?.index ?? null;
    if (hover !== s.hover) {
      s.hover = hover;
      setTooltip(n ? (n.path ?? `${n.label} (not created)`) : null);
      draw.current();
    }
  };
  const onPointerUp = (e: ReactPointerEvent<HTMLCanvasElement>) => {
    const d = drag.current;
    drag.current = null;
    if (!d || d.moved) return;
    const n = nodeAt(e);
    if (n?.kind === "note" && n.path) openNote(n.path);
  };

  const toggle = (key: "showOrphans" | "showUnresolved" | "showAttachments") => setOptions((o) => ({ ...o, [key]: !o[key] }));
  const applyTag = (text: string) => {
    setTagText(text);
    const tag = text.trim() === "" ? null : text.trim();
    setOptions((o) => (o.tag === tag ? o : { ...o, tag }));
  };

  const text = useMemo(() => (graph ? summary(graph) : ""), [graph]);

  return (
    <div className="graph-panel" data-testid="graph-panel">
      <fieldset className="graph-filters">
        <legend className="sr-only">Graph filters</legend>
        <label>
          <input type="checkbox" checked={options.showOrphans} onChange={() => toggle("showOrphans")} /> Orphans
        </label>
        <label>
          <input type="checkbox" checked={options.showUnresolved} onChange={() => toggle("showUnresolved")} /> Unresolved
        </label>
        <label>
          <input type="checkbox" checked={options.showAttachments} onChange={() => toggle("showAttachments")} /> Attachments
        </label>
        <input type="search" className="graph-tag" aria-label="Only notes with this tag" placeholder="Tag" value={tagText} spellCheck={false} autoComplete="off" onChange={(e) => applyTag(e.target.value)} />
      </fieldset>
      {state.status === "no-vault" && <p className="muted ix-note">Open a vault to see its graph.</p>}
      {state.status === "error" && (
        <p role="alert" className="ix-note ix-error">
          {state.message}
        </p>
      )}
      <div ref={wrap} className="graph-canvas-wrap" hidden={state.status === "no-vault"}>
        <canvas
          ref={canvas}
          className="graph-canvas"
          role="img"
          aria-label={text ? `Graph of the vault: ${text}` : "Graph of the vault"}
          data-testid="graph-canvas"
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onPointerLeave={() => {
            const s = scene.current;
            if (s && s.hover !== null && !drag.current) {
              s.hover = null;
              setTooltip(null);
              draw.current();
            }
          }}
        />
      </div>
      <p className="graph-status muted" role="status" data-testid="graph-summary" data-nodes={graph?.nodes.length ?? 0} data-edges={graph?.edges.length ?? 0}>
        {tooltip ?? text}
      </p>
    </div>
  );
}

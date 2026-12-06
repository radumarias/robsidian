import { Fragment, useCallback, useRef } from "react";
import type { LayoutNode, SplitNode } from "../layout/model.ts";
import { useShell } from "../state/index.ts";
import { PaneView } from "./PaneView.tsx";
import { Resizer } from "./Resizer.tsx";
import { listPanes } from "../layout/model.ts";
import { useCompact } from "../state/compact.ts";

function SplitView({ node, single }: { node: SplitNode; single: boolean }) {
  const dispatch = useShell((s) => s.dispatch);
  const ref = useRef<HTMLDivElement>(null);
  const horizontal = node.direction === "row";

  const resize = useCallback(
    (index: number, deltaPx: number) => {
      const size = horizontal ? (ref.current?.clientWidth ?? 0) : (ref.current?.clientHeight ?? 0);
      if (size > 0) dispatch({ type: "resize", splitId: node.id, index, delta: deltaPx / size });
    },
    [dispatch, horizontal, node.id],
  );

  return (
    <div ref={ref} className={`split split-${node.direction}`} data-split-id={node.id}>
      {node.children.map((child, i) => (
        <Fragment key={child.id}>
          <div className="split-child" style={{ flexGrow: node.sizes[i], flexBasis: 0 }}>
            <TreeNode node={child} single={single} />
          </div>
          {i < node.children.length - 1 && (
            <Resizer
              axis={horizontal ? "x" : "y"}
              label={`Resize ${horizontal ? "panes" : "panes vertically"}`}
              value={(node.sizes[i] ?? 0) * 100}
              onDelta={(d) => resize(i, d)}
            />
          )}
        </Fragment>
      ))}
    </div>
  );
}

function TreeNode({ node, single }: { node: LayoutNode; single: boolean }) {
  return node.type === "pane" ? <PaneView pane={node} canClose={!single} /> : <SplitView node={node} single={false} />;
}

export function PaneTree() {
  const root = useShell((s) => s.layout.root);
  const focusedId = useShell((s) => s.layout.focusedPaneId);
  const compact = useCompact();
  const dispatch = useShell((s) => s.dispatch);
  if (compact && root.type !== "pane") {
    // Phone-sized (P5-09f): splits are kept in the layout but only the focused pane is shown.
    const panes = listPanes(root);
    const at = Math.max(0, panes.findIndex((p) => p.id === focusedId));
    const pane = panes[at];
    const next = panes[(at + 1) % panes.length];
    if (pane && next) return <PaneView key={pane.id} pane={pane} canClose nextPane={() => dispatch({ type: "focusPane", paneId: next.id })} />;
  }
  return <TreeNode node={root} single={root.type === "pane"} />;
}

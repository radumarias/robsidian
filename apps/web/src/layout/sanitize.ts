import { initialLayout, listPanes, MIN_FRACTION, type LayoutNode, type LayoutState } from "./model.ts";

const isObj = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null;
const str = (v: unknown): v is string => typeof v === "string" && v.length > 0;

function node(v: unknown, depth: number): LayoutNode | null {
  if (!isObj(v) || depth > 16 || !str(v["id"])) return null;
  if (v["type"] === "pane") {
    const tabs = (Array.isArray(v["tabs"]) ? v["tabs"] : []).flatMap((t: unknown) =>
      isObj(t) && str(t["id"]) && str(t["path"]) && typeof t["title"] === "string"
        ? [{ id: t["id"], path: t["path"], title: t["title"] }]
        : [],
    );
    const active = tabs.some((t) => t.id === v["activeTabId"]) ? (v["activeTabId"] as string) : (tabs[0]?.id ?? null);
    return { type: "pane", id: v["id"], tabs, activeTabId: active };
  }
  if (v["type"] === "split" && (v["direction"] === "row" || v["direction"] === "column")) {
    const children = (Array.isArray(v["children"]) ? v["children"] : []).flatMap((c: unknown) => {
      const n = node(c, depth + 1);
      return n ? [n] : [];
    });
    if (children.length === 0) return null;
    if (children.length === 1) return children[0] ?? null;
    const raw = Array.isArray(v["sizes"]) ? v["sizes"] : [];
    let sizes = children.map((_, i) => (typeof raw[i] === "number" && raw[i] > 0 ? (raw[i] as number) : 1));
    const total = sizes.reduce((a, b) => a + b, 0);
    sizes = sizes.map((s) => Math.max(MIN_FRACTION, s / total));
    const t2 = sizes.reduce((a, b) => a + b, 0);
    return { type: "split", id: v["id"], direction: v["direction"], children, sizes: sizes.map((s) => s / t2) };
  }
  return null;
}

/** Validate untrusted persisted layout; anything unusable falls back to the default layout. */
export function sanitizeLayout(v: unknown): LayoutState {
  if (!isObj(v)) return initialLayout();
  const root = node(v["root"], 0);
  if (!root) return initialLayout();
  const panes = listPanes(root);
  const ids = new Set<string>();
  for (const id of [...panes.map((p) => p.id), ...panes.flatMap((p) => p.tabs.map((t) => t.id))]) {
    if (ids.has(id)) return initialLayout();
    ids.add(id);
  }
  const focused = panes.some((p) => p.id === v["focusedPaneId"]) ? (v["focusedPaneId"] as string) : (panes[0]?.id ?? "");
  const nextId = typeof v["nextId"] === "number" && v["nextId"] > 1 ? Math.floor(v["nextId"]) : 1;
  // Keep the id counter ahead of any numeric suffix in use.
  const used = JSON.stringify(root).match(/"(?:pane|tab|split)-(\d+)"/g) ?? [];
  const maxSuffix = Math.max(0, ...used.map((m) => Number(m.replace(/\D/g, ""))));
  return { root, focusedPaneId: focused, nextId: Math.max(nextId, maxSuffix + 1) };
}

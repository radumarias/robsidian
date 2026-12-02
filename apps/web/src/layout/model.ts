/** Pure layout model: a tree of splits whose leaves are panes holding tabs. */

export interface Tab {
  id: string;
  /** Vault-relative path or any identifier the editor row understands. */
  path: string;
  title: string;
}

export interface PaneNode {
  type: "pane";
  id: string;
  tabs: Tab[];
  activeTabId: string | null;
}

export type SplitDirection = "row" | "column";

export interface SplitNode {
  type: "split";
  id: string;
  /** "row" lays children side by side, "column" stacks them. */
  direction: SplitDirection;
  children: LayoutNode[];
  /** Fractions of the available space, one per child, summing to 1. */
  sizes: number[];
}

export type LayoutNode = PaneNode | SplitNode;

export interface LayoutState {
  root: LayoutNode;
  focusedPaneId: string;
  nextId: number;
}

export const MIN_FRACTION = 0.1;

export function initialLayout(): LayoutState {
  return {
    root: { type: "pane", id: "pane-1", tabs: [], activeTabId: null },
    focusedPaneId: "pane-1",
    nextId: 2,
  };
}

export type LayoutAction =
  | { type: "openTab"; path: string; title: string; paneId?: string }
  | { type: "closeTab"; paneId: string; tabId: string }
  | { type: "activateTab"; paneId: string; tabId: string }
  | { type: "focusPane"; paneId: string }
  /** `copyActiveTab` opens the active note in the new pane too: one note in two editors. */
  | { type: "splitPane"; paneId: string; direction: SplitDirection; moveActiveTab?: boolean; copyActiveTab?: boolean }
  | { type: "closePane"; paneId: string }
  | { type: "resize"; splitId: string; index: number; delta: number }
  /** A file or folder moved: tabs for `from` (or inside it) follow it to `to`, and take the new title. */
  | { type: "renamePath"; from: string; to: string }
  /** A file or folder is gone: tabs for `path` (or inside it) close. */
  | { type: "closePath"; path: string };

export function findPane(node: LayoutNode, id: string): PaneNode | undefined {
  if (node.type === "pane") return node.id === id ? node : undefined;
  for (const c of node.children) {
    const hit = findPane(c, id);
    if (hit) return hit;
  }
  return undefined;
}

export function listPanes(node: LayoutNode): PaneNode[] {
  return node.type === "pane" ? [node] : node.children.flatMap(listPanes);
}

function mapPane(node: LayoutNode, id: string, fn: (p: PaneNode) => LayoutNode): LayoutNode {
  if (node.type === "pane") return node.id === id ? fn(node) : node;
  return { ...node, children: node.children.map((c) => mapPane(c, id, fn)) };
}

function mapSplit(node: LayoutNode, id: string, fn: (s: SplitNode) => SplitNode): LayoutNode {
  if (node.type === "pane") return node;
  const self = node.id === id ? fn(node) : node;
  return { ...self, children: self.children.map((c) => mapSplit(c, id, fn)) };
}

/** Remove a pane; a split left with one child is replaced by that child, same-direction splits are flattened. */
function removePane(node: LayoutNode, id: string): LayoutNode | null {
  if (node.type === "pane") return node.id === id ? null : node;
  const kept: LayoutNode[] = [];
  const sizes: number[] = [];
  node.children.forEach((c, i) => {
    const r = removePane(c, id);
    if (r) {
      kept.push(r);
      sizes.push(node.sizes[i] ?? 0);
    }
  });
  if (kept.length === 0) return null;
  if (kept.length === 1) return kept[0] ?? null;
  const total = sizes.reduce((a, b) => a + b, 0) || 1;
  return { ...node, children: kept, sizes: sizes.map((s) => s / total) };
}

function nearestPaneId(state: LayoutState, preferred: string): string {
  return findPane(state.root, preferred) ? preferred : (listPanes(state.root)[0]?.id ?? preferred);
}

const under = (path: string, root: string): boolean => path === root || path.startsWith(`${root}/`);

const noteTitle = (path: string): string => (path.slice(path.lastIndexOf("/") + 1) || path).replace(/\.md$/i, "");

function mapTabs(node: LayoutNode, fn: (p: PaneNode) => PaneNode): LayoutNode {
  return node.type === "pane" ? fn(node) : { ...node, children: node.children.map((c) => mapTabs(c, fn)) };
}

export function layoutReducer(state: LayoutState, action: LayoutAction): LayoutState {
  switch (action.type) {
    case "openTab": {
      const paneId = nearestPaneId(state, action.paneId ?? state.focusedPaneId);
      const pane = findPane(state.root, paneId);
      if (!pane) return state;
      // Reuse an existing tab for the same path anywhere in the tree.
      const existing = listPanes(state.root).find((p) => p.tabs.some((t) => t.path === action.path));
      if (existing) {
        const tab = existing.tabs.find((t) => t.path === action.path);
        return {
          ...state,
          root: mapPane(state.root, existing.id, (p) => ({ ...p, activeTabId: tab?.id ?? p.activeTabId })),
          focusedPaneId: existing.id,
        };
      }
      const tab: Tab = { id: `tab-${state.nextId}`, path: action.path, title: action.title };
      return {
        root: mapPane(state.root, paneId, (p) => ({ ...p, tabs: [...p.tabs, tab], activeTabId: tab.id })),
        focusedPaneId: paneId,
        nextId: state.nextId + 1,
      };
    }
    case "closeTab": {
      return {
        ...state,
        root: mapPane(state.root, action.paneId, (p) => {
          const i = p.tabs.findIndex((t) => t.id === action.tabId);
          if (i < 0) return p;
          const tabs = p.tabs.filter((t) => t.id !== action.tabId);
          const activeTabId =
            p.activeTabId === action.tabId ? (tabs[Math.min(i, tabs.length - 1)]?.id ?? null) : p.activeTabId;
          return { ...p, tabs, activeTabId };
        }),
      };
    }
    case "activateTab":
      return {
        ...state,
        root: mapPane(state.root, action.paneId, (p) =>
          p.tabs.some((t) => t.id === action.tabId) ? { ...p, activeTabId: action.tabId } : p,
        ),
        focusedPaneId: findPane(state.root, action.paneId) ? action.paneId : state.focusedPaneId,
      };
    case "focusPane":
      return findPane(state.root, action.paneId) ? { ...state, focusedPaneId: action.paneId } : state;
    case "splitPane": {
      const pane = findPane(state.root, action.paneId);
      if (!pane) return state;
      const newId = `pane-${state.nextId}`;
      let nextId = state.nextId + 1;
      let source: PaneNode = pane;
      let fresh: PaneNode = { type: "pane", id: newId, tabs: [], activeTabId: null };
      const active = pane.tabs.find((t) => t.id === pane.activeTabId);
      if (action.moveActiveTab && active) {
        source = {
          ...pane,
          tabs: pane.tabs.filter((t) => t.id !== active.id),
        };
        source.activeTabId = source.tabs[0]?.id ?? null;
        fresh = { ...fresh, tabs: [active], activeTabId: active.id };
      } else if (action.copyActiveTab && active) {
        const copy: Tab = { ...active, id: `tab-${nextId++}` };
        fresh = { ...fresh, tabs: [copy], activeTabId: copy.id };
      }
      const splitId = `split-${nextId++}`;
      const replace = (): LayoutNode => ({
        type: "split",
        id: splitId,
        direction: action.direction,
        children: [source, fresh],
        sizes: [0.5, 0.5],
      });
      return { root: mapPane(state.root, pane.id, replace), focusedPaneId: newId, nextId };
    }
    case "closePane": {
      if (listPanes(state.root).length <= 1) return state;
      const root = removePane(state.root, action.paneId);
      if (!root) return state;
      const next = { ...state, root };
      return { ...next, focusedPaneId: nearestPaneId(next, state.focusedPaneId) };
    }
    case "renamePath": {
      if (action.from === action.to) return state;
      return {
        ...state,
        root: mapTabs(state.root, (p) => {
          if (!p.tabs.some((t) => under(t.path, action.from))) return p;
          const tabs = p.tabs.map((t) => {
            if (!under(t.path, action.from)) return t;
            const path = action.to + t.path.slice(action.from.length);
            return { ...t, path, title: noteTitle(path) };
          });
          return { ...p, tabs };
        }),
      };
    }
    case "closePath": {
      return {
        ...state,
        root: mapTabs(state.root, (p) => {
          if (!p.tabs.some((t) => under(t.path, action.path))) return p;
          const tabs = p.tabs.filter((t) => !under(t.path, action.path));
          const i = p.tabs.findIndex((t) => t.id === p.activeTabId);
          const stillActive = tabs.some((t) => t.id === p.activeTabId);
          const before = p.tabs.slice(0, Math.max(i, 0)).filter((t) => tabs.includes(t)).length;
          return { ...p, tabs, activeTabId: stillActive ? p.activeTabId : (tabs[Math.min(before, tabs.length - 1)]?.id ?? null) };
        }),
      };
    }
    case "resize": {
      return {
        ...state,
        root: mapSplit(state.root, action.splitId, (s) => {
          const a = s.sizes[action.index];
          const b = s.sizes[action.index + 1];
          if (a === undefined || b === undefined) return s;
          const pair = a + b;
          const na = Math.min(pair - MIN_FRACTION, Math.max(MIN_FRACTION, a + action.delta));
          const sizes = [...s.sizes];
          sizes[action.index] = na;
          sizes[action.index + 1] = pair - na;
          return { ...s, sizes };
        }),
      };
    }
  }
}

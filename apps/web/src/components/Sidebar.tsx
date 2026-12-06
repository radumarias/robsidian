import type { SidebarSide } from "../state/shell.ts";
import { getPanel, panelsFor } from "../panels/registry.tsx";
import { useShell } from "../state/index.ts";
import { Resizer } from "./Resizer.tsx";
import { useEffect, useRef } from "react";
import { useCompact, useDrawer } from "../state/compact.ts";

export function Sidebar({ side }: { side: SidebarSide }) {
  const sb = useShell((s) => s.sidebars[side]);
  const setActivePanel = useShell((s) => s.setActivePanel);
  const toggle = useShell((s) => s.toggleSidebar);
  const setWidth = useShell((s) => s.setSidebarWidth);
  const panels = panelsFor(side);
  const active = getPanel(sb.activePanelId) ?? panels[0];
  const label = side === "left" ? "Left sidebar" : "Right sidebar";
  const compact = useCompact();
  const drawerOpen = useDrawer((s) => s.open === side);
  const closeDrawer = useDrawer((s) => s.close);
  const drawerRef = useRef<HTMLElement>(null);

  // An opened drawer takes the focus (its selected panel button) and gives it back to its title bar button when it closes.
  useEffect(() => {
    if (!compact || !drawerOpen) return;
    const drawer = drawerRef.current;
    drawer?.querySelector<HTMLElement>(".drawer-panels [aria-pressed=true]")?.focus();
    return () => {
      const el = document.activeElement;
      if (!el || el === document.body || drawer?.contains(el) || !el.isConnected) document.querySelector<HTMLElement>(`[data-testid=drawer-${side}-toggle]`)?.focus();
    };
  }, [compact, drawerOpen, side]);

  if (compact) {
    // Phone-sized (P5-09f): a drawer over the editor, opened from the title bar. The panel
    // buttons run along its top; no resizer.
    if (!drawerOpen) return null;
    return (
      <>
        <div className="drawer-backdrop" data-testid="drawer-backdrop" aria-hidden="true" onClick={closeDrawer} />
        <aside
          ref={drawerRef}
          className={`sidebar drawer drawer-${side}`}
          aria-label={label}
          data-testid={`drawer-${side}`}
          onKeyDown={(e) => {
            // Escape closes the drawer, unless a field inside handled it (a rename is cancelled first).
            if (e.key !== "Escape" || e.defaultPrevented || e.target instanceof HTMLInputElement) return;
            e.preventDefault();
            closeDrawer();
          }}
        >
          <div className="drawer-bar">
            <div className="drawer-panels" role="toolbar" aria-label={`${label} panels`}>
              {panels.map((p) => (
                <button
                  key={p.id}
                  type="button"
                  className={`icon-btn${active?.id === p.id ? " icon-btn-on" : ""}`}
                  aria-label={p.title}
                  aria-pressed={active?.id === p.id}
                  title={p.title}
                  // Only the panel changes: the wide layout's collapsed state is left as it was.
                  onClick={() => useShell.setState((s) => ({ sidebars: { ...s.sidebars, [side]: { ...s.sidebars[side], activePanelId: p.id } } }))}
                >
                  {p.icon}
                </button>
              ))}
            </div>
            <button type="button" className="icon-btn" aria-label={`Close ${label.toLowerCase()}`} onClick={closeDrawer}>
              ×
            </button>
          </div>
          <h2 className="sidebar-title">{active?.title}</h2>
          <div className="sidebar-body">{active?.render()}</div>
        </aside>
      </>
    );
  }

  const ribbon = (
    <div className="ribbon" role="toolbar" aria-label={`${label} panels`} aria-orientation="vertical">
      <button
        type="button"
        className="icon-btn"
        aria-label={`${sb.collapsed ? "Show" : "Hide"} ${label.toLowerCase()}`}
        aria-expanded={!sb.collapsed}
        title={`${sb.collapsed ? "Show" : "Hide"} ${label.toLowerCase()}`}
        onClick={() => toggle(side)}
      >
        {side === "left" ? "◧" : "◨"}
      </button>
      {panels.map((p) => (
        <button
          key={p.id}
          type="button"
          className={`icon-btn${!sb.collapsed && active?.id === p.id ? " icon-btn-on" : ""}`}
          aria-label={p.title}
          aria-pressed={!sb.collapsed && active?.id === p.id}
          title={p.title}
          onClick={() => setActivePanel(side, p.id)}
        >
          {p.icon}
        </button>
      ))}
    </div>
  );

  const body = !sb.collapsed && (
    <aside className="sidebar" aria-label={label} style={{ width: sb.width }}>
      <h2 className={`sidebar-title${active?.id === "files" || active?.id === "projects" ? " sr-only" : ""}`}>{active?.title}</h2>
      <div className="sidebar-body">{active?.render()}</div>
    </aside>
  );
  const resizer = !sb.collapsed && (
    <Resizer
      axis="x"
      label={`Resize ${label.toLowerCase()}`}
      value={sb.width}
      // Left sidebar grows to the right, right sidebar grows to the left.
      onDelta={(d) => setWidth(side, sb.width + (side === "left" ? d : -d))}
    />
  );

  return side === "left" ? (
    <>
      {ribbon}
      {body}
      {resizer}
    </>
  ) : (
    <>
      {resizer}
      {body}
      {ribbon}
    </>
  );
}

import type { SidebarSide } from "../state/shell.ts";
import { getPanel, panelsFor } from "../panels/registry.tsx";
import { useShell } from "../state/index.ts";
import { Resizer } from "./Resizer.tsx";

export function Sidebar({ side }: { side: SidebarSide }) {
  const sb = useShell((s) => s.sidebars[side]);
  const setActivePanel = useShell((s) => s.setActivePanel);
  const toggle = useShell((s) => s.toggleSidebar);
  const setWidth = useShell((s) => s.setSidebarWidth);
  const panels = panelsFor(side);
  const active = getPanel(sb.activePanelId) ?? panels[0];
  const label = side === "left" ? "Left sidebar" : "Right sidebar";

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

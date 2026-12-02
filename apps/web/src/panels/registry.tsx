import type { ReactNode } from "react";
import type { SidebarSide } from "../state/shell.ts";

/** A sidebar panel. Later rows register real ones (file tree, search, tags, backlinks, outline). */
export interface PanelDefinition {
  id: string;
  title: string;
  /** Short glyph for the ribbon button. */
  icon: string;
  side: SidebarSide;
  render: () => ReactNode;
}

/**
 * A view that opens in a tab in place of the editor, picked by the tab's `path`. Panels live
 * in a sidebar; a view has a whole pane. Register one with `registerView`.
 */
export interface ViewDefinition {
  /** The tab path that selects this view, such as `robsidian:paste-note`. */
  path: string;
  title: string;
  render: () => ReactNode;
}

/** Context handed to an editor view; P1-05 replaces the placeholder with CodeMirror. */
export interface EditorViewProps {
  path: string;
  title: string;
}

export interface FileEntry {
  path: string;
  title: string;
}

/** Sample vault entries until the file tree (P1-08b) lands. */
export const SAMPLE_FILES: FileEntry[] = [
  { path: "Welcome.md", title: "Welcome" },
  { path: "Daily/2026-12-02.md", title: "2026-12-02" },
  { path: "Projects/Robsidian.md", title: "Robsidian" },
  { path: "Ideas.md", title: "Ideas" },
];

const registry = new Map<string, PanelDefinition>();

const views = new Map<string, ViewDefinition>();

export function registerView(view: ViewDefinition): void {
  views.set(view.path, view);
}

export function getView(path: string): ViewDefinition | undefined {
  return views.get(path);
}

export function registerPanel(panel: PanelDefinition): void {
  registry.set(panel.id, panel);
}

export function panelsFor(side: SidebarSide): PanelDefinition[] {
  return [...registry.values()].filter((p) => p.side === side);
}

export function getPanel(id: string | null): PanelDefinition | undefined {
  return id ? registry.get(id) : undefined;
}

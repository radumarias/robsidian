import { useRef } from "react";
import type { PaneNode } from "../layout/model.ts";
import { useShell } from "../state/index.ts";
import { getView } from "../panels/registry.tsx";
import { confirmClose } from "../singlefile/close.ts";
import { useDirty } from "../singlefile/hooks.ts";
import { StarButton } from "../panels/StarButton.tsx";
import { isViewPath } from "../views/paths.ts";
import { NoteView } from "../kanban/NoteView.tsx";
import { useCompact } from "../state/compact.ts";

/** `nextPane`: on a phone-sized screen, where only one pane shows, moves to the next pane of a split. */
export function PaneView({ pane, canClose, nextPane }: { pane: PaneNode; canClose: boolean; nextPane?: () => void }) {
  const compact = useCompact();
  const dispatch = useShell((s) => s.dispatch);
  const focused = useShell((s) => s.layout.focusedPaneId === pane.id);
  const tabRefs = useRef(new Map<string, HTMLElement>());
  const active = pane.tabs.find((t) => t.id === pane.activeTabId);

  const closeTab = (tabId: string) => {
    if (confirmClose(useShell.getState().layout, pane.id, [tabId])) dispatch({ type: "closeTab", paneId: pane.id, tabId });
  };

  const moveTo = (index: number) => {
    const tab = pane.tabs[(index + pane.tabs.length) % pane.tabs.length];
    if (!tab) return;
    dispatch({ type: "activateTab", paneId: pane.id, tabId: tab.id });
    tabRefs.current.get(tab.id)?.focus();
  };

  return (
    <section
      className={`pane${focused ? " pane-focused" : ""}`}
      aria-label={`Pane ${pane.id}`}
      data-pane-id={pane.id}
      onPointerDownCapture={() => dispatch({ type: "focusPane", paneId: pane.id })}
    >
      <div className="tabbar">
        <div role="tablist" aria-label="Open notes" className="tablist">
          {pane.tabs.map((tab, i) => {
            const selected = tab.id === pane.activeTabId;
            return (
              <div key={tab.id} className={`tab${selected ? " tab-active" : ""}`}>
                <button
                  type="button"
                  role="tab"
                  id={`${tab.id}-tab`}
                  aria-selected={selected}
                  aria-controls={`${pane.id}-panel`}
                  tabIndex={selected ? 0 : -1}
                  ref={(el) => {
                    if (el) tabRefs.current.set(tab.id, el);
                    else tabRefs.current.delete(tab.id);
                  }}
                  className="tab-label"
                  onClick={() => dispatch({ type: "activateTab", paneId: pane.id, tabId: tab.id })}
                  onAuxClick={(e) => {
                    if (e.button === 1) closeTab(tab.id);
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "ArrowRight") moveTo(i + 1);
                    else if (e.key === "ArrowLeft") moveTo(i - 1);
                    else if (e.key === "Home") moveTo(0);
                    else if (e.key === "End") moveTo(pane.tabs.length - 1);
                    else if (e.key === "Delete") closeTab(tab.id);
                    else return;
                    e.preventDefault();
                  }}
                >
                  {tab.title}
                  <DirtyDot path={tab.path} />
                </button>
                {!isViewPath(tab.path) && <StarButton path={tab.path} title={tab.title} className="icon-btn tab-star" mouseOnly />}
                <button
                  type="button"
                  className="icon-btn tab-close"
                  aria-label={`Close ${tab.title}`}
                  tabIndex={-1}
                  // A mouse shortcut: a tablist may hold only tabs, and the keyboard closes the tab with Delete.
                  aria-hidden="true"
                  onClick={() => closeTab(tab.id)}
                >
                  ×
                </button>
              </div>
            );
          })}
        </div>
        <div className="pane-actions">
          {nextPane && (
            <button type="button" className="icon-btn" aria-label="Next pane" title="Next pane" onClick={nextPane}>
              ⇆
            </button>
          )}
          {!compact && (
            <>
              <button
                type="button"
                className="icon-btn"
                aria-label="Split right"
                title="Split right"
                onClick={() => dispatch({ type: "splitPane", paneId: pane.id, direction: "row" })}
              >
                ◫
              </button>
              <button
                type="button"
                className="icon-btn"
                aria-label="Split down"
                title="Split down"
                onClick={() => dispatch({ type: "splitPane", paneId: pane.id, direction: "column" })}
              >
                ⬓
              </button>
            </>
          )}
          {canClose && (
            <button
              type="button"
              className="icon-btn"
              aria-label="Close pane"
              title="Close pane"
              onClick={() => {
                if (confirmClose(useShell.getState().layout, pane.id, pane.tabs.map((t) => t.id))) dispatch({ type: "closePane", paneId: pane.id });
              }}
            >
              ×
            </button>
          )}
        </div>
      </div>
      <div role="tabpanel" id={`${pane.id}-panel`} aria-labelledby={active ? `${active.id}-tab` : undefined} className="pane-body">
        {active ? (
          (getView(active.path)?.render() ?? <NoteView key={active.path} path={active.path} title={active.title} />)
        ) : (
          <div className="pane-empty muted">No note open. Pick one from the sidebar.</div>
        )}
      </div>
    </section>
  );
}

/** A dot after the tab title while a single file has unsaved edits. */
function DirtyDot({ path }: { path: string }) {
  const dirty = useDirty(path);
  if (!dirty) return null;
  return (
    <span className="tab-dirty" role="img" aria-label="unsaved changes" data-testid="dirty-indicator">
      {" ●"}
    </span>
  );
}

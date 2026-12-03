import { useCallback, useEffect, useRef, useState, type RefObject } from "react";

/**
 * Above this many visible rows the tree renders only the rows near the view, with spacers for
 * the rest. With every folder of a 5,000-note vault expanded, rendering all rows took 235 ms to
 * collapse one folder (P1-16b, docs/design/performance.md). Below it every row is in the DOM.
 */
export const VIRTUAL_FROM = 300;
/** Rows rendered above and below the view, so a quick scroll does not show the spacer. */
const OVERSCAN = 30;
const DEFAULT_ROW_HEIGHT = 28;

export interface RowWindow {
  /** First rendered row. */
  start: number;
  /** One past the last rendered row. */
  end: number;
  /** The height every row is taken to have, measured from a rendered row. */
  rowHeight: number;
  /** Scroll so that row `index` is in view (it is rendered on the next render). */
  scrollToRow(index: number): void;
}

interface View {
  /** Whether a scrolling ancestor was found; until the first measure, `null`. */
  scrolls: boolean | null;
  top: number;
  height: number;
  /** Where the tree starts inside its scrolling ancestor's content. */
  offset: number;
  rowHeight: number;
}

/** The nearest ancestor of `el` that scrolls vertically. */
function scrollParent(el: HTMLElement | null): HTMLElement | null {
  for (let p = el?.parentElement ?? null; p; p = p.parentElement) {
    const overflow = getComputedStyle(p).overflowY;
    if (overflow === "auto" || overflow === "scroll") return p;
  }
  return null;
}

/** Which of `count` rows of the element at `ref` to render: all of them, or the ones near the view. */
export function useRowWindow(ref: RefObject<HTMLElement | null>, count: number): RowWindow {
  const virtual = count > VIRTUAL_FROM;
  const [view, setView] = useState<View>({ scrolls: null, top: 0, height: 0, offset: 0, rowHeight: DEFAULT_ROW_HEIGHT });
  const scroller = useRef<HTMLElement | null>(null);

  const measure = useCallback(() => {
    const el = ref.current;
    const sc = scroller.current;
    if (!el || !sc) return;
    const row = el.querySelector<HTMLElement>(".tree-row");
    const rowHeight = row?.offsetHeight || DEFAULT_ROW_HEIGHT;
    const offset = el.getBoundingClientRect().top - sc.getBoundingClientRect().top + sc.scrollTop;
    const next = { scrolls: true, top: sc.scrollTop, height: sc.clientHeight, offset, rowHeight };
    setView((v) =>
      v.scrolls && v.top === next.top && v.height === next.height && v.offset === next.offset && v.rowHeight === next.rowHeight ? v : next,
    );
  }, [ref]);

  useEffect(() => {
    if (!virtual) return;
    const sc = scrollParent(ref.current);
    scroller.current = sc;
    if (!sc) {
      setView((v) => (v.scrolls === false ? v : { ...v, scrolls: false }));
      return;
    }
    measure();
    sc.addEventListener("scroll", measure, { passive: true });
    const resize = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    resize?.observe(sc);
    return () => {
      sc.removeEventListener("scroll", measure);
      resize?.disconnect();
      scroller.current = null;
    };
  }, [ref, virtual, measure]);

  const scrollToRow = useCallback(
    (index: number) => {
      const sc = scroller.current;
      if (!sc || index < 0) return;
      sc.scrollTop = Math.max(0, view.offset + index * view.rowHeight - sc.clientHeight / 2);
      measure();
    },
    [view.offset, view.rowHeight, measure],
  );

  if (!virtual || view.scrolls === false) return { start: 0, end: count, rowHeight: view.rowHeight, scrollToRow };
  // Before the first measure: the first rows, as many as a tall sidebar shows.
  if (view.scrolls === null) return { start: 0, end: Math.min(count, 3 * OVERSCAN), rowHeight: view.rowHeight, scrollToRow };
  const first = Math.floor((view.top - view.offset) / view.rowHeight);
  const shown = Math.ceil(view.height / view.rowHeight);
  const start = Math.max(0, Math.min(count, first - OVERSCAN));
  const end = Math.max(start, Math.min(count, first + shown + OVERSCAN));
  return { start, end, rowHeight: view.rowHeight, scrollToRow };
}

import { useCallback, useRef } from "react";

/** Pointer drag reporting the incremental delta (px) along one axis since the previous move. */
export function useDrag(axis: "x" | "y", onDelta: (delta: number) => void) {
  const last = useRef(0);
  const onPointerDown = useCallback(
    (e: React.PointerEvent<HTMLElement>) => {
      e.preventDefault();
      const el = e.currentTarget;
      el.setPointerCapture(e.pointerId);
      last.current = axis === "x" ? e.clientX : e.clientY;
    },
    [axis],
  );
  const onPointerMove = useCallback(
    (e: React.PointerEvent<HTMLElement>) => {
      if (!e.currentTarget.hasPointerCapture(e.pointerId)) return;
      const pos = axis === "x" ? e.clientX : e.clientY;
      onDelta(pos - last.current);
      last.current = pos;
    },
    [axis, onDelta],
  );
  return { onPointerDown, onPointerMove };
}

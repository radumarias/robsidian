import { useDrag } from "./useDrag.ts";

interface Props {
  /** "x" resizes horizontally (a vertical bar), "y" vertically. */
  axis: "x" | "y";
  label: string;
  value?: number;
  onDelta: (delta: number) => void;
  /** Pixels moved per arrow key press. */
  step?: number;
}

export function Resizer({ axis, label, value, onDelta, step = 16 }: Props) {
  const drag = useDrag(axis, onDelta);
  const [dec, inc] = axis === "x" ? ["ArrowLeft", "ArrowRight"] : ["ArrowUp", "ArrowDown"];
  return (
    <div
      role="separator"
      tabIndex={0}
      aria-label={label}
      aria-orientation={axis === "x" ? "vertical" : "horizontal"}
      aria-valuenow={value === undefined ? undefined : Math.round(value)}
      className={`resizer resizer-${axis}`}
      {...drag}
      onKeyDown={(e) => {
        if (e.key === dec) onDelta(-step);
        else if (e.key === inc) onDelta(step);
        else return;
        e.preventDefault();
      }}
    />
  );
}

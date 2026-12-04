import { useEffect, useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";

/** `text` with the characters at `positions` marked. */
export function Highlight({ text, positions }: { text: string; positions: readonly number[] }) {
  if (positions.length === 0) return <>{text}</>;
  const marked = new Set(positions);
  const out: ReactNode[] = [];
  let run = "";
  let on = false;
  const flush = () => {
    if (run) out.push(on ? <mark key={out.length}>{run}</mark> : run);
    run = "";
  };
  [...text].forEach((ch, i) => {
    const m = marked.has(i);
    if (m !== on) {
      flush();
      on = m;
    }
    run += ch;
  });
  flush();
  return <>{out}</>;
}

export interface PickerProps<T> {
  label: string;
  placeholder: string;
  testId: string;
  query: string;
  onQuery: (q: string) => void;
  items: readonly T[];
  itemKey: (item: T) => string;
  render: (item: T) => ReactNode;
  /** Enter, or a click. `shift` is true for Shift-Enter. */
  onChoose: (item: T | undefined, shift: boolean) => void;
  onClose: () => void;
  empty: ReactNode;
  footer?: ReactNode;
}

/**
 * A keyboard-first picker in a modal overlay: type to filter, Up and Down to move, Enter to
 * choose, Escape to close. Focus goes back to where it was when a choice is made or it closes.
 */
export function Picker<T>({ label, placeholder, testId, query, onQuery, items, itemKey, render, onChoose, onClose, empty, footer }: PickerProps<T>) {
  const [index, setIndex] = useState(0);
  const list = useRef<HTMLUListElement>(null);
  // Read while rendering: the input's `autoFocus` has moved the focus by the time an effect runs.
  const [before] = useState<{ current: Element | null }>(() => ({ current: typeof document === "undefined" ? null : document.activeElement }));
  const id = useId();

  const current = Math.min(index, Math.max(0, items.length - 1));
  useEffect(() => {
    list.current?.children[current]?.scrollIntoView?.({ block: "nearest" });
  }, [current, items]);

  const giveFocusBack = () => {
    const el = before.current;
    if (el instanceof HTMLElement && el.isConnected) el.focus();
  };
  const close = () => {
    giveFocusBack();
    onClose();
  };
  const choose = (item: T | undefined, shift: boolean) => {
    giveFocusBack();
    onChoose(item, shift);
  };

  const onKeyDown = (e: KeyboardEvent) => {
    const n = items.length;
    if (e.key === "ArrowDown" || (e.ctrlKey && e.key === "n")) setIndex((current + 1) % Math.max(n, 1));
    else if (e.key === "ArrowUp" || (e.ctrlKey && e.key === "p")) setIndex((current - 1 + n) % Math.max(n, 1));
    else if (e.key === "PageDown") setIndex(Math.min(n - 1, current + 8));
    else if (e.key === "PageUp") setIndex(Math.max(0, current - 8));
    else if (e.key === "Enter" && !e.nativeEvent.isComposing) choose(items[current], e.shiftKey);
    else if (e.key === "Escape") close();
    else return;
    e.preventDefault();
    e.stopPropagation();
  };

  return (
    <div className="picker-backdrop" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className="picker" role="dialog" aria-modal="true" aria-label={label} data-testid={testId}>
        <input
          className="picker-input"
          role="combobox"
          aria-expanded="true"
          aria-controls={`${id}-list`}
          aria-activedescendant={items.length ? `${id}-${current}` : undefined}
          aria-label={label}
          placeholder={placeholder}
          autoFocus
          spellCheck={false}
          autoComplete="off"
          value={query}
          data-testid={`${testId}-input`}
          onChange={(e) => {
            onQuery(e.target.value);
            setIndex(0);
          }}
          onKeyDown={onKeyDown}
        />
        {items.length === 0 ? (
          <p className="picker-empty muted">{empty}</p>
        ) : (
          <ul className="picker-list" role="listbox" id={`${id}-list`} aria-label={`${label} results`} ref={list}>
            {items.map((item, i) => (
              <li
                key={itemKey(item)}
                id={`${id}-${i}`}
                role="option"
                aria-selected={i === current}
                className={`picker-item${i === current ? " picker-item-on" : ""}`}
                onMouseMove={() => i !== current && setIndex(i)}
                onMouseDown={(e) => e.preventDefault()}
                onClick={(e) => choose(item, e.shiftKey)}
              >
                {render(item)}
              </li>
            ))}
          </ul>
        )}
        {footer && <div className="picker-footer muted">{footer}</div>}
      </div>
    </div>
  );
}

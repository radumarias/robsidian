import { isBookmarked } from "../bookmarks/model.ts";
import { useBookmarks } from "../state/vaultData.ts";

/** Star toggle for a note: a favourite is a top-level file bookmark. */
export function StarButton({ path, title, className = "icon-btn", mouseOnly = false }: { path: string; title: string; className?: string; mouseOnly?: boolean }) {
  const starred = useBookmarks((s) => isBookmarked(s.doc, path));
  const toggle = useBookmarks((s) => s.toggleFavourite);
  const label = `${starred ? "Remove bookmark" : "Bookmark"} ${title}`;
  return (
    <button
      type="button"
      className={`${className} star${starred ? " star-on" : ""}`}
      aria-label={label}
      aria-pressed={starred}
      title={label}
      tabIndex={-1}
      // In a tab strip the star is a mouse shortcut, hidden from assistive technology because a tablist may hold only tabs;
      // the keyboard has the "Bookmarks: Bookmark this note" command.
      aria-hidden={mouseOnly || undefined}
      onClick={() => toggle(path)}
    >
      {starred ? "★" : "☆"}
    </button>
  );
}

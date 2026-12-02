import { isBookmarked } from "../bookmarks/model.ts";
import { useBookmarks } from "../state/vaultData.ts";

/** Star toggle for a note: a favourite is a top-level file bookmark. */
export function StarButton({ path, title, className = "icon-btn" }: { path: string; title: string; className?: string }) {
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
      onClick={() => toggle(path)}
    >
      {starred ? "★" : "☆"}
    </button>
  );
}

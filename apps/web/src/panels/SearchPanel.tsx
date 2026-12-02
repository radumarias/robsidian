import { useEffect, useRef, type KeyboardEvent } from "react";
import { snippetSegments } from "../search/model.ts";
import { search, useSearch } from "../search/instance.ts";
import { openHit } from "../search/reveal.ts";
import { vaultSession } from "../vault/instance.ts";

const rowId = (i: number) => `search-hit-${i}`;

export function SearchPanel() {
  const query = useSearch((s) => s.query);
  const status = useSearch((s) => s.status);
  const groups = useSearch((s) => s.groups);
  const answered = useSearch((s) => s.answered);
  const error = useSearch((s) => s.error);
  const selected = useSearch((s) => s.selected);
  const focusPending = useSearch((s) => s.focusPending);
  const input = useRef<HTMLInputElement>(null);

  // Re-run on index changes (not by polling), and once now: the vault may have changed while
  // the panel was hidden. Another vault empties the results.
  useEffect(() => {
    const stop = search.attach();
    search.refresh();
    const unwatch = vaultSession.use.subscribe((s, prev) => {
      if (s.phase.phase !== prev.phase.phase && s.phase.phase !== "open") search.reset();
    });
    return () => {
      stop();
      unwatch();
    };
  }, []);

  useEffect(() => {
    if (!focusPending) return;
    input.current?.focus();
    input.current?.select();
    search.focusDone();
  }, [focusPending]);

  useEffect(() => {
    document.getElementById(rowId(selected))?.scrollIntoView({ block: "nearest" });
  }, [selected]);

  const open = (i: number) => {
    const g = groups[i];
    if (!g) return;
    search.select(i);
    void openHit(g.path, query);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      search.move(e.key === "ArrowDown" ? 1 : -1);
    } else if (e.key === "Enter") {
      e.preventDefault();
      if (selected >= 0) open(selected);
      else if (groups.length > 0) open(0);
      else search.search(query);
    } else if (e.key === "Escape" && query) {
      e.preventDefault();
      search.search("");
    }
  };

  return (
    <div className="search-panel" data-testid="search-panel">
      <input
        ref={input}
        type="search"
        className="search-input"
        aria-label="Search the vault"
        placeholder="Search"
        value={query}
        role="combobox"
        aria-expanded={groups.length > 0}
        aria-controls="search-results"
        aria-activedescendant={selected >= 0 ? rowId(selected) : undefined}
        spellCheck={false}
        autoComplete="off"
        onChange={(e) => search.setQuery(e.target.value)}
        onKeyDown={onKeyDown}
      />
      <p className="search-status muted" role="status" data-testid="search-count">
        {status === "loading" && "Searching…"}
        {status === "done" && (groups.length === 0 ? "No results" : `${groups.length} ${groups.length === 1 ? "result" : "results"}`)}
        {status === "idle" && "Type to search the vault's notes."}
      </p>
      {status === "error" && (
        <p role="alert" className="search-error">
          Search failed: {error}
        </p>
      )}
      <ul id="search-results" className="search-results" data-answered={answered} role="listbox" aria-label="Search results">
        {groups.map((g, i) => (
          <li
            key={g.path}
            id={rowId(i)}
            role="option"
            aria-selected={i === selected}
            className={`search-hit${i === selected ? " selected" : ""}`}
            data-path={g.path}
            onClick={() => open(i)}
          >
            <span className="search-hit-title">{g.title}</span>
            <span className="search-hit-path muted">{g.path}</span>
            {g.snippets.map((sn, k) => (
              <span key={k} className="search-hit-snippet">
                {snippetSegments(sn).map((seg, j) => (seg.mark ? <mark key={j}>{seg.text}</mark> : <span key={j}>{seg.text}</span>))}
              </span>
            ))}
          </li>
        ))}
      </ul>
    </div>
  );
}

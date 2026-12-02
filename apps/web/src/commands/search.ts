import { fuzzyMatch } from "./fuzzy.ts";
import { availableCommands, recentCommandIds, type Command } from "./registry.ts";

export interface CommandResult {
  command: Command;
  /** Indexes in `command.name` to highlight. */
  positions: number[];
  score: number;
}

/** Recent commands get this much on top of the match score, most recent most. */
const RECENT_BOOST = 12;

/**
 * The commands the palette lists for `query`. With no query: recent commands first, then the
 * rest by name. With a query: best fuzzy match first, recent commands winning close calls.
 */
export function searchCommands(query: string): CommandResult[] {
  const recent = recentCommandIds();
  const rank = (id: string) => {
    const i = recent.indexOf(id);
    return i < 0 ? -1 : i;
  };
  const results: CommandResult[] = [];
  for (const command of availableCommands()) {
    const m = fuzzyMatch(query, command.name);
    if (!m) continue;
    const r = rank(command.id);
    results.push({ command, positions: m.positions, score: m.score + (r < 0 ? 0 : RECENT_BOOST * (1 - r / (recent.length + 1))) });
  }
  if (query.trim() === "") {
    return results.sort((a, b) => {
      const ra = rank(a.command.id);
      const rb = rank(b.command.id);
      if (ra >= 0 || rb >= 0) return ra < 0 ? 1 : rb < 0 ? -1 : ra - rb;
      return a.command.name.localeCompare(b.command.name);
    });
  }
  return results.sort((a, b) => b.score - a.score || a.command.name.localeCompare(b.command.name));
}

// What the picture-comparing scripts share: how Chromium is launched and which baseline set they
// read. See "Stability" in e2e/README.md for why CI has a set of its own.
import { existsSync } from "node:fs";
import { join } from "node:path";

/** No font hinting: glyph advances and shapes then do not depend on the machine's FreeType setup. */
export const launchOptions = { args: ["--font-render-hinting=none", "--disable-lcd-text"] };

/** `snapshots/` holds the local baselines; with `CI` set the runner's own set is `snapshots-ci/`. */
export const baselineDir = (here) => join(here, process.env.CI ? "snapshots-ci" : "snapshots");

/**
 * True when `file` is a missing baseline that may be written now. On CI a missing baseline is
 * an error: writing it there would make the run pass without comparing anything.
 */
export function mayWriteMissing(file) {
  if (existsSync(file)) return false;
  if (process.env.CI) throw new Error(`no CI baseline ${file}; take it from the runner's output and commit it`);
  return true;
}

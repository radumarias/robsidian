// What the picture-comparing scripts share: how Chromium is launched and which baseline set they
// read. See "Stability" in e2e/README.md for why CI has a set of its own.
import { join } from "node:path";

/** No font hinting: glyph advances and shapes then do not depend on the machine's FreeType setup. */
export const launchOptions = { args: ["--font-render-hinting=none", "--disable-lcd-text"] };

/** `snapshots/` holds the local baselines; with `CI` set the runner's own set is `snapshots-ci/`. */
export const baselineDir = (here) => join(here, process.env.CI ? "snapshots-ci" : "snapshots");

// What the picture-comparing scripts share: how Chromium is launched and which baseline set they
// read. See "Stability" in e2e/README.md for why CI has a set of its own.
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";

/** No font hinting: glyph advances and shapes then do not depend on the machine's FreeType setup. */
export const launchOptions = { args: ["--font-render-hinting=none", "--disable-lcd-text"] };

/** `snapshots/` holds the local baselines; with `CI` set the runner's own set is `snapshots-ci/`. */
export const baselineDir = (here) => join(here, process.env.CI ? "snapshots-ci" : "snapshots");

/**
 * True when `file` is a missing baseline: the caller then writes `png` there and skips the
 * comparison. On CI a missing baseline fails the run instead of passing it: the picture is put in
 * `snapshots/__failures__/` (the `e2e-failures` artifact) and printed to the log as a
 * `CI-BASELINE <name> <base64>` line, so it can be reviewed and committed to `snapshots-ci/`.
 */
export function mayWriteMissing(file, png) {
  if (existsSync(file)) return false;
  if (process.env.CI) {
    const name = basename(file);
    const failures = join(dirname(dirname(file)), "snapshots", "__failures__");
    mkdirSync(failures, { recursive: true });
    writeFileSync(join(failures, name), png);
    console.log(`FAIL no CI baseline ${name}`);
    console.log(`CI-BASELINE ${name} ${Buffer.from(png).toString("base64")}`);
    process.exitCode = 1;
  }
  return true;
}

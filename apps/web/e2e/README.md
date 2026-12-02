# End-to-end tests

Each `*.mjs` file is a standalone Node script driving Chromium through the `playwright`
library against a `vite preview` of the built app. `pnpm e2e` builds the app and runs them
one after the other; the first failure stops the chain with a non-zero exit code.
`journey.mjs` is the user journey of P1-16a: create a vault and a note, edit it, link a second
note with `[[...]]`, rename the target from the file tree (the link is rewritten, read through
the core because Live Preview hides brackets), search and open the hit, reload.

## Locally

```sh
pnpm install --frozen-lockfile
node apps/web/scripts/build-core.mjs        # needs the wasm32 target and wasm-bindgen-cli 0.2.130
pnpm --filter web exec playwright install chromium   # once, unless Chromium is already installed
pnpm --filter web e2e                       # the whole chain
cd apps/web && pnpm build && node e2e/journey.mjs    # one script
```

Playwright is pinned in `apps/web/package.json`; its Chromium build must match that version.

## In CI

The `e2e` job of `.github/workflows/ci.yml` takes the core module built by the `wasm` job,
installs Chromium with `playwright install --with-deps` plus `fonts-dejavu-core`, and runs
`pnpm --filter web e2e`. On failure it uploads `e2e/__failures__/` (a screenshot of the
journey) and `e2e/snapshots/__failures__/` (actual and diff images) as the `e2e-failures`
artifact. Whether the job passes can only be seen once the branch is pushed.

## Stability

- Every script uses its own port (strictPort, so a clash fails at once, never silently) and
  fixed waits only for debounces; everything else waits on a condition with a timeout.
- There is no automatic retry: a flaky script should be fixed, not repeated.
- `livepreview-math-mermaid.mjs` compared PNGs byte for byte, which fails on any other machine
  (the same pixels, a different encoding); it now uses pixelmatch with the same 0.2% tolerance.
- `live-preview-snapshots.mjs` pins DejaVu Sans / Mono and a 1000x900 viewport and tolerates 0.2%
  of the pixels differing, which absorbs anti-aliasing differences between machines but not a
  missing underline. If the CI runner's rendering still differs, download the `e2e-failures`
  artifact, check the diffs, and regenerate the baselines with `pnpm --filter web e2e:snapshots:update`
  on the runner's rendering (or raise `MAX_DIFF_RATIO` with the reason written next to it).

## Performance on a 5,000-note vault

`perf-5000.mjs` (P1-16b, [docs/design/performance.md](../../../docs/design/performance.md)) is
not part of `pnpm e2e`: filling the vault takes minutes. Run it with `pnpm --filter web perf`.
It fails only on a clear regression (limits several times today's numbers), and prints every
measurement; `PERF_PROFILE=/some/dir` keeps the filled browser profile for the next run.

# End-to-end tests

Each `*.mjs` file is a standalone Node script driving Chromium through the `playwright`
library against a `vite preview` of the built app. `pnpm e2e` builds the app and runs them
one after the other; the first failure stops the chain with a non-zero exit code.
`journey.mjs` is the user journey of P1-16a: create a vault and a note, edit it, link a second
note with `[[...]]`, rename the target from the file tree (the link is rewritten, read through
the core because Live Preview hides brackets), search and open the hit, reload.

`kanban-board.mjs` is P5-04b's check: the core's project board opens as lanes and cards, a card dragged
between lanes changes only its own lines in the note, and the file still parses as the same board (read
back through the core). It also drags a card into the Complete lane and a lane, checks a card, adds one,
and compares the Markdown source with the board's text.

`task-views.mjs` is P5-03b's check: a fixture vault with tasks in three notes is listed in the Tasks panel;
filtering by status and due date (before, on, after) gives the exact list, as do priority, tag, path and
free text (words and a query), grouping by due date works, a click opens the note on the task's line, and a
toggled checkbox changes the note's text only in that line (read back through the core).

`query-blocks.mjs` is P5-02's check: a note with two fenced `query` blocks shows the first as the exact list of
notes its query finds and the second (a query that does not parse) as an error in the block. Then, with no reload,
a note edited to start matching, one edited to stop, a created, a renamed and a deleted note each change the
list, an empty result says so, editing the query text in the note re-runs it, a click on a result opens the
note, and the Markdown of the dashboard note is read back through the core, unchanged by any of it.

`review-edits.mjs` is P3-09's check: a proposal with three hunks (made through the worker protocol's
`proposeEdit`, since the agent loop is not built) is reviewed in the "Review edits" panel. One hunk is
ticked and accepted and the note is the base plus exactly that hunk; Ctrl-Z in the editor takes it back
and Ctrl-Y restores it; after a typed edit elsewhere a second hunk is accepted and the rest rejected.
Hostile text (Markdown, HTML, bidi and zero-width characters, an image) is drawn as plain text with
visible markers and nothing is loaded; a stale hunk is shown as stale and a refused accept writes nothing.
P3-06b adds a proposed new note (its path and hostile text drawn as plain text, accepted into a real note)
and a proposed move (accepted with the note's id kept), each also in the conflict case (the path taken, or
the source moved): the card is shown as stale, the accept is refused and writes nothing, and a reject drops it.

`two-tabs.mjs` is P1-01d's check: two browser tabs edit one note in one OPFS vault and
converge, and when the leader tab closes the other takes over. It prints the takeover time
and fails above 250 ms plus the open (`E2E_TAKEOVER_MS` changes the bound).

`theme-palettes.mjs` checks the colour palettes: picked from Settings (a radio group) and from the
command palette, with light and dark, across a reload, and `default` restoring the original colours.

`passkey-lock.mjs` is P1-18's check ([docs/design/temp-lock.md](../../../docs/design/temp-lock.md)):
a vault made with a passkey opens only with the passkey or the recovery phrase, and both give
the same key. The passkey is a CDP virtual authenticator with PRF. It opens the app on
`http://localhost:4460/` (WebAuthn refuses an IP address as the relying party), or on
`BASE_URL`, for example the deployed site: `BASE_URL=https://robsidian-web.42dev.workers.dev/
node e2e/passkey-lock.mjs`. Preview hosts of pull requests do not offer passkeys, so the
script fails there. The lock is an access gate, not encryption: notes stay unencrypted at
rest until Phase 4.

`a11y-audit.mjs` is P5-09a's check ([docs/design/hardening.md](../../../docs/design/hardening.md)): axe-core
(`@axe-core/playwright`) runs the WCAG 2.1 A and AA rules over the first-run vault picker, the open vault with a
note in the editor, every built-in panel of both sidebars, the command palette, the quick switcher, settings and the
error notice, in light and in dark and in each colour palette, and fails on any violation. It also drives the
panels and dialogs with the keyboard (focus lands in a dialog and returns when it closes).

`error-report.mjs` is P5-09a's other check: with a note of a distinctive title, path and text open, errors that
quote all three are thrown; the report in Settings holds none of it, has only the allow-listed fields, is not stored
and nothing leaves the origin.

`mobile-layout.mjs` is P5-09f's check: the app at a 390x844 phone viewport with touch. The sidebars are
drawers opened from the title bar; every panel of both opens from the drawer, a note opened from the file tree
closes it, nothing is cut off at the screen's edge, buttons and rows are at least 40px tall, settings and the
pickers fit, a split shows one pane at a time, and axe finds no WCAG 2.1 A/AA violation. It also compares
pictures of the editor, both drawers, settings and the command palette in light and dark (`mobile-*.png`,
the same baseline rules as the other picture scripts below).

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

## README screenshots and GIFs

`apps/web/scripts/readme-media.mjs` (not part of `pnpm e2e`) drives the built app through a demo
vault and writes the pictures the README shows: light and dark PNGs of the editor, backlinks,
outline, tags, search, command palette, quick switcher and the passkey lock screen, three short
GIFs (typing with Live Preview, following a wikilink, palette and switcher) and a
`manifest.json` with the names, sizes and commit. The colours come from the app's own theme
tokens, so a new theme needs no change to the script.

```sh
pnpm --filter web build
OUT_DIR=/tmp/media node apps/web/scripts/readme-media.mjs   # default OUT_DIR is docs/media
ONLY=editor,palette node apps/web/scripts/readme-media.mjs    # just some of the pictures
```

It needs Chromium (`playwright install chromium`) and `ffmpeg` on the `PATH` (or `FFMPEG=...`).
It serves the app on `localhost:4470`, because passkeys are offered only on `localhost` and the
production host; set `BASE_URL` to use a running app instead. Do not commit the output: the
`readme-media` workflow (`.github/workflows/readme-media.yml`) runs the script on every push to
`main` and force-pushes the result as one commit to the orphan `media` branch, which the README
links to (`raw.githubusercontent.com/radumarias/robsidian/media/<file>`). To change a picture,
change the demo vault or the scene in the script; to add one, add a `shot(...)` call and, if the
README should show it, a cell in its Screenshots table.

## Stability

- Every script uses its own port (strictPort, so a clash fails at once, never silently) and
  fixed waits only for debounces; everything else waits on a condition with a timeout.
- There is no automatic retry: a flaky script should be fixed, not repeated.
- `livepreview-math-mermaid.mjs` compared PNGs byte for byte, which fails on any other machine
  (the same pixels, a different encoding); it now uses pixelmatch with the same 0.2% tolerance.
- `live-preview-snapshots.mjs` pins DejaVu Sans / Mono, a 1000x900 viewport and a tolerance of
  0.2% of the pixels, which absorbs anti-aliasing noise but not a missing underline.
- The picture-comparing scripts (`live-preview-snapshots`, `live-preview-blocks`,
  `live-preview-tables`, `livepreview-math-mermaid`, `mobile-layout`) share `lib/snapshot-env.mjs`: Chromium runs
  with `--font-render-hinting=none`, and with `CI` set they compare against `e2e/snapshots-ci/`,
  local runs against `e2e/snapshots/`. The CI runner's Chromium draws the same fonts with the
  same layout but lighter glyph edges (0.3-1.6% of pixels differ from the local pictures, found
  by reading the runner's actual images from the job log), so it needs its own set. On CI a
  missing baseline fails the script instead of being written: the picture goes to the
  `e2e-failures` artifact and into the log as a `CI-BASELINE <name> <base64>` line. When a
  scene changes on purpose, regenerate both: `pnpm --filter web e2e:snapshots:update` locally,
  and for the CI set take the runner's pictures (the `*.actual.png` files in the `e2e-failures`
  artifact, or the `CI-BASELINE` lines) into `e2e/snapshots-ci/`.

## Performance on a 5,000-note vault

`perf-5000.mjs` (P1-16b, [docs/design/performance.md](../../../docs/design/performance.md)) is
not part of `pnpm e2e`: filling the vault takes minutes. Run it with `pnpm --filter web perf`.
It fails only on a clear regression (limits several times today's numbers), and prints every
measurement; `PERF_PROFILE=/some/dir` keeps the filled browser profile for the next run.

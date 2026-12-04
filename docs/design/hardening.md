# Hardening: accessibility, first run, error reports (P5-09a)

Done when: an accessibility audit passes; an error report holds no note text.
Checks: `apps/web/e2e/a11y-audit.mjs`, `apps/web/e2e/error-report.mjs`, `apps/web/src/errors/report.test.ts`.

## Accessibility audit

`e2e/a11y-audit.mjs` runs axe-core (`@axe-core/playwright`) in Chromium against the built app and fails on any
violation of the WCAG 2.1 rules tagged `wcag2a`, `wcag2aa`, `wcag21a`, `wcag21aa`. Best-practice rules are advice,
not conformance, and are not run. **No rule is disabled.** A rule disabled later goes in `DISABLED_RULES` in the
script with a comment, and in this list: (none).

Screens, each in light and dark (the browser's colour scheme, with the theme on "Follow system"):

- First run: the vault picker with no vault, then the picker with a vault, and the delete-vault dialog.
- The open vault with a note in the editor.
- Every built-in panel of the left and the right sidebar, opened from the ribbon with the keyboard.
- The command palette and the quick switcher, with a query typed.
- Settings (with and without an error report) and the "something went wrong" notice.
- The shell and the command palette in each of the other colour palettes (rust, ocean, forest, rose).

Keyboard checks in the same script: Tab from a fresh first-run page reaches the vault name and then "Create vault",
and Enter creates the vault; ribbon buttons open panels on Enter; dialogs take the focus when they open; the command
palette and quick switcher give the focus back to the editor when they close.

### What was fixed

- Tab strip: a `tablist` may hold only tabs, but each tab had a star and a close button beside it. Both are
  mouse shortcuts (`tabIndex=-1`), so they are now `aria-hidden`; the keyboard has the "Bookmarks: Bookmark this
  note" command and Delete on a tab. The e2e scripts that click them pass `includeHidden`.
- Contrast: the danger colour (`--danger`, new, one value per theme), the secondary text of the selected row of a
  picker (key hint, path), and form controls in the dark theme (`select`, `textarea` follow `--bg-secondary`).
- `shell.css` had an unclosed `.prop-object` block that swallowed the rules after it (the Tasks panel's); it is
  closed.
- Pickers (command palette, quick switcher) now remember the element that had the focus before they open. They read
  it after `autoFocus` had moved it, so the focus never went back.

### First run

The first screen is the vault picker: one field ("Create your first vault"), one button, reachable by keyboard, with
the privacy hint under it. The audit found no gap, so no onboarding was added; a tour is out of scope.

## Error reports

Nothing reported errors before. Now uncaught errors, unhandled rejections and failed palette commands become a
report kept **in memory** (the last ten, gone on reload). A notice offers "View report"; Settings > Error reports
shows the text with Copy and Clear. **Nothing is sent**: there is no endpoint and no network call. The user decides
whether to paste a report into a bug report.

### Fields (an allow-list)

`src/errors/report.ts` builds each report field by field; it never copies the error object.

| Field | Value |
|---|---|
| `reportVersion` | The format, 1. |
| `date` | The day, UTC, no time. |
| `appVersion` | `version` of `apps/web/package.json`, only if it looks like a version. |
| `platform` | One of `windows`, `macos`, `linux`, `android`, `ios`, `other`, from the user agent. |
| `origin`, `source` | `core` or `script`; `error`, `unhandledrejection` or `caught`. |
| `errorName` | One of the fixed JavaScript error class names, else `Error`. |
| `kind`, `code`, `retryable` | Of a core error only: identifiers of the protocol, else `other`. |
| `frames` | At most 12 of the stack: function name (identifier path, else `<anonymous>`), bundle file name (last path segment, else `<other>`), line, column. |

Never read: `message` (a message can quote a note: parse errors quote their input), `path`, `fileId`, `detail`,
`cause`, any other property, query strings and fragments of script URLs. The same holds for the core's own `CoreError`
(`path`, `fileId` and `detail` are marked not safe in `protocol.gen.ts`; here `message` is left out as well). Note
titles, search queries and keys are therefore never in a report, as they can only come from those places.

### Tests

- `report.test.ts` throws errors whose message, name, cause, own properties and stack quote a note's text, title,
  path, a query and a key (plain, core, and non-Error values) and asserts none of it is in the report, that the
  fields are exactly the list above, and that a bad kind, code or version reads as `other` / `unknown`.
- `error-report.mjs` does it in the real app with a note open, reads the report from Settings, checks the clipboard
  copy, that nothing is in `localStorage`, and that no request left the origin.

# Commands, command palette and quick switcher (P1-11)

## Commands

Every action in the web app is a command: `registerCommand({ id, name, hotkey?, run, when?, scope? })`
in `apps/web/src/commands/registry.ts`. Buttons, hotkeys and the palette all go through
`runCommand(id)`. A new action in the shell gets a command in `commands/app.ts`; a new editor
command gets an entry in `commands/editorCommands.ts` and an implementation in
`editor/commandImpl.ts` (the split keeps CodeMirror out of the first load).

- `when` hides a command while it cannot run (no note open, nothing to close).
- `scope: "app"` (default) hotkeys are run by one window listener (`commands/hotkeys.ts`).
  `scope: "editor"` hotkeys are bound by the editor's CodeMirror keymaps and shown only; a key the
  editor handled arrives with `defaultPrevented`, so the editor wins (Mod-b is bold in a note).
- Hotkeys are written as in CodeMirror (`Mod-Shift-o`) and shown per platform (`Ctrl+Shift+O`, `⌘⇧O`).

The tests keep the registry honest: one runs every registered command through the palette search
and `runCommand`, and one scans the source for `key: "…"` bindings that are not a command hotkey.
A binding that really is context editing (Tab, Enter, Backspace, arrows) is listed in the test.

## Hotkeys

| Hotkey | Command |
|---|---|
| Mod-p | Open command palette |
| Mod-o | Open quick switcher (as in Obsidian) |
| Mod-Shift-o | File: Open file… (moved from Mod-o) |
| Mod-s | File: Save file (single files) |
| Mod-b | Toggle left sidebar (bold inside a note) |
| Mod-, | Open settings |

## Command palette

Fuzzy match on the command name (`commands/fuzzy.ts`, a small scorer: word starts, runs and a
contiguous substring score higher). With no query, recent commands come first (kept in local
storage); with a query, a recent command wins close calls.

## Quick switcher and `NoteSource`

`switcher/source.ts` defines `NoteSource { list(); create?(name) }` with entries
`{ path, title, aliases?, headings? }`. The switcher matches title, path, aliases and headings, in
that order of weight, and says which one matched. Today the source is the sample vault (limited to
the active project, like the Files panel); the core index (P1-04b) installs its own with
`setNoteSource`. Shift-Enter, or Enter on the "Create note" row, calls `create(name)` and opens
the result; a source without `create` does not offer it.

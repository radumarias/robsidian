# Daily notes and templates

Row: P1-13 ([#41](https://github.com/radumarias/robsidian/issues/41)). Status: built.

A vault opened in Obsidian behaves the same, because the settings live in the vault where
Obsidian keeps them, and the files and variables are Obsidian's.

## Settings

| File | Keys | Default |
|---|---|---|
| `.obsidian/daily-notes.json` | `folder` | the vault root |
| | `format` | `YYYY-MM-DD` |
| | `template` | none; a path with or without `.md` |
| `.obsidian/templates.json` | `folder` | the whole vault |
| | `dateFormat` | `YYYY-MM-DD` |
| | `timeFormat` | `HH:mm` |

They are read with `idForPath` and `readBytes`, and written with `writeFile` (overwrite).
Unknown keys in the file are kept on write. A missing or damaged file gives the defaults.
The Settings dialog has a section for each file while a vault is open; a field is saved
when it loses focus. UI state is not keyed by vault (worker-protocol.md), so these are
kept in the vault, not in `localStorage`.

## Date formats

`apps/web/src/daily/moment.ts` is a small Moment.js subset: `YYYY YY MMMM MMM MM M DD D Do
dddd ddd d HH H hh h mm m ss s A a W WW w ww` and `[literal]`. `W` is the ISO week;
`w` is the English-locale week (Sunday start, week 1 holds January 1st). Names are English
and times are the browser's local time. No dependency was added: dayjs would need its
`advancedFormat`, `weekOfYear` and `isoWeek` plugins for the same tokens, for about 100
lines of code here.

## Template variables

`{{title}}` (the note's name), `{{date}}`, `{{time}}`, `{{date:FORMAT}}`, `{{time:FORMAT}}`.
`{{date}}` uses the templates' `dateFormat` and `{{time}}` its `timeFormat`. In a daily
note `{{date}}` is the note's day (so tomorrow's note says tomorrow) and `{{time}}` is now;
inserting a template into a note uses today. Other `{{...}}` text is left alone.

## Commands

| Command | Does |
|---|---|
| Daily notes: Open today's / yesterday's / tomorrow's daily note | Path is `folder/format(day).md`. If the note is missing it is made from the template, with its folders (`format` may contain `/`), and opened. A note that exists is never changed |
| Templates: Insert template… | A picker over the notes under the templates folder; the chosen one goes in at the cursor of the editor that last had focus |

All need an open vault (not the sample vault). Folders are made with `createFolder` after
a `list` shows they are missing; the note is made with `createNote`.

## Not done

- No ribbon button, hotkeys or calendar view; the commands are in the palette.
- A template's `{{title}}` for a daily note is the name from its format's last segment.
- Moment tokens outside the subset (eras, quarters, `X`, locale tokens) are printed as typed.

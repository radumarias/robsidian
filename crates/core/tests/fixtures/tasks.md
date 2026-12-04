---
tags: [tasks-fixture]
---
# Tasks fixture

Written by hand from the documented Obsidian Tasks formats. See docs/design/tasks-format.md.

## Dates, emoji form

- [ ] Plain task
- [ ] Pay rent 📅 2026-12-05
- [ ] Write report ➕ 2026-11-20 🛫 2026-12-01 ⏳ 2026-12-03 📅 2026-12-10
- [x] Send invoice ✅ 2026-12-02
- [-] Old idea ❌ 2026-11-30
- [ ] Alternate emoji ⌛ 2026-12-04 📆 2026-12-06
- [ ] Dates in another order 📅 2026-12-10 ⏳ 2026-12-08 ➕ 2026-12-01
- [ ] With spaces and a variation selector 📅️2026-12-07

## Priority

- [ ] Highest 🔺
- [ ] High ⏫
- [ ] High with a variation selector ⏫️
- [ ] Medium 🔼
- [ ] Low 🔽
- [ ] Lowest ⏬
- [ ] High with a date ⏫ 📅 2026-12-09
- [ ] A date then a priority 📅 2026-12-09 🔼

## Recurrence

- [ ] Water plants 🔁 every day
- [ ] Take out bins 🔁 every week on Tuesday, Friday 📅 2026-12-08
- [ ] Review budget 🔁 every month on the 1st when done 📅 2026-12-01
- [ ] Renew pass 🔁 every 6 months on the 2nd Wednesday ⏫ 📅 2026-12-09
- [ ] Rule is kept as written 🔁 whenever I feel like it!

## Dataview form

- [ ] Brackets [created:: 2026-11-01] [start:: 2026-11-02] [scheduled:: 2026-11-03] [due:: 2026-11-04]
- [x] Finished [completion:: 2026-12-01]
- [-] Dropped (cancelled:: 2026-12-02)
- [ ] Parentheses (due:: 2026-12-11) (priority:: high)
- [ ] Every priority [priority:: lowest]
- [ ] Repeats [repeat:: every week when done] [due:: 2026-12-12]
- [ ] Mixed forms 🔼 [due:: 2026-12-13] #mixed

## Ids, dependencies and completion

- [ ] Design the schema 🆔 schema-1
- [ ] Write the migration ⛔ schema-1 🆔 migrate_2
- [ ] Ship it ⛔ schema-1, migrate_2 🏁 delete
- [ ] Keep me [onCompletion:: keep] [id:: keep1] [dependsOn:: a1,b2]

## Tags and links

- [ ] Call the bank #money 📅 2026-12-14
- [ ] Tag before and after #a 📅 2026-12-15 #b/c
- [ ] Links [[Bank]] and a [site](https://example.com/page#frag) ⏫
- [ ] Hash in the middle #inbox then more text 📅 2026-12-16

## Subtasks

- [ ] Plan the trip 📅 2026-12-20
  - [ ] Book flights ⏫
    - [x] Compare prices ✅ 2026-12-03
  - [ ] Book hotel
  - A note that is not a task
    - [ ] Check visa rules 🔼
- [ ] A second top task
1. [ ] Numbered parent
   1. [ ] Numbered child 📅 2026-12-21
- [/] In progress parent 🛫 2026-12-01
	- [ ] Tab-indented child

> A quote with tasks
> - [ ] Quoted task 📅 2026-12-22
>   - [ ] Quoted subtask

## Things that stay in the description

- [ ] Not a date 📅 2026-02-30
- [ ] Not a date either 📅 26-12-05
- [ ] Date in the middle 📅 2026-12-05 then more text
- [ ] Unknown field [owner:: ana] [due:: 2026-12-17]
- [ ] Empty rule 🔁
- [!] Odd status ⏫ 📅 2026-12-18
- [ ] Date with no emoji 2026-12-19
- [ ] Repeated date 📅 2026-12-01 📅 2026-12-02

## Not tasks

- [ ]no space
- [xx] two characters

Plain line 📅 2026-12-05
- A bullet 📅 2026-12-05

```md
- [ ] In a code block 📅 2026-12-05
```

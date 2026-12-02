---
title: Link Resolution
aliases:
  - Resolver
related: "[[Alpha/Twin]]"
---
# Link Resolution

How names turn into files. Obsidian matches by file name, ignoring case, with or without
`.md`, and a path with folders matches the end of the file's path.

## Wikilinks

- Plain: [[Index]]
- Lower case: [[index]] and [[INDEX.md]]
- Two notes called Twin, the shorter path wins: [[Twin]]
- End of a path: [[Alpha/Twin]] and [[Deep/Twin]] and [[Beta/Deep/Twin]]
- From the vault root: [[Resolution/Beta/Deep/Twin]]
- Wrong end of a path: [[lpha/Twin]]
- A dot in the name: [[Version 1.2 notes]]
- Heading of the shorter Twin: [[Twin#Second]]
- Heading that is not there: [[Twin#Third]]
- Block of the shorter Twin: [[Twin#^twin-block]]
- Block that is not there: [[Twin#^nope]]
- An alias is not a name: [[Resolver]]
- A folder is not a file: [[Alpha]]
- One folder up: [[../Welcome]]
- This folder: [[./Index]]
- Out of the vault: [[../../Welcome]]
- Same note: [[#Wikilinks]], [[#Nowhere]] and [[#^idx-block]]

## Embeds

![[diagram.png]]

![[Beta/Deep/diagram.png|200]]

![[chart.png]]

![[missing.png]]

![[Twin#Second]]

## Markdown links

- [Exact](Alpha/Twin.md)
- [Spaces](Alpha/Name%20with%20spaces.md)
- [No extension](Alpha/Twin)
- [Up](../Welcome.md)
- [Dot](./Alpha/Twin.md#Second)
- [Bare](Twin.md)
- [Broken](Alpha/Nope.md)
- [Attachment](../Attachments/whitepaper.pdf#page=2)
- [Block](Alpha/Twin.md#^twin-block)

A block to link to. ^idx-block

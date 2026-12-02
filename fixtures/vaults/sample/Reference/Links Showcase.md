---
title: Links Showcase
related: "[[Welcome]]"
sources:
  - "[[Books/Deep Work|the book]]"
  - https://example.com
---
# Links Showcase

## Wikilinks

- Plain: [[Welcome]]
- With path: [[Projects/Robsidian Roadmap]]
- With alias: [[Welcome|the front page]]
- Heading: [[Markdown Syntax Tour#Headings]]
- Nested heading: [[Markdown Syntax Tour#Headings#Third level]]
- Block: [[Block References#^quote-1]]
- Heading and alias: [[Markdown Syntax Tour#Tables|see the tables]]
- Same note heading: [[#Wikilinks]]
- Same note block: [[#^local-block]]
- Spaces around: [[ Welcome ]]
- Extension: [[Welcome.md]]
- Unresolved: [[Does Not Exist]]
- Alias with pipe in a table: see below

| Link | Alias |
|------|-------|
| [[Welcome\|escaped pipe]] | [[Inbox\|another]] |

## Markdown links

- [Roadmap](Projects/Robsidian%20Roadmap.md)
- [Roadmap, angle brackets](<Projects/Robsidian Roadmap.md>)
- [Heading in other note](Markdown%20Syntax%20Tour.md#Inline%20formatting)
- [Same note heading](#Markdown-links)
- [Block link](Block%20References.md#^quote-1)
- [Unicode](Notes/%E6%97%A5%E6%9C%AC%E8%AA%9E%E3%81%AE%E3%83%8E%E3%83%BC%E3%83%88.md)
- [Attachment](Attachments/whitepaper.pdf)
- [Reference style][ref]
- [External](https://example.com/docs#intro "Title")
- <https://example.com/auto#frag> and a bare https://example.org/path#anchor
- [Mail](mailto:someone@example.com)
- [Empty]()

[ref]: Welcome.md

A local block to link to. ^local-block

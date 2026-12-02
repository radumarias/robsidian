---
title: Properties Showcase
text: Plain text value
quoted: "Quoted: with a colon"
multiline: |
  First line
  Second line
folded: >
  Folded text
  on two lines
number: 42
negative: -7
decimal: 3.14
big: 18446744073709551615
bool_true: true
bool_false: false
empty:
tilde: ~
date: 2026-12-01
datetime: 2026-12-01T09:30:00
list:
  - one
  - 2
  - true
inline_list: [a, b, c]
aliases: Showcase, Props
tags: showcase, properties props
nested:
  level1:
    level2: deep
    items: [x, y]
link: "[[Welcome]]"
links:
  - "[[Inbox]]"
  - "[[Books/Deep Work#Highlights|highlights]]"
mixed: "text with [[Ada Lovelace]] inside"
yes_string: "yes"
unicode: 日本語 ☕
123: numeric key
---
# Properties Showcase

Every YAML type the properties editor knows, plus a few it does not.

The `aliases` and `tags` properties are comma separated strings here, a legacy
form that Obsidian still reads.

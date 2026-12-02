---
title: Markdown Syntax Tour
tags: [reference, markdown]
---
# Markdown Syntax Tour

A tour of the syntax the baseline parser must survive. Headings first.

## Headings

### Third level with `code` and [[Welcome|a link]]

#### Fourth level with *emphasis* and **strong** text

Setext heading
==============

Another setext
--------------

## Inline formatting

Text with *emphasis*, **strong**, ~~strikethrough~~, ==highlight==, `inline code`
and a footnote.[^note] A hard line break follows  
right here.

## Lists

- Bullet one
- Bullet two
  - Nested bullet
    - Deeply nested bullet with [[Inbox]]
* Star bullet
+ Plus bullet

1. First
2. Second
   1. Nested numbered

## Tables

| Left | Center | Right |
|:-----|:------:|------:|
| a    |   b    |     c |
| [[Welcome]] | #table-tag | `code` |

## Block elements

> A plain block quote
> that spans two lines.

---

```
plain fenced block with no language
```

    indented code block with [[not a link]] and #not-a-tag

## Math

Inline math $e^{i\pi} + 1 = 0$ and display math:

$$
\int_0^1 x^2 dx = \frac{1}{3} \quad \text{#nottag}
$$

## HTML

<div class="note">Raw HTML with #html-tag and [[html link]]</div>

Inline <span>html #span-tag</span> then a real #after-html tag.

[^note]: The footnote text, with a link to [[Links Showcase]] and a #footnote-tag.

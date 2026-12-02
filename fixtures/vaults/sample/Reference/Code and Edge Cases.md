---
tags: [reference, edge-cases]
---
# Code and Edge Cases

Things that look like tags, links or tasks but are not.

## Inline code

`#not-a-tag`, `[[not a link]]` and ``double `tick` #code`` are inert, but #real-tag is not.

## Fenced blocks

```markdown
# Not a heading
[[Not a link]] #not-a-tag ^not-an-id
- [ ] not a task
```

~~~rust
fn main() { println!("#nope [[nope]]"); }
~~~

## Tag rules

Pure numbers are not tags: #1984 and #2026/12, but #y1984, #1984y and #v2 are.
Not tags: a#b, https://example.com/page#fragment, C#, &#35; and \#escaped.
Tags end at punctuation: (#paren), #comma, #period. And #trailing/ slash.
Allowed characters: #snake_case #kebab-case #CamelCase #a/b/c/d.

## Escapes and odd links

\[\[escaped link]] stays text. [[ ]] and [[]] are empty. A wikilink [[over
two lines]] is not read.

## Comments

Visible text. %%A hidden #comment-tag and [[hidden link]]%% then #visible-tag.

%%
Block comment with a [[block hidden link]]
and a #block-comment-tag
%%

## Tasks that are not tasks

- [] no space
- [xx] two characters
- [ ]no space after
Plain paragraph with [ ] brackets.

## Real tasks, odd shapes

* [ ] star marker
+ [x] plus marker
1) [ ] paren numbered
   - [!] important, nested under it
> - [ ] a task inside a quote

## HTML comment

<!-- #html-comment-tag [[html comment link]] -->

The end. ^last-line

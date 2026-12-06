//! Exact replacements from edits at positions. A tool that builds an edit from the note's
//! text (a tag, a link) knows where the change goes; `propose_edit` takes `old` and `new`
//! texts, each `old` found exactly once. [`exact_edits`] widens each change to whole lines
//! until its `old` is unique, and joins changes whose lines meet.
//!
//! Pure functions of the text: nothing here reaches the vault.

use super::tools::EditArg;

/// One change at a position: the bytes `start..end` of the text become `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ranged {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) text: String,
}

/// What `propose_edit` takes for these changes.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Built {
    pub(crate) edits: Vec<EditArg>,
    /// Text added at the end, for a note with no text to anchor on.
    pub(crate) append: Option<String>,
}

/// Counts of `needle` in `text` at most `2`, overlapping matches included, as the core
/// counts them: "exactly once" means `1`.
fn occurrences(text: &str, needle: &str) -> usize {
    let Some(first) = needle.chars().next() else {
        return 0;
    };
    let mut n = 0;
    let mut from = 0;
    while let Some(i) = text[from..].find(needle) {
        n += 1;
        if n > 1 {
            return n;
        }
        from += i + first.len_utf8();
    }
    n
}

/// The start of the line holding byte `at`.
fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

/// One past the end of the line holding byte `at`, its line break included.
fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |i| at + i + 1)
}

/// The text with the changes made. They are in order and apart.
pub(crate) fn apply(text: &str, edits: &[Ranged]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for e in edits {
        out.push_str(&text[at..e.start]);
        out.push_str(&e.text);
        at = e.end;
    }
    out.push_str(&text[at..]);
    out
}

/// The changes as exact replacements. `edits` must be in order and apart, at character
/// boundaries of `text`.
pub(crate) fn exact_edits(text: &str, edits: &[Ranged]) -> Built {
    if edits.is_empty() {
        return Built {
            edits: Vec::new(),
            append: None,
        };
    }
    if text.is_empty() {
        // Nothing to anchor on: the new text is all there is.
        let made = apply(text, edits);
        return Built {
            edits: Vec::new(),
            append: Some(made),
        };
    }
    // The window of each change: whole lines, grown by a line on each side until the text
    // in it is found once.
    let mut windows: Vec<(usize, usize, Vec<usize>)> = Vec::new();
    for (i, e) in edits.iter().enumerate() {
        let mut start = line_start(text, e.start);
        let mut end = line_end(text, e.end.max(e.start));
        while occurrences(text, &text[start..end]) > 1 && (start > 0 || end < text.len()) {
            if start > 0 {
                start = line_start(text, start - 1);
            }
            if end < text.len() {
                end = line_end(text, end);
            }
        }
        match windows.last_mut() {
            Some(last) if start <= last.1 => {
                last.1 = last.1.max(end);
                last.2.push(i);
            }
            _ => windows.push((start, end, vec![i])),
        }
    }
    let edits = windows
        .into_iter()
        .map(|(start, end, members)| {
            let mut new = String::new();
            let mut at = start;
            for i in members {
                let e = &edits[i];
                new.push_str(&text[at..e.start]);
                new.push_str(&e.text);
                at = e.end;
            }
            new.push_str(&text[at..end]);
            EditArg {
                old: text[start..end].to_owned(),
                new,
            }
        })
        .collect();
    Built {
        edits,
        append: None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;

    fn at(text: &str, needle: &str, with: &str) -> Ranged {
        let start = text.find(needle).unwrap();
        Ranged {
            start,
            end: start + needle.len(),
            text: with.to_owned(),
        }
    }

    /// Applies the replacements as the core does: each `old` found once.
    fn run(text: &str, built: &Built) -> String {
        let mut out = text.to_owned();
        for e in &built.edits {
            assert_eq!(occurrences(text, &e.old), 1, "{:?} is not unique", e.old);
            out = out.replacen(&e.old, &e.new, 1);
        }
        if let Some(a) = &built.append {
            out.push_str(a);
        }
        out
    }

    #[test]
    fn an_edit_widens_to_its_line() {
        let text = "a\nb c\nd\n";
        let edits = [at(text, "c", "C")];
        let built = exact_edits(text, &edits);
        assert_eq!(built.edits[0].old, "b c\n");
        assert_eq!(run(text, &built), apply(text, &edits));
    }

    #[test]
    fn a_repeated_line_grows_until_it_is_unique() {
        let text = "x\nsame\ny\nsame\nz\n";
        let second = text.rfind("same").unwrap();
        let edits = [Ranged {
            start: second,
            end: second + 4,
            text: "SAME".to_owned(),
        }];
        let built = exact_edits(text, &edits);
        assert_eq!(run(text, &built), "x\nsame\ny\nSAME\nz\n");
    }

    #[test]
    fn overlapping_matches_count_as_more_than_one() {
        // "aa\n" occurs once as a line, but "aa" inside "aaa" would be found twice.
        let text = "aaa\nb\n";
        let edits = [at(text, "b", "B")];
        let built = exact_edits(text, &edits);
        assert_eq!(run(text, &built), "aaa\nB\n");
        assert_eq!(occurrences("aaa", "aa"), 2);
    }

    #[test]
    fn changes_on_neighbouring_lines_become_one_edit() {
        let text = "a\nb\nc\nd\n";
        let edits = [at(text, "a", "A"), at(text, "b", "B")];
        let built = exact_edits(text, &edits);
        assert_eq!(built.edits.len(), 1);
        assert_eq!(run(text, &built), "A\nB\nc\nd\n");
    }

    #[test]
    fn far_apart_changes_stay_apart() {
        let text = "a\nb\nc\nd\ne\n";
        let edits = [at(text, "a", "A"), at(text, "e", "E")];
        let built = exact_edits(text, &edits);
        assert_eq!(built.edits.len(), 2);
        assert_eq!(run(text, &built), "A\nb\nc\nd\nE\n");
    }

    #[test]
    fn an_insertion_at_the_start_anchors_on_the_first_line() {
        let text = "# Title\nbody\n";
        let edits = [Ranged {
            start: 0,
            end: 0,
            text: "---\ntags: [a]\n---\n".to_owned(),
        }];
        let built = exact_edits(text, &edits);
        assert_eq!(built.edits[0].old, "# Title\n");
        assert_eq!(run(text, &built), "---\ntags: [a]\n---\n# Title\nbody\n");
    }

    #[test]
    fn an_empty_note_takes_the_text_as_an_append() {
        let built = exact_edits(
            "",
            &[Ranged {
                start: 0,
                end: 0,
                text: "x\n".to_owned(),
            }],
        );
        assert_eq!(built.edits.len(), 0);
        assert_eq!(built.append.as_deref(), Some("x\n"));
    }

    #[test]
    fn multibyte_text_is_cut_at_characters() {
        let text = "é\né\nü ok\n";
        let edits = [at(text, "ok", "OK")];
        let built = exact_edits(text, &edits);
        assert_eq!(run(text, &built), "é\né\nü OK\n");
    }
}

//! The pure layer of agent proposals (docs/design/agent-tools.md): finding the
//! replacements in the base text, cutting the diff into hunks, the base with accepted
//! hunks applied (`B'`), and the stale rule. Offsets here are UTF-8 byte offsets into the
//! base text; the API converts them to UTF-16.

use core::ops::Range;

use super::text::{self, Tag};

/// One exact replacement: `old` must occur exactly once in the base text.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Replacement {
    pub(crate) old: String,
    pub(crate) new: String,
}

/// Why the replacements do not fit the base text. Indexes are positions in the list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum EditError {
    /// The old text is empty or not in the text.
    NotFound(u32),
    /// The old text is in the text more than once (occurrences may overlap).
    Ambiguous(u32),
    /// Two old texts overlap.
    Overlap(u32, u32),
}

fn index(i: usize) -> u32 {
    u32::try_from(i).unwrap_or(u32::MAX)
}

/// The byte range of each replacement's `old` in `text`, in the order given. An
/// occurrence counts even when it overlaps another: `"aaa"` holds `"aa"` twice.
pub(crate) fn locate(text: &str, edits: &[Replacement]) -> Result<Vec<Range<usize>>, EditError> {
    let mut out = Vec::with_capacity(edits.len());
    for (i, edit) in edits.iter().enumerate() {
        if edit.old.is_empty() {
            return Err(EditError::NotFound(index(i)));
        }
        let mut found = None;
        let mut from = 0;
        while let Some(at) = text[from..].find(&edit.old) {
            let at = from + at;
            if found.is_some() {
                return Err(EditError::Ambiguous(index(i)));
            }
            found = Some(at);
            // The next search starts one character later, so overlapping matches count.
            from = at + text[at..].chars().next().map_or(1, char::len_utf8);
        }
        let at = found.ok_or(EditError::NotFound(index(i)))?;
        out.push(at..at + edit.old.len());
    }
    let mut order: Vec<usize> = (0..out.len()).collect();
    order.sort_by_key(|&i| out[i].start);
    for pair in order.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if out[a].end > out[b].start {
            let (x, y) = if a < b { (a, b) } else { (b, a) };
            return Err(EditError::Overlap(index(x), index(y)));
        }
    }
    Ok(out)
}

/// What `append` adds after `text`: a line break first when the text is not empty and
/// does not end with one.
pub(crate) fn appended(text: &str, append: &str) -> String {
    if append.is_empty() {
        return String::new();
    }
    if text.is_empty() || text.ends_with('\n') {
        append.to_owned()
    } else {
        format!("\n{append}")
    }
}

/// The proposed text as plain string edits: the oracle the Yjs copy must agree with.
#[cfg(test)]
pub(crate) fn apply_string(
    base: &str,
    ranges: &[Range<usize>],
    edits: &[Replacement],
    append: &str,
) -> String {
    let mut order: Vec<usize> = (0..ranges.len()).collect();
    order.sort_by_key(|&i| ranges[i].start);
    let mut out = String::with_capacity(base.len());
    let mut at = 0;
    for i in order {
        out.push_str(&base[at..ranges[i].start]);
        out.push_str(&edits[i].new);
        at = ranges[i].end;
    }
    out.push_str(&base[at..]);
    let tail = appended(&out, append);
    out.push_str(&tail);
    out
}

/// One hunk of a proposal: the byte range of the base text it replaces and the text that
/// takes its place.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Hunk {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) inserted: String,
}

/// The note's diff of `base` to `proposed`, cut into hunks: changes join one hunk while
/// the equal text between them holds no line break. Hunks are in text order, do not
/// overlap, and never share a line.
pub(crate) fn hunks(base: &str, proposed: &str) -> Vec<Hunk> {
    let mut out = Vec::new();
    let mut cur: Option<Hunk> = None;
    // Equal text after the open hunk, taken into it if another change follows.
    let mut gap: Option<String> = None;
    let mut at = 0;
    for op in text::diff(base, proposed) {
        match op.tag {
            Tag::Equal => {
                if cur.is_some() && !op.text.contains('\n') {
                    gap = Some(op.text.clone());
                } else {
                    out.extend(cur.take());
                    gap = None;
                }
                at += op.text.len();
            }
            Tag::Remove | Tag::Insert => {
                let hunk = cur.get_or_insert_with(|| Hunk {
                    start: at,
                    end: at,
                    inserted: String::new(),
                });
                if let Some(g) = gap.take() {
                    hunk.end += g.len();
                    hunk.inserted.push_str(&g);
                }
                if op.tag == Tag::Remove {
                    at += op.text.len();
                    hunk.end = at;
                } else {
                    hunk.inserted.push_str(&op.text);
                }
            }
        }
    }
    out.extend(cur);
    out
}

/// Hunks that are not in order, overlap, or do not fit the text: a damaged proposal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Unordered;

/// `base` with the hunks `take` picks applied. Every hunk, picked or not, must fit `base`
/// and come after the one before it.
pub(crate) fn apply_hunks(
    base: &str,
    hunks: &[Hunk],
    take: impl Fn(usize) -> bool,
) -> Result<String, Unordered> {
    let mut out = String::with_capacity(base.len());
    let mut at = 0;
    let mut last = 0;
    for (i, h) in hunks.iter().enumerate() {
        if h.start < last
            || h.end < h.start
            || !base.is_char_boundary(h.start)
            || !base.is_char_boundary(h.end)
        {
            return Err(Unordered);
        }
        last = h.end;
        if take(i) {
            out.push_str(&base[at..h.start]);
            out.push_str(&h.inserted);
            at = h.end;
        }
    }
    out.push_str(&base[at..]);
    Ok(out)
}

/// The range hunk `i` covers in `B'`, the base with the hunks `accepted` picks applied.
pub(crate) fn shifted(hunks: &[Hunk], accepted: impl Fn(usize) -> bool, i: usize) -> Range<usize> {
    let mut delta: isize = 0;
    for (j, h) in hunks.iter().enumerate().take(i) {
        if accepted(j) {
            delta += isize::try_from(h.inserted.len()).unwrap_or(0)
                - isize::try_from(h.end - h.start).unwrap_or(0);
        }
    }
    let move_by = |p: usize| p.checked_add_signed(delta).unwrap_or(0);
    move_by(hunks[i].start)..move_by(hunks[i].end)
}

/// For each range of `b_prime`, whether it is stale against `current`: one diff of the
/// two texts, and a range is fresh only when it lies inside one equal run with unchanged
/// text on each side (or the text's start or end). When the texts are equal nothing is
/// stale.
pub(crate) fn stale(b_prime: &str, current: &str, ranges: &[Range<usize>]) -> Vec<bool> {
    if b_prime == current {
        return vec![false; ranges.len()];
    }
    // The base range of each equal run, and whether it is the first or last run.
    let ops = text::diff(b_prime, current);
    let last = ops.len().saturating_sub(1);
    let mut equal = Vec::new();
    let mut at = 0;
    for (k, op) in ops.iter().enumerate() {
        let len = match op.tag {
            Tag::Equal | Tag::Remove => op.text.len(),
            Tag::Insert => 0,
        };
        if op.tag == Tag::Equal {
            equal.push((at, at + len, k == 0, k == last));
        }
        at += len;
    }
    ranges
        .iter()
        .map(|r| {
            !equal.iter().any(|&(s, e, first, final_run)| {
                s <= r.start && r.end <= e && (r.start > s || first) && (r.end < e || final_run)
            })
        })
        .collect()
}

/// 1-based line of byte offset `at`, and the text from that line's start to `at`.
pub(crate) fn line_and_lead(text: &str, at: usize) -> (u32, &str) {
    let before = &text[..at];
    let line = before.matches('\n').count() + 1;
    let start = before.rfind('\n').map_or(0, |p| p + 1);
    (index(line), &text[start..at])
}

/// The text from `at` to the end of its line, without the line break.
pub(crate) fn trail(text: &str, at: usize) -> &str {
    let rest = &text[at..];
    rest.find('\n').map_or(rest, |p| &rest[..p])
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::single_range_in_vec_init,
    reason = "tests"
)]
mod tests {
    use super::*;

    fn r(old: &str, new: &str) -> Replacement {
        Replacement {
            old: old.to_owned(),
            new: new.to_owned(),
        }
    }

    #[test]
    fn locate_counts_overlapping_matches() {
        assert_eq!(locate("aaa", &[r("aa", "b")]), Err(EditError::Ambiguous(0)));
        assert_eq!(locate("aab", &[r("ab", "x")]), Ok(vec![1..3]));
        assert_eq!(locate("abc", &[r("", "x")]), Err(EditError::NotFound(0)));
        assert_eq!(locate("abc", &[r("z", "x")]), Err(EditError::NotFound(0)));
        assert_eq!(
            locate("abcd", &[r("cd", "x"), r("bc", "y")]),
            Err(EditError::Overlap(0, 1))
        );
        // Touching ranges are fine.
        assert_eq!(
            locate("abcd", &[r("cd", "x"), r("ab", "y")]),
            Ok(vec![2..4, 0..2])
        );
    }

    #[test]
    fn hunks_never_share_a_line() {
        let base = "one two\nthree\nfour\n";
        // Two changes on one line are one hunk.
        let h = hunks(base, "1 two 2\nthree\nfour\n");
        assert_eq!(h.len(), 1);
        assert_eq!(&base[h[0].start..h[0].end], "one two");
        // Changes on two lines next to each other are two hunks.
        let h = hunks(base, "one two\nTHREE\nFOUR\n");
        assert_eq!(h.len(), 2);
        // An inserted line, a removed line.
        assert_eq!(hunks(base, "one two\nthree\nnew\nfour\n").len(), 1);
        assert_eq!(hunks(base, "one two\nfour\n").len(), 1);
        // A removed final line break.
        let h = hunks(base, "one two\nthree\nfour");
        assert_eq!(
            h,
            vec![Hunk {
                start: 18,
                end: 19,
                inserted: String::new()
            }]
        );
    }

    #[test]
    fn stale_needs_unchanged_text_around() {
        let b = "aaa\nbbb\nccc\n";
        let hunk = 4..7; // "bbb"
        assert_eq!(stale(b, b, std::slice::from_ref(&hunk)), vec![false]);
        assert_eq!(
            stale(b, "aaa\nbbb\nCCC\n", std::slice::from_ref(&hunk)),
            vec![false]
        );
        assert_eq!(
            stale(b, "aaa\nbXb\nccc\n", std::slice::from_ref(&hunk)),
            vec![true]
        );
        // An insertion right next to the hunk makes it stale.
        assert_eq!(
            stale(b, "aaa\nbbbX\nccc\n", std::slice::from_ref(&hunk)),
            vec![true]
        );
        // At the very start and end.
        assert_eq!(stale(b, "aaa\nbbb\ncc\n", &[0..3]), vec![false]);
        assert_eq!(stale(b, "Xaaa\nbbb\nccc\n", &[0..3]), vec![true]);
        assert_eq!(stale(b, "aaa\nbXb\nccc\n", &[12..12]), vec![false]);
    }

    #[test]
    fn shifted_follows_accepted_hunks() {
        let base = "a\nb\nc\n";
        let hs = hunks(base, "aa\nb\nC\n");
        assert_eq!(hs.len(), 2);
        let b_prime = apply_hunks(base, &hs, |i| i == 0).unwrap();
        let r = shifted(&hs, |i| i == 0, 1);
        assert_eq!(&b_prime[r], "c");
    }

    #[test]
    fn damaged_hunks_are_an_error_not_a_panic() {
        let h = |start, end| Hunk {
            start,
            end,
            inserted: "x".into(),
        };
        assert_eq!(
            apply_hunks("abcdef", &[h(3, 4), h(1, 2)], |_| true),
            Err(Unordered)
        );
        assert_eq!(
            apply_hunks("abcdef", &[h(1, 3), h(2, 4)], |_| true),
            Err(Unordered)
        );
        assert_eq!(apply_hunks("abc", &[h(2, 9)], |_| false), Err(Unordered));
        assert_eq!(apply_hunks("é", &[h(1, 1)], |_| true), Err(Unordered));
        assert_eq!(
            apply_hunks("abcdef", &[h(1, 2), h(2, 3)], |_| true).as_deref(),
            Ok("axxdef")
        );
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
pub(crate) mod props {
    use proptest::prelude::*;

    use super::*;

    /// Short texts of a few lines; the vault's accept test uses them too.
    pub(crate) fn text() -> impl Strategy<Value = String> {
        // Lines from a small alphabet, with emoji, a ZWJ sequence and a combining mark.
        let piece = prop::sample::select(vec![
            "a",
            "b",
            "ab",
            " ",
            "\n",
            "x\n",
            "é",
            "e\u{301}",
            "😀",
            "👩\u{200d}💻",
            "中",
        ]);
        prop::collection::vec(piece, 0..24).prop_map(|v| v.concat())
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        /// Any subset of hunks applied to the base gives the string edit of those hunks,
        /// and with the note unchanged no hunk is stale (the advisor's B3).
        #[test]
        fn subsets_apply_and_are_never_stale(base in text(), proposed in text(), mask in any::<u64>()) {
            let hs = hunks(&base, &proposed);
            prop_assert_eq!(apply_hunks(&base, &hs, |_| true).unwrap(), proposed.clone());
            let take = |i: usize| (mask >> (i % 64)) & 1 == 1;
            let t = apply_hunks(&base, &hs, take).unwrap();
            // Each hunk replaces its own range, so T is the base with those ranges replaced.
            let mut expected = String::new();
            let mut at = 0;
            for (i, h) in hs.iter().enumerate() {
                if take(i) {
                    expected.push_str(&base[at..h.start]);
                    expected.push_str(&h.inserted);
                    at = h.end;
                }
            }
            expected.push_str(&base[at..]);
            prop_assert_eq!(&t, &expected);
            // B' is the base with the accepted ones; the rest map into it and are fresh.
            let b_prime = apply_hunks(&base, &hs, take).unwrap();
            let open: Vec<_> = (0..hs.len()).filter(|&i| !take(i)).map(|i| shifted(&hs, take, i)).collect();
            prop_assert!(stale(&b_prime, &b_prime, &open).iter().all(|s| !s));
            for (k, i) in (0..hs.len()).filter(|&i| !take(i)).enumerate() {
                prop_assert_eq!(&b_prime[open[k].clone()], &base[hs[i].start..hs[i].end]);
            }
            // Hunks are on grapheme boundaries.
            for h in &hs {
                prop_assert!(base.is_char_boundary(h.start) && base.is_char_boundary(h.end));
            }
        }
    }
}

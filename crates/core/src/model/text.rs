//! The note's diff and its merge of two texts by hunks ("The diff", "Merging two texts by
//! hunks").
//!
//! The diff trims the common prefix and suffix on grapheme clusters, runs a Histogram line
//! diff on the middle, and a Myers diff over grapheme clusters inside replaced blocks of at
//! most 2,000 clusters per side. No time limit is ever set: `similar`'s deadline reads
//! `Instant::now()`, which panics on Wasm, and a deadline would make the output depend on
//! the machine.

use similar::{Algorithm, ChangeTag, DiffTag, TextDiff};
use unicode_segmentation::UnicodeSegmentation;
use yrs::{Text, TextRef, TransactionMut};

use super::utf16_len;

/// Replaced blocks larger than this, in grapheme clusters per side, are one removal and
/// one insertion.
const FINE_LIMIT: usize = 2000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Tag {
    Equal,
    Remove,
    Insert,
}

/// One run of the diff. Adjacent runs of one kind are joined.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Op {
    pub(crate) tag: Tag,
    pub(crate) text: String,
}

fn push(ops: &mut Vec<Op>, tag: Tag, s: &str) {
    if s.is_empty() {
        return;
    }
    if let Some(last) = ops.last_mut()
        && last.tag == tag
    {
        last.text.push_str(s);
        return;
    }
    ops.push(Op {
        tag,
        text: s.to_owned(),
    });
}

/// The note's diff of two canonical texts.
pub(crate) fn diff(old: &str, new: &str) -> Vec<Op> {
    let og: Vec<&str> = old.graphemes(true).collect();
    let ng: Vec<&str> = new.graphemes(true).collect();
    let mut p = 0;
    while p < og.len() && p < ng.len() && og[p] == ng[p] {
        p += 1;
    }
    let mut s = 0;
    while s < og.len() - p && s < ng.len() - p && og[og.len() - 1 - s] == ng[ng.len() - 1 - s] {
        s += 1;
    }
    let mut ops = Vec::new();
    push(&mut ops, Tag::Equal, &og[..p].concat());
    let om: String = og[p..og.len() - s].concat();
    let nm: String = ng[p..ng.len() - s].concat();
    let lines = TextDiff::configure()
        .algorithm(Algorithm::Histogram)
        .diff_lines(om.as_str(), nm.as_str());
    for op in lines.ops() {
        let (tag, o, n) = op.as_tag_tuple();
        let old_part: String = o.clone().filter_map(|i| lines.old_slice(i)).collect();
        let new_part: String = n.clone().filter_map(|i| lines.new_slice(i)).collect();
        match tag {
            DiffTag::Equal => push(&mut ops, Tag::Equal, &old_part),
            DiffTag::Delete => push(&mut ops, Tag::Remove, &old_part),
            DiffTag::Insert => push(&mut ops, Tag::Insert, &new_part),
            DiffTag::Replace => {
                if old_part.graphemes(true).count() <= FINE_LIMIT
                    && new_part.graphemes(true).count() <= FINE_LIMIT
                {
                    let inner = TextDiff::configure()
                        .algorithm(Algorithm::Myers)
                        .diff_graphemes(old_part.as_str(), new_part.as_str());
                    for change in inner.iter_all_changes() {
                        let tag = match change.tag() {
                            ChangeTag::Equal => Tag::Equal,
                            ChangeTag::Delete => Tag::Remove,
                            ChangeTag::Insert => Tag::Insert,
                        };
                        push(&mut ops, tag, change.value());
                    }
                } else {
                    push(&mut ops, Tag::Remove, &old_part);
                    push(&mut ops, Tag::Insert, &new_part);
                }
            }
        }
    }
    push(&mut ops, Tag::Equal, &og[og.len() - s..].concat());
    ops
}

/// What [`apply`] did, for tests that check the note's operations.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Applied {
    Insert(u32, String),
    Remove(u32, u32),
}

/// Applies `ops` (from `diff(current, new)`) with a running UTF-16 position.
pub(crate) fn apply(text: &TextRef, txn: &mut TransactionMut<'_>, ops: &[Op]) -> Vec<Applied> {
    let mut done = Vec::new();
    let mut pos = 0u32;
    for op in ops {
        let len = utf16_len(&op.text);
        match op.tag {
            Tag::Equal => pos += len,
            Tag::Remove => {
                text.remove_range(txn, pos, len);
                done.push(Applied::Remove(pos, len));
            }
            Tag::Insert => {
                text.insert(txn, pos, &op.text);
                done.push(Applied::Insert(pos, op.text.clone()));
                pos += len;
            }
        }
    }
    done
}

/// Grapheme clusters inserted plus removed by the note's diff (E25's distance).
pub(crate) fn grapheme_distance(a: &str, b: &str) -> usize {
    diff(a, b)
        .iter()
        .filter(|op| op.tag != Tag::Equal)
        .map(|op| op.text.graphemes(true).count())
        .sum()
}

#[derive(Clone, Copy, Debug)]
struct Run {
    tag: Tag,
    start: usize,
    end: usize,
}

/// Runs of `diff(base, side)` in byte offsets of `side`. A removal is a point.
fn runs(ops: &[Op]) -> Vec<Run> {
    let mut out = Vec::new();
    let mut pos = 0;
    for op in ops {
        if op.tag == Tag::Remove {
            out.push(Run {
                tag: Tag::Remove,
                start: pos,
                end: pos,
            });
        } else {
            out.push(Run {
                tag: op.tag,
                start: pos,
                end: pos + op.text.len(),
            });
            pos += op.text.len();
        }
    }
    out
}

fn unchanged(runs: &[Run], start: usize, end: usize) -> bool {
    if start < end {
        runs.iter()
            .any(|r| r.tag == Tag::Equal && r.start <= start && end <= r.end)
    } else {
        !runs.iter().any(|r| {
            (r.tag == Tag::Remove && r.start == start)
                || (r.tag == Tag::Insert && r.start < start && start < r.end)
        })
    }
}

/// A range `x` of `onto` (byte offsets) and the text of `other` that stands in its place.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Hunk {
    pub(crate) x_start: usize,
    pub(crate) x_end: usize,
    y_start: usize,
    y_end: usize,
    pub(crate) y: String,
}

fn hunks(ops: &[Op]) -> Vec<Hunk> {
    let mut out = Vec::new();
    let (mut x, mut y) = (0usize, 0usize);
    let mut cur: Option<Hunk> = None;
    for op in ops {
        match op.tag {
            Tag::Equal => {
                out.extend(cur.take());
                x += op.text.len();
                y += op.text.len();
            }
            Tag::Remove => {
                let h = cur.get_or_insert_with(|| Hunk {
                    x_start: x,
                    x_end: x,
                    y_start: y,
                    y_end: y,
                    y: String::new(),
                });
                x += op.text.len();
                h.x_end = x;
            }
            Tag::Insert => {
                let h = cur.get_or_insert_with(|| Hunk {
                    x_start: x,
                    x_end: x,
                    y_start: y,
                    y_end: y,
                    y: String::new(),
                });
                y += op.text.len();
                h.y_end = y;
                h.y.push_str(&op.text);
            }
        }
    }
    out.extend(cur);
    out
}

/// Some hunk was changed on both sides, or on neither.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Conflict;

/// The changes `other` made since `base` that `onto` lacks, as hunks to apply onto `onto`.
pub(crate) fn merge_text(base: &str, onto: &str, other: &str) -> Result<Vec<Hunk>, Conflict> {
    if onto == other {
        return Ok(Vec::new());
    }
    let ro = runs(&diff(base, onto));
    let rt = runs(&diff(base, other));
    let mut take = Vec::new();
    for h in hunks(&diff(onto, other)) {
        match (
            unchanged(&ro, h.x_start, h.x_end),
            unchanged(&rt, h.y_start, h.y_end),
        ) {
            (true, false) => take.push(h),
            (false, true) => {}
            _ => return Err(Conflict),
        }
    }
    Ok(take)
}

/// Applies taken hunks to a text whose content is `onto`, at their UTF-16 positions, in
/// ascending order with a running offset.
pub(crate) fn apply_hunks(
    text: &TextRef,
    txn: &mut TransactionMut<'_>,
    onto: &str,
    hunks: &[Hunk],
) -> Vec<Applied> {
    let mut done = Vec::new();
    let mut delta: i64 = 0;
    for h in hunks {
        let at = i64::from(utf16_len(&onto[..h.x_start])) + delta;
        let pos = u32::try_from(at).unwrap_or(0);
        let removed = utf16_len(&onto[h.x_start..h.x_end]);
        if removed > 0 {
            text.remove_range(txn, pos, removed);
            done.push(Applied::Remove(pos, removed));
        }
        if !h.y.is_empty() {
            text.insert(txn, pos, &h.y);
            done.push(Applied::Insert(pos, h.y.clone()));
        }
        delta += i64::from(utf16_len(&h.y)) - i64::from(removed);
    }
    done
}

/// `onto` with the hunks applied, as a string (the tests' oracle for `apply_hunks`).
#[cfg(test)]
pub(crate) fn merged_string(onto: &str, hunks: &[Hunk]) -> String {
    let mut out = String::new();
    let mut at = 0;
    for h in hunks {
        out.push_str(&onto[at..h.x_start]);
        out.push_str(&h.y);
        at = h.x_end;
    }
    out.push_str(&onto[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::ManualEnv;
    use crate::model::TEXT_ROOT;
    use crate::model::client::{load, text_of};
    use yrs::Transact;

    fn ops_of(old: &str, new: &str) -> Vec<Applied> {
        let env = ManualEnv::new(1);
        let doc = load(&env, "t", []).unwrap();
        let root = doc.get_or_insert_text(TEXT_ROOT);
        root.insert(&mut doc.transact_mut(), 0, old);
        let done = {
            let mut txn = doc.transact_mut();
            apply(&root, &mut txn, &diff(old, new))
        };
        assert_eq!(text_of(&doc), new);
        done
    }

    #[test]
    fn e18_operations_in_utf16() {
        assert_eq!(
            ops_of("Tea 🍵 time\n", "Tea 🍵🍪 time\nok\n"),
            vec![
                Applied::Insert(6, "🍪".into()),
                Applied::Insert(13, "\nok".into())
            ]
        );
    }

    #[test]
    fn graphemes_are_never_split() {
        let done = ops_of("e\u{301}x\n", "e\u{301}y\n");
        assert_eq!(done.len(), 2);
        assert_eq!(ops_of("a👍🏽b", "a👍🏿b").len(), 2);
    }

    #[test]
    fn e25_distances() {
        assert_eq!(grapheme_distance("a\nb\n", "a\nbc\n"), 1);
        assert_eq!(grapheme_distance("a\nbc\n", "a\nbc\n"), 0);
    }

    #[test]
    fn e19_merge_by_hunks_conflicts() {
        let base = "Hello world\nSecond line\n";
        let doc = "Hello dear world\nSecond line\n";
        let file = "Hello World!\nSecond line\n";
        assert_eq!(merge_text(base, doc, file), Err(Conflict));
        assert_eq!(
            ops_of(base, file),
            vec![
                Applied::Remove(6, 1),
                Applied::Insert(6, "W".into()),
                Applied::Insert(11, "!".into())
            ]
        );
        // Disjoint changes merge.
        let hunks = merge_text("a\nb\n", "A\nb\n", "a\nb\nc\n").unwrap();
        assert_eq!(merged_string("A\nb\n", &hunks), "A\nb\nc\n");
        // Changes at one place conflict.
        assert_eq!(merge_text("ab\n", "aXb\n", "aYb\n"), Err(Conflict));
        // A change both made is kept once.
        assert_eq!(merge_text("a\n", "a\nb\n", "a\nb\n"), Ok(Vec::new()));
    }

    #[test]
    fn apply_hunks_matches_merged_string() {
        let base = "one\ntwo\nthree\n";
        let onto = "ONE\ntwo\nthree\n";
        let other = "one\ntwo\n3\n";
        let hunks = merge_text(base, onto, other).unwrap();
        let env = ManualEnv::new(1);
        let doc = load(&env, "t", []).unwrap();
        let root = doc.get_or_insert_text(TEXT_ROOT);
        root.insert(&mut doc.transact_mut(), 0, onto);
        apply_hunks(&root, &mut doc.transact_mut(), onto, &hunks);
        assert_eq!(text_of(&doc), merged_string(onto, &hunks));
        assert_eq!(text_of(&doc), "ONE\ntwo\n3\n");
    }
}

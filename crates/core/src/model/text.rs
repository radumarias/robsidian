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

/// One run of `diff(base, side)`: its range in `side` and the range of `base` it stands
/// for, in byte offsets. A removal is a point of `side`, an insertion a point of `base`.
#[derive(Clone, Copy, Debug)]
struct Run {
    tag: Tag,
    start: usize,
    end: usize,
    base_start: usize,
    base_end: usize,
}

fn runs(ops: &[Op]) -> Vec<Run> {
    let mut out = Vec::new();
    let (mut pos, mut at) = (0, 0);
    for op in ops {
        let len = op.text.len();
        let (side, base) = match op.tag {
            Tag::Equal => (len, len),
            Tag::Remove => (0, len),
            Tag::Insert => (len, 0),
        };
        out.push(Run {
            tag: op.tag,
            start: pos,
            end: pos + side,
            base_start: at,
            base_end: at + base,
        });
        pos += side;
        at += base;
    }
    out
}

/// The base points a point of the side can stand for: one, except where base text was
/// removed at it (then from before to after the removal).
fn base_points(runs: &[Run], point: usize) -> (usize, usize) {
    let first = runs.partition_point(|r| r.end < point);
    let mut found: Option<(usize, usize)> = None;
    for r in runs[first..].iter().take_while(|r| r.start <= point) {
        let (lo, hi) = match r.tag {
            Tag::Equal if r.start < point && point < r.end => {
                let at = r.base_start + point - r.start;
                (at, at)
            }
            Tag::Equal if point == r.start => (r.base_start, r.base_start),
            Tag::Equal => (r.base_end, r.base_end),
            Tag::Remove | Tag::Insert => (r.base_start, r.base_end),
        };
        found = Some(found.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
    }
    found.unwrap_or((0, 0))
}

/// The base range a range of the side holds unchanged: a range inside one equal run, or a
/// point where no base text was removed and that is not strictly inside an insertion.
fn unchanged(runs: &[Run], start: usize, end: usize) -> Option<(usize, usize)> {
    if start < end {
        return runs
            .iter()
            .find(|r| r.tag == Tag::Equal && r.start <= start && end <= r.end)
            .map(|r| (r.base_start + start - r.start, r.base_start + end - r.start));
    }
    let inside = runs.iter().any(|r| {
        (r.tag == Tag::Remove && r.start == start)
            || (r.tag == Tag::Insert && r.start < start && start < r.end)
    });
    let (lo, hi) = base_points(runs, start);
    (!inside && lo == hi).then_some((lo, lo))
}

/// Whether the range of the side can stand for the base range `base`: each end can stand
/// for the base point at that end.
fn stands_for(runs: &[Run], start: usize, end: usize, base: (usize, usize)) -> bool {
    let within = |point, at| {
        let (lo, hi) = base_points(runs, point);
        lo <= at && at <= hi
    };
    within(start, base.0) && within(end, base.1)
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

impl Hunk {
    /// A hunk that replaces bytes `x_start..x_end` of `onto` with `y`: an accepted
    /// proposal's hunk on a note that did not change since (docs/design/agent-tools.md).
    pub(crate) fn replace(x_start: usize, x_end: usize, y: String) -> Self {
        Self {
            x_start,
            x_end,
            y_start: 0,
            y_end: 0,
            y,
        }
    }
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

/// Which side changed a hunk since the base.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Changed {
    Onto,
    Other,
}

/// The side that changed the hunk `x` of `onto` against `y` of `other`, when the other
/// side holds it unchanged and both stand for the same base range.
fn changed(ro: &[Run], rt: &[Run], x: (usize, usize), y: (usize, usize)) -> Option<Changed> {
    match (unchanged(ro, x.0, x.1), unchanged(rt, y.0, y.1)) {
        (Some(base), None) if stands_for(rt, y.0, y.1, base) => Some(Changed::Other),
        (None, Some(base)) if stands_for(ro, x.0, x.1, base) => Some(Changed::Onto),
        _ => None,
    }
}

/// How far a hunk that only inserts or only removes is shifted over the equal text next
/// to it, each way.
const SHIFT_LIMIT: usize = 256;

/// One side of a hunk: its text, its range, and the ends of the hunks around it.
#[derive(Clone, Copy)]
struct Side<'t> {
    text: &'t str,
    start: usize,
    end: usize,
    lo: usize,
    hi: usize,
}

/// The ranges of `full` and points of `flat` that a hunk with text on one side only
/// takes when shifted over the equal text next to it, one char at a time, to the right
/// (the char after it is the first of its text) or to the left (the char before it is
/// the last).
fn shifts(full: Side<'_>, flat: Side<'_>, right: bool) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    let (mut start, mut end, mut point) = (full.start, full.end, flat.start);
    for _ in 0..SHIFT_LIMIT {
        let next = if right {
            full.text[end..].chars().next()
        } else {
            full.text[..start].chars().next_back()
        };
        let Some(ch) = next else {
            break;
        };
        let len = ch.len_utf8();
        let fits = if right {
            end + len <= full.hi
                && point + len <= flat.hi
                && full.text[start..].starts_with(ch)
                && flat.text[point..].starts_with(ch)
        } else {
            start >= full.lo + len
                && point >= flat.lo + len
                && full.text[..end].ends_with(ch)
                && flat.text[..point].ends_with(ch)
        };
        if !fits {
            break;
        }
        (start, end, point) = if right {
            (start + len, end + len, point + len)
        } else {
            (start - len, end - len, point - len)
        };
        out.push((start, end, point));
    }
    out
}

/// The places a hunk can equally stand: itself, and, when one of its sides is empty, the
/// hunk shifted over the equal text around it (an insertion of `ab` before `a` is one of
/// `ba` after it), within `lo` and `hi`, the ends of its neighbours.
fn places(
    onto: &str,
    other: &str,
    hunk: &Hunk,
    lo: (usize, usize),
    hi: (usize, usize),
) -> Vec<((usize, usize), (usize, usize))> {
    let xs = Side {
        text: onto,
        start: hunk.x_start,
        end: hunk.x_end,
        lo: lo.0,
        hi: hi.0,
    };
    let ys = Side {
        text: other,
        start: hunk.y_start,
        end: hunk.y_end,
        lo: lo.1,
        hi: hi.1,
    };
    let mut out = vec![((xs.start, xs.end), (ys.start, ys.end))];
    let (full, flat, inserts) = match (xs.start == xs.end, ys.start == ys.end) {
        (true, false) => (ys, xs, true),
        (false, true) => (xs, ys, false),
        _ => return out,
    };
    for right in [true, false] {
        for (start, end, point) in shifts(full, flat, right) {
            out.push(if inserts {
                ((point, point), (start, end))
            } else {
                ((start, end), (point, point))
            });
        }
    }
    out
}

/// The changes `other` made since `base` that `onto` lacks, as hunks to apply onto `onto`.
pub(crate) fn merge_text(base: &str, onto: &str, other: &str) -> Result<Vec<Hunk>, Conflict> {
    if onto == other {
        return Ok(Vec::new());
    }
    let ro = runs(&diff(base, onto));
    let rt = runs(&diff(base, other));
    let all = hunks(&diff(onto, other));
    let mut take = Vec::new();
    for (i, h) in all.iter().enumerate() {
        let lo = i
            .checked_sub(1)
            .map_or((0, 0), |p| (all[p].x_end, all[p].y_end));
        let hi = all
            .get(i + 1)
            .map_or((onto.len(), other.len()), |n| (n.x_start, n.y_start));
        let mut found = None;
        for (x, y) in places(onto, other, h, lo, hi) {
            match (found, changed(&ro, &rt, x, y)) {
                (_, None) => {}
                (None, side) => found = side,
                (Some(f), Some(side)) if f != side => return Err(Conflict),
                _ => {}
            }
        }
        match found {
            Some(Changed::Other) => take.push(h.clone()),
            Some(Changed::Onto) => {}
            None => return Err(Conflict),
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

    /// The merge by hunks of the design's examples: E26a (b) and (c), E28b both ways, and
    /// E28c.
    #[test]
    fn merge_by_hunks_examples() {
        let merged =
            |base, onto, other| merge_text(base, onto, other).map(|h| merged_string(onto, &h));
        assert_eq!(
            merge_text("Milk\n", "Milk\nEggs\nBread\n", "Milk\nEggs\n"),
            Ok(Vec::new())
        );
        assert_eq!(
            merged("Milk\n", "Milk\nEggs\n", "Milk\nEggs\nJam\n"),
            Ok("Milk\nEggs\nJam\n".to_owned())
        );
        let (a, b) = ("Hello brave world\nTuesday\n", "Hello world!\nTuesday\n");
        for (onto, other) in [(a, b), (b, a)] {
            assert_eq!(
                merged("Hello world\n", onto, other),
                Ok("Hello brave world!\nTuesday\n".to_owned())
            );
        }
        assert_eq!(
            merged(
                "Hello world\nTuesday\n",
                "Hello world\nTuesday\n",
                "Hello world\nTuesday\nCall Ana\n"
            ),
            Ok("Hello world\nTuesday\nCall Ana\n".to_owned())
        );
        assert_eq!(
            merge_text(
                "Hello world\n",
                "Hello world\nTuesday\n",
                "Hello world\nWednesday\n"
            ),
            Err(Conflict)
        );
    }

    /// A hunk is taken or kept only when both sides stand for the same base range there.
    /// Judged from its ranges alone, a change right at a hunk's edge made the hunk's two
    /// sides stand for different places: a delete was dropped (`S2r`), undone (`D7fV4c`),
    /// or a hunk went in whole although part of it was there already (`E1l` twice). Each
    /// conflicts now, and the scratch merge applies both sides.
    #[test]
    fn hunks_at_a_change_of_the_other_side_conflict() {
        for (base, onto, other) in [
            ("S2rA1fB3j", "C4sS2r", "A1fB3j"),
            ("#D7fV4c\n\n", "J10b\n#", "#D7fV4c\n\nY11h"),
            ("T2u\nE1l\n", "T2uX5k\n\nK4dE1lN3z\n\n", "T2u\nE1l\nJ6t"),
        ] {
            assert_eq!(merge_text(base, onto, other), Err(Conflict), "{base:?}");
        }
        // An insertion the two diffs place on either side of equal text is one change.
        let hunks = merge_text("a\nb\n", "A\nb\n", "a\nb\nc\n").unwrap();
        assert_eq!(merged_string("A\nb\n", &hunks), "A\nb\nc\n");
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

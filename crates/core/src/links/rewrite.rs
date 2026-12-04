//! Rewriting links when files move (row P1-08a; the rules are written out in
//! `docs/design/link-resolution.md`, "Rewriting links").
//!
//! [`Relinker`] is pure: it holds the vault's paths before and after a move, and for one
//! note's text returns the edits that keep every link on the file it named. The vault
//! (`vault::relink`) applies those edits to the notes' Yjs documents.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::ops::Range;

use super::LinkIndex;
use crate::api::{VaultPath, fold};
use crate::markdown::{LinkKind, NoteMetadata, parse_note, parse_wikilink, percent_decode};

/// One replacement in a note's text: the bytes `start..end` become `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    /// First byte replaced (UTF-8 offset).
    pub start: usize,
    /// One past the last byte replaced.
    pub end: usize,
    /// What goes there.
    pub text: String,
}

/// What one note needs after a move: see [`Relinker::rewrite`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoteRewrite {
    /// The edits, in text order, not overlapping. Each replaces whole path segments of one
    /// link.
    pub edits: Vec<TextEdit>,
    /// Links that named a file before the move and that no edit can keep on it: a
    /// reference-style Markdown link (its destination is elsewhere), or a new name a
    /// wikilink cannot hold (`#`, `|`, `[`, `]`). They stay as written.
    pub stranded: usize,
}

impl NoteRewrite {
    /// `text` with the edits applied.
    #[must_use]
    pub fn apply(&self, text: &str) -> String {
        apply(text, self.edits.iter())
    }
}

/// The vault's files before and after a move, to rewrite links with.
///
/// A link is rewritten when the file it named before the move is not the file it names
/// after it, read from the note's new path. The new text keeps the link's syntax, its
/// heading, block and display text, and the form the user wrote: a bare name stays a bare
/// name while that resolves, a path keeps as many folders, a relative path stays relative,
/// a path from the root stays one. When that form would name another file, the link gets
/// the file's whole path, as Obsidian writes an ambiguous name, and when even that is taken
/// by a file in the note's own folder, `/` and the whole path. Only the path segments that
/// differ are replaced, each whole. Markdown link destinations are percent-encoded.
///
/// ```
/// # use robsidian_core::{api::VaultPath, links::Relinker};
/// let p = |s: &str| VaultPath::new(s).unwrap();
/// let paths = [p("Index.md"), p("Work/Plan.md")];
/// let relinker = Relinker::new(&paths, [(p("Work/Plan.md"), p("Work/Roadmap 2.md"))]);
/// let text = "See [[Plan#Goals|the plan]] and [it](Work/Plan.md).\n";
/// let rewrite = relinker.rewrite(&p("Index.md"), text);
/// assert_eq!(
///     rewrite.apply(text),
///     "See [[Roadmap 2#Goals|the plan]] and [it](Work/Roadmap%202.md).\n"
/// );
/// ```
pub struct Relinker {
    before: LinkIndex,
    after: LinkIndex,
    moved: HashMap<VaultPath, VaultPath>,
}

/// How a link was written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Syntax {
    Wiki,
    /// `angle`: the destination is in `<…>`.
    Markdown {
        angle: bool,
    },
}

/// One link of a note, located.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Site {
    /// The bytes of the link's path part; `None` when it cannot be found in the text (a
    /// reference-style Markdown link).
    range: Option<Range<usize>>,
    /// The path as resolution reads it (percent-decoded for Markdown).
    path: String,
    syntax: Syntax,
    /// The heading, block and display text, which a rewrite must leave alone.
    rest: (Option<String>, Option<String>, Option<String>),
}

/// What became of one link.
#[derive(Clone, Debug)]
struct Plan {
    /// The file the link must name after the move.
    expect: VaultPath,
    /// The edit and the path it leaves, when the link needs one.
    edit: Option<(TextEdit, String)>,
}

/// How a link path is written, which decides how it is written again.
enum Form {
    /// `[[Name]]`, `[[Folder/Name]]`: the end of a path, with this many segments.
    Suffix(usize),
    /// `[[/Folder/Name]]`.
    Rooted,
    /// `[[./Name]]`, `[[../Folder/Name]]`.
    Relative,
    /// A `.` or `..` segment further in, read from the vault root.
    Exact,
}

fn form(path: &str) -> Form {
    if path.starts_with('/') {
        Form::Rooted
    } else if path.starts_with("./") || path.starts_with("../") || path == "." || path == ".." {
        Form::Relative
    } else if path.split('/').any(|s| s == "." || s == "..") {
        Form::Exact
    } else {
        Form::Suffix(path.split('/').count())
    }
}

fn apply<'a>(text: &str, edits: impl Iterator<Item = &'a TextEdit>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for edit in edits {
        out.push_str(&text[at..edit.start]);
        out.push_str(&edit.text);
        at = edit.end;
    }
    out.push_str(&text[at..]);
    out
}

/// The path part inside a wikilink's `inner` text (between the brackets), as
/// `parse_wikilink` reads it: before the pipe (an escaped `\|` included) and the `#`,
/// without surrounding white space.
fn wiki_path(inner: &str) -> Range<usize> {
    let mut end = inner.find('|').unwrap_or(inner.len());
    if inner[..end].ends_with('\\') && end < inner.len() {
        end -= 1;
    }
    if let Some(hash) = inner[..end].find('#') {
        end = hash;
    }
    let part = &inner[..end];
    let trimmed = part.trim();
    if trimmed.is_empty() {
        return 0..0;
    }
    let start = part.len() - part.trim_start().len();
    start..start + trimmed.len()
}

/// The destination of an inline Markdown link `raw` (`[text](dest "title")`, an image
/// with `!`), as a range of `raw`, and whether it is in `<…>`. `None` for a
/// reference-style link.
fn markdown_destination(raw: &str) -> Option<(Range<usize>, bool)> {
    let b = raw.as_bytes();
    let mut i = usize::from(raw.starts_with('!'));
    if b.get(i) != Some(&b'[') {
        return None;
    }
    let mut depth = 0usize;
    loop {
        match *b.get(i)? {
            b'\\' => i += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    i += 1;
    if b.get(i) != Some(&b'(') {
        return None;
    }
    i += 1;
    while matches!(b.get(i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
        i += 1;
    }
    if b.get(i) == Some(&b'<') {
        let start = i + 1;
        let mut j = start;
        loop {
            match *b.get(j)? {
                b'\\' => j += 1,
                b'>' => return Some((start..j, true)),
                b'\n' | b'<' => return None,
                _ => {}
            }
            j += 1;
        }
    }
    let start = i;
    let mut parens = 0usize;
    while let Some(&c) = b.get(i) {
        match c {
            b'\\' => i += 1,
            b'(' => parens += 1,
            b')' if parens == 0 => break,
            b')' => parens -= 1,
            c if c <= b' ' || c == 0x7f => break,
            _ => {}
        }
        i += 1;
    }
    Some((start..i.min(b.len()), false))
}

/// The located links of a note: body links and embeds in text order, then property links.
fn sites(text: &str, meta: &NoteMetadata) -> Vec<Site> {
    let mut body: Vec<_> = meta.links.iter().chain(&meta.embeds).collect();
    body.sort_by_key(|l| l.span.start);
    let mut out = Vec::with_capacity(body.len() + meta.property_links.len());
    for link in body {
        let rest = (
            link.target.heading.clone(),
            link.target.block.clone(),
            link.alias.clone(),
        );
        let raw = text.get(link.span.start..link.span.end).unwrap_or_default();
        let (range, syntax) = match link.kind {
            LinkKind::Wiki => {
                let open = if raw.starts_with('!') { 3 } else { 2 };
                let inner = raw
                    .get(open..raw.len().saturating_sub(2))
                    .unwrap_or_default();
                let r = wiki_path(inner);
                let at = link.span.start + open;
                (Some(at + r.start..at + r.end), Syntax::Wiki)
            }
            LinkKind::Markdown => match markdown_destination(raw) {
                Some((dest, angle)) => {
                    let dest_text = &raw[dest.clone()];
                    let path_end = dest_text.find('#').unwrap_or(dest_text.len());
                    let part = &dest_text[..path_end];
                    let start = dest.start + part.len() - part.trim_start().len();
                    let end = dest.start + part.trim_end().len();
                    let at = link.span.start;
                    (
                        Some(at + start..at + end.max(start)),
                        Syntax::Markdown { angle },
                    )
                }
                None => (None, Syntax::Markdown { angle: false }),
            },
        };
        // The located text must read as the parser read it; if not (escapes, entities),
        // the link is not rewritten.
        let range = range.filter(|r| match syntax {
            Syntax::Wiki => text.get(r.clone()) == Some(link.target.path.as_str()),
            Syntax::Markdown { .. } => {
                text.get(r.clone())
                    .map(|t| percent_decode(t).trim().to_owned())
                    == Some(link.target.path.clone())
            }
        });
        out.push(Site {
            range,
            path: link.target.path.clone(),
            syntax,
            rest,
        });
    }
    // Property links: found again in the raw YAML, in order, each matched to the next
    // occurrence that parses to the same link.
    let region = meta
        .frontmatter
        .as_ref()
        .map_or(0..0, |f| f.span.start..f.span.end);
    let yaml = text.get(region.clone()).unwrap_or_default();
    let mut pos = 0;
    for link in &meta.property_links {
        let mut range = None;
        let mut scan = pos;
        while let Some(open) = yaml[scan..].find("[[") {
            let after = scan + open + 2;
            let Some(close) = yaml[after..].find("]]") else {
                break;
            };
            let inner = &yaml[after..after + close];
            if !inner.contains(['[', ']', '\n'])
                && let Some((target, alias)) = parse_wikilink(inner)
            {
                if target == link.target && alias == link.alias {
                    let r = wiki_path(inner);
                    let at = region.start + after;
                    range = Some(at + r.start..at + r.end);
                    pos = after + close + 2;
                    break;
                }
                scan = after + close + 2;
            } else {
                scan = scan + open + 1;
            }
        }
        out.push(Site {
            range,
            path: link.target.path.clone(),
            syntax: Syntax::Wiki,
            rest: (
                link.target.heading.clone(),
                link.target.block.clone(),
                link.alias.clone(),
            ),
        });
    }
    out
}

/// A path segment as a link of `syntax` writes it; `None` when it cannot.
fn encode(syntax: Syntax, segment: &str) -> Option<String> {
    match syntax {
        Syntax::Wiki => {
            (!segment.contains(['|', '#', '[', ']', '\n', '\r'])).then(|| segment.to_owned())
        }
        Syntax::Markdown { angle } => {
            let mut out = String::with_capacity(segment.len());
            for c in segment.chars() {
                let escape = matches!(c, '%' | '#' | '<' | '>' | '\\')
                    || c.is_control()
                    || (!angle && matches!(c, ' ' | '(' | ')' | '[' | ']'));
                if escape {
                    let mut buf = [0u8; 4];
                    for byte in c.encode_utf8(&mut buf).bytes() {
                        let _ = write!(out, "%{byte:02X}");
                    }
                } else {
                    out.push(c);
                }
            }
            Some(out)
        }
    }
}

fn decode(syntax: Syntax, raw: &str) -> String {
    match syntax {
        Syntax::Wiki => raw.to_owned(),
        Syntax::Markdown { .. } => percent_decode(raw),
    }
}

/// The edit that turns the link path at `range` of `text` into `new` (a decoded path),
/// replacing only the segments that differ, each whole. Segments compare without case
/// unless `exact`, so a folder the user wrote in another case keeps its spelling. Returns
/// the edit and the decoded path it leaves.
fn segment_edit(
    text: &str,
    range: &Range<usize>,
    syntax: Syntax,
    new: &str,
    exact: bool,
) -> Option<(TextEdit, String)> {
    let raw = text.get(range.clone())?;
    let old: Vec<&str> = raw.split('/').collect();
    let old_dec: Vec<String> = old.iter().map(|s| decode(syntax, s)).collect();
    let new_segs: Vec<&str> = new.split('/').collect();
    let same = |a: &str, b: &str| if exact { a == b } else { fold(a) == fold(b) };
    let (old_len, new_len) = (old.len(), new_segs.len());
    // Segments equal at the end, then at the start, of what is left.
    let mut tail = 0;
    while tail < old_len
        && tail < new_len
        && same(&old_dec[old_len - 1 - tail], new_segs[new_len - 1 - tail])
    {
        tail += 1;
    }
    let mut head = 0;
    while head < old_len - tail && head < new_len - tail && same(&old_dec[head], new_segs[head]) {
        head += 1;
    }
    let mid = new_segs[head..new_len - tail]
        .iter()
        .map(|seg| encode(syntax, seg))
        .collect::<Option<Vec<String>>>()?
        .join("/");
    let mut starts = Vec::with_capacity(old_len);
    let mut at = 0;
    for seg in &old {
        starts.push(at);
        at += seg.len() + 1;
    }
    let seg_end = |k: usize| starts[k] + old[k].len();
    let old_mid = head < old_len - tail;
    let new_mid = head < new_len - tail;
    let (from, to, insert) = match (old_mid, new_mid) {
        // Segments replaced.
        (true, true) => (starts[head], seg_end(old_len - tail - 1), mid),
        // Segments removed, with the separator after them, or before them at the end.
        (true, false) if tail > 0 => (starts[head], starts[old_len - tail], String::new()),
        (true, false) => (seg_end(head - 1), seg_end(old_len - 1), String::new()),
        // Segments inserted.
        (false, true) if tail > 0 => (starts[head], starts[head], format!("{mid}/")),
        (false, true) => (
            seg_end(old_len - 1),
            seg_end(old_len - 1),
            format!("/{mid}"),
        ),
        (false, false) => return None,
    };
    let new_raw = format!("{}{insert}{}", &raw[..from], &raw[to..]);
    let decoded = decode(syntax, &new_raw).trim().to_owned();
    Some((
        TextEdit {
            start: range.start + from,
            end: range.start + to,
            text: insert,
        },
        decoded,
    ))
}

/// The last `k` segments of `path`.
fn suffix(path: &str, k: usize) -> String {
    let segs: Vec<&str> = path.split('/').collect();
    segs[segs.len().saturating_sub(k)..].join("/")
}

/// `target` (a path from the root) relative to the folder `dir`, always starting with
/// `./` or `../`.
fn relative(dir: Option<&VaultPath>, target: &str) -> String {
    let d: Vec<&str> = dir.map_or_else(Vec::new, |d| d.as_str().split('/').collect());
    let t: Vec<&str> = target.split('/').collect();
    let mut c = 0;
    while c < d.len() && c + 1 < t.len() && d[c] == t[c] {
        c += 1;
    }
    let rest = t[c..].join("/");
    match d.len() - c {
        0 => format!("./{rest}"),
        ups => format!("{}{rest}", "../".repeat(ups)),
    }
}

impl Relinker {
    /// The vault's visible files are `paths`; `moves` are the files that move, old path to
    /// new path. Files that do not move keep their path.
    pub fn new<'a>(
        paths: impl IntoIterator<Item = &'a VaultPath>,
        moves: impl IntoIterator<Item = (VaultPath, VaultPath)>,
    ) -> Self {
        let paths: Vec<&VaultPath> = paths.into_iter().collect();
        let renamed: HashMap<VaultPath, VaultPath> =
            moves.into_iter().filter(|(a, b)| a != b).collect();
        let before = LinkIndex::new(paths.iter().copied());
        let after_paths: Vec<VaultPath> = paths
            .iter()
            .map(|p| renamed.get(*p).unwrap_or(p).clone())
            .collect();
        let after = LinkIndex::new(&after_paths);
        Self {
            before,
            after,
            moved: renamed,
        }
    }

    /// A relinker whose paths before and after the move are given apart, with the files
    /// that move: L3 (P1-08c) puts back the vault a rename left, `before`, beside the vault
    /// as it is now, `after`, in which other files may have come or gone meanwhile.
    pub(crate) fn between<'a>(
        before: impl IntoIterator<Item = &'a VaultPath>,
        after: impl IntoIterator<Item = &'a VaultPath>,
        moves: impl IntoIterator<Item = (VaultPath, VaultPath)>,
    ) -> Self {
        Self {
            before: LinkIndex::new(before),
            after: LinkIndex::new(after),
            moved: moves.into_iter().filter(|(a, b)| a != b).collect(),
        }
    }

    /// The index of the vault after the move.
    pub(crate) fn after(&self) -> &LinkIndex {
        &self.after
    }

    /// Where `path` is after the move.
    #[must_use]
    pub fn moved_to<'a>(&'a self, path: &'a VaultPath) -> &'a VaultPath {
        self.moved.get(path).unwrap_or(path)
    }

    /// The edits the note at `from` (its path before the move) needs so that each of its
    /// links, embeds and property links that named a file before the move names the same
    /// file after it, read from the note's path after the move. Links that did not resolve
    /// are left alone, as is every other byte of `text`.
    ///
    /// Every edit is checked by parsing the edited text: one that would not leave its link
    /// on the file, or would change any other link, is dropped and its link counted in
    /// [`NoteRewrite::stranded`].
    #[must_use]
    pub fn rewrite(&self, from: &VaultPath, text: &str) -> NoteRewrite {
        let from_new = self.moved_to(from).clone();
        let meta = parse_note(text);
        let sites = sites(text, &meta);
        let plans: Vec<Option<Plan>> = sites
            .iter()
            .map(|site| self.plan(from, &from_new, text, site))
            .collect();
        let mut kept: Vec<bool> = plans
            .iter()
            .map(|p| p.as_ref().is_some_and(|p| p.edit.is_some()))
            .collect();
        if kept.iter().any(|k| *k) && !self.check(&from_new, text, &sites, &plans, &kept, None) {
            // Each edit alone, then the ones that passed together; else none.
            for i in 0..kept.len() {
                if kept[i] {
                    kept[i] = self.check(&from_new, text, &sites, &plans, &kept, Some(i));
                }
            }
            if !self.check(&from_new, text, &sites, &plans, &kept, None) {
                kept.fill(false);
            }
        }
        let mut out = NoteRewrite::default();
        for (plan, keep) in plans.iter().zip(&kept) {
            let Some(plan) = plan else { continue };
            match (&plan.edit, keep) {
                (Some((edit, _)), true) => out.edits.push(edit.clone()),
                (Some(_), false) => out.stranded += 1,
                (None, _) => {}
            }
        }
        // Links already stranded before any edit was tried.
        out.stranded += sites
            .iter()
            .zip(&plans)
            .filter(|(site, plan)| {
                plan.as_ref().is_some_and(|p| {
                    p.edit.is_none() && self.after.resolve(&from_new, &site.path) != Some(&p.expect)
                })
            })
            .count();
        out.edits.sort_by_key(|e| e.start);
        out
    }

    /// What one link needs: `None` for a link that did not resolve before the move.
    fn plan(
        &self,
        from: &VaultPath,
        from_new: &VaultPath,
        text: &str,
        site: &Site,
    ) -> Option<Plan> {
        let old = self.before.resolve(from, &site.path)?;
        let expect = self.moved_to(old).clone();
        if self.after.resolve(from_new, &site.path) == Some(&expect) {
            return Some(Plan { expect, edit: None });
        }
        let edit = site
            .range
            .as_ref()
            .and_then(|range| self.new_path(from_new, text, range, site, old, &expect));
        Some(Plan { expect, edit })
    }

    /// The edit that makes the link at `range` name `target` (the file `old` after the
    /// move) from `from_new`, in the form the user wrote, else as Obsidian writes an
    /// ambiguous name.
    fn new_path(
        &self,
        from_new: &VaultPath,
        text: &str,
        range: &Range<usize>,
        site: &Site,
        old: &VaultPath,
        target: &VaultPath,
    ) -> Option<(TextEdit, String)> {
        let written = site.path.as_str();
        let last = written.rsplit('/').next().unwrap_or(written);
        let keep_ext = !old.is_note()
            || last
                .get(last.len().saturating_sub(3)..)
                .is_some_and(|ext| ext.eq_ignore_ascii_case(".md"));
        let name = target.file_name();
        let name = if target.is_note() && !keep_ext {
            &name[..name.len() - 3]
        } else {
            name
        };
        let full = match target.parent() {
            Some(dir) => format!("{}/{name}", dir.as_str()),
            None => name.to_owned(),
        };
        let rooted = format!("/{full}");
        let mut candidates = match form(written) {
            Form::Suffix(k) => vec![suffix(&full, k), full.clone(), rooted],
            Form::Rooted => vec![rooted],
            Form::Relative => vec![
                relative(from_new.parent().as_ref(), &full),
                full.clone(),
                rooted,
            ],
            Form::Exact => vec![full.clone(), rooted],
        };
        candidates.dedup();
        for candidate in candidates {
            if self.after.resolve(from_new, &candidate) != Some(target) {
                continue;
            }
            for exact in [false, true] {
                if let Some((edit, decoded)) =
                    segment_edit(text, range, site.syntax, &candidate, exact)
                    && self.after.resolve(from_new, &decoded) == Some(target)
                {
                    return Some((edit, decoded));
                }
            }
        }
        None
    }

    /// Whether the text with the `kept` edits (or only edit `only`) parses to the same
    /// links, each kept edit's link naming its file, and every other link as before:
    /// unchanged, and on its file when it named one.
    fn check(
        &self,
        from_new: &VaultPath,
        text: &str,
        sites: &[Site],
        plans: &[Option<Plan>],
        kept: &[bool],
        only: Option<usize>,
    ) -> bool {
        let applied = |i: usize| only.map_or(kept[i], |o| o == i);
        let mut edits: Vec<&TextEdit> = plans
            .iter()
            .enumerate()
            .filter(|(i, _)| applied(*i))
            .filter_map(|(_, p)| p.as_ref()?.edit.as_ref().map(|(e, _)| e))
            .collect();
        edits.sort_by_key(|e| e.start);
        let new_text = apply(text, edits.into_iter());
        let new_sites = sites_of(&new_text);
        if new_sites.len() != sites.len() {
            return false;
        }
        sites
            .iter()
            .zip(&new_sites)
            .zip(plans)
            .enumerate()
            .all(|(i, ((old, new), plan))| {
                if old.rest != new.rest || old.syntax != new.syntax {
                    return false;
                }
                match plan {
                    Some(Plan {
                        expect,
                        edit: Some((_, path)),
                    }) if applied(i) => {
                        new.path == *path && self.after.resolve(from_new, path) == Some(expect)
                    }
                    // Unchanged text reads the same from the same note.
                    _ => new.path == old.path,
                }
            })
    }
}

fn sites_of(text: &str) -> Vec<Site> {
    sites(text, &parse_note(text))
}

// ---------------------------------------------------------------------------------------
// L3 (P1-08c): mending the characters one rewrite wrote into a link
// (document-model.md, "Links and renames").

/// A link found by where it is: the bytes of its path, how it is written, and the parts a
/// mend leaves alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Spot {
    /// The bytes of the link's path in the note's text.
    pub(crate) path: Range<usize>,
    syntax: Syntax,
    rest: (Option<String>, Option<String>, Option<String>),
}

impl Spot {
    /// The path as resolution reads it.
    fn decoded(&self, text: &str) -> String {
        decode(self.syntax, text.get(self.path.clone()).unwrap_or_default())
            .trim()
            .to_owned()
    }
}

/// The links of `text` whose path is found in the text, in [`sites`]'s order.
fn spots(text: &str) -> Vec<Spot> {
    sites_of(text)
        .into_iter()
        .filter_map(|s| {
            Some(Spot {
                path: s.range?,
                syntax: s.syntax,
                rest: s.rest,
            })
        })
        .collect()
}

/// The link of `text` whose path holds the bytes `range`.
pub(crate) fn link_at(text: &str, range: &Range<usize>) -> Option<Spot> {
    spots(text)
        .into_iter()
        .find(|s| s.path.start <= range.start && range.end <= s.path.end)
}

/// The file the link at `spot` names, read from the note at `from`.
pub(crate) fn named<'a>(
    index: &'a LinkIndex,
    from: &VaultPath,
    text: &str,
    spot: &Spot,
) -> Option<&'a VaultPath> {
    index.resolve(from, &spot.decoded(text))
}

/// Whether the link at `spot` names `target`, read from the note at `from`.
pub(crate) fn names(
    index: &LinkIndex,
    from: &VaultPath,
    text: &str,
    spot: &Spot,
    target: &VaultPath,
) -> bool {
    named(index, from, text, spot) == Some(target)
}

/// `path` written as a link of `syntax` writes it, segment by segment; `None` when a
/// segment cannot be written.
fn encode_path(syntax: Syntax, path: &str) -> Option<String> {
    path.split('/')
        .map(|seg| match seg {
            "" | "." | ".." => Some(seg.to_owned()),
            _ => encode(syntax, seg),
        })
        .collect::<Option<Vec<String>>>()
        .map(|segs| segs.join("/"))
}

/// The ways a link written as `intended` (a decoded path) writes `target`'s path from the
/// note at `from`, in the order a rewrite tries them, encoded for `syntax`.
fn forms(syntax: Syntax, from: &VaultPath, intended: &str, target: &VaultPath) -> Vec<String> {
    let last = intended.rsplit('/').next().unwrap_or(intended);
    let keep_ext = !target.is_note()
        || last
            .get(last.len().saturating_sub(3)..)
            .is_some_and(|ext| ext.eq_ignore_ascii_case(".md"));
    let name = target.file_name();
    let name = if target.is_note() && !keep_ext {
        &name[..name.len() - 3]
    } else {
        name
    };
    let full = match target.parent() {
        Some(dir) => format!("{}/{name}", dir.as_str()),
        None => name.to_owned(),
    };
    let rooted = format!("/{full}");
    let mut out = match form(intended) {
        Form::Suffix(k) => vec![suffix(&full, k), full.clone(), rooted],
        Form::Rooted => vec![rooted],
        Form::Relative => vec![
            relative(from.parent().as_ref(), &full),
            full.clone(),
            rooted,
        ],
        Form::Exact => vec![full, rooted],
    };
    out.dedup();
    out.into_iter()
        .filter_map(|c| encode_path(syntax, &c))
        .collect()
}

/// Whether `text` reads as `before` does, but for the link at index `at`, which names
/// `target` from `from` and keeps its syntax and its heading, block and display text.
fn only_retargets(
    index: &LinkIndex,
    from: &VaultPath,
    before: &[Spot],
    old: &str,
    text: &str,
    at: usize,
    target: &VaultPath,
) -> bool {
    let after = spots(text);
    after.len() == before.len()
        && before.iter().zip(&after).enumerate().all(|(i, (b, a))| {
            if a.rest != b.rest || a.syntax != b.syntax {
                return false;
            }
            if i == at {
                names(index, from, text, a, target)
            } else {
                a.decoded(text) == b.decoded(old)
            }
        })
}

/// L3's new text for the bytes `span` of `text`, which lie in one link's path: the first
/// that leaves the link naming `target` (read from the note at `from`, every other link as
/// it was): nothing at all first, then the part of each way the link's form writes
/// `target`'s path that the link's other characters, before and after the span, leave
/// (letters compared without ASCII case). `intended` is the link's path as the rewrite
/// that wrote the span wrote it (decoded), which gives the form. `None` when none does.
pub(crate) fn refill(
    index: &LinkIndex,
    from: &VaultPath,
    text: &str,
    span: &Range<usize>,
    target: &VaultPath,
    intended: &str,
) -> Option<String> {
    let all = spots(text);
    let at = all
        .iter()
        .position(|s| s.path.start <= span.start && span.end <= s.path.end)?;
    let spot = &all[at];
    let prefix = text.get(spot.path.start..span.start)?.as_bytes();
    let suffix = text.get(span.end..spot.path.end)?.as_bytes();
    let mut tries = vec![String::new()];
    for c in forms(spot.syntax, from, intended, target) {
        let b = c.as_bytes();
        let fits = b.len() >= prefix.len() + suffix.len()
            && b[..prefix.len()].eq_ignore_ascii_case(prefix)
            && b[b.len() - suffix.len()..].eq_ignore_ascii_case(suffix);
        if let Some(mid) = c.get(prefix.len()..c.len() - suffix.len())
            && fits
            && !tries.iter().any(|t| t == mid)
        {
            tries.push(mid.to_owned());
        }
    }
    tries.into_iter().find(|x| {
        let new = format!("{}{x}{}", &text[..span.start], &text[span.end..]);
        only_retargets(index, from, &all, text, &new, at, target)
    })
}

/// L3's edit inside the bytes `span` of `text` when the span's rewrite is the one that
/// stands, and the carry-forward's (P1-08c): the link the span is in is read as that
/// rewrite wrote it, `link` (its path, the span at byte `at` of it), and `relinker` moves
/// the file it named. `None` when it needs none, or when the edit it needs is not within
/// the span (it would change other characters).
pub(crate) fn remap(
    relinker: &Relinker,
    from: &VaultPath,
    text: &str,
    span: &Range<usize>,
    link: &str,
    at: usize,
) -> Option<TextEdit> {
    let spot = link_at(text, span)?;
    let written = format!(
        "{}{link}{}",
        &text[..spot.path.start],
        &text[spot.path.end..]
    );
    let start = spot.path.start + at;
    let end = start + span.len();
    if written.get(start..end) != text.get(span.clone()) {
        return None;
    }
    let path = spot.path.start..spot.path.start + link.len();
    let mut ours = relinker
        .rewrite(from, &written)
        .edits
        .into_iter()
        .filter(|e| e.start >= path.start && e.end <= path.end);
    let edit = ours.next()?;
    if ours.next().is_some() || edit.start < start || edit.end > end {
        return None;
    }
    Some(TextEdit {
        start: edit.start - start + span.start,
        end: edit.end - start + span.start,
        text: edit.text,
    })
}

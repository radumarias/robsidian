//! Kanban boards in the Obsidian Kanban plugin's file format (row P5-04; the format is
//! written out in `docs/design/kanban-format.md`).
//!
//! A board is a Markdown note. [`parse_board`] reads it into lanes and cards without
//! changing a byte of it: every lane, card and the settings block carries the byte range
//! it came from. There is no serializer. An operation ([`Board::move_card`],
//! [`Board::add_card`], [`Board::edit_card`], [`Board::set_checked`],
//! [`Board::move_lane`]) returns [`TextEdit`]s against the text that was parsed, and each
//! edit touches only the lines it names. The edits go through the document model like any
//! other text change, so a move in this app is a Markdown edit a CRDT peer or Obsidian
//! Kanban reads as one.
//!
//! The API cannot fail on text: a note that is not a board gives `None`, and a board
//! always parses, whatever stands between the lanes.
//!
//! ```
//! use robsidian_core::kanban::{apply_edits, parse_board};
//!
//! let text = "---\n\nkanban-plugin: board\n\n---\n\n## Todo\n\n- [ ] Write\n- [ ] Ship\n\n\n\n## Done\n\n**Complete**\n\n\n\n";
//! let board = parse_board(text).unwrap();
//! let edits = board.move_card(0, 1, 1, 0).unwrap();
//! assert_eq!(
//!     apply_edits(text, &edits),
//!     "---\n\nkanban-plugin: board\n\n---\n\n## Todo\n\n- [ ] Write\n\n\n\n## Done\n\n**Complete**\n- [x] Ship\n\n\n\n"
//! );
//! ```

use std::ops::Range;

use serde_yaml_ng::Value;

use crate::links::TextEdit;
use crate::markdown::parse_note;

#[cfg(test)]
mod tests;

/// Names a text: the first bytes of its SHA-256, in hex. Not a secret and not stored; it
/// only tells a client (or an agent tool) whether the note changed under its board.
pub(crate) fn rev_of(text: &str) -> String {
    format!("{:?}", crate::model::Hash::of(text.as_bytes()))
}

/// The heading text of the archive section. The plugin translates it; this is the English
/// label the plugin writes by default.
const ARCHIVE_LABEL: &str = "Archive";
/// The line that marks a lane whose cards are done. The plugin translates the word.
const COMPLETE_MARKER: &str = "**Complete**";
/// The line that opens the settings block.
const SETTINGS_OPEN: &str = "%% kanban:settings";
/// The indent of a card's continuation lines, as the plugin writes it.
const INDENT: &str = "    ";

/// Why an operation on a board was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KanbanError {
    /// No lane has this index.
    #[error("no lane {0}")]
    NoLane(usize),
    /// No card has this index in the lane.
    #[error("no card {card} in lane {lane}")]
    NoCard {
        /// The lane asked for.
        lane: usize,
        /// The card asked for.
        card: usize,
    },
    /// A card's text must not be empty.
    #[error("a card needs text")]
    EmptyText,
    /// The card is a plain list item, with no `[ ]` to check.
    #[error("card {card} in lane {lane} has no checkbox")]
    NoCheckbox {
        /// The lane of the card.
        lane: usize,
        /// The card.
        card: usize,
    },
}

/// A board: the lanes, the archive and the settings block of a Kanban note, each with the
/// range of the text it was read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Board {
    source: String,
    eol: &'static str,
    /// The value of `kanban-plugin` in the frontmatter: `board`, or `basic` in older files.
    pub format: String,
    /// The lanes, in file order.
    pub lanes: Vec<Lane>,
    /// The cards of the archive section, in file order. Empty when there is none.
    pub archive: Vec<Card>,
    /// The settings block, when the file has one.
    pub settings: Option<Settings>,
    prelude: Range<usize>,
    archive_span: Option<Range<usize>>,
}

/// A lane: a heading and the cards under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lane {
    /// The heading text without the `(n)` limit, as written otherwise.
    pub title: String,
    /// The card limit written as `(n)` at the end of the heading.
    pub max_items: Option<u32>,
    /// The lane has the `**Complete**` line: cards moved here are checked.
    pub complete: bool,
    /// The cards, in file order.
    pub cards: Vec<Card>,
    /// From the start of the heading to the start of the next lane, the archive or the
    /// settings block. It holds the blank lines that follow the cards.
    pub span: Range<usize>,
    /// Where a card goes when the lane has none.
    empty_at: usize,
}

/// A card: one top-level list item of a lane, with its continuation lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// The character in the brackets of `- [ ]`, or `None` for a plain list item.
    pub check: Option<char>,
    /// The card's text without the checkbox, with continuation lines joined by `\n` and
    /// their indent removed, and without the block id.
    pub text: String,
    /// The block id at the end of the first line, without `^`.
    pub block_id: Option<String>,
    /// The date inside `@{...}`, as written (the plugin's date format is a setting).
    pub date: Option<String>,
    /// The time inside `@@{...}`, as written.
    pub time: Option<String>,
    /// The tags in the text, without `#`.
    pub tags: Vec<String>,
    /// The targets of the `[[wikilinks]]` and Markdown links in the text.
    pub links: Vec<String>,
    /// The whole lines of the card, with the line break at the end of the last one.
    pub span: Range<usize>,
    /// The text after the checkbox, up to the end of the last line (no line break).
    body: Range<usize>,
    /// The byte of the check character.
    check_at: Option<usize>,
}

impl Card {
    /// True when the card is checked: any character but a space in the brackets.
    #[must_use]
    pub fn checked(&self) -> bool {
        self.check.is_some_and(|c| c != ' ')
    }
}

/// The settings block at the end of the file: `%% kanban:settings`, a fenced JSON object
/// and `%%`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// From the `%% kanban:settings` line to the end of the closing `%%` line. It is never
    /// edited: the plugin owns it.
    pub span: Range<usize>,
    /// The text between the fences, when the block has them.
    pub json: Option<String>,
    /// The prefix before `{date}` in a card. `@` unless the settings say otherwise.
    pub date_trigger: String,
    /// The prefix before `{time}` in a card. `@@` unless the settings say otherwise.
    pub time_trigger: String,
}

/// One line of the source.
#[derive(Clone, Copy)]
struct Line {
    start: usize,
    /// End of the text, before `\r\n` or `\n`.
    end: usize,
    /// Start of the next line.
    next: usize,
}

fn lines_of(source: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut start = 0;
    while start < source.len() {
        let next = source[start..]
            .find('\n')
            .map_or(source.len(), |i| start + i + 1);
        let mut end = if source[start..next].ends_with('\n') {
            next - 1
        } else {
            next
        };
        if source[start..end].ends_with('\r') {
            end -= 1;
        }
        lines.push(Line { start, end, next });
        start = next;
    }
    lines
}

fn is_blank(s: &str) -> bool {
    s.trim().is_empty()
}

fn is_indented(s: &str) -> bool {
    s.starts_with(' ') || s.starts_with('\t')
}

/// A thematic break: three or more of one of `*`, `-`, `_`, with spaces between.
fn is_break(s: &str) -> bool {
    let t = s.trim();
    let Some(c) = t.chars().next() else {
        return false;
    };
    matches!(c, '*' | '-' | '_')
        && t.chars().filter(|&x| x == c).count() >= 3
        && t.chars().all(|x| x == c || x == ' ')
}

/// The text of an ATX heading of any depth.
fn heading(s: &str) -> Option<&str> {
    let hashes = s.chars().take_while(|&c| c == '#').count();
    if (1..=6).contains(&hashes) && s[hashes..].starts_with(' ') {
        Some(s[hashes..].trim())
    } else {
        None
    }
}

/// Splits `Title (3)` into the title and the limit, as the plugin does.
fn lane_title(s: &str) -> (String, Option<u32>) {
    if let Some(open) = s.strip_suffix(')').and_then(|t| t.rfind('(')) {
        let digits = &s[open + 1..s.len() - 1];
        if !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
            && let Ok(n) = digits.parse()
        {
            return (s[..open].trim_end().to_owned(), Some(n));
        }
    }
    (s.to_owned(), None)
}

/// Splits ` ^id` off the end of a line.
fn split_block_id(line: &str) -> (&str, Option<&str>) {
    if let Some(at) = line.rfind('^') {
        let id = &line[at + 1..];
        let before = &line[..at];
        if !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && before.ends_with(char::is_whitespace)
        {
            return (before.trim_end(), Some(id));
        }
    }
    (line, None)
}

/// The text inside `{...}` after `trigger`, skipping a match that is the end of a longer
/// run of the same character (the `@{` inside `@@{`).
fn braced(text: &str, trigger: &str) -> Option<String> {
    let needle = format!("{trigger}{{");
    let last = trigger.chars().last()?;
    let mut from = 0;
    while let Some(i) = text[from..].find(&needle) {
        let at = from + i;
        let inner = at + needle.len();
        if !text[..at].ends_with(last) {
            return text[inner..]
                .find('}')
                .map(|e| text[inner..inner + e].to_owned());
        }
        from = inner;
    }
    None
}

fn read_settings(source: &str, span: Range<usize>) -> Settings {
    let block = &source[span.clone()];
    let json = block.find("```").and_then(|open| {
        let after = block[open + 3..].find('\n')? + open + 4;
        let close = block[after..].find("```")? + after;
        Some(block[after..close].trim_end().to_owned())
    });
    let value = json
        .as_deref()
        .and_then(|j| serde_yaml_ng::from_str::<Value>(j).ok());
    let get = |key: &str, default: &str| {
        value
            .as_ref()
            .and_then(|v| v.get(key))
            .and_then(Value::as_str)
            .map_or_else(|| default.to_owned(), str::to_owned)
    };
    Settings {
        span,
        json,
        date_trigger: get("date-trigger", "@"),
        time_trigger: get("time-trigger", "@@"),
    }
}

/// Reads the cards of a run of lines: each top-level list item with the indented lines
/// (and blank lines between them) that follow.
fn read_cards(source: &str, lines: &[Line], settings: Option<&Settings>) -> Vec<Card> {
    let (date_trigger, time_trigger) = settings.map_or(("@", "@@"), |s| {
        (s.date_trigger.as_str(), s.time_trigger.as_str())
    });
    let text_of = |l: &Line| &source[l.start..l.end];
    let mut cards = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let first = text_of(&lines[i]);
        let Some(marker) = ["- ", "* ", "+ "].iter().find(|m| first.starts_with(**m)) else {
            i += 1;
            continue;
        };
        let mut last = i;
        let mut k = i + 1;
        while k < lines.len() {
            let t = text_of(&lines[k]);
            if is_blank(t) {
                let Some(m) = (k..lines.len()).find(|&m| !is_blank(text_of(&lines[m]))) else {
                    break;
                };
                if is_indented(text_of(&lines[m])) {
                    last = m;
                    k = m + 1;
                    continue;
                }
                break;
            }
            if is_indented(t) {
                last = k;
                k += 1;
            } else {
                break;
            }
        }
        // The checkbox: `[c]` followed by a space or the end of the line.
        let after_marker = lines[i].start + marker.len();
        let rest = &source[after_marker..lines[i].end];
        let mut chars = rest.chars();
        let (check, check_at, content_start) = match (chars.next(), chars.next(), chars.next()) {
            (Some('['), Some(c), Some(']'))
                if rest[1 + c.len_utf8() + 1..].is_empty()
                    || rest[1 + c.len_utf8() + 1..].starts_with(' ') =>
            {
                let skip = 1 + c.len_utf8() + 1;
                let space = usize::from(rest[skip..].starts_with(' '));
                (Some(c), Some(after_marker + 1), after_marker + skip + space)
            }
            _ => (None, None, after_marker),
        };
        let body = content_start..lines[last].end;
        let mut parts = vec![source[content_start..lines[i].end].to_owned()];
        for l in &lines[i + 1..=last] {
            let t = text_of(l);
            let t = t
                .strip_prefix(INDENT)
                .or_else(|| t.strip_prefix('\t'))
                .unwrap_or_else(|| t.trim_start());
            parts.push(t.to_owned());
        }
        let first_line = parts[0].clone();
        let (head, id) = split_block_id(&first_line);
        head.clone_into(&mut parts[0]);
        let text = parts.join("\n").trim().to_owned();
        let note = parse_note(&text);
        cards.push(Card {
            check,
            date: braced(&text, date_trigger),
            time: braced(&text, time_trigger),
            tags: note.tags.iter().map(|t| t.name.clone()).collect(),
            links: note.links.iter().map(|l| l.target.path.clone()).collect(),
            block_id: id.map(str::to_owned),
            text,
            span: lines[i].start..lines[last].next,
            body,
            check_at,
        });
        i = last + 1;
    }
    cards
}

/// Reads a note as a Kanban board. `None` when its frontmatter has no `kanban-plugin: board`
/// (or `basic`).
#[must_use]
pub fn parse_board(text: &str) -> Option<Board> {
    let lines = lines_of(text);
    let t = |l: &Line| &text[l.start..l.end];
    if lines.first().map(|l| t(l).trim_end()) != Some("---") {
        return None;
    }
    let fm_close = (1..lines.len()).find(|&i| matches!(t(&lines[i]).trim_end(), "---" | "..."))?;
    let format = lines[1..fm_close].iter().find_map(|l| {
        let (key, value) = t(l).split_once(':')?;
        (key.trim() == "kanban-plugin").then(|| value.trim().trim_matches(['"', '\'']).to_owned())
    })?;
    if format != "board" && format != "basic" {
        return None;
    }
    let body = fm_close + 1;

    // The settings block runs to the end of the file's last `%%` line.
    let settings_at = (body..lines.len()).find(|&i| t(&lines[i]).trim_end() == SETTINGS_OPEN);
    let settings_end_line = settings_at.map(|s| {
        (s + 1..lines.len())
            .find(|&i| t(&lines[i]).trim_end() == "%%")
            .map_or(lines.len(), |i| i + 1)
    });
    let settings = settings_at
        .zip(settings_end_line)
        .map(|(s, e)| read_settings(text, lines[s].start..lines[e - 1].next));
    let region_end = settings_at.unwrap_or(lines.len());
    let end_offset = settings_at.map_or(text.len(), |s| lines[s].start);

    // Lane headings and the archive.
    let mut heads: Vec<usize> = Vec::new();
    let mut archive_break: Option<usize> = None;
    let mut prev_nonblank: Option<usize> = None;
    for i in body..region_end {
        let line = t(&lines[i]);
        if archive_break.is_none()
            && let Some(title) = heading(line)
        {
            let after_break = prev_nonblank.is_some_and(|p| is_break(t(&lines[p])));
            if after_break && title == ARCHIVE_LABEL {
                archive_break = prev_nonblank;
            } else {
                heads.push(i);
            }
        }
        if !is_blank(line) {
            prev_nonblank = Some(i);
        }
    }

    let first_lane = heads.first().map(|&h| lines[h].start);
    let archive_start = archive_break.map(|b| lines[b].start);
    let prelude_end = first_lane.or(archive_start).unwrap_or(end_offset);
    let mut found = Vec::new();
    for (n, &h) in heads.iter().enumerate() {
        let end_line = heads.get(n + 1).copied();
        let end = end_line
            .map(|e| lines[e].start)
            .or(archive_start)
            .unwrap_or(end_offset);
        let upto = end_line.or(archive_break).unwrap_or(region_end);
        let (title, max_items) = lane_title(heading(t(&lines[h])).unwrap_or_default());
        let mut empty_at = lines[h].next;
        let mut complete = false;
        let mut from = h + 1;
        if from < upto && is_blank(t(&lines[from])) {
            empty_at = lines[from].next;
            from += 1;
        }
        if from < upto && t(&lines[from]).trim_end() == COMPLETE_MARKER {
            complete = true;
            empty_at = lines[from].next;
            from += 1;
        }
        let cards = read_cards(text, &lines[from..upto], settings.as_ref());
        found.push(Lane {
            title,
            max_items,
            complete,
            cards,
            span: lines[h].start..end,
            empty_at,
        });
    }

    let archive_span = archive_start.map(|s| s..end_offset);
    let archive = archive_break.map_or_else(Vec::new, |b| {
        let from = (b + 1..region_end)
            .find(|&i| heading(t(&lines[i])).is_some())
            .map_or(region_end, |i| i + 1);
        read_cards(text, &lines[from..region_end], settings.as_ref())
    });

    Some(Board {
        source: text.to_owned(),
        eol: if text.contains("\r\n") { "\r\n" } else { "\n" },
        format,
        lanes: found,
        archive,
        settings,
        prelude: 0..prelude_end,
        archive_span,
    })
}

/// `text` with `edits` applied. The edits must be in text order and not overlap, as every
/// operation of [`Board`] returns them.
///
/// # Panics
///
/// Panics when an edit is out of order, overlaps another, or is not on a character boundary.
#[must_use]
pub fn apply_edits(text: &str, edits: &[TextEdit]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for e in edits {
        assert!(e.start >= at && e.end >= e.start, "edits out of order");
        out.push_str(&text[at..e.start]);
        out.push_str(&e.text);
        at = e.end;
    }
    out.push_str(&text[at..]);
    out
}

impl Board {
    /// The text the board was read from.
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The board written back from its parts: the text before the first lane, each lane,
    /// the archive and the settings block, as they were read. It is the text that was
    /// parsed, byte for byte.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::with_capacity(self.source.len());
        out.push_str(&self.source[self.prelude.clone()]);
        for lane in &self.lanes {
            out.push_str(&self.source[lane.span.clone()]);
        }
        if let Some(a) = &self.archive_span {
            out.push_str(&self.source[a.clone()]);
        }
        if let Some(s) = &self.settings {
            out.push_str(&self.source[s.span.start..]);
        }
        out
    }

    /// `edits` applied to the board's text.
    #[must_use]
    pub fn apply(&self, edits: &[TextEdit]) -> String {
        apply_edits(&self.source, edits)
    }

    fn lane(&self, lane: usize) -> Result<&Lane, KanbanError> {
        self.lanes.get(lane).ok_or(KanbanError::NoLane(lane))
    }

    fn card(&self, lane: usize, card: usize) -> Result<&Card, KanbanError> {
        self.lane(lane)?
            .cards
            .get(card)
            .ok_or(KanbanError::NoCard { lane, card })
    }

    /// The edit that inserts whole lines at a line start.
    fn insert_lines(&self, at: usize, lines: &str) -> TextEdit {
        let lead =
            if at == self.source.len() && !self.source.is_empty() && !self.source.ends_with('\n') {
                self.eol
            } else {
                ""
            };
        let tail = if lines.ends_with('\n') { "" } else { self.eol };
        TextEdit {
            start: at,
            end: at,
            text: format!("{lead}{lines}{tail}"),
        }
    }

    /// The edit that removes whole lines.
    fn remove_lines(&self, range: &Range<usize>) -> TextEdit {
        let mut start = range.start;
        // The last line of a file without a final line break: take the break before it.
        if range.end == self.source.len() && !self.source.ends_with('\n') && start > 0 {
            start -= if self.source[..start].ends_with("\r\n") {
                2
            } else {
                1
            };
        }
        TextEdit {
            start,
            end: range.end,
            text: String::new(),
        }
    }

    /// Where lines go to become card `at` of `lane`, with `skip` left out of the count.
    fn card_slot(&self, lane: usize, at: Option<usize>, skip: Option<usize>) -> usize {
        let l = &self.lanes[lane];
        let cards: Vec<&Card> = l
            .cards
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != skip)
            .map(|(_, c)| c)
            .collect();
        match at {
            Some(i) if i < cards.len() => cards[i].span.start,
            _ => cards.last().map_or(l.empty_at, |c| c.span.end),
        }
    }

    /// A card's text for a card line: continuation lines indented, the block id back on
    /// the first line.
    fn card_body(&self, text: &str, block_id: Option<&str>) -> Result<String, KanbanError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(KanbanError::EmptyText);
        }
        let mut lines: Vec<String> = text
            .lines()
            .map(|l| l.trim_end_matches('\r').to_owned())
            .collect();
        if let Some(id) = block_id
            && split_block_id(&lines[0]).1.is_none()
        {
            lines[0] = format!("{} ^{id}", lines[0]);
        }
        let sep = format!("{}{INDENT}", self.eol);
        Ok(lines.join(&sep))
    }

    /// Adds a card with `text` to `lane` before card `at`, or at the end when `at` is
    /// `None` or past the last card. In a `**Complete**` lane the card is checked.
    ///
    /// # Errors
    ///
    /// When the lane does not exist or `text` is empty.
    pub fn add_card(
        &self,
        lane: usize,
        at: Option<usize>,
        text: &str,
    ) -> Result<Vec<TextEdit>, KanbanError> {
        let l = self.lane(lane)?;
        let body = self.card_body(text, None)?;
        let mark = if l.complete { 'x' } else { ' ' };
        let card = format!("- [{mark}] {body}{}", self.eol);
        Ok(vec![
            self.insert_lines(self.card_slot(lane, at, None), &card),
        ])
    }

    /// Replaces the text of a card. The card's checkbox and its block id stay.
    ///
    /// # Errors
    ///
    /// When the card does not exist or `text` is empty.
    pub fn edit_card(
        &self,
        lane: usize,
        card: usize,
        text: &str,
    ) -> Result<Vec<TextEdit>, KanbanError> {
        let c = self.card(lane, card)?;
        let body = self.card_body(text, c.block_id.as_deref())?;
        if self.source[c.body.clone()] == *body {
            return Ok(Vec::new());
        }
        Ok(vec![TextEdit {
            start: c.body.start,
            end: c.body.end,
            text: body,
        }])
    }

    /// Checks or unchecks a card: one character of the file changes.
    ///
    /// # Errors
    ///
    /// When the card does not exist or is a plain list item.
    pub fn set_checked(
        &self,
        lane: usize,
        card: usize,
        checked: bool,
    ) -> Result<Vec<TextEdit>, KanbanError> {
        let c = self.card(lane, card)?;
        let at = c.check_at.ok_or(KanbanError::NoCheckbox { lane, card })?;
        if c.checked() == checked {
            return Ok(Vec::new());
        }
        let old = c.check.unwrap_or(' ');
        Ok(vec![TextEdit {
            start: at,
            end: at + old.len_utf8(),
            text: if checked { "x" } else { " " }.to_owned(),
        }])
    }

    /// Moves a card to be card `to_card` of `to_lane` (its place in that lane after the
    /// move). A card moved into a `**Complete**` lane is checked, and one moved out of such
    /// a lane into one that is not is unchecked, as the plugin does.
    ///
    /// # Errors
    ///
    /// When the card or the target lane does not exist.
    pub fn move_card(
        &self,
        from_lane: usize,
        from_card: usize,
        to_lane: usize,
        to_card: usize,
    ) -> Result<Vec<TextEdit>, KanbanError> {
        let c = self.card(from_lane, from_card)?;
        let target = self.lane(to_lane)?;
        let same = from_lane == to_lane;
        if same && to_card.min(target.cards.len() - 1) == from_card {
            return Ok(Vec::new());
        }
        let source_complete = self.lanes[from_lane].complete;
        let mut raw = self.source[c.span.clone()].to_owned();
        if let Some(at) = c.check_at {
            let new = match (c.checked(), target.complete, source_complete) {
                (false, true, _) if !same => Some('x'),
                (true, false, true) => Some(' '),
                _ => None,
            };
            if let Some(ch) = new {
                let old = c.check.unwrap_or(' ');
                let rel = at - c.span.start;
                raw.replace_range(rel..rel + old.len_utf8(), &ch.to_string());
            }
        }
        let remove = self.remove_lines(&c.span);
        let slot = self.card_slot(to_lane, Some(to_card), same.then_some(from_card));
        let insert = self.insert_lines(slot, &raw);
        Ok(order(remove, insert))
    }

    /// Moves a lane, with the blank lines after it, to be lane `to` (its place after the
    /// move).
    ///
    /// # Errors
    ///
    /// When a lane does not exist.
    pub fn move_lane(&self, from: usize, to: usize) -> Result<Vec<TextEdit>, KanbanError> {
        let l = self.lane(from)?;
        self.lane(to)?;
        if from == to {
            return Ok(Vec::new());
        }
        let rest: Vec<&Lane> = self
            .lanes
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != from)
            .map(|(_, l)| l)
            .collect();
        let slot = if to < rest.len() {
            rest[to].span.start
        } else {
            rest[rest.len() - 1].span.end
        };
        let remove = self.remove_lines(&l.span);
        let insert = self.insert_lines(slot, &self.source[l.span.clone()]);
        Ok(order(remove, insert))
    }
}

/// The two edits of a move in text order.
fn order(a: TextEdit, b: TextEdit) -> Vec<TextEdit> {
    if (a.start, a.end) <= (b.start, b.end) {
        vec![a, b]
    } else {
        vec![b, a]
    }
}

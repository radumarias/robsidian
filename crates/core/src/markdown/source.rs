//! Maps the line and column positions that `comrak` reports to byte offsets, and keeps
//! track of which bytes must not be scanned for tags.

use super::model::Span;
use comrak::nodes::Sourcepos;

/// Line index for one note.
pub(crate) struct SourceMap<'a> {
    text: &'a str,
    line_starts: Vec<usize>,
}

impl<'a> SourceMap<'a> {
    /// `first_line` is where line 1 begins, which is after a byte order mark if there is one.
    pub(crate) fn new(text: &'a str, first_line: usize) -> Self {
        let mut line_starts = vec![first_line];
        line_starts.extend(
            text.bytes()
                .enumerate()
                .skip(first_line)
                .filter(|&(_, b)| b == b'\n')
                .map(|(i, _)| i + 1),
        );
        Self { text, line_starts }
    }

    pub(crate) fn text(&self) -> &'a str {
        self.text
    }

    fn floor(&self, mut i: usize) -> usize {
        i = i.min(self.text.len());
        while !self.text.is_char_boundary(i) {
            i -= 1;
        }
        i
    }

    fn ceil(&self, mut i: usize) -> usize {
        i = i.min(self.text.len());
        while !self.text.is_char_boundary(i) {
            i += 1;
        }
        i
    }

    /// The 1-based line that holds `offset`.
    pub(crate) fn line_of(&self, offset: usize) -> usize {
        self.line_starts.partition_point(|&s| s <= offset).max(1)
    }

    /// Byte offset where `line` (1-based) starts, or the end of the text past the last line.
    pub(crate) fn line_start(&self, line: usize) -> usize {
        self.line_starts
            .get(line.saturating_sub(1))
            .copied()
            .unwrap_or(self.text.len())
    }

    /// Byte offset of the end of `line`, before its line break.
    pub(crate) fn line_end(&self, line: usize) -> usize {
        let start = self.line_start(line);
        let rest = &self.text[start..];
        let len = rest.find('\n').unwrap_or(rest.len());
        let mut end = start + len;
        if end > start && self.text.as_bytes()[end - 1] == b'\r' {
            end -= 1;
        }
        end
    }

    /// Converts a `comrak` position, whose end column is inclusive, to a byte range.
    pub(crate) fn range(&self, sp: Sourcepos) -> Option<(usize, usize)> {
        if sp.start.line == 0 || sp.end.line == 0 {
            return None;
        }
        let start = self.floor(self.line_start(sp.start.line) + sp.start.column.saturating_sub(1));
        let end = self.ceil(self.line_start(sp.end.line) + sp.end.column);
        (start <= end).then_some((start, end))
    }

    pub(crate) fn span_of(&self, start: usize, end: usize) -> Span {
        Span {
            start,
            end,
            line: self.line_of(start),
        }
    }

    pub(crate) fn span(&self, sp: Sourcepos) -> Option<Span> {
        self.range(sp).map(|(s, e)| self.span_of(s, e))
    }
}

/// One flag per byte of the source: set where text is not prose.
pub(crate) struct Mask(Vec<bool>);

impl Mask {
    pub(crate) fn new(len: usize) -> Self {
        Self(vec![false; len])
    }

    pub(crate) fn set(&mut self, start: usize, end: usize) {
        let end = end.min(self.0.len());
        if start < end {
            self.0[start..end].fill(true);
        }
    }

    pub(crate) fn is_set(&self, i: usize) -> bool {
        self.0.get(i).copied().unwrap_or(false)
    }
}

//! Converts the byte offsets of a parsed note to UTF-16 code units.
//!
//! The parser works in UTF-8 bytes, which is what a Rust slice needs. Everything that
//! crosses a boundary (core-api.md, decision 10) counts UTF-16 code units, which is what
//! a JavaScript string and `CodeMirror` count. [`NoteMetadata::to_utf16`] converts once, when
//! a reply is built.

use super::model::{NoteMetadata, Span};

/// How many fewer UTF-16 code units than UTF-8 bytes precede a byte offset.
struct Shrink {
    /// For each non-ASCII character: the byte offset just after it, and the total
    /// shrinkage up to and including it.
    steps: Vec<(usize, usize)>,
}

impl Shrink {
    fn new(source: &str) -> Self {
        let mut total = 0;
        let mut steps = Vec::new();
        for (at, c) in source.char_indices().filter(|(_, c)| !c.is_ascii()) {
            total += c.len_utf8() - c.len_utf16();
            steps.push((at + c.len_utf8(), total));
        }
        Self { steps }
    }

    /// The UTF-16 offset of a byte offset that sits on a character boundary. An offset
    /// inside a character counts that character as not yet passed.
    fn utf16(&self, byte: usize) -> usize {
        let passed = self.steps.partition_point(|&(end, _)| end <= byte);
        let shrink = passed.checked_sub(1).map_or(0, |i| self.steps[i].1);
        byte - shrink
    }

    fn span(&self, span: &mut Span) {
        span.start = self.utf16(span.start);
        span.end = self.utf16(span.end);
    }
}

impl NoteMetadata {
    /// Converts every [`Span`] from UTF-8 byte offsets into `source` to UTF-16 code unit
    /// offsets into the same text, in place. `line` does not change.
    ///
    /// `source` must be the text this metadata was parsed from, and the call must be made
    /// once: a second call would convert offsets that are already UTF-16. A note with only
    /// ASCII text, the common case for the cost, is left as it is.
    pub fn to_utf16(&mut self, source: &str) {
        if source.is_ascii() {
            return;
        }
        let shrink = Shrink::new(source);
        let each = |span: &mut Span| shrink.span(span);
        if let Some(frontmatter) = &mut self.frontmatter {
            each(&mut frontmatter.span);
        }
        self.tags.iter_mut().for_each(|t| each(&mut t.span));
        self.links.iter_mut().for_each(|l| each(&mut l.span));
        self.embeds.iter_mut().for_each(|l| each(&mut l.span));
        self.headings.iter_mut().for_each(|h| each(&mut h.span));
        self.block_ids.iter_mut().for_each(|b| each(&mut b.span));
        self.callouts.iter_mut().for_each(|c| each(&mut c.span));
        self.tasks.iter_mut().for_each(|t| each(&mut t.span));
    }
}

/// Converts byte offsets into `source` to UTF-16 code unit offsets, in place. For a range an
/// answer computes itself, such as the part of a note a link names; the parsed spans use
/// [`NoteMetadata::to_utf16`].
pub(crate) fn offsets_to_utf16(source: &str, offsets: &mut [&mut usize]) {
    if source.is_ascii() {
        return;
    }
    let shrink = Shrink::new(source);
    for offset in offsets {
        **offset = shrink.utf16(**offset);
    }
}

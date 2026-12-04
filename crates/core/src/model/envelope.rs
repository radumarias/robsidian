//! Text on disk: a file's bytes as canonical text plus an envelope ("Decoding and
//! encoding"). `encode(decode(bytes)) == bytes` for every file the core can decode.

use similar::{Algorithm, DiffTag, TextDiff};

/// A line ending.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Eol {
    Lf,
    CrLf,
    Cr,
}

impl Eol {
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Lf => b"\n",
            Self::CrLf => b"\r\n",
            Self::Cr => b"\r",
        }
    }

    fn code(self) -> u8 {
        match self {
            Self::Lf => 0,
            Self::CrLf => 1,
            Self::Cr => 2,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Lf),
            1 => Some(Self::CrLf),
            2 => Some(Self::Cr),
            _ => None,
        }
    }
}

/// What decoding removed: the BOM, the most common line ending, and the breaks that use
/// another one (by index of the break).
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Envelope {
    pub(crate) bom: bool,
    pub(crate) eol: Eol,
    pub(crate) exceptions: Vec<(u32, Eol)>,
}

impl Default for Envelope {
    /// `\n`, no BOM: how a note that reached a device by sync is written.
    fn default() -> Self {
        Self {
            bom: false,
            eol: Eol::Lf,
            exceptions: Vec::new(),
        }
    }
}

/// A file's bytes, decoded.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Decoded {
    Text { text: String, envelope: Envelope },
    NotUtf8,
}

const BOM: &[u8] = b"\xEF\xBB\xBF";

/// Every `\r\n`, lone `\r` and `\n` made `\n`, with the ending each break had.
fn breaks(s: &str) -> (String, Vec<Eol>) {
    let mut text = String::with_capacity(s.len());
    let mut endings = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' if chars.peek() == Some(&'\n') => {
                chars.next();
                text.push('\n');
                endings.push(Eol::CrLf);
            }
            '\r' => {
                text.push('\n');
                endings.push(Eol::Cr);
            }
            '\n' => {
                text.push('\n');
                endings.push(Eol::Lf);
            }
            c => text.push(c),
        }
    }
    (text, endings)
}

/// A text with its line breaks made `\n`, as [`decode`] makes them: what text from
/// elsewhere (an agent tool's arguments) is matched against a note's canonical text with.
pub(crate) fn canonical_breaks(s: &str) -> String {
    breaks(s).0
}

/// Bytes to canonical text: BOM removed, every `\r\n`, `\r` and `\n` made `\n`.
pub(crate) fn decode(bytes: &[u8]) -> Decoded {
    let (bom, rest) = match bytes.strip_prefix(BOM) {
        Some(rest) => (true, rest),
        None => (false, bytes),
    };
    let Ok(s) = core::str::from_utf8(rest) else {
        return Decoded::NotUtf8;
    };
    let (text, endings) = breaks(s);
    let count = |e: Eol| endings.iter().filter(|x| **x == e).count();
    let (lf, crlf, cr) = (count(Eol::Lf), count(Eol::CrLf), count(Eol::Cr));
    let eol = if lf >= crlf && lf >= cr {
        Eol::Lf
    } else if crlf >= cr {
        Eol::CrLf
    } else {
        Eol::Cr
    };
    let exceptions = endings
        .iter()
        .enumerate()
        .filter(|(_, e)| **e != eol)
        .map(|(i, e)| (u32::try_from(i).unwrap_or(u32::MAX), *e))
        .collect();
    Decoded::Text {
        text,
        envelope: Envelope {
            bom,
            eol,
            exceptions,
        },
    }
}

impl Envelope {
    /// The ending of each break of a text with `breaks` line breaks.
    fn endings(&self, breaks: usize) -> Vec<Eol> {
        let mut out = vec![self.eol; breaks];
        for (i, e) in &self.exceptions {
            if let Some(slot) = usize::try_from(*i).ok().and_then(|i| out.get_mut(i)) {
                *slot = *e;
            }
        }
        out
    }

    /// The envelope's own bytes, for the disk record.
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        let mut out = vec![u8::from(self.bom), self.eol.code()];
        for (i, e) in &self.exceptions {
            out.extend_from_slice(&i.to_le_bytes());
            out.push(e.code());
        }
        out
    }

    pub(crate) fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (&bom, rest) = bytes.split_first()?;
        let (&eol, mut rest) = rest.split_first()?;
        let mut exceptions = Vec::new();
        while !rest.is_empty() {
            let (head, tail) = rest.split_at_checked(5)?;
            let index = u32::from_le_bytes(head[..4].try_into().ok()?);
            exceptions.push((index, Eol::from_code(head[4])?));
            rest = tail;
        }
        Some(Self {
            bom: bom != 0,
            eol: Eol::from_code(eol)?,
            exceptions,
        })
    }
}

/// Canonical text to bytes. Each break of `new` takes its ending from the file through a
/// line diff of `old` (the text the envelope was decoded with) and `new`: an unchanged line
/// keeps its ending, the k-th new line of a replaced block takes the k-th old line's, and
/// any further line takes the most common ending.
pub(crate) fn encode(new: &str, old: &str, envelope: &Envelope) -> Vec<u8> {
    let old_endings = envelope.endings(old.matches('\n').count());
    let mut new_endings: Vec<Eol> = Vec::with_capacity(new.matches('\n').count());
    if new == old {
        new_endings.clone_from(&old_endings);
    } else {
        let lines = TextDiff::configure()
            .algorithm(Algorithm::Histogram)
            .diff_lines(old, new);
        let ends_line = |s: Option<&str>| s.is_some_and(|l| l.ends_with('\n'));
        for op in lines.ops() {
            let (tag, o, n) = op.as_tag_tuple();
            let old_breaks: Vec<Eol> = o
                .clone()
                .filter(|i| ends_line(lines.old_slice(*i)))
                .map(|i| old_endings.get(i).copied().unwrap_or(envelope.eol))
                .collect();
            let new_breaks = n.clone().filter(|i| ends_line(lines.new_slice(*i))).count();
            match tag {
                DiffTag::Equal | DiffTag::Replace => {
                    for k in 0..new_breaks {
                        new_endings.push(old_breaks.get(k).copied().unwrap_or(envelope.eol));
                    }
                }
                DiffTag::Insert => {
                    new_endings.extend(core::iter::repeat_n(envelope.eol, new_breaks));
                }
                DiffTag::Delete => {}
            }
        }
    }
    let mut out = Vec::with_capacity(new.len() + 8);
    if envelope.bom {
        out.extend_from_slice(BOM);
    }
    let mut breaks = new_endings.iter();
    for piece in new.split_inclusive('\n') {
        match piece.strip_suffix('\n') {
            Some(line) => {
                out.extend_from_slice(line.as_bytes());
                out.extend_from_slice(breaks.next().copied().unwrap_or(envelope.eol).bytes());
            }
            None => out.extend_from_slice(piece.as_bytes()),
        }
    }
    out
}

/// Decodes `bytes` and encodes the result again with a changed text.
#[cfg(test)]
fn rewrite(bytes: &[u8], edit: impl FnOnce(&str) -> String) -> Vec<u8> {
    let Decoded::Text { text, envelope } = decode(bytes) else {
        panic!("not UTF-8");
    };
    encode(&edit(&text), &text, &envelope)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        for bytes in [
            &b"a\r\nb\r\n"[..],
            b"a\r\nb\nc\r\n",
            b"\xEF\xBB\xBF# T\n",
            b"a\nb",
            b"x\ry\r\n\n",
            b"",
        ] {
            let Decoded::Text { text, envelope } = decode(bytes) else {
                panic!()
            };
            assert!(!text.contains('\r'));
            assert_eq!(encode(&text, &text, &envelope), bytes);
            assert_eq!(Envelope::from_bytes(&envelope.to_bytes()), Some(envelope));
        }
        assert_eq!(decode(b"\xff\xfe"), Decoded::NotUtf8);
    }

    #[test]
    fn e21_line_endings() {
        // (a)
        assert_eq!(
            rewrite(b"a\r\nb\r\n", |t| format!("{t}c\n")),
            b"a\r\nb\r\nc\r\n"
        );
        // (b)
        let Decoded::Text { envelope, .. } = decode(b"a\r\nb\nc\r\n") else {
            panic!()
        };
        assert_eq!(envelope.eol, Eol::CrLf);
        assert_eq!(envelope.exceptions, vec![(1, Eol::Lf)]);
        assert_eq!(
            rewrite(b"a\r\nb\nc\r\n", |t| t.replace('b', "B")),
            b"a\r\nB\nc\r\n"
        );
        assert_eq!(
            rewrite(b"a\r\nb\nc\r\n", |t| format!("{t}d\n")),
            b"a\r\nb\nc\r\nd\r\n"
        );
        // (c)
        assert_eq!(
            rewrite(b"\xEF\xBB\xBF# T\n", |t| format!("{t}x\n")),
            b"\xEF\xBB\xBF# T\nx\n"
        );
        // (d)
        assert_eq!(rewrite(b"a\nb", |t| format!("{t}c")), b"a\nbc");
        // (e)
        let (Decoded::Text { text: a, .. }, Decoded::Text { text: b, envelope }) =
            (decode(b"a\r\nb\r\n"), decode(b"a\nb\n"))
        else {
            panic!()
        };
        assert_eq!(a, b);
        assert_eq!(envelope.eol, Eol::Lf);
    }
}

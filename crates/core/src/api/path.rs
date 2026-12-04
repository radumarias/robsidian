//! Vault-relative paths.

use core::fmt;

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use super::ErrorCode;
use crate::error::{Error, Target};

/// A validated, vault-relative, `/`-separated UTF-8 path.
///
/// - Relative to the vault root, with no leading or trailing `/`.
/// - Not empty. No empty, `.` or `..` segment. No `\0` and no `\` (a Windows backend turns
///   `\` into `/` before building one).
///
/// Names are kept exactly as storage reports them, including case and Unicode
/// normalization. A path is vault-secret: [`as_str`](Self::as_str) is the only way to its
/// text, there is no `Display`, and `Debug` prints only its length, so `{:?}` of a value
/// holding a path is safe to log.
///
/// ```
/// # use robsidian_core::api::VaultPath;
/// let path = VaultPath::new("Projects/Plan.md").unwrap();
/// assert_eq!(path.file_name(), "Plan.md");
/// assert_eq!(path.parent().unwrap().as_str(), "Projects");
/// assert!(path.is_note());
/// assert_eq!(format!("{path:?}"), "VaultPath(<16 bytes>)");
/// assert!(VaultPath::new("/abs").is_err());
/// assert!(VaultPath::new("a/../b").is_err());
/// ```
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(try_from = "String", into = "String")]
pub struct VaultPath(String);

fn invalid(code: ErrorCode) -> Error {
    Error::Invalid {
        code,
        target: Target::None,
    }
}

impl VaultPath {
    /// Checks and wraps `s`.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] with [`ErrorCode::PathEmpty`] for `""`, and with
    /// [`ErrorCode::PathSegment`] for a leading or trailing `/`, an empty, `.` or `..`
    /// segment, or a `\0` or `\`.
    pub fn new(s: impl Into<String>) -> Result<Self, Error> {
        let s = s.into();
        if s.is_empty() {
            return Err(invalid(ErrorCode::PathEmpty));
        }
        let bad_segment =
            |seg: &str| seg.is_empty() || seg == "." || seg == ".." || seg.contains(['\0', '\\']);
        if s.split('/').any(bad_segment) {
            return Err(invalid(ErrorCode::PathSegment));
        }
        Ok(Self(s))
    }

    /// The path's text. Vault-secret: never log it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The folder holding this path, or `None` at the vault root.
    #[must_use]
    pub fn parent(&self) -> Option<Self> {
        self.0
            .rsplit_once('/')
            .map(|(parent, _)| Self(parent.to_owned()))
    }

    /// The last segment.
    #[must_use]
    pub fn file_name(&self) -> &str {
        self.0.rsplit_once('/').map_or(&self.0, |(_, name)| name)
    }

    /// The text after the last `.` of the file name, when there is a non-empty stem and a
    /// non-empty extension.
    #[must_use]
    pub fn extension(&self) -> Option<&str> {
        match self.file_name().rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => Some(ext),
            _ => None,
        }
    }

    /// This path with `segment` appended. `segment` may hold several `/`-separated
    /// segments.
    ///
    /// # Errors
    ///
    /// As [`VaultPath::new`] for the joined text.
    pub fn join(&self, segment: &str) -> Result<Self, Error> {
        Self::new(format!("{}/{segment}", self.0))
    }

    /// A note is a file whose extension is `md`, compared without case.
    #[must_use]
    pub fn is_note(&self) -> bool {
        self.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
    }

    /// Whether a segment starts with `.` (`.obsidian/`, `.trash/`, `.git/`). Such a path is
    /// not a note: the core does not index it and never writes into it, except `.trash/`.
    #[must_use]
    pub fn is_hidden(&self) -> bool {
        self.0.split('/').any(|seg| seg.starts_with('.'))
    }

    /// NFC plus case folding. Finds collisions on case-insensitive storage and is used by
    /// link resolution (P1-03). Never a stored name.
    #[must_use]
    pub fn key(&self) -> PathKey {
        PathKey(fold(&self.0))
    }

    /// Problems that would stop the file working on another OS or in Obsidian. The UI asks
    /// before the app creates such a name; existing names are accepted.
    #[must_use]
    pub fn portability(&self) -> Vec<PathWarning> {
        let mut warnings = Vec::new();
        let mut add = |w| {
            if !warnings.contains(&w) {
                warnings.push(w);
            }
        };
        for seg in self.0.split('/') {
            if seg.contains(['*', '"', '<', '>', ':', '|', '?']) {
                add(PathWarning::ReservedCharacter);
            }
            if seg.contains(['#', '^', '[', ']', '|']) {
                add(PathWarning::BreaksWikilinks);
            }
            if seg.ends_with(['.', ' ']) {
                add(PathWarning::TrailingDotOrSpace);
            }
            if is_windows_reserved(seg) {
                add(PathWarning::ReservedName);
            }
        }
        warnings
    }
}

/// NFC plus case folding: the text a [`PathKey`] holds. Link resolution folds the text of a
/// link the same way, so a link and a path match exactly when their keys are equal.
pub(crate) fn fold(s: &str) -> String {
    // ASCII is its own NFC form, and its lower case is ASCII: the same result without the
    // two normalization passes, which were a quarter of an index build (P5-09b).
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    let folded: String = s.nfc().flat_map(char::to_lowercase).collect();
    folded.nfc().collect()
}

fn is_windows_reserved(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment).trim_end();
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.len() == 4
            && matches!(upper.as_bytes()[3], b'1'..=b'9'))
}

impl fmt::Debug for VaultPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VaultPath(<{} bytes>)", self.0.len())
    }
}

impl TryFrom<String> for VaultPath {
    type Error = Error;

    fn try_from(s: String) -> Result<Self, Error> {
        Self::new(s)
    }
}

impl From<VaultPath> for String {
    fn from(path: VaultPath) -> String {
        path.0
    }
}

/// A path folded for comparison: NFC and lower case. Never stored as a name. Its `Debug`
/// is redacted like [`VaultPath`]'s.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PathKey(String);

impl PathKey {
    /// The folded text. Vault-secret: never log it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for PathKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PathKey(<{} bytes>)", self.0.len())
    }
}

/// Why a name may not work on another OS or in Obsidian.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PathWarning {
    /// One of `* " < > : | ?`, which Windows does not allow.
    ReservedCharacter,
    /// A Windows reserved name such as `CON` or `LPT1`, with or without an extension.
    ReservedName,
    /// A trailing dot or space, which Windows drops.
    TrailingDotOrSpace,
    /// One of `# ^ [ ] |`, which break wikilinks.
    BreaksWikilinks,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> VaultPath {
        VaultPath::new(s).unwrap()
    }

    #[test]
    fn rejects_bad_paths() {
        assert_eq!(VaultPath::new("").unwrap_err().code(), ErrorCode::PathEmpty);
        for bad in [
            "/a", "a/", "a//b", ".", "a/./b", "..", "a/..", "a\0b", "a\\b",
        ] {
            assert_eq!(
                VaultPath::new(bad).unwrap_err().code(),
                ErrorCode::PathSegment,
                "{bad:?}"
            );
        }
    }

    /// `fold` without its ASCII shortcut.
    fn fold_slow(s: &str) -> String {
        let folded: String = s.nfc().flat_map(char::to_lowercase).collect();
        folded.nfc().collect()
    }

    #[test]
    fn folds_ascii_as_the_full_rule_does() {
        let all: String = (0u8..=127).map(char::from).collect();
        for s in [all.as_str(), "", "Folder 3/Note 12.md", "MiXeD#^[]|.md"] {
            assert_eq!(fold(s), fold_slow(s), "{s:?}");
        }
        for s in [
            "Café",
            "Cafe\u{301}",
            "ΣΊΣΥΦΟΣ",
            "İstanbul",
            "Москва",
            "会議",
        ] {
            assert_eq!(fold(s), fold_slow(s), "{s:?}");
        }
    }

    #[cfg(not(target_family = "wasm"))]
    proptest::proptest! {
        #[test]
        fn fold_matches_the_full_rule(s in "\\PC{0,24}") {
            proptest::prop_assert_eq!(fold(&s), fold_slow(&s));
        }
    }

    #[test]
    fn keeps_names_as_given() {
        let nfd = "Cafe\u{301}.md";
        assert_eq!(p(nfd).as_str(), nfd);
        assert_eq!(p(nfd).key(), p("café.MD").key());
    }

    #[test]
    fn parts() {
        let path = p("a/b/.config");
        assert_eq!(path.file_name(), ".config");
        assert_eq!(path.extension(), None);
        assert!(path.is_hidden());
        assert_eq!(p("x.tar.gz").extension(), Some("gz"));
        assert_eq!(p("top.md").parent(), None);
        assert!(p("Notes/Today.MD").is_note());
        assert!(!p("img.png").is_note());
        assert_eq!(p("a").join("b/c.md").unwrap().as_str(), "a/b/c.md");
        assert!(p("a").join("../b").is_err());
    }

    #[test]
    fn portability_warnings() {
        assert_eq!(p("Plain name.md").portability(), Vec::new());
        assert_eq!(p("con.md").portability(), vec![PathWarning::ReservedName]);
        assert_eq!(
            p("a?b|c.md").portability(),
            vec![PathWarning::ReservedCharacter, PathWarning::BreaksWikilinks]
        );
        assert_eq!(
            p("dir./x").portability(),
            vec![PathWarning::TrailingDotOrSpace]
        );
        assert_eq!(p("COM10.md").portability(), Vec::new());
    }

    #[test]
    fn serde_checks_on_the_way_in() {
        assert_eq!(serde_json::to_string(&p("a/b.md")).unwrap(), "\"a/b.md\"");
        assert!(serde_json::from_str::<VaultPath>("\"../x\"").is_err());
    }
}

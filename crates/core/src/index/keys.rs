//! The lookup keys of the index: names compared as Obsidian compares them, without case
//! and in NFC.

use crate::api::VaultPath;

/// `s` in NFC, lower-cased, in NFC again (as `VaultPath::key` and link resolution fold).
#[must_use]
pub fn text_key(s: &str) -> String {
    crate::api::fold(s)
}

/// `s` made loose: NFD, combining marks removed, lower case, NFC. How the query language
/// compares names and property values.
#[must_use]
pub(crate) fn loose(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    use unicode_normalization::char::is_combining_mark;
    let stripped: String = s.nfd().filter(|c| !is_combining_mark(*c)).collect();
    stripped.to_lowercase().nfc().collect()
}

fn strip_md(key: &str) -> &str {
    key.strip_suffix(".md").unwrap_or(key)
}

/// The key a file is found under by a link: its file name without case, a note's without
/// its `.md`. `Projects/Alpha.md` is `alpha`, `Attachments/Plan.PNG` is `plan.png`.
#[must_use]
pub fn name_key(path: &VaultPath) -> String {
    let key = text_key(path.file_name());
    if path.is_note() {
        strip_md(&key).to_owned()
    } else {
        key
    }
}

/// The key a link target is looked up by: its last segment, folded as [`name_key`] folds,
/// with a trailing `.md` removed. Every file whose [`name_key`] equals it is a candidate.
/// A blank target (a link into the same note) has the empty key.
#[must_use]
pub fn link_key(target: &str) -> String {
    let last = target
        .trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    strip_md(&text_key(last)).to_owned()
}

/// A tag's key: tags compare without case (`#Todo` is `#todo`).
#[must_use]
pub fn tag_key(tag: &str) -> String {
    text_key(tag)
}

/// The text a note is titled by in the index: its file name without `.md`.
pub(crate) fn display_name(path: &VaultPath) -> &str {
    let name = path.file_name();
    if path.is_note() {
        &name[..name.len() - 3]
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> VaultPath {
        VaultPath::new(s).unwrap()
    }

    #[test]
    fn keys_fold_case_unicode_and_the_note_extension() {
        assert_eq!(name_key(&p("Projects/Alpha.md")), "alpha");
        assert_eq!(name_key(&p("Projects/Alpha.MD")), "alpha");
        assert_eq!(name_key(&p("a/Plan.PNG")), "plan.png");
        assert_eq!(link_key("Projects/Alpha"), "alpha");
        assert_eq!(link_key("Alpha.md"), "alpha");
        assert_eq!(link_key("plan.png"), "plan.png");
        assert_eq!(link_key(""), "");
        // NFD input folds to the same key as NFC.
        assert_eq!(link_key("Cafe\u{301}"), name_key(&p("café.md")));
        assert_eq!(tag_key("Project/Alpha"), "project/alpha");
        assert_eq!(display_name(&p("a/Note.md")), "Note");
        assert_eq!(display_name(&p("a/x.png")), "x.png");
    }
}

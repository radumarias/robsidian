//! Text in scripts written without spaces between words (Chinese, Japanese, Korean, Thai,
//! Lao, Khmer, Myanmar). `unicode61` makes one token of a whole run of such text, so a
//! word inside it cannot be found; these runs also go into `fts_cjk`, whose trigram
//! tokenizer finds any substring of three characters or more (shorter ones through
//! `LIKE`, which the trigram table also serves).

/// Whether `c` belongs to a script written without spaces between words.
pub(crate) fn unsegmented(c: char) -> bool {
    matches!(u32::from(c),
        0x0E00..=0x0EFF          // Thai, Lao
        | 0x1000..=0x109F        // Myanmar
        | 0x1100..=0x11FF        // Hangul Jamo
        | 0x1780..=0x17FF        // Khmer
        | 0x3040..=0x30FF        // Hiragana, Katakana
        | 0x3130..=0x318F        // Hangul compatibility Jamo
        | 0x31F0..=0x31FF        // Katakana extension
        | 0x3400..=0x4DBF        // CJK extension A
        | 0x4E00..=0x9FFF        // CJK unified ideographs
        | 0xAC00..=0xD7AF        // Hangul syllables
        | 0xF900..=0xFAFF        // CJK compatibility ideographs
        | 0xFF66..=0xFF9F        // Half-width Katakana
        | 0x20000..=0x3134F      // CJK extensions B to G
    )
}

/// The runs of unsegmented text in `text`, one per line; empty when there is none.
pub(crate) fn runs(text: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in text.chars() {
        if unsegmented(c) {
            out.push(c);
            inside = true;
        } else if inside {
            out.push('\n');
            inside = false;
        }
    }
    if out.ends_with('\n') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_keep_only_unsegmented_text() {
        assert_eq!(runs("plain café"), "");
        assert_eq!(runs("a 東京の会議 b 회의록 c"), "東京の会議\n회의록");
        assert_eq!(runs("ภาษาไทย"), "ภาษาไทย");
    }
}

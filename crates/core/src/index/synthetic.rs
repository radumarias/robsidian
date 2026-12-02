//! A deterministic synthetic vault for the index's budget tests and benchmarks (feature
//! `test-util`): notes in folders with properties, headings, paragraphs in several
//! scripts, wikilinks (some unresolved), embeds, tags and tasks.

#![allow(
    clippy::format_push_string,
    reason = "a generator for tests: the allocations do not matter"
)]

use crate::api::VaultPath;

/// The generated vault.
pub struct SyntheticVault {
    /// Notes and their texts, in path order.
    pub notes: Vec<(VaultPath, String)>,
    /// Attachments the embeds point to (most of them; some embeds stay unresolved).
    pub attachments: Vec<VaultPath>,
}

/// xorshift64*: a small generator with a fixed sequence per seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    #[allow(clippy::cast_possible_truncation, reason = "below n")]
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

const WORDS: &[&str] = &[
    "the",
    "index",
    "note",
    "vault",
    "graph",
    "link",
    "search",
    "meeting",
    "project",
    "review",
    "design",
    "budget",
    "release",
    "worker",
    "browser",
    "sync",
    "draft",
    "plan",
    "question",
    "answer",
    "idea",
    "reading",
    "summary",
    "chapter",
    "garden",
    "kitchen",
    "travel",
    "morning",
    "evening",
    "river",
    "mountain",
    "café",
    "naïve",
    "Zürich",
    "résumé",
    "señor",
    "Ελλάδα",
    "Москва",
];
const CJK: &[&str] = &[
    "東京の会議メモ",
    "今日は良い天気です",
    "知识管理系统",
    "회의록 정리",
];
const TAGS: &[&str] = &[
    "project/alpha",
    "project/beta",
    "todo",
    "reading",
    "idea",
    "meeting",
    "Daily",
    "area/health",
];

fn sentence(rng: &mut Rng, out: &mut String) {
    let n = 6 + rng.below(12);
    for i in 0..n {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(rng.pick(WORDS));
    }
    out.push('.');
}

fn note_name(i: usize) -> String {
    format!("Note {i}")
}

fn note_path(i: usize) -> String {
    format!("Folder {}/{}.md", i % 50, note_name(i))
}

/// A vault of `notes` notes, the same for the same `seed`. Notes average about 1.7 KB.
///
/// # Panics
///
/// Never: every generated path is valid.
#[must_use]
pub fn synthetic_vault(notes: usize, seed: u64) -> SyntheticVault {
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let attachments = notes / 20;
    let mut out = Vec::with_capacity(notes);
    for i in 0..notes {
        let mut t = String::with_capacity(2048);
        if rng.below(10) < 4 {
            t.push_str("---\n");
            t.push_str(&format!("aliases: [\"N{i}\", \"Alias {i}\"]\n"));
            t.push_str(&format!("tags: [{}, {}]\n", rng.pick(TAGS), rng.pick(TAGS)));
            t.push_str(&format!(
                "related: \"[[{}]]\"\n",
                note_name(rng.below(notes))
            ));
            t.push_str("---\n");
        }
        t.push_str(&format!("# {}\n\n", note_name(i)));
        let sections = 2 + rng.below(4);
        for s in 0..sections {
            t.push_str(&format!("## Section {s}\n\n"));
            let paragraphs = 1 + rng.below(3);
            for _ in 0..paragraphs {
                let sentences = 2 + rng.below(4);
                for _ in 0..sentences {
                    sentence(&mut rng, &mut t);
                    t.push(' ');
                    match rng.below(8) {
                        0 => {
                            // About one link in ten points to no note.
                            let target = if rng.below(10) == 0 {
                                format!("Missing {}", rng.below(notes))
                            } else {
                                note_name(rng.below(notes))
                            };
                            t.push_str(&format!("See [[{target}]]. "));
                        }
                        1 => t.push_str(&format!(
                            "Also [[{}#Section 1|this part]]. ",
                            note_name(rng.below(notes))
                        )),
                        2 => t.push_str(&format!("#{} ", rng.pick(TAGS))),
                        3 => {
                            t.push_str(rng.pick(CJK));
                            t.push(' ');
                        }
                        4 => t.push_str(&format!(
                            "[md link]({}) ",
                            note_path(rng.below(notes)).replace(' ', "%20")
                        )),
                        _ => {}
                    }
                }
                t.push_str("\n\n");
            }
            if rng.below(3) == 0 {
                for k in 0..=rng.below(4) {
                    let done = if rng.below(2) == 0 { ' ' } else { 'x' };
                    t.push_str(&format!("- [{done}] Task {k} for [[{}]]\n", note_name(i)));
                }
                t.push('\n');
            }
            if attachments > 0 && rng.below(6) == 0 {
                t.push_str(&format!(
                    "![[image-{}.png]]\n\n",
                    rng.below(attachments + attachments / 10 + 1)
                ));
            }
        }
        out.push((VaultPath::new(note_path(i)).expect("path"), t));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    let attachments = (0..attachments)
        .map(|i| VaultPath::new(format!("Attachments/image-{i}.png")).expect("path"))
        .collect();
    SyntheticVault {
        notes: out,
        attachments,
    }
}

impl SyntheticVault {
    /// About `bytes` of note text: the notes from `from` on, one after another (without
    /// their properties blocks), for the edit budget of a long note.
    #[must_use]
    pub fn long_text(&self, from: usize, bytes: usize) -> String {
        let mut out = String::with_capacity(bytes + 4096);
        for (_, text) in self.notes.iter().cycle().skip(from) {
            if out.len() >= bytes {
                break;
            }
            let body = text
                .strip_prefix("---\n")
                .and_then(|t| t.split_once("\n---\n"))
                .map_or(text.as_str(), |(_, b)| b);
            out.push_str(body);
        }
        out
    }

    /// `text` as an edit in the editor changes it: a heading near the middle gets a word
    /// and a link.
    #[must_use]
    pub fn edit(text: &str) -> String {
        let at = text[text.len() / 2..]
            .find("\n## ")
            .map_or(text.len(), |i| text.len() / 2 + i + 4);
        format!("{}edited [[Note 1]] {}", &text[..at], &text[at..])
    }
}

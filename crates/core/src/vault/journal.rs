//! The link-rewrite journal (P1-08c; document-model.md, "Links and renames"): what this
//! device's renames and moves wrote into other notes' links, kept privately so that L3 can
//! mend those characters when the rename does not stand.
//!
//! One entry per rename or move with link rewrites, written in the rename's own commit
//! and keyed by the entry it renamed and the `rev` it wrote. An entry holds the registers
//! the rename wrote, as written, and one [`Span`] per link it wrote characters into: the
//! ids of those characters, the file the link names, the path it named, and the link's
//! path as written. A rename that replaced a clash repair's name also keeps the rewrites
//! that repair's register listed, as [`Kept`]: the guard keeps them for the file. Private
//! state keeps it in `dm_journal`; the vault loads it at open.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use yrs::Any;

use crate::api::{FileId, VaultPath};
use crate::model::FolderId;
use crate::model::vaultdoc::{
    self, Entry as Renamed, Parent, Reg, as_str, as_u64, name_any, num, parent_any,
};

/// The characters one rewrite inserted into one link.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Span {
    /// The note whose document they were inserted in.
    pub(crate) note: FileId,
    /// Their ids: the client, and the clock range `from..to` (UTF-16 units).
    pub(crate) client: u64,
    pub(crate) from: u32,
    pub(crate) to: u32,
    /// The file the link names.
    pub(crate) target: FileId,
    /// The path of `target` the link named when they were written.
    pub(crate) path: VaultPath,
    /// The link's path then, as the text held it, and the byte of it where they start.
    pub(crate) link: String,
    pub(crate) at: u32,
}

/// The characters another device's rename wrote into one link, listed by a clash
/// repair's name register that this device's rename of the file replaced. While the link
/// holds them and names a file with the name they were written for, no rename here
/// rewrites them: they are the other rename's, and L3 there mends them.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Kept {
    /// The note whose document they are in.
    pub(crate) note: FileId,
    /// Their ids: the client, and the clock range `from..to` (UTF-16 units).
    pub(crate) client: u64,
    pub(crate) from: u32,
    pub(crate) to: u32,
    /// The name's stem before the repair, lower-cased.
    pub(crate) was: String,
}

/// One rename or move whose links this device rewrote, or that replaced a repair's name.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Entry {
    /// The file or folder it renamed or moved.
    pub(crate) renamed: Renamed,
    /// The registers it wrote, as written.
    pub(crate) name: Option<Any>,
    pub(crate) parent: Option<Any>,
    pub(crate) spans: Vec<Span>,
    pub(crate) kept: Vec<Kept>,
}

impl Entry {
    /// The key it is stored under: its entry and the `rev` it wrote.
    pub(crate) fn key(&self) -> String {
        let rev = self
            .name()
            .map_or(0, |r| r.rev)
            .max(self.parent().map_or(0, |r| r.rev));
        let entry = match self.renamed {
            Renamed::File(id) => format!("file:{id}"),
            Renamed::Folder(id) => format!("folder:{id}"),
        };
        // Zero-padded, so keys order by `rev` within one entry.
        format!("{entry}:{rev:016}")
    }

    /// The `name` it wrote.
    pub(crate) fn name(&self) -> Option<Reg<String>> {
        self.name.as_ref().and_then(vaultdoc::name_of)
    }

    /// The `parent` it wrote.
    pub(crate) fn parent(&self) -> Option<Reg<Parent>> {
        self.parent.as_ref().and_then(vaultdoc::parent_of)
    }

    /// The registers a rename wrote.
    pub(crate) fn new(
        renamed: Renamed,
        (name, parent): (Option<&Reg<String>>, Option<&Reg<Parent>>),
        spans: Vec<Span>,
        kept: Vec<Kept>,
    ) -> Self {
        Self {
            renamed,
            name: name.map(name_any),
            parent: parent.map(parent_any),
            spans,
            kept,
        }
    }

    /// Whether it holds nothing left to mend or keep.
    pub(crate) fn is_empty(&self) -> bool {
        self.spans.is_empty() && self.kept.is_empty()
    }

    /// The entry as stored: one `Any::Map`, encoded.
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        let renamed = match self.renamed {
            Renamed::File(id) => format!("file:{id}"),
            Renamed::Folder(id) => format!("folder:{id}"),
        };
        let spans: Vec<Any> = self
            .spans
            .iter()
            .map(|s| {
                Any::Array(
                    vec![
                        Any::from(s.note.to_string()),
                        num(s.client),
                        num(u64::from(s.from)),
                        num(u64::from(s.to)),
                        Any::from(s.target.to_string()),
                        Any::from(s.path.as_str()),
                        Any::from(s.link.as_str()),
                        num(u64::from(s.at)),
                    ]
                    .into(),
                )
            })
            .collect();
        let kept: Vec<Any> = self
            .kept
            .iter()
            .map(|k| {
                Any::Array(
                    vec![
                        Any::from(k.note.to_string()),
                        num(k.client),
                        num(u64::from(k.from)),
                        num(u64::from(k.to)),
                        Any::from(k.was.as_str()),
                    ]
                    .into(),
                )
            })
            .collect();
        let map: HashMap<String, Any> = [
            ("renamed".to_owned(), Any::from(renamed)),
            ("name".to_owned(), self.name.clone().unwrap_or(Any::Null)),
            (
                "parent".to_owned(),
                self.parent.clone().unwrap_or(Any::Null),
            ),
            ("spans".to_owned(), Any::Array(spans.into())),
            ("kept".to_owned(), Any::Array(kept.into())),
        ]
        .into_iter()
        .collect();
        let mut out = Vec::new();
        Any::Map(Arc::new(map)).encode(&mut out);
        out
    }

    /// An entry from its stored bytes; `None` when they do not decode.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let mut cursor = yrs::encoding::read::Cursor::new(bytes);
        let Ok(Any::Map(map)) = Any::decode(&mut cursor) else {
            return None;
        };
        let renamed = as_str(map.get("renamed")?)?;
        let renamed = match renamed.split_once(':')? {
            ("file", id) => Renamed::File(FileId::parse(id).ok()?),
            ("folder", id) => Renamed::Folder(FolderId::parse(id)?),
            _ => return None,
        };
        let reg = |key: &str| match map.get(key) {
            Some(Any::Null) | None => None,
            Some(any) => Some(any.clone()),
        };
        let Any::Array(items) = map.get("spans")? else {
            return None;
        };
        let spans = items
            .iter()
            .map(|item| {
                let Any::Array(f) = item else { return None };
                let u32_at = |i: usize| as_u64(f.get(i)?).and_then(|v| u32::try_from(v).ok());
                Some(Span {
                    note: FileId::parse(as_str(f.first()?)?).ok()?,
                    client: as_u64(f.get(1)?)?,
                    from: u32_at(2)?,
                    to: u32_at(3)?,
                    target: FileId::parse(as_str(f.get(4)?)?).ok()?,
                    path: VaultPath::new(as_str(f.get(5)?)?).ok()?,
                    link: as_str(f.get(6)?)?.to_owned(),
                    at: u32_at(7)?,
                })
            })
            .collect::<Option<Vec<Span>>>()?;
        let Any::Array(items) = map.get("kept")? else {
            return None;
        };
        let kept = items
            .iter()
            .map(|item| {
                let Any::Array(f) = item else { return None };
                let u32_at = |i: usize| as_u64(f.get(i)?).and_then(|v| u32::try_from(v).ok());
                Some(Kept {
                    note: FileId::parse(as_str(f.first()?)?).ok()?,
                    client: as_u64(f.get(1)?)?,
                    from: u32_at(2)?,
                    to: u32_at(3)?,
                    was: as_str(f.get(4)?)?.to_owned(),
                })
            })
            .collect::<Option<Vec<Kept>>>()?;
        let entry = Self {
            renamed,
            name: reg("name"),
            parent: reg("parent"),
            spans,
            kept,
        };
        // A register that does not decode is not a rename this device made.
        let good = entry.name.is_none() == entry.name().is_none()
            && entry.parent.is_none() == entry.parent().is_none()
            && (entry.name.is_some() || entry.parent.is_some());
        good.then_some(entry)
    }
}

/// A committed change of the stored journal, mirrored in memory.
#[derive(Debug)]
pub(crate) enum Change {
    Put(String, Vec<u8>),
    Drop(String),
    Clear,
}

/// The journal in memory: the stored entries, and what L3 last looked at each with.
#[derive(Default)]
pub(crate) struct Journal {
    pub(crate) entries: BTreeMap<String, Entry>,
    /// Each entry's context when L3 last finished with it: it is looked at again only
    /// when that changes. Kept in memory only, so a restart looks at every entry once.
    pub(crate) seen: HashMap<String, u64>,
}

impl Journal {
    /// The journal private state holds; entries that do not decode are left out.
    pub(crate) fn load(rows: Vec<(String, Vec<u8>)>) -> Self {
        let entries = rows
            .into_iter()
            .filter_map(|(key, bytes)| Some((key, Entry::from_bytes(&bytes)?)))
            .collect();
        Self {
            entries,
            seen: HashMap::new(),
        }
    }

    /// Mirrors a committed change.
    pub(crate) fn mirror(&mut self, change: Change) {
        match change {
            Change::Put(key, bytes) => self.put(&key, &bytes),
            Change::Drop(key) => self.drop_entry(&key),
            Change::Clear => self.clear(),
        }
    }

    /// Mirrors a stored entry.
    pub(crate) fn put(&mut self, key: &str, bytes: &[u8]) {
        if let Some(entry) = Entry::from_bytes(bytes) {
            self.entries.insert(key.to_owned(), entry);
        }
        self.seen.remove(key);
    }

    pub(crate) fn drop_entry(&mut self, key: &str) {
        self.entries.remove(key);
        self.seen.remove(key);
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.seen.clear();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "tests")]

    use super::*;

    #[test]
    fn an_entry_reads_back_as_written() {
        let env = crate::env::ManualEnv::new(7);
        let f = FileId::generate(&env);
        let x = FileId::generate(&env);
        let mut name = Reg::user("Bar.md".to_owned(), 5, 4);
        name.rw = Some(vaultdoc::rewrites_any(
            &[(x, (11, 0, 3))].into_iter().collect(),
        ));
        let entry = Entry::new(
            Renamed::File(f),
            (Some(&name), None),
            vec![Span {
                note: x,
                client: 11,
                from: 0,
                to: 3,
                target: f,
                path: VaultPath::new("Bar.md").unwrap(),
                link: "Bar".to_owned(),
                at: 0,
            }],
            vec![Kept {
                note: x,
                client: 12,
                from: 4,
                to: 7,
                was: "bar".to_owned(),
            }],
        );
        let back = Entry::from_bytes(&entry.to_bytes()).unwrap();
        assert_eq!(back.spans, entry.spans);
        assert_eq!(back.kept, entry.kept);
        assert!(back.name().unwrap().same_write(&name));
        assert!(back.parent().is_none());
        assert_eq!(back.key(), format!("file:{f}:{:016}", 5));
        assert!(Entry::from_bytes(&[1, 2, 3]).is_none());
    }
}

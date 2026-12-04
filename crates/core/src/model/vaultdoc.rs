//! The vault document (the note's "The vault document"): roots `files`, `folders` and
//! `meta`, one nested map per entry, each register one `Any` so that a field and its
//! metadata win or lose together.
//!
//! Entries are inserted once with `MapRef::insert` of a `MapPrelim` (never
//! `get_or_init`). User writes replace a register; repairs use `Map::try_update`, which
//! writes nothing when the register already holds an equal value. A twin merge's mark
//! (`merged:<FileId>`) is a key of its own on the loser's entry, inserted only when absent
//! and never removed (P1-02e). A note entry with a genesis carries `first`, the path it
//! was created at, inserted with the entry and never written again (P1-02s).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use yrs::any::Number;
use yrs::types::{Event, PathSegment};
use yrs::{Any, DeepObservable, Doc, Map, MapPrelim, MapRef, Out, ReadTxn, TransactionMut};

use super::{FolderId, Hash};
use crate::api::{FileId, FileKind, VaultPath};

const FILES: &str = "files";
const FOLDERS: &str = "folders";
const META: &str = "meta";
/// The vault document format this core writes. A higher one opens the vault read-only;
/// a lower one is raised with the first local transaction. Format 2 (P1-02e) keeps file
/// merges as marks, not in `state`; format 3 (P1-02l) keeps every delete under a key of
/// its own, `del:<client>`; format 4 (P1-02s) gives a note entry with a genesis its first
/// path, `first`.
pub(crate) const FORMAT: i64 = 4;
/// The key of a note entry's first path: one string, the path it was created at.
const FIRST: &str = "first";

#[cfg(test)]
thread_local! {
    static FORMAT_3: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

/// Makes this thread write the vault document as a format-3 core did: `meta.format` 3 and
/// no `first`, until `on` is false. For tests of a format-3 vault.
#[cfg(test)]
pub(crate) fn write_format_3(on: bool) {
    FORMAT_3.with(|f| f.set(on));
}

#[cfg(test)]
fn format_3() -> bool {
    FORMAT_3.with(core::cell::Cell::get)
}

#[cfg(not(test))]
fn format_3() -> bool {
    false
}
/// The prefix of a mark's key: `merged:<keeper FileId>`.
const MARK: &str = "merged:";
/// The prefix of a delete's key: `del:<client id of the writer's vault document>`.
const DEL: &str = "del:";
/// At most this many hashes in a `blob` register's `seen` list.
pub(crate) const SEEN_MAX: usize = 8;

/// Who wrote a register.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum By {
    User,
    Repair,
}

/// `[value, rev, base, by]`, or with `rw` (P1-08a's link rewrites, kept as read).
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Reg<T> {
    pub(crate) value: T,
    pub(crate) rev: u64,
    pub(crate) base: u64,
    pub(crate) by: By,
    pub(crate) rw: Option<Any>,
}

impl<T> Reg<T> {
    /// A user's write at `rev` replacing a register that held `base`.
    pub(crate) fn user(value: T, rev: u64, base: u64) -> Self {
        Self {
            value,
            rev,
            base,
            by: By::User,
            rw: None,
        }
    }

    /// A repair at `rev` replacing a register that held `base`.
    pub(crate) fn repair(value: T, rev: u64, base: u64) -> Self {
        Self {
            value,
            rev,
            base,
            by: By::Repair,
            rw: None,
        }
    }
}

impl<T: PartialEq> Reg<T> {
    /// Whether `self` and `other` are one write: the same value, metadata and rewrites
    /// (`rw` compared as the ranges it lists).
    pub(crate) fn same_write(&self, other: &Self) -> bool {
        self.value == other.value
            && self.rev == other.rev
            && self.base == other.base
            && self.by == other.by
            && self.rewrites() == other.rewrites()
    }

    /// The rewrites its `rw` lists; none without one.
    pub(crate) fn rewrites(&self) -> Rewrites {
        self.rw.as_ref().map_or_else(Rewrites::new, rewrites_of)
    }
}

/// A register's `rw` (P1-08a): for each note whose links a rename or move rewrote, the
/// core's client id in that note's document and the clock range `from..to` its rewrite
/// used.
pub(crate) type Rewrites = BTreeMap<FileId, (u64, u64, u64)>;

/// `rw` as stored: a map from each note's `FileId` to `[client, from, to]`.
pub(crate) fn rewrites_any(rw: &Rewrites) -> Any {
    let map: std::collections::HashMap<String, Any> = rw
        .iter()
        .map(|(id, (client, from, to))| {
            (
                id.to_string(),
                Any::Array(vec![num(*client), num(*from), num(*to)].into()),
            )
        })
        .collect();
    Any::Map(Arc::new(map))
}

/// The rewrites a stored `rw` lists; entries that do not decode are left out.
pub(crate) fn rewrites_of(any: &Any) -> Rewrites {
    let Any::Map(map) = any else {
        return Rewrites::new();
    };
    map.iter()
        .filter_map(|(id, range)| {
            let Any::Array(items) = range else {
                return None;
            };
            Some((
                FileId::parse(id).ok()?,
                (
                    as_u64(items.first()?)?,
                    as_u64(items.get(1)?)?,
                    as_u64(items.get(2)?)?,
                ),
            ))
        })
        .collect()
}

impl Snapshot {
    /// Every clock range the `rw` of any register lists, by note and client: what a link
    /// rewrite wrote into a note, which does not bring a deleted note back (E7a).
    pub(crate) fn rewrites(&self) -> BTreeMap<FileId, Vec<(u64, u64, u64)>> {
        let files = self
            .files
            .values()
            .flat_map(|r| [r.name.rw.as_ref(), r.parent.rw.as_ref()]);
        let folders = self
            .folders
            .values()
            .flat_map(|r| [r.name.rw.as_ref(), r.parent.rw.as_ref()]);
        let mut out: BTreeMap<FileId, Vec<(u64, u64, u64)>> = BTreeMap::new();
        for rw in files.chain(folders).flatten() {
            for (id, range) in rewrites_of(rw) {
                out.entry(id).or_default().push(range);
            }
        }
        out
    }
}

/// A `parent` register's value: the root (`""`) or a folder.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub(crate) enum Parent {
    Root,
    Folder(FolderId),
}

/// A file entry's state as one value, read from its deletes by [`FileRec::state`]: `Live`
/// when it has none, else `Deleted` with the `gone` of its first delete for good, else
/// `Trashed` with the `gone` of its first trash. It says nothing of whether a delete still
/// applies: the view decides that (`View.revived`, `View.dead`). A merge is not a state: it
/// is a [`Mark`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum FileState {
    Live,
    Trashed(Vec<u8>),
    Deleted(Vec<u8>),
}

/// Where a delete is kept: the format-2 `state` register, or a `del:<client>` key.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) enum DelKey {
    State,
    Client(u64),
}

/// One delete (P1-02l): its mode and `gone`, the note document's state vector (`encode_v1`)
/// or, for an entry held as bytes, its `blob` hash; with `seen`, the `blob`'s `seen` with
/// it, so that the two name one version. A format-2 delete has no `seen` and names its
/// version by the hash alone.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Delete {
    pub(crate) permanent: bool,
    pub(crate) gone: Vec<u8>,
    pub(crate) seen: Option<Vec<Hash>>,
}

impl Delete {
    /// A delete of a note, or of an entry with no `blob`: `gone` alone.
    pub(crate) fn new(permanent: bool, gone: Vec<u8>) -> Self {
        Self {
            permanent,
            gone,
            seen: None,
        }
    }

    /// A delete of an entry held as bytes: the version its `blob` register holds, hash and
    /// `seen` from that one register; with no `blob`, `hash` (its disk record's) alone.
    pub(crate) fn of_bytes(permanent: bool, blob: Option<&Blob>, hash: Hash) -> Self {
        match blob {
            Some(b) => Self {
                permanent,
                gone: b.hash.0.to_vec(),
                seen: Some(b.seen.clone()),
            },
            None => Self::new(permanent, hash.0.to_vec()),
        }
    }

    /// A delete in `state`'s old form: its mode and `gone`, with no `seen`.
    pub(crate) fn of_state(state: &FileState) -> Option<Self> {
        match state {
            FileState::Live => None,
            FileState::Trashed(gone) => Some(Self {
                permanent: false,
                gone: gone.clone(),
                seen: None,
            }),
            FileState::Deleted(gone) => Some(Self {
                permanent: true,
                gone: gone.clone(),
                seen: None,
            }),
        }
    }

    /// Whether `blob` is the version this delete names: the same hash, and the same `seen`
    /// when the delete has one.
    pub(crate) fn names(&self, blob: &Blob) -> bool {
        Hash::from_slice(&self.gone) == Some(blob.hash)
            && self.seen.as_ref().is_none_or(|s| *s == blob.seen)
    }

    /// Whether `blob` is a version that descends from the one this delete names, so that
    /// the delete can never apply again (the note's "settled"). With `seen`, the `blob`'s
    /// `seen` must prove it: from some place where it holds `gone`, it is the delete's
    /// chain (`gone` and its `seen`, deduplicated as [`Blob::after`] does) to its end, or
    /// as far as a `seen` cut at [`SEEN_MAX`] goes. A `seen` that ends early proves
    /// nothing. Without `seen` (format 2), `gone` in the `blob`'s `seen` is enough, as
    /// P1-02h read it.
    pub(crate) fn settled_by(&self, blob: &Blob) -> bool {
        let Some(gone) = Hash::from_slice(&self.gone) else {
            return false;
        };
        let Some(seen) = &self.seen else {
            return blob.seen.contains(&gone);
        };
        let mut chain = vec![gone];
        chain.extend(seen.iter().copied());
        chain.dedup();
        let cut = blob.seen.len() >= SEEN_MAX;
        (0..blob.seen.len()).any(|i| {
            let tail = &blob.seen[i..];
            tail.len() <= chain.len()
                && *tail == chain[..tail.len()]
                && (tail.len() == chain.len() || cut)
        })
    }
}

/// A twin merge's mark, `merged:<keeper> [born, keeper born]`: the `rev` each of the two
/// entries was created at. `None` where the value does not decode; an unknown `born` orders
/// after every known one. A format-1 merge reads as [`Mark::LEGACY`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Mark {
    pub(crate) born: Option<u64>,
    pub(crate) keeper_born: Option<u64>,
}

impl Mark {
    pub(crate) const UNKNOWN: Self = Self {
        born: None,
        keeper_born: None,
    };

    /// A format-1 merge (`state ["merged", into]`) read as a mark: the loser's `born` is
    /// unknown and the keeper's reads as 0, so `into` stays the keeper.
    pub(crate) const LEGACY: Self = Self {
        born: None,
        keeper_born: Some(0),
    };

    /// The mark a merge of an entry created at `born` into one created at `keeper_born`
    /// writes.
    pub(crate) fn new(born: u64, keeper_born: u64) -> Self {
        Self {
            born: Some(born),
            keeper_born: Some(keeper_born),
        }
    }
}

/// A folder entry's `state`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum FolderState {
    Live,
    Deleted,
    Merged(FolderId),
}

/// `[hash, size, seen]`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Blob {
    pub(crate) hash: Hash,
    pub(crate) size: u64,
    pub(crate) seen: Vec<Hash>,
}

impl Blob {
    /// The register a change from `old` to `hash` writes: `seen` is the hash replaced
    /// followed by its own `seen`, at most [`SEEN_MAX`].
    pub(crate) fn after(old: Option<&Blob>, hash: Hash, size: u64) -> Self {
        let mut seen = Vec::new();
        if let Some(old) = old {
            seen.push(old.hash);
            seen.extend(old.seen.iter().copied());
        }
        seen.dedup();
        seen.truncate(SEEN_MAX);
        Self { hash, size, seen }
    }
}

/// One file entry, decoded.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct FileRec {
    pub(crate) kind: FileKind,
    pub(crate) name: Reg<String>,
    pub(crate) parent: Reg<Parent>,
    /// Every delete not taken away yet (P1-02l). Empty for a live entry.
    pub(crate) deletes: BTreeMap<DelKey, Delete>,
    pub(crate) genesis: Option<u64>,
    pub(crate) blob: Option<Blob>,
    /// The marks this entry carries, by the keeper each names.
    pub(crate) marks: BTreeMap<FileId, Mark>,
    /// The path a note with a genesis was created at (P1-02s), written once with the entry.
    /// `None` for other entries, for one a format-3 core made, and where it does not decode.
    pub(crate) first: Option<VaultPath>,
}

impl FileRec {
    /// The entry's `rev`: the larger of its `name` and `parent` revs.
    pub(crate) fn rev(&self) -> u64 {
        self.name.rev.max(self.parent.rev)
    }

    /// Its deletes as one value ([`FileState`]): whether it has any, and of which mode.
    /// Whether one of them still applies is the view's. For tests.
    #[cfg(test)]
    pub(crate) fn state(&self) -> FileState {
        let first = |permanent: bool| {
            self.deletes
                .values()
                .find(|d| d.permanent == permanent)
                .map(|d| d.gone.clone())
        };
        if let Some(gone) = first(true) {
            FileState::Deleted(gone)
        } else if let Some(gone) = first(false) {
            FileState::Trashed(gone)
        } else {
            FileState::Live
        }
    }

    /// Whether it has a delete not taken away yet.
    pub(crate) fn has_deletes(&self) -> bool {
        !self.deletes.is_empty()
    }

    /// Replaces its deletes with the one `state` names, under a key of client 0: for
    /// entries that tests make.
    #[cfg(test)]
    pub(crate) fn set_state(&mut self, state: FileState) {
        self.deletes.clear();
        let d = match state {
            FileState::Live => return,
            FileState::Trashed(gone) => Delete::new(false, gone),
            FileState::Deleted(gone) => Delete::new(true, gone),
        };
        self.deletes.insert(DelKey::Client(0), d);
    }
}

/// The deletes of an entry, with `deletes` and `blob`, that a new delete `new` covers, and
/// so takes away (the note's P1-02l, change 4): for an entry held as bytes, those that name
/// the version it names or one that version settles; for a note, those whose `gone` its
/// own contains; else those with its `gone`. Read from the document whatever the entry's
/// `name` and `parent` are (P1-02p).
fn covered(deletes: &BTreeMap<DelKey, Delete>, blob: Option<&Blob>, new: &Delete) -> Vec<DelKey> {
    let new_sv = super::client::sv_of(&new.gone);
    deletes
        .iter()
        .filter(|(_, d)| {
            if d.gone == new.gone && d.seen == new.seen {
                return true;
            }
            if let Some(blob) = blob {
                return d.names(blob) || d.settled_by(blob);
            }
            match (&new_sv, super::client::sv_of(&d.gone)) {
                (Some(new), Some(old)) => super::client::covers_except(new, &old, &[]),
                _ => false,
            }
        })
        .map(|(k, _)| *k)
        .collect()
}

/// The deletes among `deletes` that the version `blob` settles: what a change of bytes to
/// it takes away (change 5).
fn settled(deletes: &BTreeMap<DelKey, Delete>, blob: &Blob) -> Vec<DelKey> {
    deletes
        .iter()
        .filter(|(_, d)| d.settled_by(blob))
        .map(|(k, _)| *k)
        .collect()
}

/// One folder entry, decoded.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct FolderRec {
    pub(crate) name: Reg<String>,
    pub(crate) parent: Reg<Parent>,
    pub(crate) state: FolderState,
}

impl FolderRec {
    pub(crate) fn rev(&self) -> u64 {
        self.name.rev.max(self.parent.rev)
    }
}

/// The vault document as plain Rust.
#[derive(Clone, Default, PartialEq, Debug)]
pub(crate) struct Snapshot {
    pub(crate) files: BTreeMap<FileId, FileRec>,
    pub(crate) folders: BTreeMap<FolderId, FolderRec>,
    pub(crate) format: Option<i64>,
    /// Keys whose entries did not decode; left out of the view.
    pub(crate) bad: Vec<String>,
    /// Entries left out because their `name` or `parent` is absent and nothing is
    /// remembered for it (P1-02p): they never showed on this device, and read as entries
    /// that have not arrived.
    pub(crate) left_out: BTreeSet<Entry>,
}

impl Snapshot {
    /// The highest `rev` of any register.
    pub(crate) fn max_rev(&self) -> u64 {
        let files = self.files.values().map(FileRec::rev);
        let folders = self.folders.values().map(FolderRec::rev);
        files.chain(folders).max().unwrap_or(0)
    }

    /// The `name` or `parent` of `entry` as the document stores it, or `None` when the
    /// snapshot has no such entry: what a later read remembers when the key goes absent.
    /// A remembered one comes back with its `base` raised; the remembered registers, which
    /// a read looks up first, keep it as stored.
    pub(crate) fn register_any(&self, entry: Entry, field: Field) -> Option<Any> {
        let (name, parent) = match entry {
            Entry::File(id) => self.files.get(&id).map(|r| (&r.name, &r.parent))?,
            Entry::Folder(id) => self.folders.get(&id).map(|r| (&r.name, &r.parent))?,
        };
        Some(match field {
            Field::Name => name_any(name),
            Field::Parent => parent_any(parent),
        })
    }
}

/// One entry of the vault document.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) enum Entry {
    File(FileId),
    Folder(FolderId),
}

/// A register that can read as absent and be remembered (P1-02p).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) enum Field {
    Name,
    Parent,
}

impl Field {
    fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Parent => "parent",
        }
    }
}

/// The registers this device remembers (the note's "Absent registers", P1-02p): for each
/// entry whose `name` or `parent` key is absent in the document, the register it read last
/// there, as the document stored it.
pub(crate) type Remembered = BTreeMap<(Entry, Field), Any>;

fn remembered_key(entry: Entry, field: Field) -> String {
    match entry {
        Entry::File(id) => format!("file:{id}:{}", field.key()),
        Entry::Folder(id) => format!("folder:{id}:{}", field.key()),
    }
}

fn remembered_entry(key: &str) -> Option<(Entry, Field)> {
    let mut parts = key.splitn(3, ':');
    let (kind, id, field) = (parts.next()?, parts.next()?, parts.next()?);
    let entry = match kind {
        "file" => Entry::File(FileId::parse(id).ok()?),
        "folder" => Entry::Folder(FolderId::parse(id)?),
        _ => return None,
    };
    let field = match field {
        "name" => Field::Name,
        "parent" => Field::Parent,
        _ => return None,
    };
    (remembered_key(entry, field) == key).then_some((entry, field))
}

/// The remembered registers as private state keeps them: one `Any::Map` keyed
/// `file:<id>:name` and the like, encoded. An empty map is no bytes: its row is removed.
pub(crate) fn remembered_bytes(map: &Remembered) -> Vec<u8> {
    if map.is_empty() {
        return Vec::new();
    }
    let entries: std::collections::HashMap<String, Any> = map
        .iter()
        .map(|((entry, field), any)| (remembered_key(*entry, *field), any.clone()))
        .collect();
    let mut out = Vec::new();
    Any::Map(Arc::new(entries)).encode(&mut out);
    out
}

/// The remembered registers in `bytes`, and whether anything in them did not decode: an
/// entry whose key or register does not decode is left out (the caller warns once).
pub(crate) fn remembered_of(bytes: &[u8]) -> (Remembered, bool) {
    if bytes.is_empty() {
        return (Remembered::new(), false);
    }
    let mut cursor = yrs::encoding::read::Cursor::new(bytes);
    let Ok(Any::Map(entries)) = Any::decode(&mut cursor) else {
        return (Remembered::new(), true);
    };
    let mut out = Remembered::new();
    let mut bad = false;
    for (key, any) in entries.iter() {
        let good = remembered_entry(key).filter(|(_, field)| match field {
            Field::Name => decode_reg(any, |a| as_str(a).map(str::to_owned)).is_some(),
            Field::Parent => decode_reg(any, decode_parent).is_some(),
        });
        match good {
            Some(k) => {
                out.insert(k, any.clone());
            }
            None => bad = true,
        }
    }
    (out, bad)
}

/// A register write that a repair needs (the view's step 1, 2 and 5 written back).
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Repair {
    FileName(FileId, Reg<String>),
    FolderName(FolderId, Reg<String>),
    FolderParent(FolderId, Reg<Parent>),
    /// Two folders.
    FolderMerge {
        loser: FolderId,
        keeper: FolderId,
    },
    /// Two attachments with one hash: the loser's mark.
    AttachmentMerge {
        loser: FileId,
        keeper: FileId,
        mark: Mark,
    },
    /// Two notes with one genesis, created at one path: the loser's mark. Written only by
    /// a device holding both documents, with the loser's state applied to the keeper.
    NoteMerge {
        loser: FileId,
        keeper: FileId,
        mark: Mark,
    },
    /// Deletes that can never apply again (settled), taken away: a note edited past their
    /// `gone` here, or an entry held as bytes whose version descends from theirs. The entry
    /// may stay hidden by another delete.
    Undelete(FileId, Vec<DelKey>),
}

/// The three roots of a vault document.
pub(crate) struct VaultDoc {
    files: MapRef,
    folders: MapRef,
    meta: MapRef,
}

pub(crate) fn num(n: u64) -> Any {
    Any::Number(Number::Int(i64::try_from(n).unwrap_or(i64::MAX)))
}

pub(crate) fn as_u64(any: &Any) -> Option<u64> {
    match any {
        Any::Number(n) => n
            .as_i64()
            .and_then(|v| u64::try_from(v).ok())
            .filter(|v| *v < 1 << 53),
        _ => None,
    }
}

pub(crate) fn as_str(any: &Any) -> Option<&str> {
    match any {
        Any::String(s) => Some(s),
        _ => None,
    }
}

fn as_buf(any: &Any) -> Option<&[u8]> {
    match any {
        Any::Buffer(b) => Some(b),
        _ => None,
    }
}

fn reg_any(value: Any, reg_rev: u64, base: u64, by: By, rw: Option<&Any>) -> Any {
    let by = match by {
        By::User => "user",
        By::Repair => "repair",
    };
    let mut items = vec![value, num(reg_rev), num(base), Any::from(by)];
    if let Some(rw) = rw {
        items.push(rw.clone());
    }
    Any::Array(items.into())
}

pub(crate) fn name_any(reg: &Reg<String>) -> Any {
    reg_any(
        Any::from(reg.value.as_str()),
        reg.rev,
        reg.base,
        reg.by,
        reg.rw.as_ref(),
    )
}

pub(crate) fn parent_any(reg: &Reg<Parent>) -> Any {
    let value = match reg.value {
        Parent::Root => String::new(),
        Parent::Folder(id) => id.to_string(),
    };
    reg_any(Any::from(value), reg.rev, reg.base, reg.by, reg.rw.as_ref())
}

fn decode_reg<T>(any: &Any, value: impl FnOnce(&Any) -> Option<T>) -> Option<Reg<T>> {
    let Any::Array(items) = any else { return None };
    let by = match as_str(items.get(3)?)? {
        "user" => By::User,
        "repair" => By::Repair,
        _ => return None,
    };
    Some(Reg {
        value: value(items.first()?)?,
        rev: as_u64(items.get(1)?)?,
        base: as_u64(items.get(2)?)?,
        by,
        rw: items.get(4).cloned(),
    })
}

/// A `name` register from its stored value.
pub(crate) fn name_of(any: &Any) -> Option<Reg<String>> {
    decode_reg(any, |a| as_str(a).map(str::to_owned))
}

/// A `parent` register from its stored value.
pub(crate) fn parent_of(any: &Any) -> Option<Reg<Parent>> {
    decode_reg(any, decode_parent)
}

fn decode_parent(any: &Any) -> Option<Parent> {
    match as_str(any)? {
        "" => Some(Parent::Root),
        s => FolderId::parse(s).map(Parent::Folder),
    }
}

fn live_any() -> Any {
    Any::Array(vec![Any::from("live")].into())
}

fn delete_any(d: &Delete) -> Any {
    let mode = if d.permanent { "deleted" } else { "trashed" };
    let mut items = vec![Any::from(mode), Any::from(d.gone.clone())];
    if let Some(seen) = &d.seen {
        let seen: Vec<Any> = seen.iter().map(|h| Any::from(h.0.to_vec())).collect();
        items.push(Any::Array(seen.into()));
    }
    Any::Array(items.into())
}

/// A `del:` key's value. `None` where it does not decode: such a key is not a delete, so
/// the entry errs toward showing.
fn decode_delete(any: &Any) -> Option<Delete> {
    let Any::Array(items) = any else { return None };
    let permanent = match as_str(items.first()?)? {
        "deleted" => true,
        "trashed" => false,
        _ => return None,
    };
    let seen = match items.get(2) {
        None => None,
        Some(Any::Array(seen)) => Some(
            seen.iter()
                .map(|h| as_buf(h).and_then(Hash::from_slice))
                .collect::<Option<Vec<_>>>()?,
        ),
        Some(_) => return None,
    };
    Some(Delete {
        permanent,
        gone: as_buf(items.get(1)?)?.to_vec(),
        seen,
    })
}

fn del_key(client: u64) -> String {
    format!("{DEL}{client}")
}

fn mark_any(mark: &Mark) -> Any {
    let n = |v: Option<u64>| v.map_or(Any::Null, num);
    Any::Array(vec![n(mark.born), n(mark.keeper_born)].into())
}

fn decode_mark(any: &Any) -> Mark {
    let Any::Array(items) = any else {
        return Mark::UNKNOWN;
    };
    Mark {
        born: items.first().and_then(as_u64),
        keeper_born: items.get(1).and_then(as_u64),
    }
}

fn mark_key(keeper: FileId) -> String {
    format!("{MARK}{keeper}")
}

fn folder_state_any(state: FolderState) -> Any {
    let items: Vec<Any> = match state {
        FolderState::Live => vec![Any::from("live")],
        FolderState::Deleted => vec![Any::from("deleted")],
        FolderState::Merged(into) => vec![Any::from("merged"), Any::from(into.to_string())],
    };
    Any::Array(items.into())
}

/// A file's `state`, and the keeper of a format-1 merge (`["merged", into]`), which
/// format 2 reads as `live` with a [`Mark::LEGACY`] to `into`.
fn decode_file_state(any: &Any) -> Option<(FileState, Option<FileId>)> {
    let Any::Array(items) = any else { return None };
    match as_str(items.first()?)? {
        "live" => Some((FileState::Live, None)),
        "trashed" => Some((FileState::Trashed(as_buf(items.get(1)?)?.to_vec()), None)),
        "deleted" => Some((FileState::Deleted(as_buf(items.get(1)?)?.to_vec()), None)),
        "merged" => {
            let into = FileId::parse(as_str(items.get(1)?)?).ok()?;
            Some((FileState::Live, Some(into)))
        }
        _ => None,
    }
}

fn decode_folder_state(any: &Any) -> Option<FolderState> {
    let Any::Array(items) = any else { return None };
    match as_str(items.first()?)? {
        "live" => Some(FolderState::Live),
        "deleted" => Some(FolderState::Deleted),
        "merged" => FolderId::parse(as_str(items.get(1)?)?).map(FolderState::Merged),
        _ => None,
    }
}

fn blob_any(blob: &Blob) -> Any {
    let seen: Vec<Any> = blob.seen.iter().map(|h| Any::from(h.0.to_vec())).collect();
    Any::Array(
        vec![
            Any::from(blob.hash.0.to_vec()),
            num(blob.size),
            Any::Array(seen.into()),
        ]
        .into(),
    )
}

fn decode_blob(any: &Any) -> Option<Blob> {
    let Any::Array(items) = any else { return None };
    let Any::Array(seen) = items.get(2)? else {
        return None;
    };
    Some(Blob {
        hash: Hash::from_slice(as_buf(items.first()?)?)?,
        size: as_u64(items.get(1)?)?,
        seen: seen
            .iter()
            .map(|h| as_buf(h).and_then(Hash::from_slice))
            .collect::<Option<_>>()?,
    })
}

fn kind_str(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Attachment => "attachment",
        _ => "note",
    }
}

fn get_any<T: ReadTxn>(map: &MapRef, txn: &T, key: &str) -> Option<Any> {
    match map.get(txn, key)? {
        Out::Any(any) => Some(any),
        _ => None,
    }
}

/// An entry's `state` register, decoded with `decode`. Registers are replaced, never
/// removed, so an absent one was replaced by a write that has not arrived here: Yjs applies
/// an update's delete set on its own, and an update made against a state vector ahead of
/// this replica's carries its sender's whole delete set without the item that took the
/// deleted value's place. It reads as `live` (the note's "Absent registers", P1-02k).
/// `None` when the value does not decode.
fn decode_state<T: ReadTxn, S>(
    map: &MapRef,
    txn: &T,
    live: S,
    decode: impl FnOnce(&Any) -> Option<S>,
) -> Option<S> {
    match map.get(txn, "state") {
        None => {
            #[cfg(test)]
            crate::vault::testkit::probe("absent state read as live");
            Some(live)
        }
        Some(Out::Any(any)) => decode(&any),
        Some(_) => None,
    }
}

/// What an entry's `name` or `parent` key holds.
enum Key {
    Value(Any),
    /// The key is absent: a write replaced the register and has not arrived here.
    Absent,
    /// The key holds something that is not a plain value.
    Bad,
}

fn key_any<T: ReadTxn>(map: &MapRef, txn: &T, key: &str) -> Key {
    match map.get(txn, key) {
        None => Key::Absent,
        Some(Out::Any(any)) => Key::Value(any),
        Some(_) => Key::Bad,
    }
}

/// How [`VaultDoc::snapshot_remembering`] reads an absent `name` or `parent`: the register
/// this device read last for it, as the document stored it, if any.
pub(crate) type Last<'a> = &'a dyn Fn(Entry, Field) -> Option<Any>;

/// An entry's `name` and `parent` registers, each as the document stores it or as
/// remembered.
struct Regs {
    name: Any,
    parent: Any,
    /// Whether each was read as remembered: its `base` is then raised to 1.
    remembered: [bool; 2],
}

/// Why an entry is not decoded.
enum Skip {
    /// A `name` or `parent` is absent and nothing is remembered for it.
    LeftOut,
    /// It does not decode.
    Bad,
}

/// Reads `entry`'s `name` and `parent` keys. Registers are replaced, never removed, so an
/// absent one was replaced by a write that has not arrived here, as for `state`. It reads
/// as the register `last` gives, the one this device read last, which `kept` then
/// remembers (the note's "Absent registers", P1-02p).
fn registers<T: ReadTxn>(
    map: &MapRef,
    txn: &T,
    entry: Entry,
    last: Last<'_>,
    kept: &mut Remembered,
) -> Result<Regs, Skip> {
    let mut left_out = false;
    let mut read = |field: Field| match key_any(map, txn, field.key()) {
        Key::Value(any) => Ok((any, false)),
        Key::Bad => Err(Skip::Bad),
        Key::Absent => {
            if let Some(any) = last(entry, field) {
                #[cfg(test)]
                crate::vault::testkit::probe("absent name or parent read as remembered");
                kept.insert((entry, field), any.clone());
                Ok((any, true))
            } else {
                left_out = true;
                Ok((Any::Null, false))
            }
        }
    };
    // A bad `name` returns here, before `parent` is read. A remembered `parent` of this
    // entry is then not kept, and the map drops it. The entry is corrupt and out of the
    // view either way. If a later write mends `name` while `parent` is still absent, the
    // entry is left out until `parent` arrives. Reading both fields first would keep it;
    // the advisor's F3 on P1-02p judged a corrupt entry not worth that.
    let (name, name_kept) = read(Field::Name)?;
    let (parent, parent_kept) = read(Field::Parent)?;
    if left_out {
        return Err(Skip::LeftOut);
    }
    Ok(Regs {
        name,
        parent,
        remembered: [name_kept, parent_kept],
    })
}

impl Regs {
    /// The two registers decoded. A remembered one reads as touched: its `base` is raised
    /// to 1, which is true of the key, since the write that replaced it has a `base` of at
    /// least 1. So no twin merge is decided for the entry.
    fn decode(&self) -> Option<(Reg<String>, Reg<Parent>)> {
        let mut name = decode_reg(&self.name, |a| as_str(a).map(str::to_owned))?;
        let mut parent = decode_reg(&self.parent, decode_parent)?;
        if self.remembered[0] {
            name.base = name.base.max(1);
        }
        if self.remembered[1] {
            parent.base = parent.base.max(1);
        }
        Some((name, parent))
    }
}

/// An entry's `blob`; `Err` when it does not decode.
fn blob_of<T: ReadTxn>(map: &MapRef, txn: &T) -> Result<Option<Blob>, Skip> {
    match get_any(map, txn, "blob") {
        None | Some(Any::Null | Any::Undefined) => Ok(None),
        Some(any) => decode_blob(&any).map(Some).ok_or(Skip::Bad),
    }
}

/// An entry's deletes: a format-2 one in `state`, and every `del:<client>` key whose
/// value decodes. The key must be the one `del_key` writes, so `del:05` or `del:+5` is not
/// read: `undelete` could not remove it.
fn deletes_in<T: ReadTxn>(map: &MapRef, txn: &T, state: &FileState) -> BTreeMap<DelKey, Delete> {
    let mut deletes = BTreeMap::new();
    if let Some(d) = Delete::of_state(state) {
        deletes.insert(DelKey::State, d);
    }
    for (key, out) in map.iter(txn) {
        if let Some(client) = key
            .strip_prefix(DEL)
            .and_then(|k| k.parse::<u64>().ok())
            .filter(|&c| del_key(c) == key)
            && let Out::Any(any) = &out
            && let Some(d) = decode_delete(any)
        {
            deletes.insert(DelKey::Client(client), d);
        }
    }
    deletes
}

/// An entry's deletes and its `blob`, read whatever its `name` and `parent` are: what
/// `delete_file`, `restore_file` and `settle` take away, for an entry that shows with a
/// remembered register too (P1-02p). `None` where `state` or `blob` does not decode.
fn deletes_of<T: ReadTxn>(
    map: &MapRef,
    txn: &T,
) -> Option<(BTreeMap<DelKey, Delete>, Option<Blob>)> {
    let blob = blob_of(map, txn).ok()?;
    let (state, _) = decode_state(map, txn, (FileState::Live, None), decode_file_state)?;
    Some((deletes_in(map, txn, &state), blob))
}

/// Decodes a file entry whose `name` and `parent` are `regs`.
fn decode_file<T: ReadTxn>(map: &MapRef, txn: &T, regs: &Regs) -> Option<FileRec> {
    let kind = match as_str(&get_any(map, txn, "kind")?)? {
        "note" => FileKind::Note,
        "attachment" => FileKind::Attachment,
        _ => return None,
    };
    let genesis = match get_any(map, txn, "genesis") {
        None | Some(Any::Null | Any::Undefined) => None,
        Some(any) => Some(as_u64(&any)?),
    };
    let blob = blob_of(map, txn).ok()?;
    let (state, legacy) = decode_state(map, txn, (FileState::Live, None), decode_file_state)?;
    let deletes = deletes_in(map, txn, &state);
    // Every `merged:<FileId>` key is a mark; a key whose suffix is not a `FileId` is not.
    let mut marks = BTreeMap::new();
    for (key, out) in map.iter(txn) {
        let Some(keeper) = key.strip_prefix(MARK).and_then(|k| FileId::parse(k).ok()) else {
            continue;
        };
        let mark = match out {
            Out::Any(any) => decode_mark(&any),
            _ => Mark::UNKNOWN,
        };
        marks.insert(keeper, mark);
    }
    if let Some(into) = legacy {
        marks.entry(into).or_insert(Mark::LEGACY);
    }
    // A `first` that is not a vault path reads as unknown, and the entry still decodes: step
    // 3 then errs toward matching.
    let first = get_any(map, txn, FIRST)
        .as_ref()
        .and_then(as_str)
        .and_then(|p| VaultPath::new(p).ok());
    let (name, parent) = regs.decode()?;
    Some(FileRec {
        kind,
        name,
        parent,
        deletes,
        genesis,
        blob,
        marks,
        first,
    })
}

/// A file entry as the document stores it, with nothing remembered: what a write reads
/// back. `None` where a `name` or `parent` is absent.
fn stored_file<T: ReadTxn>(map: &MapRef, txn: &T, id: FileId) -> Option<FileRec> {
    let regs = registers(
        map,
        txn,
        Entry::File(id),
        &|_, _| None,
        &mut Remembered::new(),
    )
    .ok()?;
    decode_file(map, txn, &regs)
}

fn decode_folder<T: ReadTxn>(map: &MapRef, txn: &T, regs: &Regs) -> Option<FolderRec> {
    let (name, parent) = regs.decode()?;
    Some(FolderRec {
        name,
        parent,
        state: decode_state(map, txn, FolderState::Live, decode_folder_state)?,
    })
}

/// The keys of the entries the vault document's transactions changed since they were last
/// read (P1-02f): local writes, repairs, received updates, and pending updates that
/// integrate later.
#[derive(Default, Debug)]
pub(crate) struct Touched {
    pub(crate) files: BTreeSet<String>,
    pub(crate) folders: BTreeSet<String>,
}

/// What reading one entry again found.
enum Read<R> {
    Rec(R),
    LeftOut,
    Bad,
    Gone,
}

impl VaultDoc {
    /// Collects into `sink` the key of every entry a transaction changes, from now on.
    pub(crate) fn observe(&self, sink: &Arc<Mutex<Touched>>) {
        for (root, files) in [(&self.files, true), (&self.folders, false)] {
            let sink = Arc::clone(sink);
            root.observe_deep("touched", move |txn, events| {
                let mut touched = sink.lock().unwrap_or_else(PoisonError::into_inner);
                let keys = if files {
                    &mut touched.files
                } else {
                    &mut touched.folders
                };
                for event in events.iter() {
                    match event.path().front() {
                        Some(PathSegment::Key(key)) => {
                            keys.insert(key.to_string());
                        }
                        Some(PathSegment::Index(_)) => {}
                        None => {
                            if let Event::Map(e) = event {
                                keys.extend(e.keys(txn).keys().map(ToString::to_string));
                            }
                        }
                    }
                }
            });
        }
    }

    /// Reads again the entries `touched` names into `snapshot` and `remembered`, as
    /// [`Self::snapshot_remembering`] reads them, an absent `name` or `parent` as the
    /// register remembered for it, else as the snapshot holds it. Every other entry reads
    /// as it did, since none of its keys changed. Returns the ids read.
    pub(crate) fn read_entries<T: ReadTxn>(
        &self,
        txn: &T,
        snapshot: &mut Snapshot,
        remembered: &mut Remembered,
        touched: &Touched,
    ) -> (Vec<FileId>, Vec<FolderId>) {
        let mut files = Vec::new();
        for key in &touched.files {
            let id = FileId::parse(key).ok();
            let (read, kept) = {
                let last = |entry, field| {
                    remembered
                        .get(&(entry, field))
                        .cloned()
                        .or_else(|| snapshot.register_any(entry, field))
                };
                let mut kept = Remembered::new();
                let read = match (self.files.get(txn, key), id) {
                    (None, _) => Read::Gone,
                    (Some(Out::YMap(map)), Some(id)) => {
                        match registers(&map, txn, Entry::File(id), &last, &mut kept) {
                            Ok(regs) => decode_file(&map, txn, &regs).map_or(Read::Bad, Read::Rec),
                            Err(Skip::LeftOut) => Read::LeftOut,
                            Err(Skip::Bad) => Read::Bad,
                        }
                    }
                    _ => Read::Bad,
                };
                (read, kept)
            };
            snapshot.bad.retain(|k| k != key);
            if let Some(id) = id {
                snapshot.files.remove(&id);
                snapshot.left_out.remove(&Entry::File(id));
                remembered.remove(&(Entry::File(id), Field::Name));
                remembered.remove(&(Entry::File(id), Field::Parent));
                files.push(id);
            }
            match (read, id) {
                (Read::Rec(rec), Some(id)) => {
                    snapshot.files.insert(id, rec);
                }
                (Read::LeftOut, Some(id)) => {
                    snapshot.left_out.insert(Entry::File(id));
                }
                (Read::Bad, _) => snapshot.bad.push(key.clone()),
                _ => {}
            }
            remembered.extend(kept);
        }
        let mut folders = Vec::new();
        for key in &touched.folders {
            let id = FolderId::parse(key);
            let (read, kept) = {
                let last = |entry, field| {
                    remembered
                        .get(&(entry, field))
                        .cloned()
                        .or_else(|| snapshot.register_any(entry, field))
                };
                let mut kept = Remembered::new();
                let read = match (self.folders.get(txn, key), id) {
                    (None, _) => Read::Gone,
                    (Some(Out::YMap(map)), Some(id)) => {
                        match registers(&map, txn, Entry::Folder(id), &last, &mut kept) {
                            Ok(regs) => {
                                decode_folder(&map, txn, &regs).map_or(Read::Bad, Read::Rec)
                            }
                            Err(Skip::LeftOut) => Read::LeftOut,
                            Err(Skip::Bad) => Read::Bad,
                        }
                    }
                    _ => Read::Bad,
                };
                (read, kept)
            };
            snapshot.bad.retain(|k| k != key);
            if let Some(id) = id {
                snapshot.folders.remove(&id);
                snapshot.left_out.remove(&Entry::Folder(id));
                remembered.remove(&(Entry::Folder(id), Field::Name));
                remembered.remove(&(Entry::Folder(id), Field::Parent));
                folders.push(id);
            }
            match (read, id) {
                (Read::Rec(rec), Some(id)) => {
                    snapshot.folders.insert(id, rec);
                }
                (Read::LeftOut, Some(id)) => {
                    snapshot.left_out.insert(Entry::Folder(id));
                }
                (Read::Bad, _) => snapshot.bad.push(key.clone()),
                _ => {}
            }
            remembered.extend(kept);
        }
        snapshot.format = get_any(&self.meta, txn, "format").and_then(|a| match a {
            Any::Number(n) => n.as_i64(),
            _ => None,
        });
        (files, folders)
    }

    pub(crate) fn new(doc: &Doc) -> Self {
        Self {
            files: doc.get_or_insert_map(FILES),
            folders: doc.get_or_insert_map(FOLDERS),
            meta: doc.get_or_insert_map(META),
        }
    }

    /// The snapshot with nothing remembered: an entry whose `name` or `parent` is absent
    /// is left out. For the join's documents and for tests.
    pub(crate) fn snapshot<T: ReadTxn>(&self, txn: &T) -> Snapshot {
        self.snapshot_remembering(txn, &|_, _| None).0
    }

    /// The snapshot, where an absent `name` or `parent` reads as the register `last` gives
    /// for it, and the registers so read: what the device remembers from then on (P1-02p).
    /// An absent one that `last` has nothing for leaves its entry out, in
    /// `Snapshot.left_out`.
    ///
    /// A remembered register is never written back as it is: a write builds a new one, with
    /// the remembered `rev` as its `base`. A later write that copies a register from the
    /// snapshot must not copy a remembered one, which reads with `base` 1 and the old value.
    pub(crate) fn snapshot_remembering<T: ReadTxn>(
        &self,
        txn: &T,
        last: Last<'_>,
    ) -> (Snapshot, Remembered) {
        let mut snapshot = Snapshot::default();
        let mut kept = Remembered::new();
        for (key, out) in self.files.iter(txn) {
            let (Out::YMap(map), Ok(id)) = (&out, FileId::parse(key)) else {
                snapshot.bad.push(key.to_owned());
                continue;
            };
            match registers(map, txn, Entry::File(id), last, &mut kept) {
                Ok(regs) => match decode_file(map, txn, &regs) {
                    Some(rec) => {
                        snapshot.files.insert(id, rec);
                    }
                    None => snapshot.bad.push(key.to_owned()),
                },
                Err(Skip::LeftOut) => {
                    snapshot.left_out.insert(Entry::File(id));
                }
                Err(Skip::Bad) => snapshot.bad.push(key.to_owned()),
            }
        }
        for (key, out) in self.folders.iter(txn) {
            let (Out::YMap(map), Some(id)) = (&out, FolderId::parse(key)) else {
                snapshot.bad.push(key.to_owned());
                continue;
            };
            match registers(map, txn, Entry::Folder(id), last, &mut kept) {
                Ok(regs) => match decode_folder(map, txn, &regs) {
                    Some(rec) => {
                        snapshot.folders.insert(id, rec);
                    }
                    None => snapshot.bad.push(key.to_owned()),
                },
                Err(Skip::LeftOut) => {
                    snapshot.left_out.insert(Entry::Folder(id));
                }
                Err(Skip::Bad) => snapshot.bad.push(key.to_owned()),
            }
        }
        snapshot.format = get_any(&self.meta, txn, "format").and_then(|a| match a {
            Any::Number(n) => n.as_i64(),
            _ => None,
        });
        (snapshot, kept)
    }

    /// Writes `meta.format` if no one has, and raises a lower one to [`FORMAT`].
    pub(crate) fn ensure_format(&self, txn: &mut TransactionMut<'_>) {
        let current = get_any(&self.meta, txn, "format").and_then(|a| match a {
            Any::Number(n) => n.as_i64(),
            _ => None,
        });
        let format = if format_3() { 3 } else { FORMAT };
        if current.is_none_or(|f| f < format) {
            self.meta
                .insert(txn, "format", Any::Number(Number::Int(format)));
        }
    }

    pub(crate) fn insert_file(&self, txn: &mut TransactionMut<'_>, id: FileId, rec: &FileRec) {
        let mut fields: Vec<(&str, Any)> = vec![
            ("kind", Any::from(kind_str(rec.kind))),
            ("name", name_any(&rec.name)),
            ("parent", parent_any(&rec.parent)),
            ("state", live_any()),
            ("genesis", rec.genesis.map_or(Any::Null, num)),
        ];
        debug_assert!(
            rec.first.is_none() || (rec.kind == FileKind::Note && rec.genesis.is_some()),
            "only a note with a genesis has a first path"
        );
        if let Some(first) = rec.first.as_ref().filter(|_| !format_3()) {
            fields.push((FIRST, Any::from(first.as_str())));
        }
        // Only entries that tests make are inserted with deletes: every flow inserts a
        // live entry.
        debug_assert!(
            cfg!(test) || rec.deletes.is_empty(),
            "an entry is inserted live"
        );
        let deletes: Vec<(String, Any)> = rec
            .deletes
            .iter()
            .filter_map(|(k, d)| match k {
                DelKey::Client(c) => Some((del_key(*c), delete_any(d))),
                DelKey::State => None,
            })
            .collect();
        fields.extend(deletes.iter().map(|(k, v)| (k.as_str(), v.clone())));
        if let Some(blob) = &rec.blob {
            fields.push(("blob", blob_any(blob)));
        }
        let marks: Vec<(String, Any)> = rec
            .marks
            .iter()
            .map(|(keeper, mark)| (mark_key(*keeper), mark_any(mark)))
            .collect();
        fields.extend(marks.iter().map(|(k, v)| (k.as_str(), v.clone())));
        self.files
            .insert(txn, id.to_string(), MapPrelim::from_iter(fields));
    }

    pub(crate) fn insert_folder(
        &self,
        txn: &mut TransactionMut<'_>,
        id: FolderId,
        rec: &FolderRec,
    ) {
        let fields: Vec<(&str, Any)> = vec![
            ("name", name_any(&rec.name)),
            ("parent", parent_any(&rec.parent)),
            ("state", folder_state_any(rec.state)),
        ];
        self.folders
            .insert(txn, id.to_string(), MapPrelim::from_iter(fields));
    }

    fn file_map<T: ReadTxn>(&self, txn: &T, id: FileId) -> Option<MapRef> {
        match self.files.get(txn, &id.to_string())? {
            Out::YMap(map) => Some(map),
            _ => None,
        }
    }

    fn folder_map<T: ReadTxn>(&self, txn: &T, id: FolderId) -> Option<MapRef> {
        match self.folders.get(txn, &id.to_string())? {
            Out::YMap(map) => Some(map),
            _ => None,
        }
    }

    fn set(map: Option<MapRef>, txn: &mut TransactionMut<'_>, key: &str, value: Any) -> bool {
        match map {
            Some(map) => {
                map.insert(txn, key, value);
                true
            }
            None => false,
        }
    }

    fn try_set(map: Option<MapRef>, txn: &mut TransactionMut<'_>, key: &str, value: Any) -> bool {
        map.is_some_and(|map| map.try_update(txn, Arc::<str>::from(key), value))
    }

    pub(crate) fn set_file_name(
        &self,
        txn: &mut TransactionMut<'_>,
        id: FileId,
        reg: &Reg<String>,
    ) {
        Self::set(self.file_map(txn, id), txn, "name", name_any(reg));
    }

    pub(crate) fn set_file_parent(
        &self,
        txn: &mut TransactionMut<'_>,
        id: FileId,
        reg: &Reg<Parent>,
    ) {
        Self::set(self.file_map(txn, id), txn, "parent", parent_any(reg));
    }

    /// Writes a delete of `id` under this document's client id, and takes away the deletes
    /// it covers ([`covered`]), read from this transaction whatever the entry's `name` and
    /// `parent` are. The key is always inserted, never `try_update`d: an equal value would
    /// write no new item, and a removal of the old item made at once would then take this
    /// delete away too.
    pub(crate) fn delete_file(&self, txn: &mut TransactionMut<'_>, id: FileId, del: &Delete) {
        let Some(map) = self.file_map(txn, id) else {
            return;
        };
        if let Some((deletes, blob)) = deletes_of(&map, txn) {
            let covered = covered(&deletes, blob.as_ref(), del);
            self.undelete(txn, id, &covered);
        }
        let client = txn.doc().client_id();
        map.insert(txn, del_key(client.get()), delete_any(del));
    }

    /// Takes away the deletes `keys` names: a `del:` key is removed, which removes only the
    /// item this replica holds for it; a format-2 delete writes `state ["live"]`. Returns
    /// whether anything was written.
    pub(crate) fn undelete(
        &self,
        txn: &mut TransactionMut<'_>,
        id: FileId,
        keys: &[DelKey],
    ) -> bool {
        let Some(map) = self.file_map(txn, id) else {
            return false;
        };
        let mut wrote = false;
        for key in keys {
            wrote |= match key {
                DelKey::State => map.try_update(txn, Arc::<str>::from("state"), live_any()),
                DelKey::Client(c) => map.remove(txn, &del_key(*c)).is_some(),
            };
        }
        wrote
    }

    /// Takes away every delete of `id` this replica holds: a restore.
    pub(crate) fn restore_file(&self, txn: &mut TransactionMut<'_>, id: FileId) -> bool {
        let keys: Vec<DelKey> = self
            .file_map(txn, id)
            .and_then(|map| deletes_of(&map, txn))
            .map_or_else(Vec::new, |(deletes, _)| deletes.keys().copied().collect());
        self.undelete(txn, id, &keys)
    }

    /// Takes away the deletes of `id` that the version `blob` settles: what a change of
    /// bytes writes with its `blob`.
    pub(crate) fn settle(&self, txn: &mut TransactionMut<'_>, id: FileId, blob: &Blob) -> bool {
        let keys = self
            .file_map(txn, id)
            .and_then(|map| deletes_of(&map, txn))
            .map_or_else(Vec::new, |(deletes, _)| settled(&deletes, blob));
        self.undelete(txn, id, &keys)
    }

    pub(crate) fn set_blob(&self, txn: &mut TransactionMut<'_>, id: FileId, blob: &Blob) {
        Self::set(self.file_map(txn, id), txn, "blob", blob_any(blob));
    }

    pub(crate) fn set_folder_name(
        &self,
        txn: &mut TransactionMut<'_>,
        id: FolderId,
        reg: &Reg<String>,
    ) {
        Self::set(self.folder_map(txn, id), txn, "name", name_any(reg));
    }

    pub(crate) fn set_folder_parent(
        &self,
        txn: &mut TransactionMut<'_>,
        id: FolderId,
        reg: &Reg<Parent>,
    ) {
        Self::set(self.folder_map(txn, id), txn, "parent", parent_any(reg));
    }

    pub(crate) fn set_folder_state(
        &self,
        txn: &mut TransactionMut<'_>,
        id: FolderId,
        state: FolderState,
    ) {
        Self::set(
            self.folder_map(txn, id),
            txn,
            "state",
            folder_state_any(state),
        );
    }

    /// Whether entry `id` was never renamed or moved and `born` is its `rev`: what a mark
    /// says of both its entries when it is written (the note's rule 6).
    fn untouched_since<T: ReadTxn>(&self, txn: &T, id: FileId, born: Option<u64>) -> bool {
        self.file_map(txn, id)
            .and_then(|map| stored_file(&map, txn, id))
            .is_some_and(|r| r.name.base == 0 && r.parent.base == 0 && Some(r.rev()) == born)
    }

    /// Writes a repair with `try_update` (a mark: inserted when absent). Returns whether
    /// anything was written.
    pub(crate) fn repair(&self, txn: &mut TransactionMut<'_>, repair: &Repair) -> bool {
        match repair {
            Repair::FileName(id, reg) => {
                Self::try_set(self.file_map(txn, *id), txn, "name", name_any(reg))
            }
            Repair::FolderName(id, reg) => {
                Self::try_set(self.folder_map(txn, *id), txn, "name", name_any(reg))
            }
            Repair::FolderParent(id, reg) => {
                Self::try_set(self.folder_map(txn, *id), txn, "parent", parent_any(reg))
            }
            Repair::FolderMerge { loser, keeper } => Self::try_set(
                self.folder_map(txn, *loser),
                txn,
                "state",
                folder_state_any(FolderState::Merged(*keeper)),
            ),
            Repair::AttachmentMerge {
                loser,
                keeper,
                mark,
            }
            | Repair::NoteMerge {
                loser,
                keeper,
                mark,
            } => {
                let Some(map) = self.file_map(txn, *loser) else {
                    return false;
                };
                let key = mark_key(*keeper);
                // Inserted only when absent: `try_update` would replace a different value,
                // and a mark is never written again.
                if map.get(txn, &key).is_some() {
                    return false;
                }
                debug_assert!(
                    self.untouched_since(txn, *loser, mark.born)
                        && self.untouched_since(txn, *keeper, mark.keeper_born),
                    "a mark is written only for two untouched entries, with their `rev`"
                );
                map.insert(txn, key, mark_any(mark));
                true
            }
            Repair::Undelete(id, keys) => self.undelete(txn, *id, keys),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::ManualEnv;
    use crate::model::client::{apply, full_state, load};
    use yrs::Transact;

    fn note(name: &str, rev: u64) -> FileRec {
        FileRec {
            kind: FileKind::Note,
            name: Reg::user(name.to_owned(), rev, 0),
            parent: Reg::user(Parent::Root, rev, 0),
            deletes: BTreeMap::new(),
            genesis: Some(1_921_648_015_257_371),
            blob: None,
            marks: BTreeMap::new(),
            first: None,
        }
    }

    /// P1-02s: `first` is written with the entry and read back; absent, not a string, or not
    /// a vault path, it reads as `None` and the entry still decodes. A format-3 core's
    /// entries have none, and its `meta.format` is 3 until a format-4 core raises it.
    #[test]
    fn first_round_trips_and_a_bad_one_is_none() {
        let env = ManualEnv::new(12);
        let doc = load(&env, "v", []).unwrap();
        let vd = VaultDoc::new(&doc);
        let id = FileId::generate(&env);
        let mut rec = note("Ideas.md", 1);
        rec.first = Some(VaultPath::new("Projects/Ideas.md").unwrap());
        {
            let mut txn = doc.transact_mut();
            vd.ensure_format(&mut txn);
            vd.insert_file(&mut txn, id, &rec);
        }
        assert_eq!(vd.snapshot(&doc.transact()).files[&id], rec);
        for bad in [Any::from(5_i64), Any::from("../x.md"), Any::from("")] {
            {
                let mut txn = doc.transact_mut();
                let map = vd.file_map(&txn, id).unwrap();
                map.insert(&mut txn, FIRST, bad.clone());
            }
            let snap = vd.snapshot(&doc.transact());
            assert!(snap.bad.is_empty(), "{bad:?}");
            assert_eq!(snap.files[&id].first, None, "{bad:?}");
        }
        {
            let mut txn = doc.transact_mut();
            let map = vd.file_map(&txn, id).unwrap();
            map.remove(&mut txn, FIRST);
        }
        assert_eq!(vd.snapshot(&doc.transact()).files[&id].first, None);

        write_format_3(true);
        let old = load(&env, "v", []).unwrap();
        let ovd = VaultDoc::new(&old);
        {
            let mut txn = old.transact_mut();
            ovd.ensure_format(&mut txn);
            ovd.insert_file(&mut txn, id, &rec);
        }
        write_format_3(false);
        let snap = ovd.snapshot(&old.transact());
        assert_eq!(snap.format, Some(3));
        assert_eq!(snap.files[&id].first, None);
        ovd.ensure_format(&mut old.transact_mut());
        assert_eq!(ovd.snapshot(&old.transact()).format, Some(FORMAT));
    }

    #[test]
    fn entries_round_trip_and_repairs_write_once() {
        let env = ManualEnv::new(5);
        let doc = load(&env, "v", []).unwrap();
        let vd = VaultDoc::new(&doc);
        let id = FileId::generate(&env);
        let folder = FolderId::generate(&env);
        let mut rec = note("Foo.md", 4);
        rec.parent = Reg::user(Parent::Folder(folder), 4, 0);
        rec.blob = Some(Blob::after(None, Hash::of(b"x"), 1));
        {
            let mut txn = doc.transact_mut();
            vd.ensure_format(&mut txn);
            vd.insert_file(&mut txn, id, &rec);
            vd.insert_folder(
                &mut txn,
                folder,
                &FolderRec {
                    name: Reg::user("Work".into(), 4, 0),
                    parent: Reg::user(Parent::Root, 4, 0),
                    state: FolderState::Live,
                },
            );
        }
        let snap = vd.snapshot(&doc.transact());
        assert_eq!(snap.files[&id], rec);
        assert_eq!(snap.format, Some(FORMAT));
        assert_eq!(snap.max_rev(), 4);

        let fix = Repair::FileName(id, Reg::repair("Foo 1.md".into(), 5, 4));
        assert!(vd.repair(&mut doc.transact_mut(), &fix));
        let before = full_state(&doc);
        let other = load(&env, "v", [before.as_slice()]).unwrap();
        let ovd = VaultDoc::new(&other);
        assert!(
            !ovd.repair(&mut other.transact_mut(), &fix),
            "an equal value writes nothing"
        );
        apply(&other, &before, "sync").unwrap();
        assert_eq!(
            ovd.snapshot(&other.transact()).files[&id].name,
            Reg::repair("Foo 1.md".into(), 5, 4)
        );
    }

    /// A mark is a key of its own: inserted once, never replaced by a different value,
    /// and left alone by a concurrent write of `state` (E5b).
    #[test]
    fn marks_round_trip_and_survive_a_state_write() {
        let env = ManualEnv::new(7);
        let doc = load(&env, "v", []).unwrap();
        let vd = VaultDoc::new(&doc);
        let (x, y) = (FileId::generate(&env), FileId::generate(&env));
        {
            let mut txn = doc.transact_mut();
            vd.ensure_format(&mut txn);
            vd.insert_file(&mut txn, x, &note("b.md", 1));
            vd.insert_file(&mut txn, y, &note("b.md", 1));
        }
        let merge = Repair::NoteMerge {
            loser: x,
            keeper: y,
            mark: Mark::new(1, 1),
        };
        let shared = full_state(&doc);
        // The other device trashes and restores `x` without having seen the merge.
        let other = load(&env, "v", [shared.as_slice()]).unwrap();
        let ovd = VaultDoc::new(&other);
        {
            let mut txn = other.transact_mut();
            let trash = Delete::of_state(&FileState::Trashed(vec![1])).unwrap();
            ovd.delete_file(&mut txn, x, &trash);
        }
        assert!(ovd.restore_file(&mut other.transact_mut(), x));
        assert!(vd.repair(&mut doc.transact_mut(), &merge));
        let other_mark = Repair::NoteMerge {
            loser: x,
            keeper: y,
            mark: Mark::new(1, 9),
        };
        assert!(
            !vd.repair(&mut doc.transact_mut(), &other_mark),
            "a mark is not written again, even with another value"
        );
        apply(&doc, &full_state(&other), "sync").unwrap();
        apply(&other, &full_state(&doc), "sync").unwrap();
        for d in [&doc, &other] {
            let rec = &VaultDoc::new(d).snapshot(&d.transact()).files[&x];
            assert_eq!(rec.state(), FileState::Live);
            assert_eq!(rec.marks, BTreeMap::from([(y, Mark::new(1, 1))]));
        }
    }

    /// A `state` a write replaced reads as absent on a replica that gets the write's
    /// delete set before the write: an update made against a state vector ahead of the
    /// replica's has no structs it lacks, but carries its sender's whole delete set. The
    /// entry stays, read as `live`, where it was left out before P1-02k (strict run 19564);
    /// the write, when it arrives, is read as usual. A file's and a folder's alike.
    #[test]
    fn absent_state_reads_as_live() {
        let env = ManualEnv::new(11);
        let doc = load(&env, "v", []).unwrap();
        let vd = VaultDoc::new(&doc);
        let id = FileId::generate(&env);
        let folder = FolderId::generate(&env);
        {
            let mut txn = doc.transact_mut();
            vd.ensure_format(&mut txn);
            vd.insert_file(&mut txn, id, &note("a.md", 1));
            vd.insert_folder(
                &mut txn,
                folder,
                &FolderRec {
                    name: Reg::user("Work".into(), 1, 0),
                    parent: Reg::user(Parent::Root, 1, 0),
                    state: FolderState::Live,
                },
            );
        }
        let other = load(&env, "v", [full_state(&doc).as_slice()]).unwrap();
        let ovd = VaultDoc::new(&other);
        {
            let mut txn = doc.transact_mut();
            // Since P1-02l only a format-2 core replaces a file's `state`, with its delete.
            let map = vd.file_map(&txn, id).unwrap();
            map.insert(
                &mut txn,
                "state",
                Any::Array(vec![Any::from("trashed"), Any::from(vec![1u8])].into()),
            );
            vd.set_folder_state(&mut txn, folder, FolderState::Deleted);
        }
        // Made against the writer's own state vector: the delete set alone.
        let ahead = doc
            .transact()
            .encode_state_as_update_v1(&doc.transact().state_vector());
        apply(&other, &ahead, "sync").unwrap();
        let txn = other.transact();
        let entry = ovd.file_map(&txn, id).unwrap();
        assert!(
            entry.get(&txn, "state").is_none(),
            "the old value is deleted"
        );
        let snap = ovd.snapshot(&txn);
        assert_eq!(snap.bad, Vec::<String>::new());
        assert_eq!(snap.files[&id], note("a.md", 1), "read as live");
        assert_eq!(snap.folders[&folder].state, FolderState::Live);
        drop(txn);
        apply(&other, &full_state(&doc), "sync").unwrap();
        let snap = ovd.snapshot(&other.transact());
        assert_eq!(snap.files[&id].state(), FileState::Trashed(vec![1]));
        assert_eq!(snap.folders[&folder].state, FolderState::Deleted);
    }

    /// A format-1 document: a file merge in `state` reads as `live` with a mark that keeps
    /// `into` the keeper, whichever id is smaller, and the first local transaction raises
    /// the format to 2. A key that is not `merged:<FileId>` is not a mark, and a mark that
    /// does not decode has unknown `born`.
    #[test]
    fn format_one_merges_read_as_marks() {
        let env = ManualEnv::new(9);
        let mut ids = [FileId::generate(&env), FileId::generate(&env)];
        ids.sort_by_key(ToString::to_string);
        // The loser's id smaller than its keeper's, then larger.
        for (x, y) in [(ids[0], ids[1]), (ids[1], ids[0])] {
            let doc = load(&env, "v", []).unwrap();
            let vd = VaultDoc::new(&doc);
            {
                let mut txn = doc.transact_mut();
                vd.meta
                    .insert(&mut txn, "format", Any::Number(Number::Int(1)));
                vd.insert_file(&mut txn, x, &note("b.md", 1));
                vd.insert_file(&mut txn, y, &note("b.md", 2));
                let map = vd.file_map(&txn, x).unwrap();
                map.insert(
                    &mut txn,
                    "state",
                    Any::Array(vec![Any::from("merged"), Any::from(y.to_string())].into()),
                );
                let map = vd.file_map(&txn, y).unwrap();
                map.insert(&mut txn, "merged:nonsense", Any::from("x"));
                map.insert(&mut txn, mark_key(x), Any::from("x"));
            }
            let snap = vd.snapshot(&doc.transact());
            assert_eq!(snap.format, Some(1));
            assert_eq!(snap.bad, Vec::<String>::new());
            assert_eq!(snap.files[&x].state(), FileState::Live);
            assert_eq!(snap.files[&x].marks, BTreeMap::from([(y, Mark::LEGACY)]));
            assert_eq!(snap.files[&y].marks, BTreeMap::from([(x, Mark::UNKNOWN)]));
            assert_eq!(
                crate::model::view::groups(&snap),
                BTreeMap::from([(x, y)]),
                "`into` stays the keeper"
            );
            vd.ensure_format(&mut doc.transact_mut());
            let snap = vd.snapshot(&doc.transact());
            assert_eq!(snap.format, Some(FORMAT));
            assert_eq!(snap.files[&x].marks, BTreeMap::from([(y, Mark::LEGACY)]));
        }
    }

    /// P1-02l: a removal takes away only the item it saw. B removes A's first delete (it
    /// settled) while A, which has not seen that, deletes again under the same key: A's new
    /// delete stands on both, whichever order the updates arrive in. N3: the key is always
    /// inserted, so an equal value is a new item too.
    #[test]
    fn a_removal_keeps_a_new_delete_of_the_same_client() {
        for equal in [false, true] {
            for b_first in [false, true] {
                let env = ManualEnv::new(11);
                let a = load(&env, "v", []).unwrap();
                let avd = VaultDoc::new(&a);
                let x = FileId::generate(&env);
                {
                    let mut txn = a.transact_mut();
                    avd.ensure_format(&mut txn);
                    avd.insert_file(&mut txn, x, &note("x.md", 1));
                }
                avd.delete_file(&mut a.transact_mut(), x, &Delete::new(true, vec![1]));
                let b = load(&env, "v", [full_state(&a).as_slice()]).unwrap();
                let bvd = VaultDoc::new(&b);
                let keys: Vec<DelKey> = bvd.snapshot(&b.transact()).files[&x]
                    .deletes
                    .keys()
                    .copied()
                    .collect();
                assert_eq!(keys.len(), 1);
                assert!(bvd.undelete(&mut b.transact_mut(), x, &keys));
                assert!(
                    !bvd.undelete(&mut b.transact_mut(), x, &keys),
                    "N4: nothing left"
                );
                let second = Delete::new(true, if equal { vec![1] } else { vec![2] });
                avd.delete_file(&mut a.transact_mut(), x, &second);
                if b_first {
                    apply(&a, &full_state(&b), "sync").unwrap();
                    apply(&b, &full_state(&a), "sync").unwrap();
                } else {
                    apply(&b, &full_state(&a), "sync").unwrap();
                    apply(&a, &full_state(&b), "sync").unwrap();
                }
                for (d, vd) in [(&a, &avd), (&b, &bvd)] {
                    let rec = &vd.snapshot(&d.transact()).files[&x];
                    assert_eq!(
                        rec.deletes.values().collect::<Vec<_>>(),
                        vec![&second],
                        "equal {equal}, b first {b_first}"
                    );
                }
            }
        }
    }

    /// A `del:` key whose value does not decode, or whose suffix is not a number, is not a
    /// delete: the entry errs toward showing. `insert_file` writes an entry's deletes (for
    /// tests), and they read back.
    #[test]
    fn deletes_round_trip_and_a_bad_one_is_none() {
        let env = ManualEnv::new(12);
        let doc = load(&env, "v", []).unwrap();
        let vd = VaultDoc::new(&doc);
        let x = FileId::generate(&env);
        let mut rec = note("x.png", 1);
        rec.blob = Some(Blob::after(None, Hash::of(b"x"), 1));
        rec.deletes.insert(
            DelKey::Client(5),
            Delete::of_bytes(false, rec.blob.as_ref(), Hash::of(b"x")),
        );
        rec.deletes
            .insert(DelKey::Client(6), Delete::new(true, vec![3]));
        {
            let mut txn = doc.transact_mut();
            vd.insert_file(&mut txn, x, &rec);
        }
        assert_eq!(vd.snapshot(&doc.transact()).files[&x], rec);
        {
            let mut txn = doc.transact_mut();
            let map = vd.file_map(&txn, x).unwrap();
            map.insert(&mut txn, "del:7", Any::from("nonsense"));
            map.insert(&mut txn, "del:x", delete_any(&Delete::new(true, vec![1])));
            map.insert(&mut txn, "del:+9", delete_any(&Delete::new(true, vec![1])));
            map.insert(&mut txn, "del:09", delete_any(&Delete::new(true, vec![1])));
            map.insert(
                &mut txn,
                "del:8",
                Any::Array(vec![Any::from("deleted"), Any::from(vec![1u8]), Any::from(1)].into()),
            );
        }
        assert_eq!(vd.snapshot(&doc.transact()).files[&x].deletes, rec.deletes);
    }

    /// A format-2 delete (`state ["deleted", gone]`, a hash) is read as the delete under
    /// `state`, named by its hash alone. A change it did not see settles it: taking it away
    /// writes `state ["live"]`, and the first local transaction raises the format to 3.
    #[test]
    fn a_format_2_delete_is_read_and_taken_away() {
        let env = ManualEnv::new(13);
        let doc = load(&env, "v", []).unwrap();
        let vd = VaultDoc::new(&doc);
        let x = FileId::generate(&env);
        let (h0, h1) = (Hash::of(b"h0"), Hash::of(b"h1"));
        let mut rec = note("x.png", 1);
        rec.kind = FileKind::Attachment;
        rec.blob = Some(Blob::after(Some(&Blob::after(None, h0, 1)), h1, 1));
        {
            let mut txn = doc.transact_mut();
            vd.meta
                .insert(&mut txn, "format", Any::Number(Number::Int(2)));
            vd.insert_file(&mut txn, x, &rec);
            let map = vd.file_map(&txn, x).unwrap();
            map.insert(
                &mut txn,
                "state",
                Any::Array(vec![Any::from("deleted"), Any::from(h0.0.to_vec())].into()),
            );
        }
        let snap = vd.snapshot(&doc.transact());
        assert_eq!(snap.format, Some(2));
        let d = &snap.files[&x].deletes;
        assert_eq!(
            d,
            &BTreeMap::from([(DelKey::State, Delete::new(true, h0.0.to_vec()))])
        );
        assert!(d[&DelKey::State].settled_by(rec.blob.as_ref().unwrap()));
        let facts = crate::model::view::LocalFacts {
            case: crate::model::view::CaseMode::Exact,
            past_gone: std::collections::BTreeSet::new(),
        };
        let (view, repairs) = crate::model::view::compute(&snap, &facts);
        assert!(view.revived.contains(&x));
        assert_eq!(repairs, vec![Repair::Undelete(x, vec![DelKey::State])]);
        {
            let mut txn = doc.transact_mut();
            vd.ensure_format(&mut txn);
            assert!(vd.repair(&mut txn, &repairs[0]));
        }
        let snap = vd.snapshot(&doc.transact());
        assert_eq!(snap.format, Some(FORMAT));
        assert_eq!(snap.files[&x].state(), FileState::Live);
        assert!(
            !vd.repair(&mut doc.transact_mut(), &repairs[0]),
            "written once"
        );
    }

    /// P1-02p: a `name` or `parent` a write replaced reads as absent until that write
    /// arrives, as `state` does ([`absent_state_reads_as_live`]). `snapshot` leaves such an
    /// entry out, in `left_out` and not in `bad`. `snapshot_remembering` reads the register
    /// `last` gives, as it was stored (value, `rev`, `by`, `rw`) with `base` raised to 1, and
    /// returns the registers it read so; with none for a key, the entry is left out. Once the
    /// writes arrive: their registers, and nothing remembered.
    #[test]
    fn absent_name_and_parent_read_as_remembered() {
        let env = ManualEnv::new(14);
        let doc = load(&env, "v", []).unwrap();
        let vd = VaultDoc::new(&doc);
        let id = FileId::generate(&env);
        let folder = FolderId::generate(&env);
        let mut rec = note("a.md", 1);
        rec.parent = Reg::repair(Parent::Root, 1, 0);
        rec.parent.rw = Some(Any::from(vec![1u8]));
        let dir = FolderRec {
            name: Reg::user("Work".into(), 4, 3),
            parent: Reg::user(Parent::Root, 4, 0),
            state: FolderState::Live,
        };
        {
            let mut txn = doc.transact_mut();
            vd.ensure_format(&mut txn);
            vd.insert_file(&mut txn, id, &rec);
            vd.insert_folder(&mut txn, folder, &dir);
        }
        let other = load(&env, "v", [full_state(&doc).as_slice()]).unwrap();
        let ovd = VaultDoc::new(&other);
        let before = ovd.snapshot(&other.transact());
        let (name, parent) = (
            Reg::user("b.md".into(), 5, 1),
            Reg::user(Parent::Folder(folder), 5, 1),
        );
        let (dir_name, dir_parent) = (
            Reg::user("Play".into(), 5, 4),
            Reg::user(Parent::Root, 5, 4),
        );
        {
            let mut txn = doc.transact_mut();
            vd.set_file_name(&mut txn, id, &name);
            vd.set_file_parent(&mut txn, id, &parent);
            vd.set_folder_name(&mut txn, folder, &dir_name);
            vd.set_folder_parent(&mut txn, folder, &dir_parent);
        }
        // Made against the writer's own state vector: the delete set alone.
        let ahead = doc
            .transact()
            .encode_state_as_update_v1(&doc.transact().state_vector());
        apply(&other, &ahead, "sync").unwrap();
        let txn = other.transact();
        assert!(ovd.file_map(&txn, id).unwrap().get(&txn, "name").is_none());
        let both = BTreeSet::from([Entry::File(id), Entry::Folder(folder)]);
        let snap = ovd.snapshot(&txn);
        assert!(snap.files.is_empty() && snap.folders.is_empty());
        assert_eq!(snap.bad, Vec::<String>::new());
        assert_eq!(snap.left_out, both);
        // Read as the previous snapshot's registers.
        let last = |entry, field| before.register_any(entry, field);
        let (snap, kept) = ovd.snapshot_remembering(&txn, &last);
        let mut want = rec.clone();
        want.name.base = 1;
        want.parent.base = 1;
        assert_eq!(snap.files[&id], want);
        let mut want_dir = dir.clone();
        want_dir.parent.base = 1;
        assert_eq!(snap.folders[&folder], want_dir, "a `base` above 0 stays");
        assert!(snap.left_out.is_empty() && snap.bad.is_empty());
        assert_eq!(kept.len(), 4);
        assert_eq!(kept[&(Entry::File(id), Field::Name)], name_any(&rec.name));
        assert_eq!(
            kept[&(Entry::File(id), Field::Parent)],
            parent_any(&rec.parent)
        );
        // Read again from what was remembered alone: the same.
        let again =
            ovd.snapshot_remembering(&txn, &|entry, field| kept.get(&(entry, field)).cloned());
        assert_eq!(again, (snap, kept.clone()));
        // Only the parents remembered: both entries are left out, their parents kept.
        let parents = |entry, field| {
            (field == Field::Parent)
                .then(|| last(entry, field))
                .flatten()
        };
        let (snap, kept) = ovd.snapshot_remembering(&txn, &parents);
        assert_eq!(snap.left_out, both);
        assert_eq!(
            kept.keys().map(|(_, f)| *f).collect::<Vec<_>>(),
            vec![Field::Parent; 2]
        );
        drop(txn);
        apply(&other, &full_state(&doc), "sync").unwrap();
        let (snap, kept) = ovd.snapshot_remembering(&other.transact(), &last);
        assert!(kept.is_empty());
        assert_eq!(
            (&snap.files[&id].name, &snap.files[&id].parent),
            (&name, &parent)
        );
        assert_eq!(
            (&snap.folders[&folder].name, &snap.folders[&folder].parent),
            (&dir_name, &dir_parent)
        );
    }

    /// P1-02p: the writes that take deletes away read them whatever the entry's `name` is.
    /// On an entry whose `name` is absent, `settle` takes away the deletes the new version
    /// settles, `delete_file` those the new delete covers, and `restore_file` every one.
    #[test]
    fn deletes_of_an_entry_with_an_absent_name() {
        let env = ManualEnv::new(15);
        let doc = load(&env, "v", []).unwrap();
        let vd = VaultDoc::new(&doc);
        let x = FileId::generate(&env);
        let (h0, h1) = (Hash::of(b"h0"), Hash::of(b"h1"));
        let b0 = Blob::after(None, h0, 1);
        let mut rec = note("x.png", 1);
        rec.kind = FileKind::Attachment;
        rec.blob = Some(b0.clone());
        rec.deletes
            .insert(DelKey::Client(5), Delete::of_bytes(false, Some(&b0), h0));
        rec.deletes
            .insert(DelKey::Client(6), Delete::new(true, vec![3]));
        {
            let mut txn = doc.transact_mut();
            vd.ensure_format(&mut txn);
            vd.insert_file(&mut txn, x, &rec);
        }
        let other = load(&env, "v", [full_state(&doc).as_slice()]).unwrap();
        let ovd = VaultDoc::new(&other);
        vd.set_file_name(&mut doc.transact_mut(), x, &Reg::user("y.png".into(), 2, 1));
        let ahead = doc
            .transact()
            .encode_state_as_update_v1(&doc.transact().state_vector());
        apply(&other, &ahead, "sync").unwrap();
        let keys = || {
            let txn = other.transact();
            let map = ovd.file_map(&txn, x).unwrap();
            assert!(map.get(&txn, "name").is_none(), "the name stays absent");
            deletes_of(&map, &txn)
                .unwrap()
                .0
                .into_keys()
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(), vec![DelKey::Client(5), DelKey::Client(6)]);
        let b1 = Blob::after(Some(&b0), h1, 1);
        assert!(ovd.settle(&mut other.transact_mut(), x, &b1));
        assert_eq!(keys(), vec![DelKey::Client(6)]);
        ovd.delete_file(&mut other.transact_mut(), x, &Delete::new(true, vec![3]));
        let client = other.client_id().get();
        assert_eq!(keys(), vec![DelKey::Client(client)]);
        assert!(ovd.restore_file(&mut other.transact_mut(), x));
        assert_eq!(keys(), Vec::<DelKey>::new());
    }

    /// P1-02p: the remembered registers' bytes read back; no bytes are none remembered.
    /// Bytes that do not decode read as none, and an entry whose key or register does not
    /// decode is left out while the others stay, both flagged for the warning.
    #[test]
    fn remembered_round_trips() {
        let env = ManualEnv::new(16);
        let (f, d) = (FileId::generate(&env), FolderId::generate(&env));
        let mut parent = Reg::repair(Parent::Folder(d), 2, 0);
        parent.rw = Some(Any::from(vec![1u8]));
        let map = Remembered::from([
            (
                (Entry::File(f), Field::Name),
                name_any(&Reg::user("a.md".into(), 3, 1)),
            ),
            ((Entry::File(f), Field::Parent), parent_any(&parent)),
            (
                (Entry::Folder(d), Field::Name),
                name_any(&Reg::user("Work".into(), 1, 0)),
            ),
        ]);
        let bytes = remembered_bytes(&map);
        assert_eq!(remembered_of(&bytes), (map.clone(), false));
        assert_eq!(remembered_bytes(&Remembered::new()), Vec::<u8>::new());
        assert_eq!(remembered_of(&[]), (Remembered::new(), false));
        assert_eq!(remembered_of(&[0xFF]), (Remembered::new(), true));
        let mut entries: std::collections::HashMap<String, Any> = map
            .iter()
            .map(|((e, k), any)| (remembered_key(*e, *k), any.clone()))
            .collect();
        let good = name_any(&Reg::user("b.md".into(), 1, 0));
        for key in [
            "file:nonsense:name".to_owned(),
            format!("file:{f}:size"),
            format!("note:{f}:name"),
            format!("file:{f}:name:x"),
        ] {
            entries.insert(key, good.clone());
        }
        entries.insert(format!("folder:{d}:parent"), Any::from("not a register"));
        let mut bytes = Vec::new();
        Any::Map(Arc::new(entries)).encode(&mut bytes);
        assert_eq!(remembered_of(&bytes), (map, true));
    }
}

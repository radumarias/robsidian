//! The vault document (the note's "The vault document"): roots `files`, `folders` and
//! `meta`, one nested map per entry, each register one `Any` so that a field and its
//! metadata win or lose together.
//!
//! Entries are inserted once with `MapRef::insert` of a `MapPrelim` (never
//! `get_or_init`). User writes replace a register; repairs use `Map::try_update`, which
//! writes nothing when the register already holds an equal value.

use std::collections::BTreeMap;
use std::sync::Arc;

use yrs::any::Number;
use yrs::{Any, Doc, Map, MapPrelim, MapRef, Out, ReadTxn, TransactionMut};

use super::{FolderId, Hash};
use crate::api::{FileId, FileKind};

const FILES: &str = "files";
const FOLDERS: &str = "folders";
const META: &str = "meta";
/// The vault document format this core writes. A higher one opens the vault read-only.
pub(crate) const FORMAT: i64 = 1;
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

/// A file entry's `state`. `gone` is the note document's state vector (`encode_v1`) or,
/// for an attachment or a note held as bytes, its hash.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum FileState {
    Live,
    Trashed(Vec<u8>),
    Deleted(Vec<u8>),
    Merged(FileId),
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
    pub(crate) state: FileState,
    pub(crate) genesis: Option<u64>,
    pub(crate) blob: Option<Blob>,
}

impl FileRec {
    /// The entry's `rev`: the larger of its `name` and `parent` revs.
    pub(crate) fn rev(&self) -> u64 {
        self.name.rev.max(self.parent.rev)
    }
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
}

impl Snapshot {
    /// The highest `rev` of any register.
    pub(crate) fn max_rev(&self) -> u64 {
        let files = self.files.values().map(FileRec::rev);
        let folders = self.folders.values().map(FolderRec::rev);
        files.chain(folders).max().unwrap_or(0)
    }
}

/// A register write that a repair needs (the view's step 1, 2 and 5 written back).
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Repair {
    FileName(FileId, Reg<String>),
    FolderName(FolderId, Reg<String>),
    FolderParent(FolderId, Reg<Parent>),
    /// Two folders, or two attachments with one hash.
    FolderMerge {
        loser: FolderId,
        keeper: FolderId,
    },
    AttachmentMerge {
        loser: FileId,
        keeper: FileId,
    },
    /// Two notes with one genesis, created at one path. Written only by a device holding
    /// both documents, after the loser's state was applied to the keeper.
    NoteMerge {
        loser: FileId,
        keeper: FileId,
    },
    /// An edit past `gone` brought a deleted note back.
    Resurrect(FileId),
}

/// The three roots of a vault document.
pub(crate) struct VaultDoc {
    files: MapRef,
    folders: MapRef,
    meta: MapRef,
}

fn num(n: u64) -> Any {
    Any::Number(Number::Int(i64::try_from(n).unwrap_or(i64::MAX)))
}

fn as_u64(any: &Any) -> Option<u64> {
    match any {
        Any::Number(n) => n
            .as_i64()
            .and_then(|v| u64::try_from(v).ok())
            .filter(|v| *v < 1 << 53),
        _ => None,
    }
}

fn as_str(any: &Any) -> Option<&str> {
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

fn name_any(reg: &Reg<String>) -> Any {
    reg_any(
        Any::from(reg.value.as_str()),
        reg.rev,
        reg.base,
        reg.by,
        reg.rw.as_ref(),
    )
}

fn parent_any(reg: &Reg<Parent>) -> Any {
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

fn decode_parent(any: &Any) -> Option<Parent> {
    match as_str(any)? {
        "" => Some(Parent::Root),
        s => FolderId::parse(s).map(Parent::Folder),
    }
}

fn file_state_any(state: &FileState) -> Any {
    let items: Vec<Any> = match state {
        FileState::Live => vec![Any::from("live")],
        FileState::Trashed(gone) => vec![Any::from("trashed"), Any::from(gone.clone())],
        FileState::Deleted(gone) => vec![Any::from("deleted"), Any::from(gone.clone())],
        FileState::Merged(into) => vec![Any::from("merged"), Any::from(into.to_string())],
    };
    Any::Array(items.into())
}

fn folder_state_any(state: FolderState) -> Any {
    let items: Vec<Any> = match state {
        FolderState::Live => vec![Any::from("live")],
        FolderState::Deleted => vec![Any::from("deleted")],
        FolderState::Merged(into) => vec![Any::from("merged"), Any::from(into.to_string())],
    };
    Any::Array(items.into())
}

fn decode_file_state(any: &Any) -> Option<FileState> {
    let Any::Array(items) = any else { return None };
    match as_str(items.first()?)? {
        "live" => Some(FileState::Live),
        "trashed" => Some(FileState::Trashed(as_buf(items.get(1)?)?.to_vec())),
        "deleted" => Some(FileState::Deleted(as_buf(items.get(1)?)?.to_vec())),
        "merged" => FileId::parse(as_str(items.get(1)?)?)
            .ok()
            .map(FileState::Merged),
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

fn decode_file<T: ReadTxn>(map: &MapRef, txn: &T) -> Option<FileRec> {
    let kind = match as_str(&get_any(map, txn, "kind")?)? {
        "note" => FileKind::Note,
        "attachment" => FileKind::Attachment,
        _ => return None,
    };
    let genesis = match get_any(map, txn, "genesis") {
        None | Some(Any::Null | Any::Undefined) => None,
        Some(any) => Some(as_u64(&any)?),
    };
    let blob = match get_any(map, txn, "blob") {
        None | Some(Any::Null | Any::Undefined) => None,
        Some(any) => Some(decode_blob(&any)?),
    };
    Some(FileRec {
        kind,
        name: decode_reg(&get_any(map, txn, "name")?, |a| {
            as_str(a).map(str::to_owned)
        })?,
        parent: decode_reg(&get_any(map, txn, "parent")?, decode_parent)?,
        state: decode_file_state(&get_any(map, txn, "state")?)?,
        genesis,
        blob,
    })
}

fn decode_folder<T: ReadTxn>(map: &MapRef, txn: &T) -> Option<FolderRec> {
    Some(FolderRec {
        name: decode_reg(&get_any(map, txn, "name")?, |a| {
            as_str(a).map(str::to_owned)
        })?,
        parent: decode_reg(&get_any(map, txn, "parent")?, decode_parent)?,
        state: decode_folder_state(&get_any(map, txn, "state")?)?,
    })
}

impl VaultDoc {
    pub(crate) fn new(doc: &Doc) -> Self {
        Self {
            files: doc.get_or_insert_map(FILES),
            folders: doc.get_or_insert_map(FOLDERS),
            meta: doc.get_or_insert_map(META),
        }
    }

    pub(crate) fn snapshot<T: ReadTxn>(&self, txn: &T) -> Snapshot {
        let mut snapshot = Snapshot::default();
        for (key, out) in self.files.iter(txn) {
            let rec = match (&out, FileId::parse(key)) {
                (Out::YMap(map), Ok(id)) => decode_file(map, txn).map(|rec| (id, rec)),
                _ => None,
            };
            match rec {
                Some((id, rec)) => {
                    snapshot.files.insert(id, rec);
                }
                None => snapshot.bad.push(key.to_owned()),
            }
        }
        for (key, out) in self.folders.iter(txn) {
            let rec = match (&out, FolderId::parse(key)) {
                (Out::YMap(map), Some(id)) => decode_folder(map, txn).map(|rec| (id, rec)),
                _ => None,
            };
            match rec {
                Some((id, rec)) => {
                    snapshot.folders.insert(id, rec);
                }
                None => snapshot.bad.push(key.to_owned()),
            }
        }
        snapshot.format = get_any(&self.meta, txn, "format").and_then(|a| match a {
            Any::Number(n) => n.as_i64(),
            _ => None,
        });
        snapshot
    }

    /// Writes `meta.format` if no one has.
    pub(crate) fn ensure_format(&self, txn: &mut TransactionMut<'_>) {
        if self.meta.get(txn, "format").is_none() {
            self.meta
                .insert(txn, "format", Any::Number(Number::Int(FORMAT)));
        }
    }

    pub(crate) fn insert_file(&self, txn: &mut TransactionMut<'_>, id: FileId, rec: &FileRec) {
        let mut fields: Vec<(&str, Any)> = vec![
            ("kind", Any::from(kind_str(rec.kind))),
            ("name", name_any(&rec.name)),
            ("parent", parent_any(&rec.parent)),
            ("state", file_state_any(&rec.state)),
            ("genesis", rec.genesis.map_or(Any::Null, num)),
        ];
        if let Some(blob) = &rec.blob {
            fields.push(("blob", blob_any(blob)));
        }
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

    pub(crate) fn set_file_state(
        &self,
        txn: &mut TransactionMut<'_>,
        id: FileId,
        state: &FileState,
    ) {
        Self::set(self.file_map(txn, id), txn, "state", file_state_any(state));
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

    /// Writes a repair with `try_update`. Returns whether anything was written.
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
            Repair::AttachmentMerge { loser, keeper } | Repair::NoteMerge { loser, keeper } => {
                Self::try_set(
                    self.file_map(txn, *loser),
                    txn,
                    "state",
                    file_state_any(&FileState::Merged(*keeper)),
                )
            }
            Repair::Resurrect(id) => Self::try_set(
                self.file_map(txn, *id),
                txn,
                "state",
                file_state_any(&FileState::Live),
            ),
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
            state: FileState::Live,
            genesis: Some(1_921_648_015_257_371),
            blob: None,
        }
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
        assert_eq!(snap.format, Some(1));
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
}

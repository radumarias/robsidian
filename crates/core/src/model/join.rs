//! The join (the note's "Join as a function" and "Matching", with P1-02d's changes): a
//! joiner's provisional vault planned against the shared vault. Pure: ids, client ids and
//! the date in a conflict copy's name come from [`Env`], so a seeded `ManualEnv` gives the
//! same plan every time.

use std::collections::{BTreeMap, BTreeSet};

use yrs::updates::encoder::Encode;
use yrs::{ReadTxn, Transact};

use super::client::{self, EMPTY_UPDATE, corrupt, text_of};
use super::date::conflict_suffix;
use super::genesis::{at_genesis, genesis_id, genesis_update};
use super::text::{Applied, apply_hunks, merge_text};
use super::vaultdoc::{
    Blob, DelKey, Delete, FileRec, FolderRec, FolderState, Parent, Reg, Snapshot, VaultDoc,
};
use super::view::{self, CaseMode, LocalFacts, View, conflict_name, free_name, name_key};
use super::{FolderId, Hash, TEXT_ROOT};
use crate::api::{FileId, FileKind, VaultPath};
use crate::env::Env;
use crate::error::{Error, Result};

/// The joiner's provisional vault, as its device holds it after a scan, the after-change
/// step and a flush.
pub(crate) struct Provisional {
    pub(crate) snapshot: Snapshot,
    /// The device's view of it (its trashed notes edited past their delete are visible).
    pub(crate) view: View,
    /// Every note with a document, live or not.
    pub(crate) notes: BTreeMap<FileId, LocalNote>,
    /// Each file the device has at a vault path.
    pub(crate) records: BTreeMap<FileId, Record>,
}

/// A provisional note's document.
pub(crate) struct LocalNote {
    /// Its whole state.
    pub(crate) state: Vec<u8>,
    /// The text it held at its genesis, stored when it left it; `None` at its genesis.
    pub(crate) first: Option<String>,
}

/// A file's bytes as this device's disk record has them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Record {
    pub(crate) hash: Hash,
    pub(crate) size: u64,
}

/// The shared vault as downloaded: the vault document and every note document.
pub(crate) struct Shared {
    pub(crate) vault: Vec<u8>,
    pub(crate) notes: BTreeMap<FileId, Vec<u8>>,
}

/// The rule a matched note took (the note's step 7).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Rule {
    R0,
    R1,
    R2,
    R3,
}

/// What happens to a matched note's documents, by its shared id.
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum NotePlan {
    /// R0: the local document is kept under the shared id, lineage and all; `apply` is
    /// what the shared document holds that it lacks.
    KeepLocal {
        local: FileId,
        apply: Option<Vec<u8>>,
    },
    /// R1 and R2: the shared document is taken, stored as `base` and `tail`; `applied` is
    /// what R2's hunks did to it.
    Take {
        local: FileId,
        rule: Rule,
        base: Vec<u8>,
        tail: Vec<Vec<u8>>,
        applied: Vec<Applied>,
    },
    /// R3: the shared document is taken as it is; the local text goes to `copy`.
    TakeWithCopy { local: FileId, copy: FileId },
}

/// What happens to a local file entry, by its local id.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum LocalPlan {
    /// Matched to this shared entry: its record (and, for R0, its document) take the
    /// shared id, and the local id is an alias.
    Matched(FileId),
    /// Its file became a conflict copy: the record goes to `copy`, and the local id is an
    /// alias of the shared entry at its path.
    Copied { alias: FileId, copy: FileId },
    /// A new shared entry with its own id: nothing moves in private state.
    Kept,
    /// A tombstone or a member, dropped with its document and record; an alias when it
    /// stands for a shared entry.
    Dropped(Option<FileId>),
}

/// A conflict copy the join makes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ConflictCopy {
    pub(crate) id: FileId,
    /// The local entry whose file it is.
    pub(crate) from: FileId,
    /// The shared entry at that file's path.
    pub(crate) alias: FileId,
    pub(crate) path: VaultPath,
    /// A note copy's text: its genesis. `None` for bytes.
    pub(crate) text: Option<String>,
}

/// The plan.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct JoinPlan {
    /// One update on the shared vault document.
    pub(crate) vault: Vec<u8>,
    pub(crate) notes: BTreeMap<FileId, NotePlan>,
    pub(crate) local: BTreeMap<FileId, LocalPlan>,
    /// Each matched local folder to the shared folder at its path.
    pub(crate) folders: BTreeMap<FolderId, FolderId>,
    /// In path order.
    pub(crate) copies: Vec<ConflictCopy>,
    /// Shared notes the plan trashes (step 6).
    pub(crate) trashed: Vec<FileId>,
    /// The rule each matched note took and the hunks R2 applied, by shared id.
    pub(crate) rules: BTreeMap<FileId, (Rule, Vec<Applied>)>,
    /// The local folders step 4 paired through notes, or below such a pair by name
    /// (P1-02o): each is in `folders` too.
    pub(crate) through: BTreeSet<FolderId>,
}

/// A file's form: a note with a document, or bytes (an attachment, a note held as bytes).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Form {
    Text,
    Bytes,
}

/// A matched pair of notes with documents, as step 7 reads it.
struct Pair {
    l: FileId,
    s: FileId,
    g_l: Option<u64>,
    g_s: Option<u64>,
    text_l: String,
    /// The effective shared text.
    text_s: String,
    local_at_genesis: bool,
    /// The effective shared state.
    state: Vec<u8>,
}

/// A copy waiting for its name: made once every other entry is in the plan.
struct CopyReq {
    from: FileId,
    alias: FileId,
    kind: FileKind,
    text: Option<String>,
    bytes: Option<Record>,
}

struct Planner<'a> {
    local: &'a Provisional,
    shared: &'a Shared,
    env: &'a dyn Env,
    snap: Snapshot,
    sview: View,
    /// The shared written groups: member to keeper.
    written: BTreeMap<FileId, FileId>,
    rev: u64,
    facts: LocalFacts,
    /// Local folder to the folder it is in the plan: the shared one at its path, or
    /// itself.
    folder_map: BTreeMap<FolderId, FolderId>,
    plan: JoinPlan,
    copies: Vec<CopyReq>,
    /// Shared files matched, or trashed by step 6.
    taken: BTreeSet<FileId>,
    /// The local folders paired through notes (P1-02o): their registers are read as step
    /// 3 reads a note's.
    noted: BTreeSet<FolderId>,
}

/// The whole state of `id`'s shared document with every member of its written group
/// merged in: what the twin merges after the join make of it on the joiner. Only written
/// marks move text (twin groups, rule 4). `None` when the document is not here.
fn effective(
    shared: &Shared,
    written: &BTreeMap<FileId, FileId>,
    id: FileId,
) -> Result<Option<Vec<u8>>> {
    let Some(own) = shared.notes.get(&id) else {
        return Ok(None);
    };
    let members = written
        .iter()
        .filter(|(_, keeper)| **keeper == id)
        .filter_map(|(member, _)| shared.notes.get(member));
    client::merge(core::iter::once(own.as_slice()).chain(members.map(Vec::as_slice))).map(Some)
}

/// The deletes of shared notes whose documents hold items past that delete's `gone`, as
/// the joiner's after-change step will find them (P1-02l: each delete on its own).
fn past_gone(
    s: &Snapshot,
    written: &BTreeMap<FileId, FileId>,
    shared: &Shared,
) -> Result<BTreeSet<(FileId, DelKey)>> {
    let mut rewrites: BTreeMap<FileId, Vec<(u64, u64, u64)>> = BTreeMap::new();
    for (id, ranges) in s.rewrites() {
        let keeper = written.get(&id).copied().unwrap_or(id);
        rewrites.entry(keeper).or_default().extend(ranges);
    }
    let mut out = BTreeSet::new();
    for (id, rec) in &s.files {
        if !rec.has_deletes() || rec.kind != FileKind::Note || written.contains_key(id) {
            continue;
        }
        let Some(state) = effective(shared, written, *id)? else {
            continue;
        };
        let sv = client::state_vector_of(&state)?;
        let except = rewrites.get(id).map_or(&[][..], Vec::as_slice);
        for (key, d) in &rec.deletes {
            let Some(gone) = client::sv_of(&d.gone) else {
                continue;
            };
            if !client::covers_except(&gone, &sv, except) {
                out.insert((*id, *key));
            }
        }
    }
    Ok(out)
}

/// The path a visible file was created at, when its registers and the view show it (the
/// note's "first path", P1-02i): its `name` and `parent` at `base` 0, their `rev` its
/// birth; no folder its `parent` chain names written at or after that birth (a folder
/// renamed or moved before the file was made changed nothing of its path); and the view
/// showing the file exactly at the path those registers give, so that a repair counts
/// whether or not it is written. `None` otherwise: the file was renamed or moved, or a
/// folder above it was, or the chain does not resolve.
fn first_path(s: &Snapshot, view: &View, id: FileId) -> Option<VaultPath> {
    let rec = s.files.get(&id)?;
    if rec.name.base > 0 || rec.parent.base > 0 {
        return None;
    }
    let birth = rec.rev();
    let since = |base: u64, rev: u64| base > 0 && rev >= birth;
    let mut cur = rec.parent.value;
    for _ in 0..=s.folders.len() {
        match cur {
            Parent::Root => {
                let path = view::path_in(s, rec.parent.value, &rec.name.value)?;
                return (view.files.get(&id) == Some(&path)).then_some(path);
            }
            Parent::Folder(f) => {
                let folder = s.folders.get(&f)?;
                if since(folder.name.base, folder.name.rev)
                    || since(folder.parent.base, folder.parent.rev)
                {
                    return None;
                }
                cur = folder.parent.value;
            }
        }
    }
    None
}

/// A note's first path as step 3 reads it (P1-02s): its `first`, written with the entry;
/// for an entry a format-3 core made, which has none, the one its registers and the view
/// show ([`first_path`]).
fn first_of(s: &Snapshot, view: &View, id: FileId) -> Option<VaultPath> {
    s.files
        .get(&id)
        .and_then(|rec| rec.first.clone())
        .or_else(|| first_path(s, view, id))
}

/// The visible folders above note `id`, innermost first, that were above it when it was
/// made (P1-02o, after the advisor's B1 and B3), as far as `first`, its first path, goes.
/// The walk follows the registers, as [`first_path`] does: the folder the note's `parent`
/// names, then each folder's own `parent`. Each level is the visible folder that one
/// resolves to through folder merges. A level holds only while the view shows the entry
/// below it in that folder, and while the folder's `name`, when never written (`base` 0),
/// is the first path's name at that depth by key. The walk goes on past a folder only when
/// it is its own visible folder (not merged into another), and only when its `parent` was
/// not written since the note was made: on the joiner (`exact`), whose provisional vault
/// one device wrote, `base` 0 or a `rev` below the note's; on the shared side, `base` 0.
/// Empty when the note's own `parent` was written.
fn folders_above(
    s: &Snapshot,
    view: &View,
    id: FileId,
    first: &VaultPath,
    exact: bool,
) -> Vec<FolderId> {
    let mut out = Vec::new();
    let (Some(rec), Some(mut below)) = (s.files.get(&id), view.files.get(&id).cloned()) else {
        return out;
    };
    if rec.parent.base > 0 {
        return out;
    }
    let birth = rec.parent.rev;
    let segments: Vec<&str> = first.as_str().split('/').collect();
    let dirs = &segments[..segments.len() - 1];
    let mut cur = rec.parent.value;
    for name in dirs.iter().rev() {
        let Parent::Folder(f) = cur else {
            break;
        };
        let Some(folder) = s.folders.get(&f) else {
            break;
        };
        let node = view.folder_into.get(&f).copied().unwrap_or(f);
        let Some(path) = view.folders.get(&node) else {
            break;
        };
        if below.parent().as_ref() != Some(path)
            || (folder.name.base == 0 && name_key(&folder.name.value) != name_key(name))
        {
            break;
        }
        out.push(node);
        let written = folder.parent.base > 0 && (!exact || folder.parent.rev >= birth);
        if node != f || written {
            break;
        }
        below = path.clone();
        cur = folder.parent.value;
    }
    out
}

/// The visible entries of `entries` directly in the visible folder `dir`, each with its
/// name as a path of one segment.
fn children_of<T: Copy + Ord>(
    entries: &BTreeMap<T, VaultPath>,
    folders: &BTreeMap<FolderId, VaultPath>,
    dir: FolderId,
) -> Vec<(T, VaultPath)> {
    let Some(dir) = folders.get(&dir) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter(|(_, p)| p.parent().as_ref() == Some(dir))
        .filter_map(|(id, p)| Some((*id, VaultPath::new(p.file_name()).ok()?)))
        .collect()
}

fn depth(path: &VaultPath) -> usize {
    path.as_str().matches('/').count()
}

/// Pairs `left` with `right` by path: exact first, then by key where the key is held by
/// one unmatched entry on each side.
fn pair_by_path<T: Copy + Ord, U: Copy + Ord>(
    left: &[(T, VaultPath)],
    right: &[(U, VaultPath)],
    used: &BTreeSet<U>,
) -> Vec<(T, U)> {
    let mut out = Vec::new();
    let mut done_l: BTreeSet<T> = BTreeSet::new();
    let mut done_r: BTreeSet<U> = used.clone();
    let exact: BTreeMap<&VaultPath, U> = right.iter().map(|(id, p)| (p, *id)).collect();
    for (l, path) in left {
        if let Some(r) = exact.get(path)
            && !done_r.contains(r)
        {
            out.push((*l, *r));
            done_l.insert(*l);
            done_r.insert(*r);
        }
    }
    let mut by_key: BTreeMap<String, (Vec<T>, Vec<U>)> = BTreeMap::new();
    for (l, path) in left.iter().filter(|(l, _)| !done_l.contains(l)) {
        by_key
            .entry(path.key().as_str().to_owned())
            .or_default()
            .0
            .push(*l);
    }
    for (r, path) in right.iter().filter(|(r, _)| !done_r.contains(r)) {
        by_key
            .entry(path.key().as_str().to_owned())
            .or_default()
            .1
            .push(*r);
    }
    for (ls, rs) in by_key.values() {
        if let ([l], [r]) = (ls.as_slice(), rs.as_slice()) {
            out.push((*l, *r));
        }
    }
    out
}

impl Planner<'_> {
    fn local_form(&self, id: FileId) -> Form {
        match self.local.snapshot.files.get(&id) {
            Some(rec) if rec.kind == FileKind::Note && self.local.notes.contains_key(&id) => {
                Form::Text
            }
            _ => Form::Bytes,
        }
    }

    fn shared_form(&self, id: FileId) -> Form {
        match self.snap.files.get(&id) {
            Some(rec) if rec.kind == FileKind::Note && rec.blob.is_none() => Form::Text,
            _ => Form::Bytes,
        }
    }

    /// The folder a local path's parent is in the plan.
    fn planned_parent(&self, path: &VaultPath) -> Parent {
        let Some(dir) = path.parent() else {
            return Parent::Root;
        };
        self.local
            .view
            .folder_at(&dir)
            .and_then(|f| self.folder_map.get(&f).copied())
            .or_else(|| self.sview.folder_at(&dir))
            .map_or(Parent::Root, Parent::Folder)
    }

    fn local_text(&self, id: FileId) -> Result<(String, bool)> {
        let note = &self.local.notes[&id];
        let doc = client::load(self.env, "local", [note.state.as_slice()])?;
        Ok((text_of(&doc), at_genesis(&doc)))
    }

    /// Step 4, first: each visible local folder, shallowest first, to the visible shared
    /// folder at its path, exact and then by a key held by one unmatched folder on each
    /// side. Nothing is inserted yet.
    fn folders_by_path(&mut self) {
        let mut left: Vec<(FolderId, VaultPath)> = self
            .local
            .view
            .folders
            .iter()
            .map(|(id, p)| (*id, p.clone()))
            .collect();
        left.sort_by(|a, b| (depth(&a.1), &a.1).cmp(&(depth(&b.1), &b.1)));
        let right: Vec<(FolderId, VaultPath)> = self
            .sview
            .folders
            .iter()
            .map(|(id, p)| (*id, p.clone()))
            .collect();
        for (l, s) in pair_by_path(&left, &right, &BTreeSet::new()) {
            self.folder_map.insert(l, s);
            self.plan.folders.insert(l, s);
        }
    }

    /// Step 4, through notes (P1-02o): each pair step 3 made with two known first paths
    /// votes for the folders above its two notes, level by level ([`folders_above`]),
    /// until a level where either folder is matched already. A local and a shared folder
    /// are paired when every vote of each names the other.
    fn folders_by_notes(&mut self, pairs: &[(FileId, FileId, bool)]) {
        let mut votes_l: BTreeMap<FolderId, BTreeSet<FolderId>> = BTreeMap::new();
        let mut votes_s: BTreeMap<FolderId, BTreeSet<FolderId>> = BTreeMap::new();
        let shared_matched: BTreeSet<FolderId> = self.plan.folders.values().copied().collect();
        for (l, s, by_genesis) in pairs {
            if !by_genesis {
                continue;
            }
            let (Some(first_l), Some(first_s)) = (
                first_of(&self.local.snapshot, &self.local.view, *l),
                first_of(&self.snap, &self.sview, *s),
            ) else {
                continue;
            };
            let up_l = folders_above(&self.local.snapshot, &self.local.view, *l, &first_l, true);
            let up_s = folders_above(&self.snap, &self.sview, *s, &first_s, false);
            for (fl, fs) in up_l.into_iter().zip(up_s) {
                if self.plan.folders.contains_key(&fl) || shared_matched.contains(&fs) {
                    break;
                }
                votes_l.entry(fl).or_default().insert(fs);
                votes_s.entry(fs).or_default().insert(fl);
            }
        }
        for (fl, named) in &votes_l {
            let Some(fs) = named.first().copied().filter(|_| named.len() == 1) else {
                continue;
            };
            if votes_s
                .get(&fs)
                .is_some_and(|from| from.len() == 1 && from.contains(fl))
            {
                self.folder_map.insert(*fl, fs);
                self.plan.folders.insert(*fl, fs);
                self.noted.insert(*fl);
                self.plan.through.insert(*fl);
            }
        }
    }

    /// Step 4, below a pair through notes (P1-02o): a local folder still unmatched, whose
    /// parent is paired through notes or so, is matched by name, exact and then by a key
    /// held by one unmatched folder on each side, among the shared folder's children.
    fn folders_below(&mut self) {
        let mut left: Vec<(FolderId, VaultPath)> = self
            .local
            .view
            .folders
            .iter()
            .filter(|(id, _)| !self.plan.folders.contains_key(*id))
            .map(|(id, p)| (*id, p.clone()))
            .collect();
        left.sort_by(|a, b| (depth(&a.1), &a.1).cmp(&(depth(&b.1), &b.1)));
        let mut by_parent: BTreeMap<FolderId, Vec<(FolderId, VaultPath)>> = BTreeMap::new();
        for (id, path) in left {
            if let Some(up) = path
                .parent()
                .and_then(|dir| self.local.view.folder_at(&dir))
                && let Ok(name) = VaultPath::new(path.file_name())
            {
                by_parent.entry(up).or_default().push((id, name));
            }
        }
        // A pair made here lets its children be matched in turn. The shared children of
        // two local folders are never the same folders, so the order does not matter.
        let mut todo: Vec<FolderId> = self.plan.through.iter().copied().collect();
        while let Some(up) = todo.pop() {
            let Some(children) = by_parent.get(&up) else {
                continue;
            };
            let shared_up = self.plan.folders[&up];
            let used: BTreeSet<FolderId> = self.plan.folders.values().copied().collect();
            let right = children_of(&self.sview.folders, &self.sview.folders, shared_up);
            for (l, s) in pair_by_path(children, &right, &used) {
                self.folder_map.insert(l, s);
                self.plan.folders.insert(l, s);
                self.plan.through.insert(l);
                todo.push(l);
            }
        }
    }

    /// The local folders matched nowhere are inserted with their own ids, their parent
    /// mapped through the pairs. A register the joiner wrote keeps `base` 1 (P1-02o, the
    /// advisor's B2), as step 5 marks a note's: a later joiner's rename of the folder then
    /// does not replace this joiner's.
    fn insert_folders(&mut self, vd: &VaultDoc, txn: &mut yrs::TransactionMut<'_>) {
        let mut left: Vec<(FolderId, VaultPath)> = self
            .local
            .view
            .folders
            .iter()
            .filter(|(id, _)| !self.plan.folders.contains_key(*id))
            .map(|(id, p)| (*id, p.clone()))
            .collect();
        left.sort_by(|a, b| (depth(&a.1), &a.1).cmp(&(depth(&b.1), &b.1)));
        for (id, _) in &left {
            self.folder_map.insert(*id, *id);
        }
        for (id, path) in &left {
            let rec = &self.local.snapshot.folders[id];
            let parent = self.planned_parent(path);
            vd.insert_folder(
                txn,
                *id,
                &FolderRec {
                    name: Reg::user(
                        path.file_name().to_owned(),
                        self.rev,
                        u64::from(rec.name.base > 0),
                    ),
                    parent: Reg::user(parent, self.rev, u64::from(rec.parent.base > 0)),
                    state: FolderState::Live,
                },
            );
        }
    }

    /// The registers of each folder paired through notes, as step 3 treats a note's (E32,
    /// E32a): the joiner's value is written only where only the joiner changed it.
    fn folder_registers(&self, vd: &VaultDoc, txn: &mut yrs::TransactionMut<'_>) {
        for l in &self.noted {
            let s = self.plan.folders[l];
            let (Some(lrec), Some(srec), Some(path)) = (
                self.local.snapshot.folders.get(l),
                self.snap.folders.get(&s),
                self.local.view.folders.get(l),
            ) else {
                continue;
            };
            if lrec.name.base > 0 && srec.name.base == 0 {
                let reg = Reg::user(path.file_name().to_owned(), self.rev, srec.name.rev);
                vd.set_folder_name(txn, s, &reg);
            }
            if lrec.parent.base > 0 && srec.parent.base == 0 {
                let reg = Reg::user(self.planned_parent(path), self.rev, srec.parent.rev);
                vd.set_folder_parent(txn, s, &reg);
            }
        }
    }

    /// Step 2 again (P1-02o): each visible local file in no pair, in a folder paired
    /// through notes or below one, to the visible shared file in no pair in the paired
    /// folder, by name, exact and then by a key held by one on each side.
    fn match_below(&self, pairs: &[(FileId, FileId, bool)]) -> Vec<(FileId, FileId, bool)> {
        let used_l: BTreeSet<FileId> = pairs.iter().map(|(l, _, _)| *l).collect();
        let used_s: BTreeSet<FileId> = pairs.iter().map(|(_, s, _)| *s).collect();
        let mut out = Vec::new();
        for l_dir in &self.plan.through {
            let s_dir = self.plan.folders[l_dir];
            let left: Vec<(FileId, VaultPath)> =
                children_of(&self.local.view.files, &self.local.view.folders, *l_dir)
                    .into_iter()
                    .filter(|(id, _)| !used_l.contains(id))
                    .collect();
            let right = children_of(&self.sview.files, &self.sview.folders, s_dir);
            for (l, s) in pair_by_path(&left, &right, &used_s) {
                out.push((l, s, false));
            }
        }
        out
    }

    /// Steps 2 and 3: the matched pairs, and whether each was matched by genesis.
    fn match_files(&self) -> Vec<(FileId, FileId, bool)> {
        let mut left: Vec<(FileId, VaultPath)> = self
            .local
            .view
            .files
            .iter()
            .map(|(id, p)| (*id, p.clone()))
            .collect();
        left.sort_by(|a, b| a.1.cmp(&b.1));
        let right: Vec<(FileId, VaultPath)> = self
            .sview
            .files
            .iter()
            .map(|(id, p)| (*id, p.clone()))
            .collect();
        let mut pairs: Vec<(FileId, FileId, bool)> = pair_by_path(&left, &right, &BTreeSet::new())
            .into_iter()
            .map(|(l, s)| (l, s, false))
            .collect();
        let used_l: BTreeSet<FileId> = pairs.iter().map(|(l, _, _)| *l).collect();
        let used_s: BTreeSet<FileId> = pairs.iter().map(|(_, s, _)| *s).collect();
        // Step 3: the same non-null genesis, the only one with it on each side.
        let mut by_genesis: BTreeMap<u64, (Vec<FileId>, Vec<FileId>)> = BTreeMap::new();
        for (l, _) in &left {
            if used_l.contains(l) || self.local_form(*l) != Form::Text {
                continue;
            }
            if let Some(g) = self.local.snapshot.files[l].genesis {
                by_genesis.entry(g).or_default().0.push(*l);
            }
        }
        for (s, _) in &right {
            if used_s.contains(s) || self.shared_form(*s) != Form::Text {
                continue;
            }
            if let Some(g) = self.snap.files[s].genesis {
                by_genesis.entry(g).or_default().1.push(*s);
            }
        }
        for (ls, ss) in by_genesis.values() {
            if let ([l], [s]) = (ls.as_slice(), ss.as_slice())
                && !self.created_apart(*l, *s)
            {
                pairs.push((*l, *s, true));
            }
        }
        pairs
    }

    /// Whether local `l` and shared `s` were created at two paths: both first paths known,
    /// with different keys (P1-02i, read from `first` since P1-02s). Two notes made from one
    /// template at two paths are two notes, whatever moved since.
    fn created_apart(&self, l: FileId, s: FileId) -> bool {
        match (
            first_of(&self.local.snapshot, &self.local.view, l),
            first_of(&self.snap, &self.sview, s),
        ) {
            (Some(a), Some(b)) => a.key() != b.key(),
            _ => false,
        }
    }

    /// The first path step 5 writes on the entry it adds for local `l` (P1-02s): the local
    /// note's own, for every note with a genesis, so that a later joiner reads it.
    fn first_for(&self, l: FileId) -> Option<VaultPath> {
        let rec = &self.local.snapshot.files[&l];
        if rec.kind != FileKind::Note || rec.genesis.is_none() {
            return None;
        }
        first_of(&self.local.snapshot, &self.local.view, l)
    }

    /// The `base` of the `name` and `parent` registers step 5 inserts for local note `l`
    /// with a document (0 for any other entry): 1 on a register the joiner wrote (its `name` when it renamed the note, its `parent`
    /// when it moved it), so that `base` stays true for step 3's registers and the twin
    /// merge. A note step 3 could read (a document and a non-null genesis) with no first
    /// path known here, so none to write (an entry a format-3 core made), keeps it unknown
    /// in the shared vault as P1-02i did: `base` 1 on its `parent` also when neither
    /// register changed and a folder above it, a repair or the view moved it.
    fn first_path_marks(&self, l: FileId) -> (u64, u64) {
        let rec = &self.local.snapshot.files[&l];
        if self.local_form(l) != Form::Text || rec.genesis.is_none() {
            return (0, 0);
        }
        let name = rec.name.base > 0;
        let parent = rec.parent.base > 0 || (!name && self.first_for(l).is_none());
        (u64::from(name), u64::from(parent))
    }

    /// Step 3's registers (E32, E32a): the joiner's value is written only where only the
    /// joiner changed it.
    fn registers(&self, vd: &VaultDoc, txn: &mut yrs::TransactionMut<'_>, l: FileId, s: FileId) {
        let (lrec, srec) = (&self.local.snapshot.files[&l], &self.snap.files[&s]);
        let Some(path) = self.local.view.files.get(&l) else {
            return;
        };
        if lrec.name.base > 0 && srec.name.base == 0 {
            let reg = Reg::user(path.file_name().to_owned(), self.rev, srec.name.rev);
            vd.set_file_name(txn, s, &reg);
        }
        if lrec.parent.base > 0 && srec.parent.base == 0 {
            let reg = Reg::user(self.planned_parent(path), self.rev, srec.parent.rev);
            vd.set_file_parent(txn, s, &reg);
        }
    }

    /// Step 7 for a matched pair of notes with documents.
    fn rules(&mut self, l: FileId, s: FileId) -> Result<()> {
        let Some(state) = effective(self.shared, &self.written, s)? else {
            // P4-12's first download brings every document before a join is planned.
            return Err(Error::Busy);
        };
        let (text_l, local_at_genesis) = self.local_text(l)?;
        let text_s = text_of(&client::load(self.env, "shared", [state.as_slice()])?);
        let pair = Pair {
            l,
            s,
            g_l: self.local.snapshot.files[&l].genesis,
            g_s: self.snap.files[&s].genesis,
            text_l,
            text_s,
            local_at_genesis,
            state,
        };
        if pair.g_l.is_some() && pair.g_l == pair.g_s && pair.local_at_genesis {
            return self.r0(&pair);
        }
        if pair.text_l == pair.text_s {
            self.take(&pair, Rule::R1, pair.state.clone(), Vec::new(), Vec::new());
            return Ok(());
        }
        if self.r2(&pair)? {
            return Ok(());
        }
        self.plan.rules.insert(s, (Rule::R3, Vec::new()));
        self.copies.push(CopyReq {
            from: l,
            alias: s,
            kind: FileKind::Note,
            text: Some(pair.text_l),
            bytes: None,
        });
        Ok(())
    }

    /// R0: the local document kept, with what the shared one holds that it lacks.
    fn r0(&mut self, pair: &Pair) -> Result<()> {
        let ldoc = client::load(
            self.env,
            "local",
            [self.local.notes[&pair.l].state.as_slice()],
        )?;
        // Each read transaction ends before `text_of` opens its own.
        let sv = ldoc.transact().state_vector();
        let diff = yrs::diff_updates_v1(&pair.state, &sv.encode_v1()).map_err(corrupt)?;
        client::apply(&ldoc, &diff, "sync")?;
        let after = ldoc.transact().state_vector();
        let changed = after != sv || text_of(&ldoc) != pair.text_l;
        self.plan.notes.insert(
            pair.s,
            NotePlan::KeepLocal {
                local: pair.l,
                apply: changed.then_some(diff),
            },
        );
        self.plan.local.insert(pair.l, LocalPlan::Matched(pair.s));
        self.plan.rules.insert(pair.s, (Rule::R0, Vec::new()));
        Ok(())
    }

    /// R1 and R2: the shared document taken, stored as `base` and `tail`.
    fn take(
        &mut self,
        pair: &Pair,
        rule: Rule,
        base: Vec<u8>,
        tail: Vec<Vec<u8>>,
        applied: Vec<Applied>,
    ) {
        self.plan.rules.insert(pair.s, (rule, applied.clone()));
        self.plan.notes.insert(
            pair.s,
            NotePlan::Take {
                local: pair.l,
                rule,
                base,
                tail,
                applied,
            },
        );
        self.plan.local.insert(pair.l, LocalPlan::Matched(pair.s));
    }

    /// R2's base, text and state: the bases the note names are one text, unless each
    /// side's text is the other side's first text; then no base is known.
    fn r2_base(&self, pair: &Pair) -> Option<(String, Vec<u8>)> {
        let (g_l, g_s) = (pair.g_l, pair.g_s);
        let mut bases: Vec<(String, Vec<u8>)> = Vec::new();
        if g_l == g_s {
            let first = match &self.local.notes[&pair.l].first {
                Some(first) => Some(first.clone()),
                None if pair.local_at_genesis => Some(pair.text_l.clone()),
                // A null genesis stands for the empty text.
                None if g_l.is_none() => Some(String::new()),
                None => None,
            };
            if let Some(first) = first.filter(|f| genesis_id(f) == g_l) {
                let state = genesis_update(&first);
                bases.push((first, state));
            }
        }
        if genesis_id(&pair.text_s) == g_l {
            bases.push((pair.text_s.clone(), pair.state.clone()));
        }
        if genesis_id(&pair.text_l) == g_s {
            bases.push((pair.text_l.clone(), genesis_update(&pair.text_l)));
        }
        let distinct: BTreeSet<&str> = bases.iter().map(|(t, _)| t.as_str()).collect();
        if distinct.len() == 1 {
            bases.into_iter().next()
        } else {
            None
        }
    }

    /// R2: a known base and a merge by hunks that does not conflict. Returns whether it
    /// applied.
    fn r2(&mut self, pair: &Pair) -> Result<bool> {
        let Some((base_text, base)) = self.r2_base(pair) else {
            return Ok(false);
        };
        let Ok(hunks) = merge_text(&base_text, &pair.text_s, &pair.text_l) else {
            return Ok(false);
        };
        let mut tail = Vec::new();
        if base != pair.state {
            tail.push(pair.state.clone());
        }
        let mut applied = Vec::new();
        if !hunks.is_empty() {
            let scratch = client::load(self.env, "scratch", [pair.state.as_slice()])?;
            let text = scratch.get_or_insert_text(TEXT_ROOT);
            let update = {
                let mut txn = scratch.transact_mut_with("sync");
                applied = apply_hunks(&text, &mut txn, &pair.text_s, &hunks);
                txn.encode_update_v1()
            };
            if update != EMPTY_UPDATE {
                tail.push(update);
            }
        }
        self.take(pair, Rule::R2, base, tail, applied);
        Ok(true)
    }

    /// A matched pair where one side has no document: compared by hash when both are
    /// bytes, otherwise the local file becomes a copy of its own form (the advisor's
    /// point 2).
    fn bytes(&mut self, l: FileId, s: FileId) -> Result<()> {
        let lrec = &self.local.snapshot.files[&l];
        let record = self.local.records.get(&l).copied();
        let local_hash = record
            .map(|r| r.hash)
            .or_else(|| lrec.blob.as_ref().map(|b| b.hash));
        let shared_hash = self.snap.files[&s].blob.as_ref().map(|b| b.hash);
        let form = (self.local_form(l), self.shared_form(s));
        let same =
            form == (Form::Bytes, Form::Bytes) && local_hash.is_some() && local_hash == shared_hash;
        if same || (form.0 == Form::Bytes && record.is_none()) {
            // Equal bytes, or no bytes here to keep: the shared entry stands for it.
            self.plan.local.insert(l, LocalPlan::Matched(s));
            return Ok(());
        }
        let text = match form.0 {
            Form::Text => Some(self.local_text(l)?.0),
            Form::Bytes => None,
        };
        self.copies.push(CopyReq {
            from: l,
            alias: s,
            kind: lrec.kind,
            text,
            bytes: record,
        });
        Ok(())
    }

    /// Step 6: notes deleted while provisional.
    fn tombstones(&mut self, vd: &VaultDoc, txn: &mut yrs::TransactionMut<'_>) -> Result<()> {
        let local_written = view::groups(&self.local.snapshot);
        let right: Vec<(FileId, VaultPath)> = self
            .sview
            .files
            .iter()
            .filter(|(id, _)| !self.taken.contains(*id) && self.shared_form(**id) == Form::Text)
            .map(|(id, p)| (*id, p.clone()))
            .collect();
        let ids: Vec<FileId> = self.local.snapshot.files.keys().copied().collect();
        for l in ids {
            let rec = &self.local.snapshot.files[&l];
            if self.local.view.files.contains_key(&l)
                || self.local.view.merged_into.contains_key(&l)
                || local_written.contains_key(&l)
            {
                continue;
            }
            if !rec.has_deletes() || self.local.view.revived.contains(&l) {
                // Live, or brought back by its view, and not visible (its folder is gone):
                // its file, if any, is found again by the scan.
                self.plan.local.insert(l, LocalPlan::Dropped(None));
                continue;
            }
            let mut found = None;
            // In a folder paired through notes or below one (P1-02o, the advisor's N6), the
            // tombstone is looked for in the paired folder, by its name.
            let through = match rec.parent.value {
                Parent::Folder(f) => {
                    let node = self.local.view.folder_into.get(&f).copied().unwrap_or(f);
                    self.plan
                        .through
                        .contains(&node)
                        .then(|| self.plan.folders[&node])
                }
                Parent::Root => None,
            };
            let at = match through {
                Some(dir) => VaultPath::new(rec.name.value.as_str()).ok().map(|name| {
                    let candidates = children_of(&self.sview.files, &self.sview.folders, dir);
                    (name, candidates)
                }),
                None => view::path_in(&self.local.snapshot, rec.parent.value, &rec.name.value)
                    .map(|path| (path, right.clone())),
            };
            if self.local_form(l) == Form::Text
                && let Some((path, right)) = at
            {
                let candidates: Vec<(FileId, VaultPath)> = right
                    .into_iter()
                    .filter(|(s, _)| {
                        !self.taken.contains(s)
                            && self.shared_form(*s) == Form::Text
                            && self.snap.files[s].genesis == rec.genesis
                    })
                    .collect();
                if let Some((_, s)) =
                    pair_by_path(&[(l, path)], &candidates, &BTreeSet::new()).first()
                {
                    found = Some(*s);
                }
            }
            if let Some(s) = found {
                self.taken.insert(s);
                let state = effective(self.shared, &self.written, s)?.ok_or(Error::Busy)?;
                let doc = client::load(self.env, "shared", [state.as_slice()])?;
                if at_genesis(&doc) {
                    let gone = doc.transact().state_vector().encode_v1();
                    vd.delete_file(txn, s, &Delete::new(false, gone));
                    self.plan.trashed.push(s);
                }
            }
            self.plan.local.insert(l, LocalPlan::Dropped(found));
        }
        Ok(())
    }

    /// Names and inserts the copies, next to the shared entry each stands beside, once
    /// every other entry is in the plan.
    fn name_copies(&mut self, vd: &VaultDoc, txn: &mut yrs::TransactionMut<'_>) -> Result<()> {
        let planned = vd.snapshot(txn);
        let (pview, _) = view::compute(&planned, &self.facts);
        let suffix = conflict_suffix(self.env.now());
        let mut reqs: Vec<(VaultPath, CopyReq)> = core::mem::take(&mut self.copies)
            .into_iter()
            .map(|req| {
                let at = pview
                    .files
                    .get(&req.alias)
                    .or_else(|| self.local.view.files.get(&req.from))
                    .cloned()
                    .expect("a matched file is visible");
                (at, req)
            })
            .collect();
        reqs.sort_by(|a, b| a.0.cmp(&b.0));
        let mut named: BTreeMap<Option<VaultPath>, BTreeSet<String>> = BTreeMap::new();
        for (at, req) in reqs {
            let dir = at.parent();
            let taken = named.entry(dir.clone()).or_insert_with(|| {
                pview
                    .files
                    .values()
                    .chain(pview.folders.values())
                    .filter(|p| p.parent() == dir)
                    .map(|p| name_key(p.file_name()))
                    .collect()
            });
            let mut name = conflict_name(at.file_name(), &suffix);
            if taken.contains(&name_key(&name)) {
                name = free_name(&name, false, taken);
            }
            taken.insert(name_key(&name));
            let path = match &dir {
                Some(d) => d.join(&name)?,
                None => VaultPath::new(name.clone())?,
            };
            let parent = planned
                .files
                .get(&req.alias)
                .map_or(Parent::Root, |r| r.parent.value);
            let id = FileId::generate(self.env);
            vd.insert_file(
                txn,
                id,
                &FileRec {
                    kind: req.kind,
                    name: Reg::user(name, self.rev, 0),
                    parent: Reg::user(parent, self.rev, 0),
                    deletes: BTreeMap::new(),
                    genesis: req.text.as_deref().and_then(genesis_id),
                    blob: req.bytes.map(|r| Blob {
                        hash: r.hash,
                        size: r.size,
                        seen: Vec::new(),
                    }),
                    marks: BTreeMap::new(),
                    first: (req.kind == FileKind::Note)
                        .then(|| req.text.as_deref().and_then(genesis_id))
                        .flatten()
                        .map(|_| path.clone()),
                },
            );
            if self
                .plan
                .rules
                .get(&req.alias)
                .is_some_and(|(r, _)| *r == Rule::R3)
            {
                self.plan.notes.insert(
                    req.alias,
                    NotePlan::TakeWithCopy {
                        local: req.from,
                        copy: id,
                    },
                );
            }
            self.plan.local.insert(
                req.from,
                LocalPlan::Copied {
                    alias: req.alias,
                    copy: id,
                },
            );
            self.plan.copies.push(ConflictCopy {
                id,
                from: req.from,
                alias: req.alias,
                path,
                text: req.text,
            });
        }
        self.plan.copies.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(())
    }
}

/// Plans the join of `local` to `shared` (the note's matching steps 2 to 7).
pub(crate) fn plan_join(
    local: &Provisional,
    shared: &Shared,
    case: CaseMode,
    env: &dyn Env,
) -> Result<JoinPlan> {
    // A scratch copy of the shared vault document, with a client it does not hold: every
    // register the plan writes is written in one transaction on it.
    let doc = client::load(env, "vault", [shared.vault.as_slice()])?;
    let vd = VaultDoc::new(&doc);
    let snap = vd.snapshot(&doc.transact());
    let written = view::groups(&snap);
    let facts = LocalFacts {
        case,
        past_gone: past_gone(&snap, &written, shared)?,
    };
    let (sview, _) = view::compute(&snap, &facts);
    let rev = snap.max_rev() + 1;
    let mut p = Planner {
        local,
        shared,
        env,
        snap,
        sview,
        written,
        rev,
        facts,
        folder_map: BTreeMap::new(),
        plan: JoinPlan {
            vault: Vec::new(),
            notes: BTreeMap::new(),
            local: BTreeMap::new(),
            folders: BTreeMap::new(),
            copies: Vec::new(),
            trashed: Vec::new(),
            rules: BTreeMap::new(),
            through: BTreeSet::new(),
        },
        copies: Vec::new(),
        taken: BTreeSet::new(),
        noted: BTreeSet::new(),
    };
    let mut txn = doc.transact_mut_with("sync");
    vd.ensure_format(&mut txn);
    // Step 4 by path, steps 2 and 3, then step 4 through the notes step 3 matched and
    // below those pairs, and step 2 again in them (P1-02o). Steps 2 and 3 read no folder.
    p.folders_by_path();
    let mut pairs = p.match_files();
    p.folders_by_notes(&pairs);
    p.folders_below();
    p.insert_folders(&vd, &mut txn);
    p.folder_registers(&vd, &mut txn);
    let below = p.match_below(&pairs);
    pairs.extend(below);
    for (l, s, by_genesis) in &pairs {
        p.taken.insert(*s);
        if *by_genesis {
            p.registers(&vd, &mut txn, *l, *s);
        }
    }
    p.tombstones(&vd, &mut txn)?;
    for (l, s, _) in &pairs {
        if (p.local_form(*l), p.shared_form(*s)) == (Form::Text, Form::Text) {
            p.rules(*l, *s)?;
        } else {
            p.bytes(*l, *s)?;
        }
    }
    // Step 5: local files still unmatched are new shared entries with their own ids; a
    // note renamed or moved here keeps its first path unknown (P1-02i).
    let mut kept: Vec<(FileId, VaultPath)> = p
        .local
        .view
        .files
        .iter()
        .filter(|(l, _)| !p.plan.local.contains_key(*l) && !pairs.iter().any(|(x, _, _)| x == *l))
        .map(|(l, path)| (*l, path.clone()))
        .collect();
    kept.sort_by(|a, b| a.1.cmp(&b.1));
    for (l, path) in kept {
        let lrec = &local.snapshot.files[&l];
        let (name_base, parent_base) = p.first_path_marks(l);
        let rec = FileRec {
            kind: lrec.kind,
            name: Reg::user(path.file_name().to_owned(), rev, name_base),
            parent: Reg::user(p.planned_parent(&path), rev, parent_base),
            deletes: BTreeMap::new(),
            genesis: lrec.genesis,
            blob: lrec.blob.clone(),
            marks: BTreeMap::new(),
            first: p.first_for(l),
        };
        vd.insert_file(&mut txn, l, &rec);
        p.plan.local.insert(l, LocalPlan::Kept);
    }
    p.name_copies(&vd, &mut txn)?;
    // Local members: where their keeper went (none in practice: one device never makes
    // two entries at one path).
    let mut members: BTreeMap<FileId, FileId> = view::groups(&local.snapshot);
    members.extend(local.view.merged_into.iter().map(|(m, k)| (*m, *k)));
    for (member, keeper) in members {
        let to = match p.plan.local.get(&keeper) {
            Some(LocalPlan::Matched(s) | LocalPlan::Copied { alias: s, .. }) => Some(*s),
            Some(LocalPlan::Kept) => Some(keeper),
            Some(LocalPlan::Dropped(to)) => *to,
            None => None,
        };
        p.plan.local.insert(member, LocalPlan::Dropped(to));
    }
    p.plan.vault = txn.encode_update_v1();
    drop(txn);
    Ok(p.plan)
}

#[cfg(test)]
impl Provisional {
    /// A provisional vault from its vault document and notes, its view computed with no
    /// note edited past its delete (the pure tests).
    pub(crate) fn of(
        vault: &[u8],
        notes: BTreeMap<FileId, LocalNote>,
        records: BTreeMap<FileId, Record>,
        env: &dyn Env,
    ) -> Result<Self> {
        let doc = client::load(env, "vault", [vault])?;
        let snapshot = VaultDoc::new(&doc).snapshot(&doc.transact());
        let (view, _) = view::compute(
            &snapshot,
            &LocalFacts {
                case: CaseMode::Exact,
                past_gone: BTreeSet::new(),
            },
        );
        Ok(Self {
            snapshot,
            view,
            notes,
            records,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::ManualEnv;
    use crate::model::Hash;
    use crate::model::client::{fresh_client, full_state, new_doc};
    use crate::model::text::{apply, diff};
    use crate::model::vaultdoc::{FileState, Mark};
    use yrs::StateVector;

    fn fid(n: u8) -> FileId {
        FileId::parse(&format!("00000000-0000-4000-8000-0000000000{n:02x}")).unwrap()
    }

    fn note(name: &str, rev: u64, base: u64, first: &str) -> FileRec {
        FileRec {
            kind: FileKind::Note,
            name: Reg::user(name.into(), rev, base),
            parent: Reg::user(Parent::Root, rev, 0),
            deletes: BTreeMap::new(),
            genesis: genesis_id(first),
            blob: None,
            marks: BTreeMap::new(),
            first: None,
        }
    }

    /// A vault document holding `files`.
    fn vault(env: &ManualEnv, files: &[(FileId, FileRec)]) -> Vec<u8> {
        vault_with(env, &[], files)
    }

    /// A vault document holding `folders` and `files`.
    fn vault_with(
        env: &ManualEnv,
        folders: &[(FolderId, FolderRec)],
        files: &[(FileId, FileRec)],
    ) -> Vec<u8> {
        let doc = new_doc("vault", fresh_client(env, &StateVector::default()));
        let vd = VaultDoc::new(&doc);
        {
            let mut txn = doc.transact_mut();
            vd.ensure_format(&mut txn);
            for (id, rec) in folders {
                vd.insert_folder(&mut txn, *id, rec);
            }
            for (id, rec) in files {
                vd.insert_file(&mut txn, *id, rec);
            }
        }
        full_state(&doc)
    }

    fn dir_id(n: u8) -> FolderId {
        FolderId::parse(&format!("00000000-0000-4000-8000-0000000001{n:02x}")).unwrap()
    }

    /// A folder at the root, its `name` written at `rev` over `base` and its `parent` at
    /// `parent_rev` over `parent_base`.
    fn dir(name: &str, rev: u64, base: u64, parent_rev: u64, parent_base: u64) -> FolderRec {
        FolderRec {
            name: Reg::user(name.into(), rev, base),
            parent: Reg::user(Parent::Root, parent_rev, parent_base),
            state: FolderState::Live,
        }
    }

    /// A note made at `rev` in folder `f`.
    fn note_in(f: FolderId, name: &str, rev: u64, first: &str) -> FileRec {
        let mut rec = note(name, rev, 0, first);
        rec.parent = Reg::user(Parent::Folder(f), rev, 0);
        rec
    }

    /// A note document born `first` and edited to `text` by one client.
    fn doc(env: &ManualEnv, first: &str, text: &str) -> Vec<u8> {
        let d = client::load(env, "note", [genesis_update(first).as_slice()]).unwrap();
        if text != first {
            let t = d.get_or_insert_text(TEXT_ROOT);
            let mut txn = d.transact_mut();
            apply(&t, &mut txn, &diff(first, text));
        }
        full_state(&d)
    }

    /// A provisional vault: `notes` are `(id, first, text)`.
    fn local(
        env: &ManualEnv,
        files: &[(FileId, FileRec)],
        notes: &[(FileId, &str, &str)],
    ) -> Provisional {
        let notes = notes
            .iter()
            .map(|(id, first, text)| {
                let state = doc(env, first, text);
                let first = (first != text).then(|| (*first).to_owned());
                (*id, LocalNote { state, first })
            })
            .collect();
        Provisional::of(&vault(env, files), notes, BTreeMap::new(), env).unwrap()
    }

    fn shared(
        env: &ManualEnv,
        files: &[(FileId, FileRec)],
        notes: &[(FileId, &str, &str)],
    ) -> Shared {
        Shared {
            vault: vault(env, files),
            notes: notes
                .iter()
                .map(|(id, first, text)| (*id, doc(env, first, text)))
                .collect(),
        }
    }

    /// The shared vault with the plan applied.
    fn planned(shared: &Shared, plan: &JoinPlan, env: &ManualEnv) -> Snapshot {
        let doc = client::load(
            env,
            "vault",
            [shared.vault.as_slice(), plan.vault.as_slice()],
        )
        .unwrap();
        VaultDoc::new(&doc).snapshot(&doc.transact())
    }

    /// R0's result: the local document with what the plan applies to it.
    fn kept_text(local: &Provisional, plan: &JoinPlan, s: FileId, env: &ManualEnv) -> String {
        let Some(NotePlan::KeepLocal { local: l, apply }) = plan.notes.get(&s) else {
            panic!("not R0: {:?}", plan.notes.get(&s));
        };
        let mut updates = vec![local.notes[l].state.as_slice()];
        if let Some(update) = apply {
            updates.push(update);
        }
        text_of(&client::load(env, "check", updates).unwrap())
    }

    /// The advisor's Q6: when more than one base applies they are the same text (here the
    /// first text and the unchanged shared text). The only exception is the crossing case:
    /// each side's text is the other's first text; then no base is known, and R3 keeps
    /// both.
    #[test]
    fn r2_bases_are_one_text_or_none_is_known() {
        let env = ManualEnv::new(1);
        let (l, s) = (fid(1), fid(2));
        let loc = local(
            &env,
            &[(l, note("x.md", 1, 0, "x\n"))],
            &[(l, "x\n", "x\ny\n")],
        );
        let sh = shared(
            &env,
            &[(s, note("x.md", 1, 0, "x\n"))],
            &[(s, "x\n", "x\n")],
        );
        let plan = plan_join(&loc, &sh, CaseMode::Exact, &env).unwrap();
        assert_eq!(
            plan.rules[&s],
            (Rule::R2, vec![Applied::Insert(2, "y\n".into())])
        );

        let loc = local(
            &env,
            &[(l, note("x.md", 1, 0, "a\n"))],
            &[(l, "a\n", "b\n")],
        );
        let sh = shared(
            &env,
            &[(s, note("x.md", 1, 0, "b\n"))],
            &[(s, "b\n", "a\n")],
        );
        let plan = plan_join(&loc, &sh, CaseMode::Exact, &env).unwrap();
        assert_eq!(plan.rules[&s].0, Rule::R3);
        assert_eq!(plan.copies.len(), 1);
        assert_eq!(plan.copies[0].text.as_deref(), Some("b\n"));
    }

    /// The advisor's blocking point 1: the shared document R0 brings in is the keeper's
    /// with its written group's members only. A merge the view decided and nobody wrote
    /// moves no text.
    #[test]
    fn the_effective_document_takes_written_groups_only() {
        let env = ManualEnv::new(2);
        let (l, k, m) = (fid(1), fid(2), fid(3));
        let loc = local(
            &env,
            &[(l, note("t.md", 1, 0, "#\n"))],
            &[(l, "#\n", "#\n")],
        );
        for written in [false, true] {
            let mut member = note("t.md", 2, 0, "#\n");
            if written {
                member.marks.insert(k, Mark::new(2, 1));
            }
            let sh = shared(
                &env,
                &[(k, note("t.md", 1, 0, "#\n")), (m, member)],
                &[(k, "#\n", "#\n- k\n"), (m, "#\n", "#\n- m\n")],
            );
            let plan = plan_join(&loc, &sh, CaseMode::Exact, &env).unwrap();
            assert_eq!(plan.local[&l], LocalPlan::Matched(k));
            let text = kept_text(&loc, &plan, k, &env);
            assert!(text.contains("- k\n"));
            assert_eq!(text.contains("- m\n"), written, "{text:?}");
        }
    }

    /// The plan is a function of its inputs and the seed: copy ids and the date come from
    /// the environment.
    #[test]
    fn the_same_seed_gives_the_same_plan() {
        let env = ManualEnv::new(3);
        let (l, s) = (fid(1), fid(2));
        let loc = local(
            &env,
            &[(l, note("Plan.md", 1, 0, "b\n"))],
            &[(l, "b\n", "b\n")],
        );
        let sh = shared(
            &env,
            &[(s, note("Plan.md", 1, 0, "a\n"))],
            &[(s, "a\n", "a\nA\n")],
        );
        let run = || plan_join(&loc, &sh, CaseMode::Exact, &ManualEnv::new(9)).unwrap();
        let (one, two) = (run(), run());
        assert_eq!(one.rules[&s].0, Rule::R3);
        // The vault update's bytes list a new entry's keys in no fixed order: its
        // content is compared.
        assert_eq!(planned(&sh, &one, &env), planned(&sh, &two, &env));
        let without = |plan: JoinPlan| JoinPlan {
            vault: Vec::new(),
            ..plan
        };
        assert_eq!(without(one), without(two));
    }

    /// Step 6 (E33): a note the joiner deleted trashes the shared one only while it is at
    /// its genesis; either way the local id becomes an alias.
    #[test]
    fn step_6_trashes_a_shared_note_only_at_its_genesis() {
        let env = ManualEnv::new(4);
        let (l, s) = (fid(1), fid(2));
        let mut gone = note("Old.md", 1, 0, "old\n");
        gone.set_state(FileState::Trashed(StateVector::default().encode_v1()));
        let loc = local(&env, &[(l, gone)], &[(l, "old\n", "old\n")]);
        for edited in [false, true] {
            let text = if edited { "old\nA\n" } else { "old\n" };
            let sh = shared(
                &env,
                &[(s, note("Old.md", 1, 0, "old\n"))],
                &[(s, "old\n", text)],
            );
            let plan = plan_join(&loc, &sh, CaseMode::Exact, &env).unwrap();
            assert_eq!(plan.local[&l], LocalPlan::Dropped(Some(s)));
            let state = planned(&sh, &plan, &env).files[&s].state();
            if edited {
                assert_eq!(plan.trashed, vec![]);
                assert_eq!(state, FileState::Live);
            } else {
                assert_eq!(plan.trashed, [s]);
                assert!(matches!(state, FileState::Trashed(_)));
            }
        }
    }

    /// A copy's name skips the names its folder holds.
    #[test]
    fn a_copy_name_skips_the_names_taken() {
        let env = ManualEnv::new(5);
        let (l, s, t) = (fid(1), fid(2), fid(3));
        let loc = local(
            &env,
            &[(l, note("Plan.md", 1, 0, "b\n"))],
            &[(l, "b\n", "b\n")],
        );
        let sh = shared(
            &env,
            &[
                (s, note("Plan.md", 1, 0, "a\n")),
                (t, note("Plan (conflict 1970-01-01).md", 2, 0, "t\n")),
            ],
            &[(s, "a\n", "a\nA\n"), (t, "t\n", "t\n")],
        );
        let plan = plan_join(&loc, &sh, CaseMode::Exact, &env).unwrap();
        assert_eq!(plan.copies.len(), 1);
        assert_eq!(
            plan.copies[0].path.as_str(),
            "Plan (conflict 1970-01-01) 1.md"
        );
        let copy = plan.copies[0].id;
        assert_eq!(plan.notes[&s], NotePlan::TakeWithCopy { local: l, copy });
        assert_eq!(plan.local[&l], LocalPlan::Copied { alias: s, copy });
        let snap = planned(&sh, &plan, &env);
        assert_eq!(snap.files[&copy].genesis, genesis_id("b\n"));
        assert_eq!(
            snap.files[&copy].name.value,
            "Plan (conflict 1970-01-01) 1.md"
        );
    }

    /// Step 3's registers (E32, E32a): the joiner's name is written only where only the
    /// joiner renamed the note.
    #[test]
    fn a_name_only_the_joiner_changed_is_written() {
        let env = ManualEnv::new(6);
        let (l, s) = (fid(1), fid(2));
        for (local_name, local_base, shared_name, shared_base, want) in [
            ("Ideas 2025.md", 1, "Ideas.md", 0, "Ideas 2025.md"),
            ("Ideas.md", 0, "Ideas 2025.md", 1, "Ideas 2025.md"),
            ("Ideas B.md", 1, "Ideas 2025.md", 1, "Ideas 2025.md"),
        ] {
            let loc = local(
                &env,
                &[(l, note(local_name, 2, local_base, "i\n"))],
                &[(l, "i\n", "i\n")],
            );
            let sh = shared(
                &env,
                &[(s, note(shared_name, 2, shared_base, "i\n"))],
                &[(s, "i\n", "i\n")],
            );
            let plan = plan_join(&loc, &sh, CaseMode::Exact, &env).unwrap();
            assert_eq!(plan.rules[&s].0, Rule::R0);
            let name = planned(&sh, &plan, &env).files[&s].name.clone();
            assert_eq!(name.value, want);
            if local_base > 0 && shared_base == 0 {
                assert_eq!(
                    (name.rev, name.base),
                    (3, 2),
                    "a rename of the shared entry"
                );
            } else {
                assert_eq!(name.rev, 2, "nothing written");
            }
        }
    }

    /// One side of a step 3 case: its folders and its notes.
    type Side = (Vec<(FolderId, FolderRec)>, Vec<(FileId, FileRec)>);

    /// The first text a test note's genesis names: `t\n` or `u\n`.
    fn first_of(rec: &FileRec) -> &'static str {
        if rec.genesis == genesis_id("t\n") {
            "t\n"
        } else {
            "u\n"
        }
    }

    /// Plans the join of `local` to `shared`, both views computed in `case`, every note
    /// at its genesis.
    fn plan_sides(env: &ManualEnv, local: &Side, shared: &Side, case: CaseMode) -> JoinPlan {
        let notes = local
            .1
            .iter()
            .map(|(id, rec)| {
                let first = first_of(rec);
                let state = doc(env, first, first);
                (*id, LocalNote { state, first: None })
            })
            .collect();
        let vault = vault_with(env, &local.0, &local.1);
        let d = client::load(env, "vault", [vault.as_slice()]).unwrap();
        let snapshot = VaultDoc::new(&d).snapshot(&d.transact());
        let facts = LocalFacts {
            case,
            past_gone: BTreeSet::new(),
        };
        let (view, _) = view::compute(&snapshot, &facts);
        let provisional = Provisional {
            snapshot,
            view,
            notes,
            records: BTreeMap::new(),
        };
        let sh = Shared {
            vault: vault_with(env, &shared.0, &shared.1),
            notes: shared
                .1
                .iter()
                .map(|(id, rec)| (*id, doc(env, first_of(rec), first_of(rec))))
                .collect(),
        };
        plan_join(&provisional, &sh, case, env).unwrap()
    }

    /// P1-02i, step 3: a pair with one genesis is kept apart only when both first paths are
    /// known and differ by key. Each case is one local note `fid(1)` and one shared note
    /// `fid(2)` with the text `t\n`, and the other entries it needs.
    #[test]
    #[allow(clippy::too_many_lines, reason = "one entry per case")]
    fn step_3_keeps_apart_notes_created_at_two_paths() {
        let env = ManualEnv::new(8);
        let (here, there, other) = (fid(1), fid(2), fid(3));
        let (dir_a, dir_b) = (dir_id(1), dir_id(2));
        let local =
            |name: &str, base: u64| -> Side { (vec![], vec![(here, note(name, 2, base, "t\n"))]) };
        let shared = |name: &str, rev: u64, base: u64| -> Side {
            (vec![], vec![(there, note(name, rev, base, "t\n"))])
        };
        let moved_there = {
            let mut rec = note_in(dir_a, "b.md", 2, "t\n");
            rec.parent = Reg::user(Parent::Folder(dir_a), 3, 2);
            rec
        };
        let under_moved_folder: Side = (
            vec![(dir_a, dir("p", 1, 0, 1, 0)), (dir_b, dir("q", 5, 0, 5, 1))],
            vec![(here, note_in(dir_b, "a.md", 2, "t\n"))],
        );
        let clash: Side = (
            vec![],
            vec![
                (other, note("a.md", 1, 0, "u\n")),
                (there, note("A.md", 2, 0, "t\n")),
            ],
        );
        let merged_folders: Side = (
            vec![(dir_a, dir("x", 1, 0, 1, 0)), (dir_b, dir("X", 2, 0, 2, 0))],
            vec![(there, note_in(dir_b, "n.md", 3, "t\n"))],
        );
        let in_renamed = |folder_rev: u64, note_rev: u64| -> Side {
            (
                vec![(dir_a, dir("w", folder_rev, 1, 1, 0))],
                vec![(there, note_in(dir_a, "b.md", note_rev, "t\n"))],
            )
        };
        let ambiguous_key: Side = (
            vec![],
            vec![
                (here, note("Ideas.md", 2, 0, "t\n")),
                (other, note("IDEAS.md", 2, 0, "u\n")),
            ],
        );
        let (exact, key) = (CaseMode::Exact, CaseMode::Key);
        let cases: Vec<(&str, Side, Side, CaseMode, bool)> = vec![
            (
                "both at their first paths",
                local("a.md", 0),
                shared("b.md", 2, 0),
                exact,
                false,
            ),
            (
                "renamed here",
                local("a.md", 1),
                shared("b.md", 2, 0),
                exact,
                true,
            ),
            (
                "renamed there",
                local("a.md", 0),
                shared("b.md", 3, 2),
                exact,
                true,
            ),
            (
                "moved there",
                local("a.md", 0),
                (
                    vec![(dir_a, dir("x", 1, 0, 1, 0))],
                    vec![(there, moved_there)],
                ),
                exact,
                true,
            ),
            (
                "a folder renamed there after the note",
                local("a.md", 0),
                in_renamed(5, 2),
                exact,
                true,
            ),
            (
                "a folder moved here after the note",
                under_moved_folder,
                shared("b.md", 2, 0),
                exact,
                true,
            ),
            (
                "a folder renamed there before the note",
                local("a.md", 0),
                in_renamed(2, 3),
                exact,
                false,
            ),
            (
                "a clash the view renames, storage ignoring case",
                local("y.md", 0),
                clash.clone(),
                key,
                true,
            ),
            (
                "the same names, storage keeping case",
                local("y.md", 0),
                clash,
                exact,
                false,
            ),
            (
                "under a folder merged into one in another case",
                local("m.md", 0),
                merged_folders.clone(),
                key,
                true,
            ),
            (
                "the same folders, storage keeping case",
                local("m.md", 0),
                merged_folders,
                exact,
                false,
            ),
            (
                "first paths equal by key, step 2 ambiguous",
                ambiguous_key,
                shared("ideas.md", 2, 0),
                exact,
                true,
            ),
        ];
        for (what, here_side, there_side, case, matched) in cases {
            let plan = plan_sides(&env, &here_side, &there_side, case);
            if matched {
                assert_eq!(
                    plan.local.get(&here),
                    Some(&LocalPlan::Matched(there)),
                    "{what}"
                );
                assert_eq!(plan.rules[&there].0, Rule::R0, "{what}");
            } else {
                assert_eq!(plan.local.get(&here), Some(&LocalPlan::Kept), "{what}");
                assert!(!plan.rules.contains_key(&there), "{what}");
            }
        }
    }

    /// P1-02i, step 5: a note whose first path the joiner does not know is added with
    /// `base` 1 on the register it changed: `name` when renamed (also under a folder
    /// renamed after it was made), `parent` when moved or, not renamed, under such a
    /// folder, both when renamed and moved. A note at its first path, one under a folder
    /// renamed before it was made, and an empty note, at 0.
    #[test]
    fn step_5_keeps_a_first_path_unknown() {
        let env = ManualEnv::new(9);
        let (dir_a, dir_b, dir_c) = (dir_id(1), dir_id(2), dir_id(3));
        let moved = |name: &str, name_base: u64, first: &str| {
            let mut rec = note_in(dir_c, name, 3, first);
            rec.name.base = name_base;
            rec.parent.base = 2;
            rec
        };
        let renamed_under = {
            let mut rec = note_in(dir_a, "both.md", 3, "b\n");
            rec.name.base = 2;
            rec
        };
        let files = [
            (fid(1), note("renamed.md", 3, 2, "r\n")),
            (fid(2), note("kept.md", 2, 0, "k\n")),
            (fid(3), note_in(dir_a, "under.md", 2, "o\n")),
            (fid(4), note_in(dir_b, "later.md", 6, "l\n")),
            (fid(5), note("empty.md", 3, 2, "")),
            (fid(6), moved("moved.md", 0, "m\n")),
            (fid(7), moved("renamed and moved.md", 2, "n\n")),
            (fid(8), renamed_under),
        ];
        let folders = [
            (dir_a, dir("w", 5, 1, 1, 0)),
            (dir_b, dir("v", 5, 1, 1, 0)),
            (dir_c, dir("u", 1, 0, 1, 0)),
        ];
        let notes = files
            .iter()
            .map(|(id, rec)| {
                let first = ["r\n", "k\n", "o\n", "l\n", "", "m\n", "n\n", "b\n"]
                    .into_iter()
                    .find(|t| genesis_id(t) == rec.genesis)
                    .unwrap();
                let state = doc(&env, first, first);
                (*id, LocalNote { state, first: None })
            })
            .collect();
        let vault = vault_with(&env, &folders, &files);
        let loc = Provisional::of(&vault, notes, BTreeMap::new(), &env).unwrap();
        let sh = shared(&env, &[], &[]);
        let plan = plan_join(&loc, &sh, CaseMode::Exact, &env).unwrap();
        let snap = planned(&sh, &plan, &env);
        for (id, bases) in [
            (1, (1, 0)),
            (2, (0, 0)),
            (3, (0, 1)),
            (4, (0, 0)),
            (5, (0, 0)),
            (6, (0, 1)),
            (7, (1, 1)),
            (8, (1, 0)),
        ] {
            assert_eq!(plan.local[&fid(id)], LocalPlan::Kept);
            let rec = &snap.files[&fid(id)];
            assert_eq!(
                (rec.name.base, rec.parent.base),
                bases,
                "{}",
                rec.name.value
            );
        }
    }

    /// `rec` with its first path.
    fn at(mut rec: FileRec, first: &str) -> FileRec {
        rec.first = Some(VaultPath::new(first).unwrap());
        rec
    }

    /// P1-02s, step 3 reads `first`: two notes from one template created at two paths are
    /// kept apart whatever moved on either side; a note and its renamed copy, created at one
    /// path, are matched (E32, E32a, E32c). So are two notes from one template created at
    /// one path and renamed apart (the advisor's N1, what remains of Known limit 22). An entry with no
    /// `first` (a format-3 core's) is read by its registers. Local `fid(1)`, shared `fid(2)`.
    #[test]
    #[allow(clippy::too_many_lines, reason = "one entry per case")]
    fn step_3_reads_first_paths() {
        let env = ManualEnv::new(10);
        let (here, there, other) = (fid(1), fid(2), fid(3));
        let (dir_a, dir_b) = (dir_id(1), dir_id(2));
        let one = |rec: FileRec| -> Side { (vec![], vec![(here, rec)]) };
        let two = |rec: FileRec| -> Side { (vec![], vec![(there, rec)]) };
        let ana = || two(at(note("Meeting Ana.md", 2, 0, "t\n"), "Meeting Ana.md"));
        let bob = |name: &str, base: u64| one(at(note(name, 2, base, "t\n"), "Meeting Bob.md"));
        let moved_here = {
            let mut rec = at(note_in(dir_a, "Meeting Bob.md", 2, "t\n"), "Meeting Bob.md");
            rec.parent = Reg::user(Parent::Folder(dir_a), 3, 2);
            (vec![(dir_a, dir("Archive", 1, 0, 1, 0))], vec![(here, rec)])
        };
        let under_renamed = |name: &str, first: &str, id: FileId| -> Side {
            (
                vec![(dir_b, dir("Work", 5, 1, 1, 0))],
                vec![(id, at(note_in(dir_b, name, 2, "t\n"), first))],
            )
        };
        let repaired = {
            let mut rec = at(note("Meeting Bob 1.md", 4, 0, "t\n"), "Meeting Bob.md");
            rec.name = Reg::repair("Meeting Bob 1.md".into(), 4, 2);
            one(rec)
        };
        // The view renames `A.md` (storage ignoring case): a repair not written.
        let clash: Side = (
            vec![],
            vec![
                (other, at(note("a.md", 1, 0, "u\n"), "a.md")),
                (there, at(note("A.md", 2, 0, "t\n"), "A.md")),
            ],
        );
        let (exact, key) = (CaseMode::Exact, CaseMode::Key);
        let cases: Vec<(&str, Side, Side, CaseMode, bool)> = vec![
            ("renamed here", bob("Plan.md", 1), ana(), exact, false),
            ("moved here", moved_here, ana(), exact, false),
            (
                "under a folder renamed here after it",
                under_renamed("Meeting Bob.md", "Projects/Meeting Bob.md", here),
                ana(),
                exact,
                false,
            ),
            ("renamed here by a repair", repaired, ana(), exact, false),
            (
                "renamed there by the view's repair",
                one(at(note("y.md", 2, 0, "t\n"), "y.md")),
                clash,
                key,
                false,
            ),
            (
                "renamed there",
                bob("Meeting Bob.md", 0),
                two(at(note("Plan.md", 3, 2, "t\n"), "Meeting Ana.md")),
                exact,
                false,
            ),
            (
                "added there by an earlier joiner after a rename",
                bob("Meeting Bob.md", 0),
                two(at(note("Plan.md", 2, 1, "t\n"), "Meeting Ana.md")),
                exact,
                false,
            ),
            (
                "E32: renamed here",
                one(at(note("Ideas 2025.md", 2, 1, "t\n"), "Ideas.md")),
                two(at(note("Ideas.md", 2, 0, "t\n"), "Ideas.md")),
                exact,
                true,
            ),
            (
                "E32a: renamed there",
                one(at(note("Ideas.md", 2, 0, "t\n"), "Ideas.md")),
                two(at(note("Ideas 2025.md", 3, 2, "t\n"), "Ideas.md")),
                exact,
                true,
            ),
            (
                "E32c: under a folder renamed here",
                under_renamed("Ideas.md", "Projects/Ideas.md", here),
                (
                    vec![(dir_a, dir("Projects", 1, 0, 1, 0))],
                    vec![(
                        there,
                        at(note_in(dir_a, "Ideas.md", 2, "t\n"), "Projects/Ideas.md"),
                    )],
                ),
                exact,
                true,
            ),
            (
                "E32c: under a folder renamed there",
                (
                    vec![(dir_a, dir("Projects", 1, 0, 1, 0))],
                    vec![(
                        here,
                        at(note_in(dir_a, "Ideas.md", 2, "t\n"), "Projects/Ideas.md"),
                    )],
                ),
                under_renamed("Ideas.md", "Projects/Ideas.md", there),
                exact,
                true,
            ),
            (
                "first paths equal by key",
                one(at(note("Ideas 2025.md", 2, 1, "t\n"), "IDEAS.md")),
                two(at(note("Ideas.md", 2, 0, "t\n"), "ideas.md")),
                exact,
                true,
            ),
            (
                "one template, made at one path, renamed apart (what remains of Known limit 22)",
                one(at(note("Meeting Bob.md", 2, 1, "t\n"), "Untitled.md")),
                two(at(note("Meeting Ana.md", 3, 2, "t\n"), "Untitled.md")),
                exact,
                true,
            ),
            (
                "format 3 there, at its first path",
                bob("Plan.md", 1),
                two(note("Meeting Ana.md", 2, 0, "t\n")),
                exact,
                false,
            ),
            (
                "format 3 there, renamed",
                bob("Plan.md", 1),
                two(note("Meeting Ana.md", 3, 2, "t\n")),
                exact,
                true,
            ),
            (
                "format 3 here, renamed",
                one(note("Plan.md", 2, 1, "t\n")),
                ana(),
                exact,
                true,
            ),
        ];
        for (what, here_side, there_side, case, matched) in cases {
            let plan = plan_sides(&env, &here_side, &there_side, case);
            if matched {
                assert_eq!(
                    plan.local.get(&here),
                    Some(&LocalPlan::Matched(there)),
                    "{what}"
                );
            } else {
                assert_eq!(plan.local.get(&here), Some(&LocalPlan::Kept), "{what}");
                assert!(!plan.rules.contains_key(&there), "{what}");
            }
        }
    }

    /// P1-02s, step 5: the entry it adds has the joiner's first path, and `base` 1 only on
    /// a register the joiner wrote. A note with no `first` (a format-3 core's) gets its
    /// first path from its registers when they show it, and else none and P1-02i's marks.
    #[test]
    fn step_5_copies_the_first_path() {
        let env = ManualEnv::new(11);
        let (dir_a, dir_c) = (dir_id(1), dir_id(3));
        let moved = |rec: FileRec| {
            let mut rec = rec;
            rec.parent = Reg::user(Parent::Folder(dir_c), 3, 2);
            rec
        };
        let files = [
            (fid(1), at(note("renamed.md", 3, 2, "r\n"), "r.md")),
            (
                fid(2),
                moved(at(note_in(dir_c, "moved.md", 2, "m\n"), "moved.md")),
            ),
            (
                fid(3),
                at(note_in(dir_a, "under.md", 2, "o\n"), "p/under.md"),
            ),
            (fid(4), note("old renamed.md", 3, 2, "k\n")),
            (fid(5), note_in(dir_a, "old under.md", 2, "l\n")),
            (fid(6), note("old kept.md", 2, 0, "n\n")),
            (fid(7), note("empty.md", 2, 0, "")),
        ];
        let folders = [(dir_a, dir("w", 5, 1, 1, 0)), (dir_c, dir("u", 1, 0, 1, 0))];
        let notes = files
            .iter()
            .map(|(id, rec)| {
                let first = ["r\n", "m\n", "o\n", "k\n", "l\n", "n\n", ""]
                    .into_iter()
                    .find(|t| genesis_id(t) == rec.genesis)
                    .unwrap();
                (
                    *id,
                    LocalNote {
                        state: doc(&env, first, first),
                        first: None,
                    },
                )
            })
            .collect();
        let vault = vault_with(&env, &folders, &files);
        let loc = Provisional::of(&vault, notes, BTreeMap::new(), &env).unwrap();
        let sh = shared(&env, &[], &[]);
        let plan = plan_join(&loc, &sh, CaseMode::Exact, &env).unwrap();
        let snap = planned(&sh, &plan, &env);
        for (id, first, bases) in [
            (1, Some("r.md"), (1, 0)),
            (2, Some("moved.md"), (0, 1)),
            (3, Some("p/under.md"), (0, 0)),
            (4, None, (1, 0)),
            (5, None, (0, 1)),
            (6, Some("old kept.md"), (0, 0)),
            (7, None, (0, 0)),
        ] {
            assert_eq!(plan.local[&fid(id)], LocalPlan::Kept);
            let rec = &snap.files[&fid(id)];
            assert_eq!(
                rec.first.as_ref().map(VaultPath::as_str),
                first,
                "{}",
                rec.name.value
            );
            assert_eq!(
                (rec.name.base, rec.parent.base),
                bases,
                "{}",
                rec.name.value
            );
        }
    }

    /// The advisor's blocking point 2: a document against bytes, either way round, is a
    /// copy of the joiner's file in its own form.
    #[test]
    fn a_document_against_bytes_is_copied_in_its_own_form() {
        let env = ManualEnv::new(7);
        let (l, s) = (fid(1), fid(2));
        let bytes = Record {
            hash: Hash::of(b"\xff"),
            size: 1,
        };
        let mut held = note("Bin.md", 1, 0, "");
        held.genesis = None;
        held.blob = Some(Blob {
            hash: bytes.hash,
            size: 1,
            seen: Vec::new(),
        });
        // A local document against shared bytes: a note copy.
        let loc = local(
            &env,
            &[(l, note("Bin.md", 1, 0, "t\n"))],
            &[(l, "t\n", "t\n")],
        );
        let sh = shared(&env, &[(s, held.clone())], &[]);
        let plan = plan_join(&loc, &sh, CaseMode::Exact, &env).unwrap();
        assert_eq!(plan.copies.len(), 1);
        assert_eq!(plan.copies[0].text.as_deref(), Some("t\n"));
        assert!(plan.rules.is_empty());
        // Local bytes against a shared document: a copy of the bytes.
        let mut loc = local(&env, &[(l, held)], &[]);
        loc.records.insert(l, bytes);
        let sh = shared(
            &env,
            &[(s, note("Bin.md", 1, 0, "t\n"))],
            &[(s, "t\n", "t\n")],
        );
        let plan = plan_join(&loc, &sh, CaseMode::Exact, &env).unwrap();
        assert_eq!(plan.copies.len(), 1);
        assert_eq!(plan.copies[0].text, None);
        let copy = plan.copies[0].id;
        let snap = planned(&sh, &plan, &env);
        assert_eq!(
            snap.files[&copy].blob.as_ref().map(|b| b.hash),
            Some(bytes.hash)
        );
        assert_eq!(snap.files[&copy].kind, FileKind::Note);
    }

    /// Note documents as `(id, first, text)`.
    type Texts<'a> = &'a [(FileId, &'a str, &'a str)];

    /// A provisional vault and a shared one from their folders, files, note documents
    /// (`(id, first, text)`) and the joiner's records.
    fn sides(
        env: &ManualEnv,
        local: (&Side, Texts<'_>, &[(FileId, Record)]),
        shared: (&Side, Texts<'_>),
        case: CaseMode,
    ) -> (Provisional, Shared) {
        let notes = local
            .1
            .iter()
            .map(|(id, first, text)| {
                let state = doc(env, first, text);
                let first = (first != text).then(|| (*first).to_owned());
                (*id, LocalNote { state, first })
            })
            .collect();
        let vault = vault_with(env, &local.0.0, &local.0.1);
        let d = client::load(env, "vault", [vault.as_slice()]).unwrap();
        let snapshot = VaultDoc::new(&d).snapshot(&d.transact());
        let (view, _) = view::compute(
            &snapshot,
            &LocalFacts {
                case,
                past_gone: BTreeSet::new(),
            },
        );
        let provisional = Provisional {
            snapshot,
            view,
            notes,
            records: local.2.iter().copied().collect(),
        };
        let sh = Shared {
            vault: vault_with(env, &shared.0.0, &shared.0.1),
            notes: shared
                .1
                .iter()
                .map(|(id, first, text)| (*id, doc(env, first, text)))
                .collect(),
        };
        (provisional, sh)
    }

    /// An attachment `name` made at `rev` in `parent` with `bytes`.
    fn attachment(name: &str, parent: Parent, rev: u64, bytes: &[u8]) -> FileRec {
        FileRec {
            kind: FileKind::Attachment,
            name: Reg::user(name.into(), rev, 0),
            parent: Reg::user(parent, rev, 0),
            deletes: BTreeMap::new(),
            genesis: None,
            blob: Some(Blob {
                hash: Hash::of(bytes),
                size: bytes.len() as u64,
                seen: Vec::new(),
            }),
            marks: BTreeMap::new(),
            first: None,
        }
    }

    fn record(bytes: &[u8]) -> Record {
        Record {
            hash: Hash::of(bytes),
            size: bytes.len() as u64,
        }
    }

    /// The advisor's N8 (P1-02o): a join in which no folder was renamed or moved plans what
    /// it planned before P1-02o. The fixture has a path pair, a note matched by genesis
    /// after a rename, R3 with its copy, a note kept in a folder of the joiner's own, a
    /// note deleted while provisional, and attachments with equal and other bytes. The
    /// hash pins the planned vault and the plan's other fields as `main` made them before
    /// P1-02p and P1-02o; a change to a type's `Debug` output needs it pinned again.
    #[test]
    fn a_join_with_no_folder_renamed_plans_as_before() {
        let env = ManualEnv::new(30);
        let (dl, dm, ds) = (dir_id(1), dir_id(2), dir_id(3));
        let ids: Vec<FileId> = (1..=14).map(fid).collect();
        let mut renamed = note("Ideas 2025.md", 2, 1, "ideas\n");
        renamed.first = Some(VaultPath::new("Ideas.md").unwrap());
        let mut gone = note("Old.md", 1, 0, "old\n");
        gone.set_state(FileState::Trashed(StateVector::default().encode_v1()));
        let local_side: Side = (
            vec![
                (dl, dir("Projects", 1, 0, 1, 0)),
                (dm, dir("Mine", 1, 0, 1, 0)),
            ],
            vec![
                (
                    ids[0],
                    at(note_in(dl, "Plan.md", 1, "plan\n"), "Projects/Plan.md"),
                ),
                (ids[1], renamed),
                (ids[2], at(note_in(dl, "x.md", 1, "b\n"), "Projects/x.md")),
                (ids[3], at(note_in(dm, "own.md", 1, "own\n"), "Mine/own.md")),
                (ids[4], gone),
                (ids[5], attachment("img.png", Parent::Root, 1, b"\x89same")),
                (
                    ids[6],
                    attachment("pic.png", Parent::Folder(dl), 1, b"\x89B"),
                ),
            ],
        );
        let shared_side: Side = (
            vec![(ds, dir("Projects", 1, 0, 1, 0))],
            vec![
                (
                    ids[7],
                    at(note_in(ds, "Plan.md", 1, "plan\n"), "Projects/Plan.md"),
                ),
                (ids[8], at(note("Ideas.md", 1, 0, "ideas\n"), "Ideas.md")),
                (ids[9], at(note_in(ds, "x.md", 1, "a\n"), "Projects/x.md")),
                (ids[10], at(note("Old.md", 1, 0, "old\n"), "Old.md")),
                (ids[11], attachment("img.png", Parent::Root, 1, b"\x89same")),
                (
                    ids[12],
                    attachment("pic.png", Parent::Folder(ds), 1, b"\x89A"),
                ),
            ],
        );
        let (loc, sh) = sides(
            &env,
            (
                &local_side,
                &[
                    (ids[0], "plan\n", "plan\n"),
                    (ids[1], "ideas\n", "ideas\n"),
                    (ids[2], "b\n", "b\n"),
                    (ids[3], "own\n", "own\n- mine\n"),
                    (ids[4], "old\n", "old\n"),
                ],
                &[(ids[5], record(b"\x89same")), (ids[6], record(b"\x89B"))],
            ),
            (
                &shared_side,
                &[
                    (ids[7], "plan\n", "plan\n- s\n"),
                    (ids[8], "ideas\n", "ideas\n"),
                    (ids[9], "a\n", "a\nA\n"),
                    (ids[10], "old\n", "old\n"),
                ],
            ),
            CaseMode::Exact,
        );
        let plan = plan_join(&loc, &sh, CaseMode::Exact, &ManualEnv::new(31)).unwrap();
        let snap = planned(&sh, &plan, &env);
        let rest = JoinPlan {
            vault: Vec::new(),
            ..plan
        };
        assert!(rest.through.is_empty());
        assert!(snap.left_out.is_empty());
        // `left_out` came with P1-02p and `through` with P1-02o: the pinned text is the
        // snapshot's and the plan's without them, as `main` printed both before.
        let without = |text: String, field: &str| {
            let kept = text
                .strip_suffix(&format!(", {field}: {{}} }}"))
                .unwrap_or_else(|| panic!("{field} last"));
            format!("{kept} }}")
        };
        let text = format!(
            "{} {}",
            without(format!("{snap:?}"), "left_out"),
            without(format!("{rest:?}"), "through")
        );
        let pinned = Hash::of(text.as_bytes());
        assert_eq!(format!("{pinned:?}"), "d56f8dbc7e2b", "{snap:#?} {rest:#?}");
    }

    // -----------------------------------------------------------------------------------
    // P1-02o: step 4 through notes, step 2 again and step 6 below such a pair.

    /// The texts the step 4 cases' notes are born with.
    const BORN: [&str; 4] = ["t\n", "u\n", "v\n", "w\n"];

    /// The text a note of the step 4 cases was born with: one of [`BORN`].
    fn born(rec: &FileRec) -> &'static str {
        BORN.iter()
            .find(|t| genesis_id(t) == rec.genesis)
            .copied()
            .expect("a step 4 note")
    }

    /// A folder made at `rev` in `up`, its `name` written at `rev` over `base` and its
    /// `parent` at `parent_rev` over `parent_base`.
    fn dir_in(
        up: FolderId,
        name: &str,
        rev: u64,
        base: u64,
        parent_rev: u64,
        parent_base: u64,
    ) -> FolderRec {
        let mut rec = dir(name, rev, base, parent_rev, parent_base);
        rec.parent.value = Parent::Folder(up);
        rec
    }

    /// `rec` moved into `to` at `rev` over the `parent` it was made with.
    fn moved_to(mut rec: FileRec, to: Parent, rev: u64) -> FileRec {
        rec.parent = Reg::user(to, rev, rec.parent.rev);
        rec
    }

    /// The shared side's view.
    fn shared_view(sh: &Shared, env: &ManualEnv) -> View {
        let d = client::load(env, "vault", [sh.vault.as_slice()]).unwrap();
        let snap = VaultDoc::new(&d).snapshot(&d.transact());
        view::compute(
            &snap,
            &LocalFacts {
                case: CaseMode::Exact,
                past_gone: BTreeSet::new(),
            },
        )
        .0
    }

    /// Plans `local` against `shared`, every note at its genesis (one of [`BORN`]): the
    /// plan, the planned shared snapshot and the shared view before the plan.
    fn plan_folders(env: &ManualEnv, local: &Side, shared: &Side) -> (JoinPlan, Snapshot, View) {
        let notes = |side: &Side| -> Vec<(FileId, &'static str, &'static str)> {
            side.1
                .iter()
                .filter(|(_, r)| r.kind == FileKind::Note)
                .map(|(id, r)| (*id, born(r), born(r)))
                .collect()
        };
        let (loc, sh) = sides(
            env,
            (local, &notes(local), &[]),
            (shared, &notes(shared)),
            CaseMode::Exact,
        );
        let plan = plan_join(&loc, &sh, CaseMode::Exact, env).unwrap();
        let snap = planned(&sh, &plan, env);
        (plan, snap, shared_view(&sh, env))
    }

    /// The advisor's B1, B3 and N2 (P1-02o): which folders step 4 pairs through the notes
    /// step 3 matched, one case at a time. Local folders are `dir_id(1..)`, shared ones
    /// `dir_id(11..)`; a note was made at `rev` 1 unless said.
    #[test]
    #[allow(clippy::too_many_lines, reason = "one block per case")]
    fn step_4_pairs_folders_through_notes() {
        let env = ManualEnv::new(40);
        let (l1, l2, l3, l4, l7) = (dir_id(1), dir_id(2), dir_id(3), dir_id(4), dir_id(7));
        let (s1, s2, s3, s4, s5) = (dir_id(11), dir_id(12), dir_id(13), dir_id(14), dir_id(15));
        let (s6, s7, s8, s9, s10) = (dir_id(16), dir_id(17), dir_id(18), dir_id(19), dir_id(20));
        let n = |f: FolderId, first: &str| at(note_in(f, "N.md", 1, "t\n"), first);
        let m = |f: FolderId, first: &str| at(note_in(f, "M.md", 1, "u\n"), first);
        let pairs = |plan: &JoinPlan| plan.folders.clone();

        // Paired: renamed there. The shared name is kept and nothing is written.
        let (plan, snap, _) = plan_folders(
            &env,
            &(
                vec![(l1, dir("Projects", 1, 0, 1, 0))],
                vec![(fid(1), n(l1, "Projects/N.md"))],
            ),
            &(
                vec![(s1, dir("Work", 2, 1, 1, 0))],
                vec![(fid(2), n(s1, "Projects/N.md"))],
            ),
        );
        assert_eq!(pairs(&plan), BTreeMap::from([(l1, s1)]), "renamed there");
        assert_eq!(plan.through, BTreeSet::from([l1]));
        assert_eq!(snap.folders[&s1].name, Reg::user("Work".into(), 2, 1));

        // Paired: renamed here. The local name is written over the shared `rev`.
        let (plan, snap, _) = plan_folders(
            &env,
            &(
                vec![(l1, dir("Work", 2, 1, 1, 0))],
                vec![(fid(1), n(l1, "Projects/N.md"))],
            ),
            &(
                vec![(s1, dir("Projects", 1, 0, 1, 0))],
                vec![(fid(2), n(s1, "Projects/N.md"))],
            ),
        );
        assert_eq!(pairs(&plan), BTreeMap::from([(l1, s1)]), "renamed here");
        assert_eq!(snap.folders[&s1].name.value, "Work");
        assert_eq!(snap.folders[&s1].name.base, 1);

        // Paired: renamed on both. The shared name is kept.
        let (plan, snap, _) = plan_folders(
            &env,
            &(
                vec![(l1, dir("Job", 2, 1, 1, 0))],
                vec![(fid(1), n(l1, "Projects/N.md"))],
            ),
            &(
                vec![(s1, dir("Work", 2, 1, 1, 0))],
                vec![(fid(2), n(s1, "Projects/N.md"))],
            ),
        );
        assert_eq!(pairs(&plan), BTreeMap::from([(l1, s1)]), "renamed on both");
        assert_eq!(snap.folders[&s1].name.value, "Work");

        // Paired: moved here into a folder both have. The shared `parent` is written.
        let (plan, snap, _) = plan_folders(
            &env,
            &(
                vec![
                    (l2, dir("Archive", 1, 0, 1, 0)),
                    (l1, dir_in(l2, "Projects", 1, 0, 2, 1)),
                ],
                vec![(fid(1), n(l1, "Projects/N.md"))],
            ),
            &(
                vec![
                    (s2, dir("Archive", 1, 0, 1, 0)),
                    (s1, dir("Projects", 1, 0, 1, 0)),
                ],
                vec![(fid(2), n(s1, "Projects/N.md"))],
            ),
        );
        assert_eq!(
            pairs(&plan),
            BTreeMap::from([(l1, s1), (l2, s2)]),
            "moved here"
        );
        assert_eq!(plan.through, BTreeSet::from([l1]));
        assert_eq!(snap.folders[&s1].parent.value, Parent::Folder(s2));

        // Paired: moved there. The shared `parent` is kept.
        let (plan, snap, _) = plan_folders(
            &env,
            &(
                vec![
                    (l2, dir("Archive", 1, 0, 1, 0)),
                    (l1, dir("Projects", 1, 0, 1, 0)),
                ],
                vec![(fid(1), n(l1, "Projects/N.md"))],
            ),
            &(
                vec![
                    (s2, dir("Archive", 1, 0, 1, 0)),
                    (s1, dir_in(s2, "Projects", 1, 0, 2, 1)),
                ],
                vec![(fid(2), n(s1, "Projects/N.md"))],
            ),
        );
        assert_eq!(
            pairs(&plan),
            BTreeMap::from([(l1, s1), (l2, s2)]),
            "moved there"
        );
        assert_eq!(snap.folders[&s1].parent.value, Parent::Folder(s2));

        // Paired: two levels, the note in `Projects/2025` and `Projects` renamed there.
        let (plan, _, _) = plan_folders(
            &env,
            &(
                vec![
                    (l1, dir("Projects", 1, 0, 1, 0)),
                    (l3, dir_in(l1, "2025", 1, 0, 1, 0)),
                ],
                vec![(fid(1), n(l3, "Projects/2025/N.md"))],
            ),
            &(
                vec![
                    (s1, dir("Work", 2, 1, 1, 0)),
                    (s3, dir_in(s1, "2025", 1, 0, 1, 0)),
                ],
                vec![(fid(2), n(s3, "Projects/2025/N.md"))],
            ),
        );
        assert_eq!(
            pairs(&plan),
            BTreeMap::from([(l1, s1), (l3, s3)]),
            "two levels"
        );
        assert_eq!(plan.through, BTreeSet::from([l1, l3]));

        // The `rev` bound, on the joiner only: `2025` was moved into `X` at `rev` 2 and the
        // note made at `rev` 3, so `X` was above it when it was made. Paired here; on the
        // shared side the level above is not (the advisor's B1 (c)).
        let mut later = n(l3, "X/2025/N.md");
        later.name.rev = 3;
        later.parent.rev = 3;
        let mut later_s = later.clone();
        later_s.parent.value = Parent::Folder(s3);
        let (plan, _, _) = plan_folders(
            &env,
            &(
                vec![
                    (l4, dir("X", 1, 0, 1, 0)),
                    (l3, dir_in(l4, "2025", 1, 0, 2, 1)),
                ],
                vec![(fid(1), later.clone())],
            ),
            &(
                vec![
                    (s4, dir("Y", 4, 1, 1, 0)),
                    (s3, dir_in(s4, "2025", 1, 0, 1, 0)),
                ],
                vec![(fid(2), later_s.clone())],
            ),
        );
        assert_eq!(
            pairs(&plan),
            BTreeMap::from([(l3, s3), (l4, s4)]),
            "moved before, here"
        );
        let (plan, _, _) = plan_folders(
            &env,
            &(
                vec![
                    (l4, dir("X", 1, 0, 1, 0)),
                    (l3, dir_in(l4, "2025", 1, 0, 1, 0)),
                ],
                vec![(fid(1), later)],
            ),
            &(
                vec![
                    (s4, dir("Y", 4, 1, 1, 0)),
                    (s3, dir_in(s4, "2025", 1, 0, 2, 1)),
                ],
                vec![(fid(2), later_s)],
            ),
        );
        assert_eq!(
            pairs(&plan),
            BTreeMap::from([(l3, s3)]),
            "moved before, there"
        );

        // Not paired above: `2025` was moved into `X` (renamed, so its name cannot be
        // checked) after the note was made in `Z/2025`.
        let (plan, _, _) = plan_folders(
            &env,
            &(
                vec![
                    (l4, dir("X", 2, 1, 1, 0)),
                    (l3, dir_in(l4, "2025", 1, 0, 3, 1)),
                ],
                vec![(fid(1), n(l3, "Z/2025/N.md"))],
            ),
            &(
                vec![
                    (s5, dir("Z", 1, 0, 1, 0)),
                    (s3, dir_in(s5, "2025", 1, 0, 1, 0)),
                ],
                vec![(fid(2), n(s3, "Z/2025/N.md"))],
            ),
        );
        assert_eq!(
            pairs(&plan),
            BTreeMap::from([(l3, s3)]),
            "moved after, here"
        );

        // Not paired above: the name of a folder never renamed is not the first path's (the
        // advisor's B1 (b)). The shared `2025` is in `C`, made there, and the note's first
        // path says `A`.
        let (plan, _, _) = plan_folders(
            &env,
            &(
                vec![
                    (l4, dir("Z", 2, 1, 1, 0)),
                    (l3, dir_in(l4, "2025", 1, 0, 1, 0)),
                ],
                vec![(fid(1), n(l3, "A/2025/N.md"))],
            ),
            &(
                vec![
                    (s5, dir("C", 1, 0, 1, 0)),
                    (s3, dir_in(s5, "2025", 1, 0, 1, 0)),
                ],
                vec![(fid(2), n(s3, "A/2025/N.md"))],
            ),
        );
        assert_eq!(
            pairs(&plan),
            BTreeMap::from([(l3, s3)]),
            "name not the first path's"
        );

        // Not paired: the note was moved into the folder on each side.
        let (plan, _, _) = plan_folders(
            &env,
            &(
                vec![(l1, dir("Projects", 1, 0, 1, 0))],
                vec![(fid(1), moved_to(n(l1, "N.md"), Parent::Folder(l1), 2))],
            ),
            &(
                vec![(s1, dir("Work", 1, 0, 1, 0))],
                vec![(fid(2), moved_to(n(s1, "N.md"), Parent::Folder(s1), 2))],
            ),
        );
        assert_eq!(pairs(&plan), BTreeMap::new(), "note moved in");

        // Not paired: a format-3 note (no `first`) under a folder renamed after it.
        let (plan, _, _) = plan_folders(
            &env,
            &(
                vec![(l1, dir("Projects", 1, 0, 1, 0))],
                vec![(fid(1), note_in(l1, "N.md", 1, "t\n"))],
            ),
            &(
                vec![(s1, dir("Work", 2, 1, 1, 0))],
                vec![(fid(2), note_in(s1, "N.md", 1, "t\n"))],
            ),
        );
        assert_eq!(pairs(&plan), BTreeMap::new(), "format 3");

        // Not paired: the votes disagree (one local folder, its notes in two shared ones).
        let (plan, _, _) = plan_folders(
            &env,
            &(
                vec![(l1, dir("Projects", 1, 0, 1, 0))],
                vec![
                    (fid(1), n(l1, "Projects/N.md")),
                    (fid(3), m(l1, "Projects/M.md")),
                ],
            ),
            &(
                vec![(s1, dir("Work", 2, 1, 1, 0)), (s2, dir("Job", 2, 1, 1, 0))],
                vec![
                    (fid(2), n(s1, "Projects/N.md")),
                    (fid(4), m(s2, "Projects/M.md")),
                ],
            ),
        );
        assert_eq!(pairs(&plan), BTreeMap::new(), "votes disagree");

        // Paths first: a shared folder made at the old name is matched by path, and the
        // vote for the renamed one is ignored.
        let (plan, _, _) = plan_folders(
            &env,
            &(
                vec![(l1, dir("Projects", 1, 0, 1, 0))],
                vec![(fid(1), n(l1, "Projects/N.md"))],
            ),
            &(
                vec![
                    (s1, dir("Work", 2, 1, 1, 0)),
                    (s2, dir("Projects", 3, 0, 3, 0)),
                ],
                vec![(fid(2), n(s1, "Projects/N.md"))],
            ),
        );
        assert_eq!(pairs(&plan), BTreeMap::from([(l1, s2)]), "paths first");
        assert!(plan.through.is_empty());

        // Votes win below a pair (the advisor's N2): the creator renamed `Projects`, moved
        // `Projects/2025` to the root and made a new `2025` in the renamed folder. The
        // joiner's `2025` goes with the moved one, where its note is.
        let (plan, _, _) = plan_folders(
            &env,
            &(
                vec![
                    (l1, dir("Projects", 1, 0, 1, 0)),
                    (l3, dir_in(l1, "2025", 1, 0, 1, 0)),
                ],
                vec![
                    (fid(1), n(l3, "Projects/2025/N.md")),
                    (fid(3), m(l1, "Projects/M.md")),
                ],
            ),
            &(
                vec![
                    (s1, dir("Work", 2, 1, 1, 0)),
                    (s3, dir("2025", 1, 0, 3, 1)),
                    (s6, dir_in(s1, "2025", 4, 0, 4, 0)),
                ],
                vec![
                    (fid(2), n(s3, "Projects/2025/N.md")),
                    (fid(4), m(s1, "Projects/M.md")),
                ],
            ),
        );
        assert_eq!(
            pairs(&plan),
            BTreeMap::from([(l1, s1), (l3, s3)]),
            "votes below"
        );

        // Below a pair by name: a folder no note votes for.
        let (plan, _, _) = plan_folders(
            &env,
            &(
                vec![
                    (l1, dir("Projects", 1, 0, 1, 0)),
                    (l3, dir_in(l1, "Sub", 1, 0, 1, 0)),
                ],
                vec![(fid(1), n(l1, "Projects/N.md"))],
            ),
            &(
                vec![
                    (s1, dir("Work", 2, 1, 1, 0)),
                    (s3, dir_in(s1, "Sub", 1, 0, 1, 0)),
                ],
                vec![(fid(2), n(s1, "Projects/N.md"))],
            ),
        );
        assert_eq!(
            pairs(&plan),
            BTreeMap::from([(l1, s1), (l3, s3)]),
            "below by name"
        );
        assert_eq!(plan.through, BTreeSet::from([l1, l3]));

        // The advisor's B3: the shared note's `parent` names `Projects` (s9), moved from `G`
        // into `H`, where a `Projects` (s10) was: the two merge. The level votes for the
        // folder the view shows, and the walk does not go past a merged folder to `H`.
        let (plan, _, sview) = plan_folders(
            &env,
            &(
                vec![
                    (l7, dir("G", 1, 0, 1, 0)),
                    (l1, dir_in(l7, "Projects", 1, 0, 1, 0)),
                ],
                vec![(fid(1), n(l1, "G/Projects/N.md"))],
            ),
            &(
                vec![
                    (s7, dir("G2", 3, 1, 1, 0)),
                    (s8, dir("H", 1, 0, 1, 0)),
                    (s9, dir_in(s8, "Projects", 1, 0, 2, 1)),
                    (s10, dir_in(s8, "Projects", 1, 0, 1, 0)),
                ],
                vec![(fid(2), n(s9, "G/Projects/N.md"))],
            ),
        );
        let keeper = sview.folder_into.get(&s9).copied().unwrap_or(s9);
        assert!(sview.folders.contains_key(&keeper));
        assert_eq!(
            pairs(&plan),
            BTreeMap::from([(l1, keeper)]),
            "merged folder"
        );
        // A `Projects` (s9) made in `H` at `rev` 2, its `parent` never written, merged into
        // one made there at `rev` 1 (s10, the keeper). The keeper's registers say nothing of
        // s9, so the walk stops there, though `H` was renamed and its name cannot be checked.
        let mut late = n(s9, "H/Projects/N.md");
        late.name.rev = 3;
        late.parent.rev = 3;
        let mut late_l = late.clone();
        late_l.parent.value = Parent::Folder(l1);
        let (plan, _, sview) = plan_folders(
            &env,
            &(
                vec![
                    (l7, dir("H", 1, 0, 1, 0)),
                    (l1, dir_in(l7, "Projects", 2, 0, 2, 0)),
                ],
                vec![(fid(1), late_l)],
            ),
            &(
                vec![
                    (s8, dir("H2", 4, 1, 1, 0)),
                    (s9, dir_in(s8, "Projects", 2, 0, 2, 0)),
                    (s10, dir_in(s8, "Projects", 1, 0, 1, 0)),
                ],
                vec![(fid(2), late)],
            ),
        );
        assert_eq!(sview.folder_into.get(&s9), Some(&s10));
        assert_eq!(
            pairs(&plan),
            BTreeMap::from([(l1, s10)]),
            "merged, made in place"
        );

        // The advisor's B3: two notes in the two halves of a merged shared folder vote for
        // one folder.
        let (plan, _, sview) = plan_folders(
            &env,
            &(
                vec![(l1, dir("Projects", 1, 0, 1, 0))],
                vec![
                    (fid(1), n(l1, "Projects/N.md")),
                    (fid(3), m(l1, "Projects/M.md")),
                ],
            ),
            &(
                vec![(s1, dir("Work", 2, 1, 1, 0)), (s2, dir("Work", 3, 1, 1, 0))],
                vec![
                    (fid(2), n(s1, "Projects/N.md")),
                    (fid(4), m(s2, "Projects/M.md")),
                ],
            ),
        );
        let keeper = sview.folder_into.get(&s1).copied().unwrap_or(s1);
        assert_eq!(sview.folder_into.get(&s2).copied().unwrap_or(s2), keeper);
        assert_eq!(pairs(&plan), BTreeMap::from([(l1, keeper)]), "two halves");
    }

    /// Step 2 again under a folder paired through notes (P1-02o): `Projects` renamed `Work`
    /// on the shared side, `Ideas.md` voting for the pair. Each other entry is matched in
    /// the paired folder by name, as step 2 matches at one path; without the note that
    /// votes, each joins as an entry of its own.
    #[test]
    #[allow(clippy::too_many_lines, reason = "one fixture, both ways")]
    fn step_2_runs_again_under_a_folder_paired_through_notes() {
        let env = ManualEnv::new(41);
        let (l1, l3, s1, s3) = (dir_id(1), dir_id(3), dir_id(11), dir_id(13));
        let ids: Vec<FileId> = (1..=18).map(fid).collect();
        let bin: &[u8] = b"\xff\xfe not text";
        let bytes_note = |parent: FolderId| {
            let mut rec = attachment("Bin.md", Parent::Folder(parent), 1, bin);
            rec.kind = FileKind::Note;
            rec
        };
        for vote in [true, false] {
            let mut local_files = vec![
                (
                    ids[2],
                    attachment("plot.png", Parent::Folder(l1), 1, b"\x89P"),
                ),
                (
                    ids[4],
                    attachment("pic.png", Parent::Folder(l1), 1, b"\x89B"),
                ),
                (ids[6], note_in(l1, "Empty.md", 1, "")),
                (ids[8], bytes_note(l1)),
                (
                    ids[10],
                    at(note_in(l1, "t1.md", 1, "same\n"), "Projects/t1.md"),
                ),
                (
                    ids[12],
                    at(note_in(l1, "t2.md", 1, "same\n"), "Projects/t2.md"),
                ),
                (
                    ids[14],
                    attachment("x.png", Parent::Folder(l3), 1, b"\x89X"),
                ),
                (
                    ids[16],
                    at(note_in(l1, "Mine.md", 1, "mine\n"), "Projects/Mine.md"),
                ),
            ];
            let mut shared_files = vec![
                (
                    ids[3],
                    attachment("plot.png", Parent::Folder(s1), 1, b"\x89P"),
                ),
                (
                    ids[5],
                    attachment("pic.png", Parent::Folder(s1), 1, b"\x89A"),
                ),
                (ids[7], note_in(s1, "Empty.md", 1, "")),
                (ids[9], bytes_note(s1)),
                (
                    ids[11],
                    at(note_in(s1, "t1.md", 1, "same\n"), "Projects/t1.md"),
                ),
                (
                    ids[13],
                    at(note_in(s1, "t2.md", 1, "same\n"), "Projects/t2.md"),
                ),
                (
                    ids[15],
                    attachment("x.png", Parent::Folder(s3), 1, b"\x89X"),
                ),
            ];
            let mut local_notes = vec![
                (ids[6], "", ""),
                (ids[10], "same\n", "same\n"),
                (ids[12], "same\n", "same\n"),
                (ids[16], "mine\n", "mine\n"),
            ];
            let mut shared_notes = vec![
                (ids[7], "", ""),
                (ids[11], "same\n", "same\n"),
                (ids[13], "same\n", "same\n"),
            ];
            if vote {
                local_files.push((
                    ids[0],
                    at(note_in(l1, "Ideas.md", 1, "t\n"), "Projects/Ideas.md"),
                ));
                shared_files.push((
                    ids[1],
                    at(note_in(s1, "Ideas.md", 1, "t\n"), "Projects/Ideas.md"),
                ));
                local_notes.push((ids[0], "t\n", "t\n"));
                shared_notes.push((ids[1], "t\n", "t\n"));
            }
            let local_side: Side = (
                vec![
                    (l1, dir("Projects", 1, 0, 1, 0)),
                    (l3, dir_in(l1, "Sub", 1, 0, 1, 0)),
                ],
                local_files,
            );
            let shared_side: Side = (
                vec![
                    (s1, dir("Work", 2, 1, 1, 0)),
                    (s3, dir_in(s1, "Sub", 1, 0, 1, 0)),
                ],
                shared_files,
            );
            let (loc, sh) = sides(
                &env,
                (
                    &local_side,
                    &local_notes,
                    &[
                        (ids[2], record(b"\x89P")),
                        (ids[4], record(b"\x89B")),
                        (ids[8], record(bin)),
                        (ids[14], record(b"\x89X")),
                    ],
                ),
                (&shared_side, &shared_notes),
                CaseMode::Exact,
            );
            let plan = plan_join(&loc, &sh, CaseMode::Exact, &env).unwrap();
            let snap = planned(&sh, &plan, &env);
            if !vote {
                assert!(plan.folders.is_empty(), "{:?}", plan.folders);
                for l in [2, 4, 6, 8, 10, 12, 14, 16] {
                    assert_eq!(plan.local[&ids[l]], LocalPlan::Kept, "{l}");
                }
                assert!(plan.copies.is_empty(), "{:?}", plan.copies);
                continue;
            }
            assert_eq!(plan.folders, BTreeMap::from([(l1, s1), (l3, s3)]));
            assert_eq!(plan.local[&ids[0]], LocalPlan::Matched(ids[1]));
            assert_eq!(plan.rules[&ids[1]].0, Rule::R0);
            // Equal bytes are one entry; other bytes make a copy in the shared folder.
            assert_eq!(plan.local[&ids[2]], LocalPlan::Matched(ids[3]));
            let LocalPlan::Copied { alias, copy } = plan.local[&ids[4]] else {
                panic!("pic.png: {:?}", plan.local[&ids[4]]);
            };
            assert_eq!(alias, ids[5]);
            assert_eq!(snap.files[&copy].parent.value, Parent::Folder(s1));
            assert_eq!(plan.copies.len(), 1);
            // An empty note is R1; a note held as bytes with equal bytes is one entry; two
            // notes from one text, which step 3 leaves, are R0 by name.
            assert_eq!(plan.local[&ids[6]], LocalPlan::Matched(ids[7]));
            assert_eq!(plan.rules[&ids[7]].0, Rule::R1);
            assert_eq!(plan.local[&ids[8]], LocalPlan::Matched(ids[9]));
            for (l, s) in [(10, 11), (12, 13)] {
                assert_eq!(plan.local[&ids[l]], LocalPlan::Matched(ids[s]), "t{l}");
                assert_eq!(plan.rules[&ids[s]].0, Rule::R0);
            }
            // A file in a subfolder below the pair.
            assert_eq!(plan.local[&ids[14]], LocalPlan::Matched(ids[15]));
            // An entry the shared folder lacks joins it.
            assert_eq!(plan.local[&ids[16]], LocalPlan::Kept);
            assert_eq!(snap.files[&ids[16]].parent.value, Parent::Folder(s1));
            assert!(!snap.folders.contains_key(&l1));
        }
    }

    /// Step 6 under a folder paired through notes (P1-02o, the advisor's N6): the joiner
    /// deleted `Projects/Old.md`, and the creator renamed `Projects` to `Work`. The
    /// tombstone is looked for in the paired folder: the shared note at its genesis is
    /// trashed, and an edited one stays.
    #[test]
    fn step_6_reads_the_path_in_the_plan() {
        let env = ManualEnv::new(42);
        let (l1, s1) = (dir_id(1), dir_id(11));
        let (ideas_l, old_l, ideas_s, old_s) = (fid(1), fid(3), fid(2), fid(4));
        let mut gone = at(note_in(l1, "Old.md", 1, "old\n"), "Projects/Old.md");
        gone.set_state(FileState::Trashed(StateVector::default().encode_v1()));
        let local_side: Side = (
            vec![(l1, dir("Projects", 1, 0, 1, 0))],
            vec![
                (
                    ideas_l,
                    at(note_in(l1, "Ideas.md", 1, "t\n"), "Projects/Ideas.md"),
                ),
                (old_l, gone),
            ],
        );
        let shared_side: Side = (
            vec![(s1, dir("Work", 2, 1, 1, 0))],
            vec![
                (
                    ideas_s,
                    at(note_in(s1, "Ideas.md", 1, "t\n"), "Projects/Ideas.md"),
                ),
                (
                    old_s,
                    at(note_in(s1, "Old.md", 1, "old\n"), "Projects/Old.md"),
                ),
            ],
        );
        for edited in [false, true] {
            let text = if edited { "old\nA\n" } else { "old\n" };
            let (loc, sh) = sides(
                &env,
                (
                    &local_side,
                    &[(ideas_l, "t\n", "t\n"), (old_l, "old\n", "old\n")],
                    &[],
                ),
                (
                    &shared_side,
                    &[(ideas_s, "t\n", "t\n"), (old_s, "old\n", text)],
                ),
                CaseMode::Exact,
            );
            let plan = plan_join(&loc, &sh, CaseMode::Exact, &env).unwrap();
            assert_eq!(plan.folders, BTreeMap::from([(l1, s1)]));
            assert_eq!(plan.local[&old_l], LocalPlan::Dropped(Some(old_s)));
            let state = planned(&sh, &plan, &env).files[&old_s].state();
            if edited {
                assert_eq!(plan.trashed, vec![]);
                assert_eq!(state, FileState::Live);
            } else {
                assert_eq!(plan.trashed, [old_s]);
                assert!(matches!(state, FileState::Trashed(_)));
            }
        }
    }

    /// The advisor's N4 (P1-02o): the joiner moved `B` into `X`, and the creator moved `X`
    /// into `B`. Both are paired through notes, and the joiner's `parent` is written onto
    /// the shared `B`: the planned registers hold a cycle. The view breaks it at the
    /// greatest `rev`, the join's write, so the creator's move stands; step 5 puts the
    /// joiner's new note in the shared `B`, and every note shows once.
    #[test]
    fn a_folder_cycle_from_the_folder_registers_plans_stably() {
        let env = ManualEnv::new(43);
        let (lb, lx, sb, sx) = (dir_id(1), dir_id(2), dir_id(11), dir_id(12));
        let mut own = at(note_in(lb, "own.md", 3, "v\n"), "X/B/own.md");
        own.parent.rev = 3;
        let local_side: Side = (
            vec![
                (lx, dir("X", 1, 0, 1, 0)),
                (lb, dir_in(lx, "B", 1, 0, 2, 1)),
            ],
            vec![
                (fid(1), at(note_in(lb, "N.md", 1, "t\n"), "B/N.md")),
                (fid(3), at(note_in(lx, "M.md", 1, "u\n"), "X/M.md")),
                (fid(5), own),
            ],
        );
        let shared_side: Side = (
            vec![
                (sb, dir("B", 1, 0, 1, 0)),
                (sx, dir_in(sb, "X", 1, 0, 2, 1)),
            ],
            vec![
                (fid(2), at(note_in(sb, "N.md", 1, "t\n"), "B/N.md")),
                (fid(4), at(note_in(sx, "M.md", 1, "u\n"), "X/M.md")),
            ],
        );
        let (plan, snap, _) = plan_folders(&env, &local_side, &shared_side);
        assert_eq!(plan.folders, BTreeMap::from([(lb, sb), (lx, sx)]));
        assert_eq!(snap.folders[&sb].parent.value, Parent::Folder(sx));
        assert_eq!(snap.folders[&sx].parent.value, Parent::Folder(sb));
        assert_eq!(snap.files[&fid(5)].parent.value, Parent::Folder(sb));
        let (view, _) = view::compute(
            &snap,
            &LocalFacts {
                case: CaseMode::Exact,
                past_gone: BTreeSet::new(),
            },
        );
        let shown: BTreeSet<&str> = view.files.values().map(VaultPath::as_str).collect();
        assert_eq!(shown, BTreeSet::from(["B/N.md", "B/X/M.md", "B/own.md"]));
        let (again, _, _) = plan_folders(&env, &local_side, &shared_side);
        assert_eq!(again.folders, plan.folders);
    }

    // -----------------------------------------------------------------------------------
    // P1-02o, the advisor's N1: folder pairs against known folder identities.

    /// `SplitMix64`.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        fn below(&mut self, n: usize) -> usize {
            usize::try_from(self.next() % n as u64).unwrap()
        }

        fn chance(&mut self, percent: u64) -> bool {
            self.next() % 100 < percent
        }
    }

    /// What a side's history did to one folder: the folder it is (one identity for each
    /// folder of the imported vault, a new one for each folder made later), and whether
    /// this side left it under another name or in another folder than it was made with.
    #[derive(Clone, Copy, Debug)]
    struct Truth {
        ident: u32,
        renamed: bool,
        moved: bool,
    }

    /// One side of a property run: its vault document as the core writes it, the truth of
    /// each folder, and each note's text.
    struct Grown {
        doc: yrs::Doc,
        folders: BTreeMap<FolderId, Truth>,
        notes: BTreeMap<FileId, String>,
    }

    /// The imported vault's folders (`name`, identity, parent's index) and notes (`name`,
    /// folder's index). Every name is its own, so a path of these names is one folder's.
    const TREE: [(&str, u32, Option<usize>); 5] = [
        ("a", 0, None),
        ("b", 1, Some(0)),
        ("g", 2, Some(1)),
        ("d", 3, None),
        ("e", 4, Some(3)),
    ];
    const TREE_NOTES: [(&str, usize); 5] = [
        ("n0.md", 0),
        ("n1.md", 1),
        ("n2.md", 2),
        ("n3.md", 4),
        ("n4.md", 3),
    ];

    /// Grows one side: it imports the subtrees under `a` and `d`, each three times in
    /// four, then renames folders to names of its own, moves folders, makes folders with
    /// names of its own, moves a note now and then, and makes each of `events` (a text
    /// made in the folder of one identity) once in two, in a random order. Every write is
    /// the core's: one transaction each, `rev` one above the document's, `base` the
    /// register's old `rev`.
    #[allow(clippy::too_many_lines, reason = "one generator")]
    fn grow(env: &ManualEnv, rng: &mut Rng, tag: char, events: &[(u32, &str)]) -> Grown {
        let doc = new_doc("vault", fresh_client(env, &StateVector::default()));
        let vd = VaultDoc::new(&doc);
        let mut g = Grown {
            doc: doc.clone(),
            folders: BTreeMap::new(),
            notes: BTreeMap::new(),
        };
        let mut ids: Vec<Option<FolderId>> = vec![None; TREE.len()];
        let mut made: BTreeMap<FolderId, (String, Parent)> = BTreeMap::new();
        {
            let mut txn = doc.transact_mut();
            vd.ensure_format(&mut txn);
            let with_a = rng.chance(75);
            let with_d = rng.chance(75);
            for (i, (name, ident, up)) in TREE.iter().enumerate() {
                let root = if i < 3 { with_a } else { with_d };
                if !root {
                    continue;
                }
                let id = FolderId::generate(env);
                ids[i] = Some(id);
                let parent = up.map_or(Parent::Root, |u| Parent::Folder(ids[u].unwrap()));
                vd.insert_folder(
                    &mut txn,
                    id,
                    &FolderRec {
                        name: Reg::user((*name).into(), 1, 0),
                        parent: Reg::user(parent, 1, 0),
                        state: FolderState::Live,
                    },
                );
                made.insert(id, ((*name).to_owned(), parent));
                g.folders.insert(
                    id,
                    Truth {
                        ident: *ident,
                        renamed: false,
                        moved: false,
                    },
                );
            }
            for (name, at) in TREE_NOTES {
                let Some(dir) = ids[at] else {
                    continue;
                };
                let snap = vd.snapshot(&txn);
                let path = view::path_in(&snap, Parent::Folder(dir), name).unwrap();
                let text = format!("{name}\n");
                let mut rec = note_in(dir, name, 1, &text);
                rec.first = Some(path);
                let id = FileId::generate(env);
                vd.insert_file(&mut txn, id, &rec);
                g.notes.insert(id, text);
            }
        }
        let mut pending: Vec<&(u32, &str)> = events.iter().filter(|_| rng.chance(50)).collect();
        let mut fresh = 0;
        let steps = rng.below(7) + pending.len();
        for _ in 0..steps {
            let snap = vd.snapshot(&doc.transact());
            let rev = snap.max_rev() + 1;
            let folders: Vec<FolderId> = snap.folders.keys().copied().collect();
            let mut txn = doc.transact_mut();
            let kind = rng.below(100);
            if kind < 25 && !pending.is_empty() {
                let (ident, text) = pending.remove(0);
                let Some((dir, _)) = g.folders.iter().find(|(_, t)| t.ident == *ident) else {
                    continue;
                };
                let name = format!("{}.md", text.trim_end());
                let path = view::path_in(&snap, Parent::Folder(*dir), &name).unwrap();
                let mut rec = note_in(*dir, &name, rev, text);
                rec.first = Some(path);
                let id = FileId::generate(env);
                vd.insert_file(&mut txn, id, &rec);
                g.notes.insert(id, (*text).to_owned());
            } else if kind < 45 && !folders.is_empty() {
                let f = folders[rng.below(folders.len())];
                fresh += 1;
                let reg = Reg::user(format!("{tag}{fresh}"), rev, snap.folders[&f].name.rev);
                vd.set_folder_name(&mut txn, f, &reg);
            } else if kind < 70 && !folders.is_empty() {
                let f = folders[rng.below(folders.len())];
                // Not into itself or a folder below it.
                let inside = |mut c: FolderId| {
                    for _ in 0..=folders.len() {
                        if c == f {
                            return true;
                        }
                        match snap.folders[&c].parent.value {
                            Parent::Folder(up) => c = up,
                            Parent::Root => return false,
                        }
                    }
                    true
                };
                let targets: Vec<Parent> = core::iter::once(Parent::Root)
                    .chain(
                        folders
                            .iter()
                            .filter(|c| !inside(**c))
                            .map(|c| Parent::Folder(*c)),
                    )
                    .filter(|t| *t != snap.folders[&f].parent.value)
                    .collect();
                if targets.is_empty() {
                    continue;
                }
                let to = targets[rng.below(targets.len())];
                let reg = Reg::user(to, rev, snap.folders[&f].parent.rev);
                vd.set_folder_parent(&mut txn, f, &reg);
            } else if kind < 85 {
                fresh += 1;
                let id = FolderId::generate(env);
                let parent = if folders.is_empty() || rng.chance(40) {
                    Parent::Root
                } else {
                    Parent::Folder(folders[rng.below(folders.len())])
                };
                vd.insert_folder(
                    &mut txn,
                    id,
                    &FolderRec {
                        name: Reg::user(format!("{tag}{fresh}"), rev, 0),
                        parent: Reg::user(parent, rev, 0),
                        state: FolderState::Live,
                    },
                );
                made.insert(id, (format!("{tag}{fresh}"), parent));
                let ident = 100 + u32::from(tag as u8) * 100 + fresh;
                g.folders.insert(
                    id,
                    Truth {
                        ident,
                        renamed: false,
                        moved: false,
                    },
                );
            } else if !folders.is_empty() && !g.notes.is_empty() {
                let notes: Vec<FileId> = g.notes.keys().copied().collect();
                let n = notes[rng.below(notes.len())];
                let to = Parent::Folder(folders[rng.below(folders.len())]);
                let rec = &snap.files[&n];
                if rec.parent.value != to {
                    vd.set_file_parent(&mut txn, n, &Reg::user(to, rev, rec.parent.rev));
                }
            }
        }
        // A folder moved away and back is where it was made.
        let snap = vd.snapshot(&doc.transact());
        for (f, truth) in &mut g.folders {
            let (name, parent) = &made[f];
            truth.renamed = snap.folders[f].name.value != *name;
            truth.moved = snap.folders[f].parent.value != *parent;
        }
        g
    }

    /// The truth of each shared folder: the folder items it stands for, one per side that
    /// joined it.
    type SharedTruth = BTreeMap<FolderId, Vec<Truth>>;

    /// Checks a plan against the truth: every folder pair joins two folders of one
    /// identity, and the plan writes a folder's `name` or `parent` only onto a folder it
    /// paired, and only where no side renamed or moved the shared folder.
    fn check_folder_plan(
        what: &str,
        local: (&Provisional, &BTreeMap<FolderId, Truth>),
        shared: (&Shared, &SharedTruth),
        plan: &JoinPlan,
        env: &ManualEnv,
    ) {
        let (provisional, l_truth) = local;
        let (sh, s_truth) = shared;
        let d = client::load(env, "vault", [sh.vault.as_slice()]).unwrap();
        let snap = VaultDoc::new(&d).snapshot(&d.transact());
        let (sview, _) = view::compute(
            &snap,
            &LocalFacts {
                case: CaseMode::Exact,
                past_gone: BTreeSet::new(),
            },
        );
        let mut items: BTreeMap<FolderId, Vec<Truth>> = BTreeMap::new();
        for (f, truth) in s_truth {
            let node = sview.folder_into.get(f).copied().unwrap_or(*f);
            items.entry(node).or_default().extend(truth.iter().copied());
        }
        for (l, s) in &plan.folders {
            let lt = l_truth[l];
            assert!(
                items[s].iter().any(|t| t.ident == lt.ident),
                "{what}: local {:?} ({lt:?}) paired with shared {:?} ({:?})",
                provisional.view.folders.get(l),
                sview.folders.get(s),
                items[s]
            );
        }
        let after = planned(sh, plan, env);
        for (s, before) in &snap.folders {
            let now = &after.folders[s];
            let l = plan.folders.iter().find(|(_, x)| *x == s).map(|(l, _)| *l);
            let renamed: fn(&Truth) -> bool = |t| t.renamed;
            let moved: fn(&Truth) -> bool = |t| t.moved;
            for (written, renamed, field) in [
                (now.name.value != before.name.value, renamed, "name"),
                (now.parent.value != before.parent.value, moved, "parent"),
            ] {
                if !written {
                    continue;
                }
                let theirs = items.get(s).into_iter().flatten().any(renamed);
                assert!(
                    l.is_some() && !theirs,
                    "{what}: the shared {field} of {:?} written over a change ({:?})",
                    sview.folders.get(s),
                    items.get(s)
                );
            }
        }
    }

    /// A side as a provisional vault, every note at its genesis.
    fn provisional_of(g: &Grown, env: &ManualEnv) -> Provisional {
        let notes = g
            .notes
            .iter()
            .map(|(id, text)| {
                let state = doc(env, text, text);
                (*id, LocalNote { state, first: None })
            })
            .collect();
        Provisional::of(&full_state(&g.doc), notes, BTreeMap::new(), env).unwrap()
    }

    /// The advisor's N1: on small folder trees with known identities, grown on three sides
    /// by renames, moves, new folders, moved notes and notes made later, every folder pair
    /// a join makes joins two folders of one identity, and no folder register it writes
    /// replaces a rename or a move made before. In half the runs the shared vault is A's
    /// with B's join in it, and C joins that. `ROBSIDIAN_FOLDER_RUNS` sets the number of
    /// runs.
    #[test]
    fn folder_pairs_join_one_folder() {
        let runs: u64 = std::env::var("ROBSIDIAN_FOLDER_RUNS")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(400);
        let mut paired_through = 0;
        for seed in 0..runs {
            let env = ManualEnv::new(0xF0_1D00 + seed);
            let mut rng = Rng(seed);
            let events: Vec<(u32, &str)> = ["e0\n", "e1\n", "e2\n", "e3\n"]
                .iter()
                .map(|text| (TREE[rng.below(TREE.len())].1, *text))
                .collect();
            let a = grow(&env, &mut rng, 'A', &events);
            let b = grow(&env, &mut rng, 'B', &events);
            let shared = Shared {
                vault: full_state(&a.doc),
                notes: a
                    .notes
                    .iter()
                    .map(|(id, t)| (*id, doc(&env, t, t)))
                    .collect(),
            };
            let s_truth: SharedTruth = a.folders.iter().map(|(f, t)| (*f, vec![*t])).collect();
            let pb = provisional_of(&b, &env);
            let plan = plan_join(&pb, &shared, CaseMode::Exact, &env).unwrap();
            check_folder_plan(
                &format!("seed {seed}, B"),
                (&pb, &b.folders),
                (&shared, &s_truth),
                &plan,
                &env,
            );
            paired_through += plan.through.len();
            if !rng.chance(50) {
                continue;
            }
            let c = grow(&env, &mut rng, 'C', &events);
            let mut truth_c = s_truth.clone();
            for (l, t) in &b.folders {
                match plan.folders.get(l) {
                    Some(s) => truth_c.get_mut(s).unwrap().push(*t),
                    None => {
                        truth_c.insert(*l, vec![*t]);
                    }
                }
            }
            let mut notes = shared.notes.clone();
            for (id, t) in &b.notes {
                notes.entry(*id).or_insert_with(|| doc(&env, t, t));
            }
            let shared2 = Shared {
                vault: client::merge([shared.vault.as_slice(), plan.vault.as_slice()]).unwrap(),
                notes,
            };
            let pc = provisional_of(&c, &env);
            let plan = plan_join(&pc, &shared2, CaseMode::Exact, &env).unwrap();
            check_folder_plan(
                &format!("seed {seed}, C"),
                (&pc, &c.folders),
                (&shared2, &truth_c),
                &plan,
                &env,
            );
            paired_through += plan.through.len();
        }
        assert!(
            runs < 100 || paired_through > usize::try_from(runs / 10).unwrap(),
            "{paired_through} pairs through notes"
        );
    }
}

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

    /// Step 4: folders by path; the others are inserted with their own ids.
    fn folders(&mut self, vd: &VaultDoc, txn: &mut yrs::TransactionMut<'_>) {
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
        for (id, path) in &left {
            if self.folder_map.contains_key(id) {
                continue;
            }
            let parent = self.planned_parent(path);
            vd.insert_folder(
                txn,
                *id,
                &FolderRec {
                    name: Reg::user(path.file_name().to_owned(), self.rev, 0),
                    parent: Reg::user(parent, self.rev, 0),
                    state: FolderState::Live,
                },
            );
            self.folder_map.insert(*id, *id);
        }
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
            if self.local_form(l) == Form::Text
                && let Some(path) =
                    view::path_in(&self.local.snapshot, rec.parent.value, &rec.name.value)
            {
                let candidates: Vec<(FileId, VaultPath)> = right
                    .iter()
                    .filter(|(s, _)| {
                        !self.taken.contains(s) && self.snap.files[s].genesis == rec.genesis
                    })
                    .cloned()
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
        },
        copies: Vec::new(),
        taken: BTreeSet::new(),
    };
    let mut txn = doc.transact_mut_with("sync");
    vd.ensure_format(&mut txn);
    p.folders(&vd, &mut txn);
    let pairs = p.match_files();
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
}

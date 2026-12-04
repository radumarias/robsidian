//! The view kept up to date from what a change touched (P1-02f; the implementation plan's
//! "Incremental vault view"). [`view::compute`] stays the definition: [`Inc::compute`]
//! gives exactly what it gives, and the vault checks that after every step in debug and
//! test builds.
//!
//! The view is kept with what it was computed from: indexes over the snapshot (each
//! file's parent, clash key, marks and `rw` ranges), the written twin groups, each file's
//! deletes read on its own, the candidates (files that show unless a clash merges them),
//! the folder level (nodes, chains, which folders show, their paths), and per sibling set
//! its members by clash key, with the clashes of a set that has one. A change invalidates
//! what its entries reach, and only that is computed again.
//!
//! The incremental path does not model folder repairs (a cycle, two folders that clash)
//! nor a merge whose group keeper is not its clash keeper. In those states, and at the step
//! after one, the view is computed whole with [`view::compute`], while the parts above are
//! still kept up to date.

#[cfg(any(test, debug_assertions))]
use core::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::FolderId;
use super::vaultdoc::{
    DelKey, Entry, FileRec, FolderRec, FolderState, Mark, Parent, Reg, Repair, Snapshot,
    rewrites_of,
};
use super::view::{self, CaseMode, LocalFacts, View, free_name, name_key};
use crate::api::{DeleteMode, FileId, FileKind, VaultPath};

#[cfg(any(test, debug_assertions))]
thread_local! {
    static CHECKS: Cell<bool> = const { Cell::new(true) };
}

/// Whether the vault checks each step against a full recompute: in debug and test builds,
/// unless this thread turned it off.
pub(crate) fn checks() -> bool {
    #[cfg(any(test, debug_assertions))]
    {
        CHECKS.with(Cell::get)
    }
    #[cfg(not(any(test, debug_assertions)))]
    {
        false
    }
}

/// Turns the checks on or off for this thread: a timing test turns them off.
#[cfg(test)]
pub(crate) fn set_checks(on: bool) {
    CHECKS.with(|c| c.set(on));
}

/// Panics when `kept`, the snapshot read entry by entry, is not `whole`, the snapshot read
/// whole. `bad` is compared as a set: a whole read lists it in the map's order.
pub(crate) fn check_snapshot(kept: &Snapshot, whole: &Snapshot) {
    let mut a = kept.bad.clone();
    let mut b = whole.bad.clone();
    a.sort();
    b.sort();
    assert!(a == b, "snapshot: bad keys differ from a whole read");
    for (id, rec) in kept.files.iter().chain(whole.files.iter()) {
        assert!(
            kept.files.get(id) == whole.files.get(id),
            "snapshot: file {id} differs from a whole read: {rec:?}"
        );
    }
    assert!(
        kept.folders == whole.folders,
        "snapshot: folders differ from a whole read"
    );
    assert!(
        kept.left_out == whole.left_out,
        "snapshot: left out differs from a whole read"
    );
    assert!(
        kept.format == whole.format,
        "snapshot: format differs from a whole read"
    );
}

/// Panics when `kept` is not `whole`, naming the first part that differs.
pub(crate) fn check_view(kept: &View, whole: &View) {
    fn first<K: Ord + Copy + core::fmt::Debug, V: PartialEq + core::fmt::Debug>(
        what: &str,
        a: &BTreeMap<K, V>,
        b: &BTreeMap<K, V>,
    ) {
        for k in a.keys().chain(b.keys()) {
            assert!(
                a.get(k) == b.get(k),
                "view: {what} of {k:?} differs from a full recompute: kept {:?}, full {:?}",
                a.get(k),
                b.get(k)
            );
        }
    }
    first("file", &kept.files, &whole.files);
    first("folder", &kept.folders, &whole.folders);
    first("merged_into", &kept.merged_into, &whole.merged_into);
    first("written_into", &kept.written_into, &whole.written_into);
    first("folder_into", &kept.folder_into, &whole.folder_into);
    first("dead", &kept.dead, &whole.dead);
    assert!(
        kept.revived == whole.revived,
        "view: revived differs from a full recompute: kept {:?}, full {:?}",
        kept.revived,
        whole.revived
    );
}

/// The ids whose view entries a step may have changed: their path, their group, their
/// deletes. `all` stands for every id.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub(crate) struct Delta {
    pub(crate) all: bool,
    pub(crate) files: BTreeSet<FileId>,
    pub(crate) folders: BTreeSet<FolderId>,
}

impl Delta {
    pub(crate) fn add(&mut self, other: &Self) {
        self.all |= other.all;
        self.files.extend(other.files.iter().copied());
        self.folders.extend(other.folders.iter().copied());
    }
}

/// A member of a sibling set.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) enum Node {
    Folder(FolderId),
    File(FileId),
}

/// A sibling set: the files and folders whose resolved parent is one folder node, or the
/// root (`None`).
type Set = Option<FolderId>;

/// A link-rewrite range an `rw` register lists: client, clock, length.
type Rewrite = (u64, u64, u64);

/// A file's deletes, each read on its own (the note's P1-02l): the settled ones, and
/// whether one still applies, with the mode of those that do.
#[derive(Clone, PartialEq, Eq, Debug)]
struct DelPart {
    settled: Vec<DelKey>,
    /// No delete applies: the entry counts as live (a resurrection).
    revived: bool,
    mode: Option<DeleteMode>,
}

fn del_part(id: FileId, rec: &FileRec, past_gone: &BTreeSet<(FileId, DelKey)>) -> DelPart {
    let settled = rec
        .deletes
        .iter()
        .filter(|(k, d)| view::settled(id, rec, **k, d, past_gone))
        .map(|(k, _)| *k)
        .collect();
    let applying: Vec<bool> = rec
        .deletes
        .iter()
        .filter(|(k, d)| view::applies(id, rec, **k, d, past_gone))
        .map(|(_, d)| d.permanent)
        .collect();
    let mode = if applying.is_empty() {
        None
    } else if applying.contains(&true) {
        Some(DeleteMode::Permanent)
    } else {
        Some(DeleteMode::Trash)
    };
    DelPart {
        settled,
        revived: applying.is_empty(),
        mode,
    }
}

/// The key two siblings clash by on this device.
fn clash_key(case: CaseMode, name: &str) -> String {
    match case {
        CaseMode::Exact => name.to_owned(),
        CaseMode::Key => name_key(name),
    }
}

/// Twin groups from marks, as [`view::groups`] makes them from a snapshot's: each member
/// that is not its group's keeper, to the keeper. A mark to an entry that is not here
/// joins nothing.
fn groups_of<'a>(
    marks: impl IntoIterator<Item = (FileId, FileId, &'a Mark)>,
    here: impl Fn(&FileId) -> bool,
) -> BTreeMap<FileId, FileId> {
    let mut parent: BTreeMap<FileId, FileId> = BTreeMap::new();
    let mut born: BTreeMap<FileId, u64> = BTreeMap::new();
    let mut note = |id: FileId, value: Option<u64>| {
        if let Some(v) = value {
            born.entry(id).and_modify(|b| *b = (*b).min(v)).or_insert(v);
        }
    };
    for (id, to, mark) in marks {
        if to == id || !here(&to) || !here(&id) {
            continue;
        }
        note(id, mark.born);
        note(to, mark.keeper_born);
        parent.entry(id).or_insert(id);
        parent.entry(to).or_insert(to);
        let (a, b) = (find(&mut parent, id), find(&mut parent, to));
        if a != b {
            parent.insert(a, b);
        }
    }
    let ids: Vec<FileId> = parent.keys().copied().collect();
    let mut members: BTreeMap<FileId, Vec<FileId>> = BTreeMap::new();
    for id in ids {
        let root = find(&mut parent, id);
        members.entry(root).or_default().push(id);
    }
    let mut out = BTreeMap::new();
    for group in members.values() {
        let Some(keeper) = group
            .iter()
            .min_by_key(|x| (born.get(x).copied().unwrap_or(u64::MAX), x.to_string()))
            .copied()
        else {
            continue;
        };
        for member in group {
            if *member != keeper {
                out.insert(*member, keeper);
            }
        }
    }
    out
}

fn find(parent: &mut BTreeMap<FileId, FileId>, x: FileId) -> FileId {
    let mut cur = x;
    loop {
        let up = parent.get(&cur).copied().unwrap_or(cur);
        if up == cur {
            return cur;
        }
        let grand = parent.get(&up).copied().unwrap_or(up);
        parent.insert(cur, grand);
        cur = grand;
    }
}

/// The folder level: what the folders give the sets, computed over the folders alone.
#[derive(Clone, Default, PartialEq, Debug)]
struct Folders {
    /// Each folder's node: itself, or the folder its merges lead to.
    node: BTreeMap<FolderId, FolderId>,
    /// Each node whose chain reaches the root: the names on it, from the root, joined by
    /// `/`. A file directly in the node has the path `prefix/name`.
    prefix: BTreeMap<FolderId, String>,
    /// The folders that show, each to its parent node.
    shown: BTreeMap<FolderId, Option<FolderId>>,
    /// `View.folders`.
    paths: BTreeMap<FolderId, VaultPath>,
    /// `View.folder_into`.
    into: BTreeMap<FolderId, FolderId>,
    /// The fixed point would repair a folder: a cycle, or two shown folders that clash.
    repair: bool,
}

impl Folders {
    fn of(
        s: &Snapshot,
        holding: &BTreeMap<FolderId, usize>,
        case: CaseMode,
        keys: &HashMap<FolderId, String>,
    ) -> Self {
        let mut out = Self::default();
        for id in s.folders.keys() {
            let node = view::resolve_folder(s, *id);
            out.node.insert(*id, node);
            if node != *id {
                out.into.insert(*id, node);
            }
        }
        let nodes: BTreeSet<FolderId> = out.node.values().copied().collect();
        for node in &nodes {
            if let Some(up) = view::chain(s, Parent::Folder(*node)) {
                let names: Vec<&str> = up
                    .iter()
                    .rev()
                    .map(|f| s.folders[f].name.value.as_str())
                    .collect();
                out.prefix.insert(*node, names.join("/"));
            }
        }
        let mark = |chain: &[FolderId], shown: &mut BTreeMap<FolderId, Option<FolderId>>| {
            for (i, f) in chain.iter().enumerate() {
                shown.insert(*f, chain.get(i + 1).copied());
            }
        };
        for (id, rec) in &s.folders {
            if rec.state == FolderState::Live
                && out.node.get(id) == Some(id)
                && let Some(up) = view::chain(s, rec.parent.value)
            {
                let mut all = vec![*id];
                all.extend(up);
                mark(&all, &mut out.shown);
            }
        }
        for (folder, n) in holding {
            if *n > 0
                && s.folders.contains_key(folder)
                && let Some(up) = view::chain(s, Parent::Folder(*folder))
            {
                mark(&up, &mut out.shown);
            }
        }
        for (id, rec) in &s.folders {
            if out.shown.contains_key(id)
                && let Some(up) = view::chain(s, rec.parent.value)
                && let Some(path) = view::path_of(s, &rec.name.value, &up)
            {
                out.paths.insert(*id, path);
            }
        }
        let mut clash: BTreeSet<(Set, String)> = BTreeSet::new();
        for (id, parent) in &out.shown {
            let key = keys
                .get(id)
                .cloned()
                .unwrap_or_else(|| clash_key(case, &s.folders[id].name.value));
            if !clash.insert((*parent, key)) {
                out.repair = true;
            }
        }
        out.repair |= !view::cycle_breaks(s).is_empty();
        out
    }

    /// The set of a file whose `parent` register is `parent`: `None` when that folder is
    /// not here or its chain does not reach the root.
    fn set_of(&self, parent: Parent) -> Option<Set> {
        match parent {
            Parent::Root => Some(None),
            Parent::Folder(f) => {
                let node = self.node.get(&f)?;
                self.prefix.contains_key(node).then_some(Some(*node))
            }
        }
    }

    /// What a file directly in folder `f` reads from the folder level.
    fn seen_from(&self, f: FolderId) -> Option<(FolderId, Option<&String>)> {
        let node = self.node.get(&f)?;
        Some((*node, self.prefix.get(node)))
    }
}

/// A set's clashes resolved over its members alone, as the fixed point resolves them.
#[derive(Clone, Default, PartialEq, Debug)]
struct Outcome {
    /// The repairs of each pass, the first pass first.
    passes: Vec<Vec<Repair>>,
    /// The final name of each file a pass renamed.
    names: BTreeMap<FileId, String>,
    /// The merges decided and not written, in order: loser, keeper, mark.
    merges: Vec<(FileId, FileId, Mark)>,
    /// Whether a rename is among the repairs: they carry the repair `rev`.
    renames: bool,
    /// A state this path does not model: a folder merge, or a merge whose group keeper is
    /// not its clash keeper. The view is computed whole meanwhile.
    whole: bool,
}

impl Outcome {
    fn ids(&self) -> impl Iterator<Item = FileId> + '_ {
        self.names
            .keys()
            .copied()
            .chain(self.merges.iter().flat_map(|(l, k, _)| [*l, *k]))
    }

    fn hidden(&self, id: FileId) -> bool {
        self.merges.iter().any(|(l, _, _)| *l == id)
    }
}

/// The view's state between changes.
#[derive(Default)]
pub(crate) struct Inc {
    /// The next compute starts from nothing and gives every id.
    fresh: bool,
    /// The last compute was whole for a state this path does not model: the next one is
    /// whole too.
    stale: bool,
    /// Set once indexed from a whole snapshot. Until then every change is read at the
    /// next prepare.
    case: Option<CaseMode>,
    // ---- indexes over the snapshot
    parent_of: HashMap<FileId, Parent>,
    by_parent: HashMap<Parent, BTreeSet<FileId>>,
    key_of: HashMap<FileId, String>,
    folder_key: HashMap<FolderId, String>,
    /// Files that carry a mark, with their marks.
    marks: BTreeMap<FileId, BTreeMap<FileId, Mark>>,
    /// Each entry a mark names, to the files whose marks name it (here or not).
    marked: BTreeMap<FileId, BTreeSet<FileId>>,
    /// The `rw` ranges each entry's registers list, by the note they name.
    rw_of: BTreeMap<Entry, Vec<(FileId, Rewrite)>>,
    rw_to: BTreeMap<FileId, BTreeSet<Entry>>,
    // ---- derived
    written: BTreeMap<FileId, FileId>,
    past_gone: BTreeSet<(FileId, DelKey)>,
    deletes: BTreeMap<FileId, DelPart>,
    /// The files whose deletes include settled ones.
    settled: BTreeSet<FileId>,
    /// Candidates, each with the `parent` it is counted under.
    cand: BTreeMap<FileId, Parent>,
    /// Candidates directly in each folder.
    holding: BTreeMap<FolderId, usize>,
    folders: Folders,
    member: HashMap<Node, (Set, String)>,
    keys: HashMap<(Set, String), BTreeSet<Node>>,
    clashing: BTreeMap<Set, BTreeSet<String>>,
    sets: HashMap<Set, BTreeSet<Node>>,
    outcomes: BTreeMap<Set, Outcome>,
    rev: u64,
    // ---- what the next compute must look at
    del_dirty: BTreeSet<FileId>,
    dirty: BTreeSet<FileId>,
    facts_dirty: BTreeSet<FileId>,
    folders_dirty: bool,
    /// Files whose written keeper changed since the last compute.
    written_changed: BTreeSet<FileId>,
}

impl Inc {
    /// The written twin groups: each member that is not its group's keeper, to the keeper.
    pub(crate) fn written(&self) -> &BTreeMap<FileId, FileId> {
        &self.written
    }

    /// The facts the last compute read.
    pub(crate) fn past_gone(&self) -> &BTreeSet<(FileId, DelKey)> {
        &self.past_gone
    }

    /// Builds the indexes from the whole snapshot when they are not built: at the first
    /// compute after the vault document was loaded. Every file's facts are then due.
    pub(crate) fn prepare(&mut self, s: &Snapshot, case: CaseMode) {
        if self.case.is_some() {
            return;
        }
        *self = Self {
            fresh: true,
            case: Some(case),
            ..Self::default()
        };
        let files: Vec<FileId> = s.files.keys().copied().collect();
        let folders: Vec<FolderId> = s.folders.keys().copied().collect();
        self.absorb(s, &files, &folders);
        self.facts_dirty.extend(files);
    }

    fn case(&self) -> CaseMode {
        self.case.unwrap_or(CaseMode::Exact)
    }

    /// Takes in the entries a change touched, after the snapshot read them again.
    pub(crate) fn absorb(&mut self, s: &Snapshot, files: &[FileId], folders: &[FolderId]) {
        if self.case.is_none() {
            return;
        }
        let case = self.case();
        let mut groups = false;
        for id in files {
            let rec = s.files.get(id);
            // Parent and clash key.
            let old_parent = self.parent_of.remove(id);
            if let Some(p) = old_parent
                && let Some(set) = self.by_parent.get_mut(&p)
            {
                set.remove(id);
                if set.is_empty() {
                    self.by_parent.remove(&p);
                }
            }
            match rec {
                Some(r) => {
                    self.parent_of.insert(*id, r.parent.value);
                    self.by_parent
                        .entry(r.parent.value)
                        .or_default()
                        .insert(*id);
                    self.key_of.insert(*id, clash_key(case, &r.name.value));
                }
                None => {
                    self.key_of.remove(id);
                }
            }
            // Marks: a carrier, or an entry a mark names, coming or going.
            let new_marks = rec.map_or_default(|r| r.marks.clone());
            let old_marks = self.marks.get(id).cloned().unwrap_or_default();
            if new_marks != old_marks || self.marked.contains_key(id) {
                groups = true;
            }
            for to in old_marks.keys() {
                if let Some(c) = self.marked.get_mut(to) {
                    c.remove(id);
                    if c.is_empty() {
                        self.marked.remove(to);
                    }
                }
            }
            for to in new_marks.keys() {
                self.marked.entry(*to).or_default().insert(*id);
            }
            if new_marks.is_empty() {
                self.marks.remove(id);
            } else {
                self.marks.insert(*id, new_marks);
            }
            self.rw(Entry::File(*id), rec.map(|r| (&r.name.rw, &r.parent.rw)));
            self.facts_dirty.insert(*id);
            self.del_dirty.insert(*id);
            self.dirty.insert(*id);
        }
        for id in folders {
            let rec = s.folders.get(id);
            match rec {
                Some(r) => {
                    self.folder_key.insert(*id, clash_key(case, &r.name.value));
                }
                None => {
                    self.folder_key.remove(id);
                }
            }
            self.rw(Entry::Folder(*id), rec.map(|r| (&r.name.rw, &r.parent.rw)));
            self.folders_dirty = true;
        }
        if groups {
            self.regroup(s);
        }
    }

    /// The `rw` ranges of `entry`'s registers, indexed again. The notes they named before
    /// and name now need their facts again.
    fn rw(&mut self, entry: Entry, regs: Option<(&Option<yrs::Any>, &Option<yrs::Any>)>) {
        let new: Vec<(FileId, Rewrite)> = regs
            .map_or_default(|(a, b)| [a, b].into_iter().flatten().flat_map(rewrites_of).collect());
        let old = self.rw_of.remove(&entry).unwrap_or_default();
        if old == new {
            if !new.is_empty() {
                self.rw_of.insert(entry, new);
            }
            return;
        }
        for (to, _) in &old {
            if let Some(e) = self.rw_to.get_mut(to) {
                e.remove(&entry);
                if e.is_empty() {
                    self.rw_to.remove(to);
                }
            }
            self.facts_dirty.insert(*to);
            self.facts_dirty
                .insert(self.written.get(to).copied().unwrap_or(*to));
        }
        for (to, _) in &new {
            self.rw_to.entry(*to).or_default().insert(entry);
            self.facts_dirty.insert(*to);
            self.facts_dirty
                .insert(self.written.get(to).copied().unwrap_or(*to));
        }
        if !new.is_empty() {
            self.rw_of.insert(entry, new);
        }
    }

    /// The written groups computed again over the carriers. Every file whose keeper
    /// changed is invalidated, and the facts of the keepers before and after.
    fn regroup(&mut self, s: &Snapshot) {
        let new = groups_of(
            self.marks
                .iter()
                .flat_map(|(id, m)| m.iter().map(move |(to, mark)| (*id, *to, mark))),
            |id| s.files.contains_key(id),
        );
        let changed: BTreeSet<FileId> = new
            .keys()
            .chain(self.written.keys())
            .filter(|id| new.get(id) != self.written.get(id))
            .copied()
            .collect();
        for id in &changed {
            for k in [self.written.get(id), new.get(id)].into_iter().flatten() {
                self.facts_dirty.insert(*k);
                self.dirty.insert(*k);
            }
            self.facts_dirty.insert(*id);
            self.del_dirty.insert(*id);
            self.dirty.insert(*id);
        }
        self.written_changed.extend(changed);
        self.written = new;
    }

    /// The files whose facts are due: their entry, document, group or `rw` ranges changed.
    pub(crate) fn take_facts_dirty(&mut self) -> BTreeSet<FileId> {
        core::mem::take(&mut self.facts_dirty)
    }

    /// The `rw` ranges that do not bring note `id` back: those that name it, and those that
    /// name a member of its written group (E7a).
    pub(crate) fn rewrites_for(&self, id: FileId) -> Vec<Rewrite> {
        let mut targets = vec![id];
        targets.extend(
            self.written
                .iter()
                .filter(|(_, k)| **k == id)
                .map(|(m, _)| *m),
        );
        let mut out = Vec::new();
        for t in targets {
            for entry in self.rw_to.get(&t).into_iter().flatten() {
                for (to, range) in self.rw_of.get(entry).into_iter().flatten() {
                    if *to == t {
                        out.push(*range);
                    }
                }
            }
        }
        out
    }

    /// Sets the deletes of `id` this device finds edited past, as the facts read them.
    pub(crate) fn set_facts(&mut self, id: FileId, keys: BTreeSet<DelKey>) {
        let old: BTreeSet<DelKey> = self
            .past_gone
            .range((id, DelKey::State)..)
            .take_while(|(f, _)| *f == id)
            .map(|(_, k)| *k)
            .collect();
        if old == keys {
            return;
        }
        for k in old {
            self.past_gone.remove(&(id, k));
        }
        for k in keys {
            self.past_gone.insert((id, k));
        }
        self.del_dirty.insert(id);
    }

    /// Adds or removes a node's membership of a set, keeping the clash keys.
    fn set_member(
        &mut self,
        node: Node,
        new: Option<(Set, String)>,
        sets_dirty: &mut BTreeSet<Set>,
    ) {
        let old = self.member.get(&node).cloned();
        for set in [old.as_ref(), new.as_ref()].into_iter().flatten() {
            if self.clashing.contains_key(&set.0) {
                sets_dirty.insert(set.0);
            }
        }
        if old == new {
            return;
        }
        if let Some((set, key)) = &old {
            if let Some(nodes) = self.keys.get_mut(&(*set, key.clone())) {
                nodes.remove(&node);
                if nodes.len() == 1
                    && let Some(c) = self.clashing.get_mut(set)
                {
                    c.remove(key);
                    if c.is_empty() {
                        self.clashing.remove(set);
                    }
                }
                if nodes.is_empty() {
                    self.keys.remove(&(*set, key.clone()));
                }
            }
            if let Some(m) = self.sets.get_mut(set) {
                m.remove(&node);
                if m.is_empty() {
                    self.sets.remove(set);
                }
            }
            sets_dirty.insert(*set);
            self.member.remove(&node);
        }
        if let Some((set, key)) = new {
            let nodes = self.keys.entry((set, key.clone())).or_default();
            nodes.insert(node);
            if nodes.len() == 2 {
                self.clashing.entry(set).or_default().insert(key.clone());
            }
            self.sets.entry(set).or_default().insert(node);
            sets_dirty.insert(set);
            self.member.insert(node, (set, key));
        }
    }

    /// Brings `view` up to date with the snapshot and the facts; returns the repairs, as
    /// [`view::compute`] orders them, and the ids whose view entries may have changed.
    pub(crate) fn compute(&mut self, s: &Snapshot, view: &mut View) -> (Vec<Repair>, Delta) {
        #[cfg(test)]
        crate::vault::testkit::probe("view computed");
        let case = self.case();
        let rev = s.max_rev() + 1;
        let mut delta = Delta::default();
        if self.fresh {
            self.fresh = false;
            *view = View::default();
            delta.all = true;
            self.folders_dirty = true;
            self.written_changed.extend(self.written.keys().copied());
        }
        self.read_deletes(s, view, &mut delta);
        let mut moved = self.count_candidates(s);
        let mut sets_dirty: BTreeSet<Set> = BTreeSet::new();
        if core::mem::take(&mut self.folders_dirty) {
            self.folder_level(s, view, &mut delta, &mut moved, &mut sets_dirty);
        }
        // Each file's set.
        for id in &moved {
            let new = self
                .cand
                .get(id)
                .and_then(|p| self.folders.set_of(*p))
                .map(|set| (set, self.key_of.get(id).cloned().unwrap_or_default()));
            self.set_member(Node::File(*id), new, &mut sets_dirty);
        }
        let written_changed = core::mem::take(&mut self.written_changed);
        let (renamed, merges_changed) = self.clashes(s, rev, &written_changed, sets_dirty);
        if merges_changed || !written_changed.is_empty() {
            self.merged_into(s, view, &mut delta);
        }
        if !written_changed.is_empty() {
            delta.files.extend(written_changed.iter().copied());
            view.written_into.clone_from(&self.written);
        }
        // Paths.
        for id in moved.iter().chain(renamed.iter()) {
            let new = self.path(s, *id);
            if view.files.get(id) != new.as_ref() {
                delta.files.insert(*id);
                match new {
                    Some(p) => {
                        view.files.insert(*id, p);
                    }
                    None => {
                        view.files.remove(id);
                    }
                }
            }
        }
        let whole = self.folders.repair || self.outcomes.values().any(|o| o.whole);
        if whole || self.stale {
            #[cfg(test)]
            crate::vault::testkit::probe(if whole {
                "view computed whole: a folder repair or a keeper switch"
            } else {
                "view computed whole: the step after"
            });
            let facts = LocalFacts {
                case,
                past_gone: self.past_gone.clone(),
            };
            let (full, full_repairs) = view::compute(s, &facts);
            diff_views(view, &full, &mut delta);
            *view = full;
            self.stale = whole;
            return (full_repairs, delta);
        }
        self.stale = false;
        (self.repairs(), delta)
    }

    /// Each changed file's deletes, read on its own: `revived`, `dead`, and the settled
    /// deletes.
    fn read_deletes(&mut self, s: &Snapshot, view: &mut View, delta: &mut Delta) {
        for id in core::mem::take(&mut self.del_dirty) {
            let new = s
                .files
                .get(&id)
                .filter(|r| r.has_deletes() && !self.written.contains_key(&id))
                .map(|r| del_part(id, r, &self.past_gone));
            if self.deletes.get(&id) == new.as_ref() {
                continue;
            }
            self.dirty.insert(id);
            delta.files.insert(id);
            if new.as_ref().is_some_and(|p| p.revived) {
                view.revived.insert(id);
            } else {
                view.revived.remove(&id);
            }
            match new.as_ref().and_then(|p| p.mode) {
                Some(mode) => {
                    view.dead.insert(id, mode);
                }
                None => {
                    view.dead.remove(&id);
                }
            }
            if new.as_ref().is_some_and(|p| !p.settled.is_empty()) {
                self.settled.insert(id);
            } else {
                self.settled.remove(&id);
            }
            match new {
                Some(p) => {
                    self.deletes.insert(id, p);
                }
                None => {
                    self.deletes.remove(&id);
                }
            }
        }
    }

    /// The candidates among the changed files, and how many each folder holds. A folder
    /// whose count goes from 0 to 1 or back makes the folder level due. Returns the files
    /// looked at: each may have moved to another set.
    fn count_candidates(&mut self, s: &Snapshot) -> BTreeSet<FileId> {
        let dirty = core::mem::take(&mut self.dirty);
        for id in &dirty {
            let new = s
                .files
                .get(id)
                .filter(|r| {
                    (!r.has_deletes() || self.deletes.get(id).is_some_and(|p| p.revived))
                        && !self.written.contains_key(id)
                })
                .map(|r| r.parent.value);
            let old = self.cand.get(id).copied();
            if old == new {
                continue;
            }
            if let Some(Parent::Folder(f)) = old {
                let n = self.holding.entry(f).or_default();
                *n -= 1;
                if *n == 0 {
                    self.holding.remove(&f);
                    self.folders_dirty = true;
                }
            }
            if let Some(Parent::Folder(f)) = new {
                let n = self.holding.entry(f).or_default();
                *n += 1;
                if *n == 1 {
                    self.folders_dirty = true;
                }
            }
            match new {
                Some(p) => {
                    self.cand.insert(*id, p);
                }
                None => {
                    self.cand.remove(id);
                }
            }
        }
        dirty
    }

    /// The folder level computed again over the folders. Files directly in a folder seen
    /// differently are added to `moved`; folders that show or stop showing change their
    /// set's members.
    fn folder_level(
        &mut self,
        s: &Snapshot,
        view: &mut View,
        delta: &mut Delta,
        moved: &mut BTreeSet<FileId>,
        sets_dirty: &mut BTreeSet<Set>,
    ) {
        let case = self.case();
        let new = Folders::of(s, &self.holding, case, &self.folder_key);
        let old = core::mem::replace(&mut self.folders, new);
        let fresh = &self.folders;
        let all: BTreeSet<FolderId> = old.node.keys().chain(fresh.node.keys()).copied().collect();
        for f in &all {
            if old.seen_from(*f) != fresh.seen_from(*f) {
                moved.extend(
                    self.by_parent
                        .get(&Parent::Folder(*f))
                        .into_iter()
                        .flatten()
                        .copied(),
                );
            }
        }
        // Against the view, not the old folder level: a whole compute may have left the
        // view with folders the folder level does not give.
        for f in view.folders.keys().chain(fresh.paths.keys()) {
            if view.folders.get(f) != fresh.paths.get(f) {
                delta.folders.insert(*f);
            }
        }
        for f in view.folder_into.keys().chain(fresh.into.keys()) {
            if view.folder_into.get(f) != fresh.into.get(f) {
                delta.folders.insert(*f);
            }
        }
        view.folders.clone_from(&fresh.paths);
        view.folder_into.clone_from(&fresh.into);
        let shown: BTreeSet<FolderId> = old
            .shown
            .keys()
            .chain(fresh.shown.keys())
            .copied()
            .collect();
        for f in shown {
            let new = self.folders.shown.get(&f).map(|parent| {
                let key = self
                    .folder_key
                    .get(&f)
                    .cloned()
                    .unwrap_or_else(|| clash_key(case, &s.folders[&f].name.value));
                (*parent, key)
            });
            self.set_member(Node::Folder(f), new, sets_dirty);
        }
    }

    /// The clashes of the sets that changed, of those that rename again when the repair
    /// `rev` moved, and of those that merge again when the written groups changed. Returns
    /// the files whose rename or merge changed, and whether a decided merge did.
    fn clashes(
        &mut self,
        s: &Snapshot,
        rev: u64,
        written_changed: &BTreeSet<FileId>,
        mut sets_dirty: BTreeSet<Set>,
    ) -> (BTreeSet<FileId>, bool) {
        for (set, o) in &self.outcomes {
            if (o.renames && rev != self.rev)
                || (!o.merges.is_empty() && !written_changed.is_empty())
            {
                sets_dirty.insert(*set);
            }
        }
        self.rev = rev;
        let mut renamed: BTreeSet<FileId> = BTreeSet::new();
        let mut merges_changed = false;
        for set in sets_dirty {
            let new = if self.clashing.contains_key(&set) {
                Some(self.resolve_set(s, set, rev))
            } else {
                None
            };
            let old = self.outcomes.get(&set);
            if old == new.as_ref() {
                continue;
            }
            for o in [old, new.as_ref()].into_iter().flatten() {
                renamed.extend(o.ids());
            }
            merges_changed |= old.map(|o| &o.merges) != new.as_ref().map(|o| &o.merges);
            match new {
                Some(o) => {
                    self.outcomes.insert(set, o);
                }
                None => {
                    self.outcomes.remove(&set);
                }
            }
        }
        (renamed, merges_changed)
    }

    /// `merged_into` computed again: the written groups with every set's decided merges.
    fn merged_into(&self, s: &Snapshot, view: &mut View, delta: &mut Delta) {
        let decided: Vec<(FileId, FileId, Mark)> = self
            .outcomes
            .values()
            .flat_map(|o| o.merges.iter().copied())
            .filter(|(l, k, _)| self.marks.get(l).is_none_or(|m| !m.contains_key(k)))
            .collect();
        let merged = groups_of(
            self.carried()
                .chain(decided.iter().map(|(l, k, m)| (*l, *k, m))),
            |id| s.files.contains_key(id),
        );
        for id in merged.keys().chain(view.merged_into.keys()) {
            if merged.get(id) != view.merged_into.get(id) {
                delta.files.insert(*id);
            }
        }
        view.merged_into = merged;
    }

    /// Every mark the carriers hold: loser, keeper, mark.
    fn carried(&self) -> impl Iterator<Item = (FileId, FileId, &Mark)> {
        self.marks
            .iter()
            .flat_map(|(id, m)| m.iter().map(move |(to, mark)| (*id, *to, mark)))
    }

    /// The repairs, in the order of [`view::compute`]: the settled deletes by file, then
    /// each pass, by set.
    fn repairs(&self) -> Vec<Repair> {
        let mut repairs: Vec<Repair> = self
            .settled
            .iter()
            .filter_map(|id| Some(Repair::Undelete(*id, self.deletes.get(id)?.settled.clone())))
            .collect();
        let passes = self
            .outcomes
            .values()
            .map(|o| o.passes.len())
            .max()
            .unwrap_or(0);
        for pass in 0..passes {
            for o in self.outcomes.values() {
                if let Some(changes) = o.passes.get(pass) {
                    repairs.extend(changes.iter().cloned());
                }
            }
        }
        repairs
    }

    /// The path of file `id` in the view: in its set, at its name or a pass's rename,
    /// unless a merge decided in its set hides it.
    fn path(&self, s: &Snapshot, id: FileId) -> Option<VaultPath> {
        let (set, _) = self.member.get(&Node::File(id))?;
        let outcome = self.outcomes.get(set);
        if outcome.is_some_and(|o| o.hidden(id)) {
            return None;
        }
        let name = outcome
            .and_then(|o| o.names.get(&id))
            .unwrap_or(&s.files.get(&id)?.name.value);
        match set {
            None => VaultPath::new(name.clone()).ok(),
            Some(node) => VaultPath::new(format!("{}/{name}", self.folders.prefix.get(node)?)).ok(),
        }
    }

    /// The fixed point of one set's clashes, over its members alone: the passes of
    /// `view::compute`'s loop as they act on this set.
    fn resolve_set(&self, s: &Snapshot, set: Set, rev: u64) -> Outcome {
        let mut pass = Pass {
            s,
            case: self.case(),
            rev,
            alive: self.sets.get(&set).cloned().unwrap_or_default(),
            files: BTreeMap::new(),
            folders: BTreeMap::new(),
        };
        let mut out = Outcome::default();
        let mut decided: Vec<(FileId, FileId, Mark)> = Vec::new();
        for _ in 0..256 {
            let Some(changes) = pass.changes() else {
                out.whole = true;
                return out;
            };
            if changes.is_empty() {
                break;
            }
            for change in &changes {
                match change {
                    Repair::FileName(id, reg) => {
                        out.names.insert(*id, reg.value.clone());
                        out.renames = true;
                    }
                    Repair::FolderName(..) => {
                        out.renames = true;
                        out.whole = true;
                    }
                    Repair::NoteMerge {
                        loser,
                        keeper,
                        mark,
                    }
                    | Repair::AttachmentMerge {
                        loser,
                        keeper,
                        mark,
                    } if !decided.iter().any(|(l, k, _)| l == loser && k == keeper) => {
                        decided.push((*loser, *keeper, *mark));
                    }
                    _ => {}
                }
                pass.apply(change);
            }
            out.passes.push(changes);
            // A merge hides its loser while its keeper, in this set, still shows: unless
            // the group the merge makes has another keeper.
            let groups = groups_of(
                self.carried().chain(
                    decided
                        .iter()
                        .filter(|(l, k, _)| self.marks.get(l).is_none_or(|m| !m.contains_key(k)))
                        .map(|(l, k, m)| (*l, *k, m)),
                ),
                |id| s.files.contains_key(id),
            );
            for (l, k, _) in &decided {
                if groups.contains_key(k) || groups.get(l) != Some(k) {
                    out.whole = true;
                    return out;
                }
                pass.alive.remove(&Node::File(*l));
            }
        }
        out.merges = decided;
        let renamed: Vec<FileId> = out.names.keys().copied().collect();
        for id in renamed {
            if out.hidden(id) {
                out.names.remove(&id);
            }
        }
        out
    }
}

/// One set's state between the passes of [`Inc::resolve_set`]: the members still shown,
/// and the entries the passes renamed so far.
struct Pass<'a> {
    s: &'a Snapshot,
    case: CaseMode,
    rev: u64,
    alive: BTreeSet<Node>,
    files: BTreeMap<FileId, FileRec>,
    folders: BTreeMap<FolderId, FolderRec>,
}

impl Pass<'_> {
    fn file(&self, id: FileId) -> &FileRec {
        self.files.get(&id).unwrap_or_else(|| &self.s.files[&id])
    }

    fn folder(&self, id: FolderId) -> &FolderRec {
        self.folders
            .get(&id)
            .unwrap_or_else(|| &self.s.folders[&id])
    }

    fn name(&self, n: Node) -> &str {
        match n {
            Node::Folder(id) => &self.folder(id).name.value,
            Node::File(id) => &self.file(id).name.value,
        }
    }

    fn rev_of(&self, n: Node) -> u64 {
        match n {
            Node::Folder(id) => self.folder(id).rev(),
            Node::File(id) => self.file(id).rev(),
        }
    }

    /// The clash order: folders first, then by `rev`, then by id.
    fn order(&self, n: Node) -> (u8, u64, String) {
        match n {
            Node::Folder(id) => (0, self.rev_of(n), id.to_string()),
            Node::File(id) => (1, self.rev_of(n), id.to_string()),
        }
    }

    /// One pass's repairs in this set, as `view::compute` makes them. `None` when two
    /// folders clash: a folder repair, not modelled here.
    fn changes(&self) -> Option<Vec<Repair>> {
        let mut groups: BTreeMap<String, Vec<Node>> = BTreeMap::new();
        for n in &self.alive {
            groups
                .entry(clash_key(self.case, self.name(*n)))
                .or_default()
                .push(*n);
        }
        let mut taken: BTreeSet<String> =
            self.alive.iter().map(|n| name_key(self.name(*n))).collect();
        let mut changes: Vec<Repair> = Vec::new();
        for group in groups.values().filter(|g| g.len() > 1) {
            let mut sorted = group.clone();
            sorted.sort_by_key(|n| self.order(*n));
            let keeper = sorted[0];
            let mut losers = sorted[1..].to_vec();
            losers.sort_by_key(|n| (self.rev_of(*n), self.order(*n).2));
            for loser in losers {
                if matches!((keeper, loser), (Node::Folder(_), Node::Folder(_))) {
                    return None;
                }
                if let Some(merge) = self.merge(keeper, loser) {
                    changes.push(merge);
                    continue;
                }
                let folder_node = matches!(loser, Node::Folder(_));
                let new = free_name(self.name(loser), folder_node, &taken);
                taken.insert(name_key(&new));
                // The link rewrites of the write it replaces stand for it (P1-08c).
                changes.push(match loser {
                    Node::Folder(id) => {
                        let old = &self.folder(id).name;
                        let mut reg = Reg::repair(new, self.rev, old.rev);
                        reg.rw.clone_from(&old.rw);
                        Repair::FolderName(id, reg)
                    }
                    Node::File(id) => {
                        let old = &self.file(id).name;
                        let mut reg = Reg::repair(new, self.rev, old.rev);
                        reg.rw.clone_from(&old.rw);
                        Repair::FileName(id, reg)
                    }
                });
            }
        }
        Some(changes)
    }

    /// The merge of `loser` into `keeper`, if they are twin files.
    fn merge(&self, keeper: Node, loser: Node) -> Option<Repair> {
        let (Node::File(k), Node::File(l)) = (keeper, loser) else {
            return None;
        };
        let mark = Mark::new(self.file(l).rev(), self.file(k).rev());
        match view::merge_kind(self.file(k), self.file(l))? {
            FileKind::Attachment => Some(Repair::AttachmentMerge {
                loser: l,
                keeper: k,
                mark,
            }),
            _ => Some(Repair::NoteMerge {
                loser: l,
                keeper: k,
                mark,
            }),
        }
    }

    /// A rename made, for the next pass.
    fn apply(&mut self, change: &Repair) {
        match change {
            Repair::FileName(id, reg) => {
                let mut rec = self.file(*id).clone();
                rec.name = reg.clone();
                self.files.insert(*id, rec);
            }
            Repair::FolderName(id, reg) => {
                let mut rec = self.folder(*id).clone();
                rec.name = reg.clone();
                self.folders.insert(*id, rec);
            }
            _ => {}
        }
    }
}

/// Adds to `delta` every id whose entries differ between two views.
fn diff_views(a: &View, b: &View, delta: &mut Delta) {
    fn keys<K: Ord + Copy, V: PartialEq>(
        x: &BTreeMap<K, V>,
        y: &BTreeMap<K, V>,
        out: &mut BTreeSet<K>,
    ) {
        for k in x.keys().chain(y.keys()) {
            if x.get(k) != y.get(k) {
                out.insert(*k);
            }
        }
    }
    keys(&a.files, &b.files, &mut delta.files);
    keys(&a.merged_into, &b.merged_into, &mut delta.files);
    keys(&a.written_into, &b.written_into, &mut delta.files);
    keys(&a.dead, &b.dead, &mut delta.files);
    for id in a.revived.symmetric_difference(&b.revived) {
        delta.files.insert(*id);
    }
    keys(&a.folders, &b.folders, &mut delta.folders);
    keys(&a.folder_into, &b.folder_into, &mut delta.folders);
}

/// An index of the view by path, kept with the view's delta: what `file_at`, `folder_at`
/// and the sibling check read without going through every entry.
#[derive(Default, Debug, PartialEq)]
pub(crate) struct ViewIndex {
    files: HashMap<FileId, VaultPath>,
    folders: HashMap<FolderId, VaultPath>,
    siblings: HashMap<(Option<VaultPath>, String), BTreeSet<Node>>,
    file_path: HashMap<VaultPath, BTreeSet<FileId>>,
    file_key: HashMap<String, BTreeSet<FileId>>,
    folder_path: HashMap<VaultPath, BTreeSet<FolderId>>,
}

/// Takes `item` out of the set at `key`, and the set out of the map once empty.
fn drop_from<K: core::hash::Hash + Eq, T: Ord>(
    map: &mut HashMap<K, BTreeSet<T>>,
    key: &K,
    item: &T,
) {
    if let Some(set) = map.get_mut(key) {
        set.remove(item);
        if set.is_empty() {
            map.remove(key);
        }
    }
}

impl ViewIndex {
    /// An index of `view`.
    pub(crate) fn of(view: &View) -> Self {
        let mut out = Self::default();
        for (id, path) in &view.files {
            out.put_file(*id, path);
        }
        for (id, path) in &view.folders {
            out.put_folder(*id, path);
        }
        out
    }

    fn put_file(&mut self, id: FileId, path: &VaultPath) {
        self.siblings
            .entry((path.parent(), name_key(path.file_name())))
            .or_default()
            .insert(Node::File(id));
        self.file_path.entry(path.clone()).or_default().insert(id);
        self.file_key
            .entry(path.key().as_str().to_owned())
            .or_default()
            .insert(id);
        self.files.insert(id, path.clone());
    }

    fn drop_file(&mut self, id: FileId) {
        let Some(path) = self.files.remove(&id) else {
            return;
        };
        drop_from(
            &mut self.siblings,
            &(path.parent(), name_key(path.file_name())),
            &Node::File(id),
        );
        drop_from(&mut self.file_key, &path.key().as_str().to_owned(), &id);
        drop_from(&mut self.file_path, &path, &id);
    }

    fn put_folder(&mut self, id: FolderId, path: &VaultPath) {
        self.siblings
            .entry((path.parent(), name_key(path.file_name())))
            .or_default()
            .insert(Node::Folder(id));
        self.folder_path.entry(path.clone()).or_default().insert(id);
        self.folders.insert(id, path.clone());
    }

    fn drop_folder(&mut self, id: FolderId) {
        let Some(path) = self.folders.remove(&id) else {
            return;
        };
        drop_from(
            &mut self.siblings,
            &(path.parent(), name_key(path.file_name())),
            &Node::Folder(id),
        );
        drop_from(&mut self.folder_path, &path, &id);
    }

    /// Brings the index to `view` for the ids in `delta`.
    pub(crate) fn update(&mut self, view: &View, delta: &Delta) {
        if delta.all {
            *self = Self::of(view);
            return;
        }
        for id in &delta.files {
            if self.files.get(id) == view.files.get(id) {
                continue;
            }
            self.drop_file(*id);
            if let Some(path) = view.files.get(id) {
                self.put_file(*id, path);
            }
        }
        for id in &delta.folders {
            if self.folders.get(id) == view.folders.get(id) {
                continue;
            }
            self.drop_folder(*id);
            if let Some(path) = view.folders.get(id) {
                self.put_folder(*id, path);
            }
        }
    }

    /// [`View::file_at`].
    pub(crate) fn file_at(&self, path: &VaultPath, case: CaseMode) -> Option<FileId> {
        match case {
            CaseMode::Exact => self.file_path.get(path)?.first().copied(),
            CaseMode::Key => self.file_key.get(path.key().as_str())?.first().copied(),
        }
    }

    /// [`View::folder_at`].
    pub(crate) fn folder_at(&self, path: &VaultPath) -> Option<FolderId> {
        self.folder_path.get(path)?.first().copied()
    }

    /// The visible entries in folder `parent` whose name has the key `key`: files first,
    /// then folders, each in id order, as `check_free` reads the view.
    pub(crate) fn siblings(&self, parent: Option<&VaultPath>, key: &str) -> Vec<Node> {
        let Some(nodes) = self.siblings.get(&(parent.cloned(), key.to_owned())) else {
            return Vec::new();
        };
        let files = nodes.iter().filter(|n| matches!(n, Node::File(_)));
        let folders = nodes.iter().filter(|n| matches!(n, Node::Folder(_)));
        files.chain(folders).copied().collect()
    }

    /// The path the index holds for a node.
    pub(crate) fn path_of(&self, node: Node) -> Option<&VaultPath> {
        match node {
            Node::File(id) => self.files.get(&id),
            Node::Folder(id) => self.folders.get(&id),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Hash;
    use crate::model::vaultdoc::{Blob, Delete, FileState};
    use crate::vault::testkit::probes;

    fn fid(n: u8) -> FileId {
        FileId::parse(&format!("00000000-0000-4000-8000-0000000000{n:02x}")).unwrap()
    }

    fn did(n: u8) -> FolderId {
        FolderId::parse(&format!("00000000-0000-4000-8000-0000000001{n:02x}")).unwrap()
    }

    fn file(name: &str, parent: Parent, rev: u64) -> FileRec {
        FileRec {
            kind: if name.to_ascii_lowercase().ends_with(".md") {
                FileKind::Note
            } else {
                FileKind::Attachment
            },
            name: Reg::user(name.into(), rev, 0),
            parent: Reg::user(parent, rev, 0),
            deletes: BTreeMap::new(),
            genesis: Some(rev * 1000 + 7),
            blob: None,
            marks: BTreeMap::new(),
            first: None,
        }
    }

    fn folder(name: &str, parent: Parent, rev: u64) -> FolderRec {
        FolderRec {
            name: Reg::user(name.into(), rev, 0),
            parent: Reg::user(parent, rev, 0),
            state: FolderState::Live,
        }
    }

    /// The entries a repair writes to.
    fn touched(repairs: &[Repair]) -> (Vec<FileId>, Vec<FolderId>) {
        let (mut files, mut folders) = (Vec::new(), Vec::new());
        for r in repairs {
            match r {
                Repair::FileName(id, _) | Repair::Undelete(id, _) => files.push(*id),
                Repair::NoteMerge { loser, .. } | Repair::AttachmentMerge { loser, .. } => {
                    files.push(*loser);
                }
                Repair::FolderName(id, _) | Repair::FolderParent(id, _) => folders.push(*id),
                Repair::FolderMerge { loser, .. } => folders.push(*loser),
            }
        }
        (files, folders)
    }

    /// A snapshot taken through changes one at a time. After each, the kept view, its
    /// repairs and its delta are checked against a full recompute.
    struct Run {
        s: Snapshot,
        inc: Inc,
        view: View,
        index: ViewIndex,
        past_gone: BTreeSet<(FileId, DelKey)>,
        case: CaseMode,
        repairs: Vec<Repair>,
    }

    impl Run {
        fn new(case: CaseMode) -> Self {
            let mut run = Self {
                s: Snapshot::default(),
                inc: Inc::default(),
                view: View::default(),
                index: ViewIndex::default(),
                past_gone: BTreeSet::new(),
                case,
                repairs: Vec::new(),
            };
            run.inc.prepare(&run.s, case);
            run.step(&[], &[], |_| {});
            run
        }

        /// Makes `change`, which touches the entries `files` and `folders`, and computes.
        /// Returns whether the view was computed whole.
        fn step(
            &mut self,
            files: &[FileId],
            folders: &[FolderId],
            change: impl FnOnce(&mut Snapshot),
        ) -> bool {
            change(&mut self.s);
            self.inc.absorb(&self.s, files, folders);
            for id in self.inc.take_facts_dirty() {
                let keys = self
                    .past_gone
                    .iter()
                    .filter(|(f, _)| *f == id)
                    .map(|(_, k)| *k)
                    .collect();
                self.inc.set_facts(id, keys);
            }
            let old = self.view.clone();
            probes();
            let (repairs, delta) = self.inc.compute(&self.s, &mut self.view);
            let whole = probes()
                .keys()
                .any(|p| p.starts_with("view computed whole"));
            let facts = LocalFacts {
                case: self.case,
                past_gone: self.past_gone.clone(),
            };
            let (full, full_repairs) = view::compute(&self.s, &facts);
            check_view(&self.view, &full);
            assert_eq!(repairs, full_repairs, "repairs");
            if !delta.all {
                let mut moved = Delta::default();
                diff_views(&old, &self.view, &mut moved);
                assert!(
                    moved.files.is_subset(&delta.files) && moved.folders.is_subset(&delta.folders),
                    "the delta {delta:?} misses changes {moved:?}: folders {:?} -> {:?}, into {:?} -> {:?}",
                    old.folders
                        .iter()
                        .map(|(i, p)| (i.to_string(), p.as_str()))
                        .collect::<Vec<_>>(),
                    self.view
                        .folders
                        .iter()
                        .map(|(i, p)| (i.to_string(), p.as_str()))
                        .collect::<Vec<_>>(),
                    old.folder_into
                        .iter()
                        .map(|(a, b)| (a.to_string(), b.to_string()))
                        .collect::<Vec<_>>(),
                    self.view
                        .folder_into
                        .iter()
                        .map(|(a, b)| (a.to_string(), b.to_string()))
                        .collect::<Vec<_>>(),
                );
            }
            self.index.update(&self.view, &delta);
            assert!(self.index == ViewIndex::of(&self.view), "the index");
            self.repairs = repairs;
            whole
        }

        /// Changes a file entry.
        fn file(&mut self, id: FileId, change: impl FnOnce(&mut FileRec)) -> bool {
            self.step(&[id], &[], |s| change(s.files.get_mut(&id).unwrap()))
        }

        /// Adds a file entry.
        fn add(&mut self, id: FileId, rec: FileRec) -> bool {
            self.step(&[id], &[], |s| {
                s.files.insert(id, rec);
            })
        }

        /// Changes a folder entry, or adds one.
        fn folder(&mut self, id: FolderId, rec: FolderRec) -> bool {
            self.step(&[], &[id], |s| {
                s.folders.insert(id, rec);
            })
        }

        /// Writes the last repairs, as the repair task does.
        fn write(&mut self) -> bool {
            let repairs = core::mem::take(&mut self.repairs);
            let (files, folders) = touched(&repairs);
            self.step(&files, &folders, |s| {
                for r in &repairs {
                    view::apply(s, r);
                }
            })
        }

        /// Sets the deletes of `id` this device finds edited past (a document changed).
        fn facts(&mut self, id: FileId, keys: &[DelKey]) -> bool {
            self.past_gone.retain(|(f, _)| *f != id);
            self.past_gone.extend(keys.iter().map(|k| (id, *k)));
            self.inc.set_facts(id, keys.iter().copied().collect());
            self.step(&[], &[], |_| {})
        }

        fn rev(&self) -> u64 {
            self.s.max_rev() + 1
        }

        fn paths(&self) -> Vec<&str> {
            let mut out: Vec<&str> = self
                .view
                .files
                .values()
                .chain(self.view.folders.values())
                .map(VaultPath::as_str)
                .collect();
            out.sort_unstable();
            out
        }
    }

    #[test]
    fn a_note_created_renamed_moved_trashed_and_restored() {
        let mut run = Run::new(CaseMode::Exact);
        let w = did(1);
        assert!(!run.folder(w, folder("Work", Parent::Root, 1)));
        assert!(!run.add(fid(1), file("a.md", Parent::Root, 2)));
        assert_eq!(run.paths(), vec!["Work", "a.md"]);
        let rev = run.rev();
        assert!(!run.file(fid(1), |r| r.name = Reg::user("b.md".into(), rev, 2)));
        let rev = run.rev();
        assert!(!run.file(fid(1), |r| r.parent = Reg::user(Parent::Folder(w), rev, 2)));
        assert_eq!(run.paths(), vec!["Work", "Work/b.md"]);
        assert!(!run.file(fid(1), |r| r.set_state(FileState::Trashed(vec![1]))));
        assert_eq!(run.paths(), vec!["Work"]);
        // Edited past its delete here: it comes back, and the delete is taken away.
        assert!(!run.facts(fid(1), &[DelKey::Client(0)]));
        assert_eq!(run.paths(), vec!["Work", "Work/b.md"]);
        assert!(run.view.revived.contains(&fid(1)));
        assert_eq!(
            run.repairs,
            vec![Repair::Undelete(fid(1), vec![DelKey::Client(0)])]
        );
        assert!(!run.write());
        assert!(run.view.revived.is_empty());
    }

    #[test]
    fn a_folder_created_renamed_moved_and_deleted_with_a_live_child() {
        let mut run = Run::new(CaseMode::Exact);
        let (a, b) = (did(1), did(2));
        run.folder(a, folder("A", Parent::Root, 1));
        run.folder(b, folder("B", Parent::Root, 2));
        run.add(fid(1), file("x.md", Parent::Folder(b), 3));
        assert_eq!(run.paths(), vec!["A", "B", "B/x.md"]);
        assert!(!run.folder(b, folder("C", Parent::Root, 4)));
        assert_eq!(run.paths(), vec!["A", "C", "C/x.md"]);
        assert!(!run.folder(b, folder("C", Parent::Folder(a), 5)));
        assert_eq!(run.paths(), vec!["A", "A/C", "A/C/x.md"]);
        let mut gone = folder("C", Parent::Folder(a), 5);
        gone.state = FolderState::Deleted;
        assert!(!run.folder(b, gone));
        assert_eq!(run.paths(), vec!["A", "A/C", "A/C/x.md"], "E12");
        assert!(!run.file(fid(1), |r| r.set_state(FileState::Trashed(vec![1]))));
        assert_eq!(
            run.paths(),
            vec!["A"],
            "a deleted folder with no live child"
        );
    }

    #[test]
    fn a_clash_and_its_repair_written() {
        let mut run = Run::new(CaseMode::Key);
        run.add(fid(1), file("Roadmap.md", Parent::Root, 1));
        assert!(!run.add(fid(2), file("roadmap.md", Parent::Root, 2)));
        assert_eq!(run.paths(), vec!["Roadmap.md", "roadmap 1.md"]);
        assert_eq!(run.repairs.len(), 1);
        // Another change moves the repair `rev`: the rename is made again at the new one.
        run.add(fid(3), file("other.md", Parent::Root, 3));
        assert!(
            matches!(&run.repairs[..], [Repair::FileName(id, reg)] if *id == fid(2) && reg.rev == 4)
        );
        assert!(!run.write());
        assert_eq!(run.repairs, Vec::new());
        assert_eq!(run.paths(), vec!["Roadmap.md", "other.md", "roadmap 1.md"]);
    }

    #[test]
    fn a_merge_decided_then_dissolved_by_a_rename() {
        let mut run = Run::new(CaseMode::Exact);
        let mut a = file("day.md", Parent::Root, 1);
        let mut b = file("day.md", Parent::Root, 2);
        a.genesis = Some(9);
        b.genesis = Some(9);
        run.add(fid(1), a);
        assert!(!run.add(fid(2), b));
        assert_eq!(run.view.merged_into.get(&fid(2)), Some(&fid(1)));
        assert_eq!(run.paths(), vec!["day.md"]);
        // Not written: a rename takes the twin out of the clash, and the group shrinks.
        let rev = run.rev();
        assert!(!run.file(fid(2), |r| r.name = Reg::user("night.md".into(), rev, 2)));
        assert!(run.view.merged_into.is_empty());
        assert_eq!(run.paths(), vec!["day.md", "night.md"]);
    }

    #[test]
    fn a_mark_that_waits_for_the_entry_it_names() {
        let mut run = Run::new(CaseMode::Exact);
        let mut b = file("b.md", Parent::Root, 2);
        b.marks.insert(fid(1), Mark::new(2, 1));
        assert!(!run.add(fid(2), b));
        assert_eq!(run.paths(), vec!["b.md"], "the mark joins nothing yet");
        assert!(run.inc.written().is_empty());
        assert!(!run.add(fid(1), file("a.md", Parent::Root, 1)));
        assert_eq!(run.inc.written().get(&fid(2)), Some(&fid(1)));
        assert_eq!(run.paths(), vec!["a.md"]);
    }

    /// A mark that joins two written groups whose keeper is another member: every member's
    /// keeper changes at once.
    #[test]
    fn a_keeper_switch_moves_the_whole_group() {
        let mut run = Run::new(CaseMode::Exact);
        for (n, name, rev) in [
            (1, "a.md", 1),
            (2, "b.md", 2),
            (3, "c.md", 3),
            (4, "d.md", 4),
        ] {
            run.add(fid(n), file(name, Parent::Root, rev));
        }
        // {c, d} kept by c; then b joins, then a.
        run.file(fid(4), |r| {
            r.marks.insert(fid(3), Mark::new(4, 3));
        });
        assert_eq!(run.paths(), vec!["a.md", "b.md", "c.md"]);
        run.file(fid(3), |r| {
            r.marks.insert(fid(2), Mark::new(3, 2));
        });
        assert_eq!(run.inc.written().get(&fid(4)), Some(&fid(2)));
        assert!(!run.file(fid(2), |r| {
            r.marks.insert(fid(1), Mark::new(2, 1));
        }));
        for n in [2, 3, 4] {
            assert_eq!(run.inc.written().get(&fid(n)), Some(&fid(1)));
        }
        assert_eq!(run.paths(), vec!["a.md"]);
    }

    #[test]
    fn a_cycle_and_a_folder_clash_are_computed_whole() {
        let mut run = Run::new(CaseMode::Exact);
        let (x, y) = (did(1), did(2));
        run.folder(x, folder("X", Parent::Root, 1));
        run.folder(y, folder("Y", Parent::Folder(x), 2));
        run.add(fid(1), file("n.md", Parent::Folder(y), 3));
        assert!(run.folder(x, folder("X", Parent::Folder(y), 4)), "a cycle");
        assert_ne!(run.repairs, Vec::new());
        assert!(run.write(), "the step after");
        assert!(!run.add(fid(2), file("m.md", Parent::Root, 6)));
        assert_eq!(run.paths(), vec!["X", "X/Y", "X/Y/n.md", "m.md"]);
        let z = did(3);
        assert!(
            run.folder(z, folder("X", Parent::Root, 7)),
            "a folder clash"
        );
        assert_eq!(run.view.folder_into.get(&z), Some(&x));
        assert!(run.write(), "the step after");
        assert!(!run.add(fid(3), file("k.md", Parent::Folder(z), 9)));
        assert_eq!(run.paths(), vec!["X", "X/Y", "X/Y/n.md", "X/k.md", "m.md"]);
    }

    /// A small deterministic generator, as in the view's tests.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (z ^ (z >> 31)) % n
        }

        fn pick<T: Copy>(&mut self, items: &[T]) -> T {
            items[usize::try_from(self.below(items.len() as u64)).unwrap()]
        }
    }

    /// Random changes to a small vault, one at a time, each checked against a full
    /// recompute: entries created, renamed, moved, deleted and brought back; folders made,
    /// moved into cycles and clashes; marks, some naming entries not here yet; facts; and
    /// the repairs written now and then.
    #[test]
    #[allow(clippy::too_many_lines, reason = "one generator")]
    fn random_changes_match_a_full_recompute() {
        let names = ["a.md", "A.md", "b.md", "a 1.md", "p.png", "P.png", "q.png"];
        let dirs = ["X", "x", "Y", "Z"];
        let hashes: Vec<Hash> = (0u8..2).map(|i| Hash::of(&[i])).collect();
        let mut whole = 0;
        let mut steps = 0;
        for seed in 0..400u64 {
            let mut rng = Rng(seed);
            let case = if rng.below(2) == 0 {
                CaseMode::Exact
            } else {
                CaseMode::Key
            };
            let mut run = Run::new(case);
            let files: Vec<FileId> = (1..=8).map(fid).collect();
            let folders: Vec<FolderId> = (1..=4).map(did).collect();
            for _ in 0..40 {
                let rev = run.rev();
                let parents: Vec<Parent> = folders
                    .iter()
                    .map(|f| Parent::Folder(*f))
                    .chain([Parent::Root, Parent::Root])
                    .collect();
                let id = rng.pick(&files);
                let here = run.s.files.contains_key(&id);
                steps += 1;
                let went_whole = match rng.below(12) {
                    0 | 1 if !here => {
                        let name = rng.pick(&names);
                        let mut rec = file(name, rng.pick(&parents), rev);
                        rec.genesis = Some(rng.below(2));
                        if rec.kind == FileKind::Attachment {
                            rec.blob = Some(Blob::after(None, rng.pick(&hashes), 1));
                        }
                        run.add(id, rec)
                    }
                    0..=2 if here => {
                        let name = rng.pick(&names).to_owned();
                        run.file(id, |r| r.name = Reg::user(name, rev, r.name.rev))
                    }
                    3 if here => {
                        let p = rng.pick(&parents);
                        run.file(id, |r| r.parent = Reg::user(p, rev, r.parent.rev))
                    }
                    4 if here => {
                        let key = DelKey::Client(rng.below(2));
                        let permanent = rng.below(2) == 0;
                        run.file(id, |r| {
                            let d = match &r.blob {
                                Some(b) => Delete::of_bytes(permanent, Some(b), b.hash),
                                None => Delete::new(permanent, vec![1]),
                            };
                            r.deletes.insert(key, d);
                        })
                    }
                    5 if here => {
                        let keys: Vec<DelKey> = run.s.files[&id]
                            .deletes
                            .keys()
                            .copied()
                            .filter(|_| rng.below(2) == 0)
                            .collect();
                        run.facts(id, &keys)
                    }
                    6 if here => {
                        let to = rng.pick(&files);
                        let mark = Mark::new(rev, rng.below(rev));
                        run.file(id, |r| {
                            if to != id {
                                r.marks.insert(to, mark);
                            }
                        })
                    }
                    7 if here => {
                        let h = rng.pick(&hashes);
                        run.file(id, |r| {
                            if r.blob.is_some() {
                                r.blob = Some(Blob::after(r.blob.as_ref(), h, 1));
                            }
                        })
                    }
                    8 | 9 => {
                        let f = rng.pick(&folders);
                        let mut rec = run
                            .s
                            .folders
                            .get(&f)
                            .cloned()
                            .unwrap_or_else(|| folder(rng.pick(&dirs), Parent::Root, rev));
                        match rng.below(4) {
                            0 => rec.name = Reg::user(rng.pick(&dirs).into(), rev, rec.name.rev),
                            1 => {
                                let p = rng.pick(&parents);
                                rec.parent = Reg::user(p, rev, rec.parent.rev);
                            }
                            2 => rec.state = FolderState::Deleted,
                            _ => rec.state = FolderState::Live,
                        }
                        run.folder(f, rec)
                    }
                    _ => run.write(),
                };
                whole += usize::from(went_whole);
            }
        }
        // Most steps take the incremental path.
        assert!(whole * 4 < steps, "{whole} of {steps} steps computed whole");
    }
}

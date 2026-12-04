//! The view (the note's "The view" and "When a clash is merged"): paths computed from the
//! vault document, the same on every device with the same state and case mode, and the
//! repairs that take it to its fixed point.

use std::collections::{BTreeMap, BTreeSet};

use super::FolderId;
use super::vaultdoc::{DelKey, Delete, FileRec, FolderState, Mark, Parent, Reg, Repair, Snapshot};
use crate::api::DeleteMode;
use crate::api::{FileId, FileKind, StorageCaps, VaultPath};

/// How names clash on this device's storage.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CaseMode {
    /// Names clash only when equal.
    Exact,
    /// Names clash when their keys (NFC plus case folding) are equal.
    Key,
}

impl CaseMode {
    pub(crate) fn of(caps: &StorageCaps) -> Self {
        if caps.case_sensitive && caps.normalization_sensitive {
            Self::Exact
        } else {
            Self::Key
        }
    }
}

/// What the view needs that is not in the vault document.
#[derive(Clone, Debug)]
pub(crate) struct LocalFacts {
    pub(crate) case: CaseMode,
    /// Deletes of notes whose stored document has edits past that delete's `gone`.
    pub(crate) past_gone: BTreeSet<(FileId, DelKey)>,
}

/// Paths of the visible entries, and where merged entries went.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(crate) struct View {
    pub(crate) files: BTreeMap<FileId, VaultPath>,
    pub(crate) folders: BTreeMap<FolderId, VaultPath>,
    /// Each member of a twin group that is not its keeper, to the keeper: the groups the
    /// written marks make with the merges the fixed point decided. A member stands for its
    /// keeper.
    pub(crate) merged_into: BTreeMap<FileId, FileId>,
    /// The same for the groups the written marks alone make: where a member's text goes.
    pub(crate) written_into: BTreeMap<FileId, FileId>,
    /// Each merged folder to its keeper.
    pub(crate) folder_into: BTreeMap<FolderId, FolderId>,
    /// Trashed or deleted entries the view counts as live (resurrections), written back or
    /// not: they keep their files even while they show nowhere (their folder has not
    /// arrived).
    pub(crate) revived: BTreeSet<FileId>,
    /// Each entry that a delete still hides (not a twin group's member), with its mode:
    /// for good when one of the deletes that apply is for good, else to the trash.
    pub(crate) dead: BTreeMap<FileId, DeleteMode>,
}

impl View {
    /// The visible file at `path`, by exact name or by key.
    pub(crate) fn file_at(&self, path: &VaultPath, case: CaseMode) -> Option<FileId> {
        match case {
            CaseMode::Exact => self.files.iter().find(|(_, p)| *p == path),
            CaseMode::Key => {
                let key = path.key();
                self.files.iter().find(|(_, p)| p.key() == key)
            }
        }
        .map(|(id, _)| *id)
    }

    /// The visible folder at `path`, exactly.
    pub(crate) fn folder_at(&self, path: &VaultPath) -> Option<FolderId> {
        self.folders
            .iter()
            .find(|(_, p)| *p == path)
            .map(|(id, _)| *id)
    }

    /// The keeper of the twin group `id` is in: `id` itself unless it is a member.
    pub(crate) fn resolve(&self, id: FileId) -> FileId {
        self.merged_into.get(&id).copied().unwrap_or(id)
    }

    /// The keeper of the group the written marks put `id` in, whose document holds its
    /// text once both are here.
    pub(crate) fn written(&self, id: FileId) -> FileId {
        self.written_into.get(&id).copied().unwrap_or(id)
    }
}

/// The key of one name segment.
pub(crate) fn name_key(name: &str) -> String {
    VaultPath::new(name).map_or_else(|_| name.to_lowercase(), |p| p.key().as_str().to_owned())
}

/// The first `stem N.ext` (or `name N` for a folder) whose key is not in `taken`.
pub(crate) fn free_name(name: &str, folder: bool, taken: &BTreeSet<String>) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if !folder && dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    };
    // `taken` is finite, so one of its length + 1 candidates is free.
    (1..=taken.len() + 1)
        .map(|n| format!("{stem} {n}{ext}"))
        .find(|candidate| !taken.contains(&name_key(candidate)))
        .unwrap_or_default()
}

/// `stem (conflict YYYY-MM-DD).ext` for a file name.
pub(crate) fn conflict_name(name: &str, suffix: &str) -> String {
    match name.rfind('.') {
        Some(dot) if dot > 0 => format!("{} {suffix}{}", &name[..dot], &name[dot..]),
        _ => format!("{name} {suffix}"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Node {
    Folder(FolderId),
    File(FileId),
}

/// The folder `id` stands for: its `into`, followed to the end; in a loop of merges, the
/// member with the smallest `(rev, id)`.
pub(crate) fn resolve_folder(s: &Snapshot, id: FolderId) -> FolderId {
    let mut seen: Vec<FolderId> = Vec::new();
    let mut cur = id;
    loop {
        match s.folders.get(&cur).map(|f| f.state) {
            Some(FolderState::Merged(into)) if s.folders.contains_key(&into) => {
                if let Some(at) = seen.iter().position(|x| *x == cur) {
                    // A loop of merges: its smallest (rev, id) member is live.
                    return seen[at..]
                        .iter()
                        .copied()
                        .min_by_key(|x| (s.folders[x].rev(), *x))
                        .unwrap_or(cur);
                }
                seen.push(cur);
                cur = into;
            }
            _ => return cur,
        }
    }
}

/// The root of `x` in a union-find forest, halving the path on the way.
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

/// Twin groups (the note's "Twin groups"): files joined by marks, in either direction,
/// directly or through other files. Returns each member that is not its group's keeper,
/// mapped to the keeper. A mark to an entry not in `s` joins nothing yet. The keeper is
/// the member with the smallest `(born, id)`, ids compared as their canonical strings; a
/// member's `born` comes from the marks that join it (the smallest, should two differ),
/// and an unknown one orders after every known one.
pub(crate) fn groups(s: &Snapshot) -> BTreeMap<FileId, FileId> {
    let mut parent: BTreeMap<FileId, FileId> = BTreeMap::new();
    let mut born: BTreeMap<FileId, u64> = BTreeMap::new();
    let mut note = |id: FileId, value: Option<u64>| {
        if let Some(v) = value {
            born.entry(id).and_modify(|b| *b = (*b).min(v)).or_insert(v);
        }
    };
    for (id, rec) in &s.files {
        for (to, mark) in &rec.marks {
            if to == id || !s.files.contains_key(to) {
                continue;
            }
            note(*id, mark.born);
            note(*to, mark.keeper_born);
            parent.entry(*id).or_insert(*id);
            parent.entry(*to).or_insert(*to);
            let (a, b) = (find(&mut parent, *id), find(&mut parent, *to));
            if a != b {
                parent.insert(a, b);
            }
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

fn folder_is_node(s: &Snapshot, id: FolderId) -> bool {
    resolve_folder(s, id) == id
}

/// A folder node's parent node, `None` for the root. `Err` for a parent not known yet.
fn parent_node(s: &Snapshot, parent: Parent) -> Result<Option<FolderId>, ()> {
    match parent {
        Parent::Root => Ok(None),
        Parent::Folder(p) if s.folders.contains_key(&p) => Ok(Some(resolve_folder(s, p))),
        Parent::Folder(_) => Err(()),
    }
}

/// The folder each cycle breaks at: its greatest `(rev, id)`.
pub(crate) fn cycle_breaks(s: &Snapshot) -> BTreeSet<FolderId> {
    let nodes: Vec<FolderId> = s
        .folders
        .keys()
        .copied()
        .filter(|id| folder_is_node(s, *id))
        .collect();
    let mut breaks: BTreeSet<FolderId> = BTreeSet::new();
    let mut done: BTreeSet<FolderId> = BTreeSet::new();
    for start in nodes {
        let mut path: Vec<FolderId> = Vec::new();
        let mut cur = Some(start);
        while let Some(f) = cur {
            if done.contains(&f) {
                break;
            }
            if let Some(at) = path.iter().position(|x| *x == f) {
                let cycle = &path[at..];
                if let Some(worst) = cycle
                    .iter()
                    .copied()
                    .max_by_key(|x| (s.folders[x].rev(), *x))
                {
                    breaks.insert(worst);
                }
                break;
            }
            path.push(f);
            cur = parent_node(s, s.folders[&f].parent.value).ok().flatten();
        }
        done.extend(path);
    }
    breaks
}

/// Breaks every folder cycle at its greatest `(rev, id)`. Returns whether it changed
/// anything.
fn break_cycles(s: &mut Snapshot, rev: u64, repairs: &mut Vec<Repair>) -> bool {
    let breaks = cycle_breaks(s);
    for id in &breaks {
        let rec = s.folders.get_mut(id).expect("a node");
        let mut reg = Reg::repair(Parent::Root, rev, rec.parent.rev);
        // The link rewrites of the write it replaces stand for it (P1-08c).
        reg.rw.clone_from(&rec.parent.rw);
        rec.parent = reg.clone();
        repairs.push(Repair::FolderParent(*id, reg));
    }
    !breaks.is_empty()
}

/// The chain of folder nodes from `parent` to the root, or `None` when a parent is not
/// known yet or the chain does not end.
pub(crate) fn chain(s: &Snapshot, parent: Parent) -> Option<Vec<FolderId>> {
    let mut out = Vec::new();
    let mut cur = parent_node(s, parent).ok()?;
    while let Some(f) = cur {
        if out.contains(&f) || out.len() > s.folders.len() {
            return None;
        }
        out.push(f);
        cur = parent_node(s, s.folders[&f].parent.value).ok()?;
    }
    Some(out)
}

struct Visible {
    folders: BTreeMap<FolderId, Option<FolderId>>,
    files: BTreeMap<FileId, Option<FolderId>>,
}

fn visible(s: &Snapshot) -> Visible {
    let mut folders: BTreeMap<FolderId, Option<FolderId>> = BTreeMap::new();
    let mark = |chain: &[FolderId], folders: &mut BTreeMap<FolderId, Option<FolderId>>| {
        for (i, f) in chain.iter().enumerate() {
            folders.insert(*f, chain.get(i + 1).copied());
        }
    };
    for (id, rec) in &s.folders {
        if rec.state == FolderState::Live
            && folder_is_node(s, *id)
            && let Some(up) = chain(s, rec.parent.value)
        {
            let mut all = vec![*id];
            all.extend(up);
            mark(&all, &mut folders);
        }
    }
    // A member's own deletes, `name` and `parent` are not read: its group shows as its
    // keeper.
    let members = groups(s);
    let mut files = BTreeMap::new();
    for (id, rec) in &s.files {
        if !rec.has_deletes()
            && !members.contains_key(id)
            && let Some(up) = chain(s, rec.parent.value)
        {
            mark(&up, &mut folders);
            files.insert(*id, up.first().copied());
        }
    }
    Visible { folders, files }
}

fn rev_of(s: &Snapshot, node: Node) -> u64 {
    match node {
        Node::Folder(id) => s.folders[&id].rev(),
        Node::File(id) => s.files[&id].rev(),
    }
}

fn name_of(s: &Snapshot, node: Node) -> &str {
    match node {
        Node::Folder(id) => &s.folders[&id].name.value,
        Node::File(id) => &s.files[&id].name.value,
    }
}

/// The ordering key of a clash member: folders first, then `(rev, id)` with ids compared
/// as their canonical strings.
fn order(s: &Snapshot, node: Node) -> (u8, u64, String) {
    match node {
        Node::Folder(id) => (0, rev_of(s, node), id.to_string()),
        Node::File(id) => (1, rev_of(s, node), id.to_string()),
    }
}

fn untouched(rec: &FileRec) -> bool {
    rec.name.base == 0 && rec.parent.base == 0
}

pub(crate) fn merge_kind(keeper: &FileRec, loser: &FileRec) -> Option<FileKind> {
    if !untouched(keeper) || !untouched(loser) || keeper.kind != loser.kind {
        return None;
    }
    match keeper.kind {
        FileKind::Attachment => (keeper.blob.as_ref().map(|b| b.hash)
            == loser.blob.as_ref().map(|b| b.hash)
            && keeper.blob.is_some())
        .then_some(FileKind::Attachment),
        _ => {
            (keeper.genesis.is_some() && keeper.genesis == loser.genesis).then_some(FileKind::Note)
        }
    }
}

/// Resolves clashes among visible siblings. Returns whether it changed anything.
fn resolve_clashes(s: &mut Snapshot, case: CaseMode, rev: u64, repairs: &mut Vec<Repair>) -> bool {
    let vis = visible(s);
    let mut siblings: BTreeMap<Option<FolderId>, Vec<Node>> = BTreeMap::new();
    for (id, parent) in &vis.folders {
        siblings.entry(*parent).or_default().push(Node::Folder(*id));
    }
    for (id, parent) in &vis.files {
        siblings.entry(*parent).or_default().push(Node::File(*id));
    }
    let mut changes: Vec<Repair> = Vec::new();
    for members in siblings.values() {
        let group_key = |n: Node| match case {
            CaseMode::Exact => name_of(s, n).to_owned(),
            CaseMode::Key => name_key(name_of(s, n)),
        };
        let mut groups: BTreeMap<String, Vec<Node>> = BTreeMap::new();
        for n in members {
            groups.entry(group_key(*n)).or_default().push(*n);
        }
        let mut taken: BTreeSet<String> =
            members.iter().map(|n| name_key(name_of(s, *n))).collect();
        for group in groups.values().filter(|g| g.len() > 1) {
            let mut sorted = group.clone();
            sorted.sort_by_key(|n| order(s, *n));
            let keeper = sorted[0];
            let mut losers = sorted[1..].to_vec();
            losers.sort_by_key(|n| (rev_of(s, *n), order(s, *n).2));
            for loser in losers {
                let merge = match (keeper, loser) {
                    (Node::Folder(k), Node::Folder(l)) => Some(Repair::FolderMerge {
                        loser: l,
                        keeper: k,
                    }),
                    (Node::File(k), Node::File(l)) => {
                        // Both are untouched, so each `rev` is the one it was created at:
                        // its `born`, and the clash order is the groups' order.
                        let mark = Mark::new(s.files[&l].rev(), s.files[&k].rev());
                        match merge_kind(&s.files[&k], &s.files[&l]) {
                            Some(FileKind::Attachment) => Some(Repair::AttachmentMerge {
                                loser: l,
                                keeper: k,
                                mark,
                            }),
                            Some(_) => Some(Repair::NoteMerge {
                                loser: l,
                                keeper: k,
                                mark,
                            }),
                            None => None,
                        }
                    }
                    _ => None,
                };
                if let Some(merge) = merge {
                    changes.push(merge);
                    continue;
                }
                let folder = matches!(loser, Node::Folder(_));
                let new = free_name(name_of(s, loser), folder, &taken);
                taken.insert(name_key(&new));
                // The link rewrites of the write it replaces stand for it (P1-08c).
                changes.push(match loser {
                    Node::Folder(id) => {
                        let old = &s.folders[&id].name;
                        let mut reg = Reg::repair(new, rev, old.rev);
                        reg.rw.clone_from(&old.rw);
                        Repair::FolderName(id, reg)
                    }
                    Node::File(id) => {
                        let old = &s.files[&id].name;
                        let mut reg = Reg::repair(new, rev, old.rev);
                        reg.rw.clone_from(&old.rw);
                        Repair::FileName(id, reg)
                    }
                });
            }
        }
    }
    for change in &changes {
        apply(s, change);
    }
    let any = !changes.is_empty();
    repairs.extend(changes);
    any
}

/// Applies a repair to a snapshot, as writing it would.
pub(crate) fn apply(s: &mut Snapshot, repair: &Repair) {
    match repair {
        Repair::FileName(id, reg) => {
            if let Some(rec) = s.files.get_mut(id) {
                rec.name = reg.clone();
            }
        }
        Repair::FolderName(id, reg) => {
            if let Some(rec) = s.folders.get_mut(id) {
                rec.name = reg.clone();
            }
        }
        Repair::FolderParent(id, reg) => {
            if let Some(rec) = s.folders.get_mut(id) {
                rec.parent = reg.clone();
            }
        }
        Repair::FolderMerge { loser, keeper } => {
            if let Some(rec) = s.folders.get_mut(loser) {
                rec.state = FolderState::Merged(*keeper);
            }
        }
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
            if let Some(rec) = s.files.get_mut(loser) {
                rec.marks.entry(*keeper).or_insert(*mark);
            }
        }
        Repair::Undelete(id, keys) => {
            if let Some(rec) = s.files.get_mut(id) {
                for k in keys {
                    rec.deletes.remove(k);
                }
            }
        }
    }
}

/// Whether delete `key` of entry `id` still deletes it (the note's "applies"): for an entry
/// held as bytes, its `blob` is the version the delete names (a `gone` that is not a hash
/// names none, so the entry errs toward showing; no flow writes one); for a note, this
/// device's document has no item past its `gone` (`facts.past_gone`).
pub(crate) fn applies(
    id: FileId,
    rec: &FileRec,
    key: DelKey,
    d: &Delete,
    past_gone: &BTreeSet<(FileId, DelKey)>,
) -> bool {
    match &rec.blob {
        Some(blob) => d.names(blob),
        None => !past_gone.contains(&(id, key)),
    }
}

/// Whether delete `key` can never apply again, and so is taken away: a note's as soon as
/// it does not apply (items never leave a state vector); an entry held as bytes' when its
/// `blob` proves it descends from the version the delete names ([`Delete::settled_by`]).
/// A delete that waits for the change it saw (E34d), or names a version that lost the
/// `blob` register, never settles and stays.
pub(crate) fn settled(
    id: FileId,
    rec: &FileRec,
    key: DelKey,
    d: &Delete,
    past_gone: &BTreeSet<(FileId, DelKey)>,
) -> bool {
    match &rec.blob {
        Some(blob) => d.settled_by(blob),
        None => past_gone.contains(&(id, key)),
    }
}

/// The path an entry's `name` and `parent` give, through its folders whatever their
/// state (a tombstone's path). `None` when a folder is not known yet or the chain does
/// not end.
pub(crate) fn path_in(s: &Snapshot, parent: Parent, name: &str) -> Option<VaultPath> {
    let mut segments = vec![name.to_owned()];
    let mut cur = parent;
    for _ in 0..=s.folders.len() {
        match cur {
            Parent::Root => {
                segments.reverse();
                return VaultPath::new(segments.join("/")).ok();
            }
            Parent::Folder(f) => {
                let rec = s.folders.get(&f)?;
                segments.push(rec.name.value.clone());
                cur = rec.parent.value;
            }
        }
    }
    None
}

pub(crate) fn path_of(s: &Snapshot, name: &str, up: &[FolderId]) -> Option<VaultPath> {
    let mut parts: Vec<&str> = up
        .iter()
        .rev()
        .map(|f| s.folders[f].name.value.as_str())
        .collect();
    parts.push(name);
    VaultPath::new(parts.join("/")).ok()
}

/// The view and the repairs that reach its fixed point. Every repair carries
/// `rev = max_rev + 1` and `base` = the register's previous `rev`.
pub(crate) fn compute(snapshot: &Snapshot, facts: &LocalFacts) -> (View, Vec<Repair>) {
    let mut s = snapshot.clone();
    let rev = snapshot.max_rev() + 1;
    let mut repairs = Vec::new();
    let written = groups(snapshot);
    let mut revived = BTreeSet::new();
    let mut dead = BTreeMap::new();
    for (id, rec) in &mut s.files {
        // A member's deletes are not read, so none is taken away for it: its edits go to
        // its keeper, whose own deletes decide.
        if written.contains_key(id) || !rec.has_deletes() {
            continue;
        }
        // Each delete is read on its own (P1-02l): the settled ones are taken away, also
        // while another delete keeps the entry hidden; the entry comes back when none of
        // them applies.
        let settled: Vec<DelKey> = rec
            .deletes
            .iter()
            .filter(|(k, d)| settled(*id, rec, **k, d, &facts.past_gone))
            .map(|(k, _)| *k)
            .collect();
        if !settled.is_empty() {
            repairs.push(Repair::Undelete(*id, settled));
        }
        let applying: Vec<bool> = rec
            .deletes
            .iter()
            .filter(|(k, d)| applies(*id, rec, **k, d, &facts.past_gone))
            .map(|(_, d)| d.permanent)
            .collect();
        if applying.is_empty() {
            rec.deletes.clear();
            revived.insert(*id);
        } else {
            let mode = if applying.contains(&true) {
                DeleteMode::Permanent
            } else {
                DeleteMode::Trash
            };
            dead.insert(*id, mode);
        }
    }
    for _ in 0..256 {
        if break_cycles(&mut s, rev, &mut repairs) {
            continue;
        }
        if !resolve_clashes(&mut s, facts.case, rev, &mut repairs) {
            break;
        }
    }
    let vis = visible(&s);
    let mut view = View::default();
    for (id, rec) in &s.folders {
        if vis.folders.contains_key(id)
            && let Some(up) = chain(&s, rec.parent.value)
            && let Some(path) = path_of(&s, &rec.name.value, &up)
        {
            view.folders.insert(*id, path);
        }
        let to = resolve_folder(&s, *id);
        if to != *id {
            view.folder_into.insert(*id, to);
        }
    }
    for (id, rec) in &s.files {
        if vis.files.contains_key(id)
            && let Some(up) = chain(&s, rec.parent.value)
            && let Some(path) = path_of(&s, &rec.name.value, &up)
        {
            view.files.insert(*id, path);
        }
    }
    view.merged_into = groups(&s);
    view.written_into = written;
    view.revived = revived;
    view.dead = dead;
    (view, repairs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Hash;
    use crate::model::vaultdoc::{Blob, FileState, FolderRec};

    fn fid(n: u8) -> FileId {
        FileId::parse(&format!("00000000-0000-4000-8000-0000000000{n:02x}")).unwrap()
    }

    fn did(n: u8) -> FolderId {
        FolderId::parse(&format!("00000000-0000-4000-8000-0000000001{n:02x}")).unwrap()
    }

    fn file(name: &str, parent: Parent, rev: u64, base: u64) -> FileRec {
        FileRec {
            kind: if name.to_ascii_lowercase().ends_with(".md") {
                FileKind::Note
            } else {
                FileKind::Attachment
            },
            name: Reg::user(name.into(), rev, base),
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

    fn facts(case: CaseMode) -> LocalFacts {
        LocalFacts {
            case,
            past_gone: BTreeSet::new(),
        }
    }

    fn paths(view: &View) -> Vec<&str> {
        let mut out: Vec<&str> = view
            .files
            .values()
            .chain(view.folders.values())
            .map(VaultPath::as_str)
            .collect();
        out.sort_unstable();
        out
    }

    #[test]
    fn e04_clash_renames_the_later_entry() {
        let mut s = Snapshot::default();
        // f:a renamed onto Roadmap.md at rev 9 (base 3); f:r created there at rev 7.
        s.files
            .insert(fid(0xa), file("Roadmap.md", Parent::Root, 9, 3));
        s.files.get_mut(&fid(0xa)).unwrap().parent = Reg::user(Parent::Root, 3, 0);
        s.files
            .insert(fid(0xf), file("Roadmap.md", Parent::Root, 7, 0));
        let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!(
            repairs,
            vec![Repair::FileName(
                fid(0xa),
                Reg::repair("Roadmap 1.md".into(), 10, 9)
            )]
        );
        assert_eq!(view.files[&fid(0xf)].as_str(), "Roadmap.md");
        assert_eq!(view.files[&fid(0xa)].as_str(), "Roadmap 1.md");
        // Written back, the view needs nothing more.
        let mut written = s.clone();
        apply(&mut written, &repairs[0]);
        assert_eq!(
            compute(&written, &facts(CaseMode::Exact)),
            (view, Vec::new())
        );
    }

    #[test]
    fn e05_twins_merge_in_the_view() {
        let mut s = Snapshot::default();
        let daily = did(1);
        s.folders.insert(daily, folder("Daily", Parent::Root, 1));
        let mut a = file("2026-12-02.md", Parent::Folder(daily), 4, 0);
        let mut b = file("2026-12-02.md", Parent::Folder(daily), 6, 0);
        a.genesis = Some(99);
        b.genesis = Some(99);
        s.files.insert(fid(0xda), a);
        s.files.insert(fid(0xdb), b);
        let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!(
            repairs,
            vec![Repair::NoteMerge {
                loser: fid(0xdb),
                keeper: fid(0xda),
                mark: Mark::new(6, 4),
            }]
        );
        assert_eq!(view.merged_into[&fid(0xdb)], fid(0xda));
        assert_eq!(paths(&view), vec!["Daily", "Daily/2026-12-02.md"]);
    }

    #[test]
    fn e10_cycle_broken_at_the_greatest_rev() {
        let mut s = Snapshot::default();
        let (x, y) = (did(0xa), did(0xb));
        s.folders.insert(x, folder("X", Parent::Folder(y), 2));
        s.folders.get_mut(&x).unwrap().parent = Reg::user(Parent::Folder(y), 11, 2);
        s.folders.insert(y, folder("Y", Parent::Folder(x), 3));
        s.folders.get_mut(&y).unwrap().parent = Reg::user(Parent::Folder(x), 10, 3);
        let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!(
            repairs,
            vec![Repair::FolderParent(x, Reg::repair(Parent::Root, 12, 11))]
        );
        assert_eq!(paths(&view), vec!["X", "X/Y"]);
    }

    #[test]
    fn e11_twin_folders_merge() {
        let mut s = Snapshot::default();
        let (pa, pb) = (did(0xa), did(0xb));
        s.folders.insert(pa, folder("Projects", Parent::Root, 5));
        s.folders.insert(pb, folder("Projects", Parent::Root, 6));
        s.files
            .insert(fid(0xa), file("a.md", Parent::Folder(pa), 5, 0));
        s.files
            .insert(fid(0xb), file("b.md", Parent::Folder(pb), 6, 0));
        let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!(
            repairs,
            vec![Repair::FolderMerge {
                loser: pb,
                keeper: pa
            }]
        );
        assert_eq!(
            paths(&view),
            vec!["Projects", "Projects/a.md", "Projects/b.md"]
        );
        assert_eq!(view.folder_into[&pb], pa);
    }

    #[test]
    fn e12_deleted_folder_with_a_live_child_shows() {
        let mut s = Snapshot::default();
        let w = did(1);
        s.folders.insert(w, folder("Work", Parent::Root, 1));
        s.folders.get_mut(&w).unwrap().state = FolderState::Deleted;
        let mut a = file("a.md", Parent::Folder(w), 1, 0);
        a.set_state(FileState::Trashed(vec![0]));
        s.files.insert(fid(1), a);
        s.files
            .insert(fid(2), file("new.md", Parent::Folder(w), 2, 0));
        let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!(repairs, []);
        assert_eq!(paths(&view), vec!["Work", "Work/new.md"]);
    }

    #[test]
    fn e13_case_clash_only_by_key() {
        let mut s = Snapshot::default();
        s.files.insert(fid(1), file("Foo.md", Parent::Root, 1, 0));
        s.files.insert(fid(2), file("foo.md", Parent::Root, 1, 0));
        s.files.get_mut(&fid(2)).unwrap().genesis = Some(5);
        let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!(repairs, []);
        assert_eq!(view.files.len(), 2);
        let (view, repairs) = compute(&s, &facts(CaseMode::Key));
        assert_eq!(
            repairs,
            vec![Repair::FileName(
                fid(2),
                Reg::repair("foo 1.md".into(), 2, 1)
            )]
        );
        assert_eq!(paths(&view), vec!["Foo.md", "foo 1.md"]);
    }

    #[test]
    fn attachments_merge_on_one_hash_and_resurrection() {
        let mut s = Snapshot::default();
        let mut a = file("img.png", Parent::Root, 1, 0);
        let mut b = file("img.png", Parent::Root, 2, 0);
        a.blob = Some(Blob::after(None, Hash::of(b"x"), 1));
        b.blob = a.blob.clone();
        s.files.insert(fid(1), a);
        s.files.insert(fid(2), b);
        let mut gone = file("Draft.md", Parent::Root, 1, 0);
        gone.set_state(FileState::Trashed(vec![1]));
        s.files.insert(fid(3), gone);
        let mut f = facts(CaseMode::Exact);
        f.past_gone.insert((fid(3), DelKey::Client(0)));
        let (view, repairs) = compute(&s, &f);
        assert_eq!(
            repairs,
            vec![
                Repair::Undelete(fid(3), vec![DelKey::Client(0)]),
                Repair::AttachmentMerge {
                    loser: fid(2),
                    keeper: fid(1),
                    mark: Mark::new(2, 1),
                }
            ]
        );
        assert_eq!(paths(&view), vec!["Draft.md", "img.png"]);
    }

    /// The note's Attachments, rule 6 (P1-02h), for a delete with no `seen` (format 2, as
    /// `set_state` makes one): an entry held as bytes whose `blob` hash is not its `gone` is
    /// live in the view, from the vault document alone. The delete is taken away only when
    /// `gone` is in the `blob`'s `seen` (E34a); otherwise the view shows the entry and
    /// nothing is written (E34d). Trash and permanent deletes alike; a member of a written
    /// group is not looked at; a note with no `blob` needs this device's facts; a `gone`
    /// that is not a hash names none.
    #[test]
    fn a_byte_entry_changed_since_its_delete_comes_back() {
        let (h0, h1) = (Hash::of(b"h0"), Hash::of(b"h1"));
        let plot = |state: FileState, blob: Blob| {
            let mut rec = file("plot.png", Parent::Root, 1, 0);
            rec.set_state(state);
            rec.blob = Some(blob);
            rec
        };
        let changed = Blob::after(Some(&Blob::after(None, h0, 1)), h1, 2);
        let cases = [
            // E34a: the change descends from the version the delete named.
            (
                FileState::Deleted(h0.0.to_vec()),
                changed.clone(),
                true,
                true,
            ),
            (
                FileState::Trashed(h0.0.to_vec()),
                changed.clone(),
                true,
                true,
            ),
            // E34d: the delete saw a change that is not here yet.
            (
                FileState::Deleted(h1.0.to_vec()),
                Blob::after(None, h0, 1),
                true,
                false,
            ),
            // The delete saw the bytes the register holds: it stands.
            (
                FileState::Deleted(h1.0.to_vec()),
                changed.clone(),
                false,
                false,
            ),
            (
                FileState::Trashed(h1.0.to_vec()),
                changed.clone(),
                false,
                false,
            ),
            // A `gone` of another length names no hash.
            (FileState::Deleted(vec![1]), changed.clone(), true, false),
            (FileState::Live, changed, true, false),
        ];
        for (state, blob, shown, written) in cases {
            let mut s = Snapshot::default();
            s.files.insert(fid(1), plot(state.clone(), blob));
            let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
            let what = format!("{state:?}");
            assert_eq!(
                paths(&view),
                if shown { vec!["plot.png"] } else { vec![] },
                "{what}"
            );
            let back = shown && state != FileState::Live;
            assert_eq!(view.revived.contains(&fid(1)), back, "{what}");
            let want = if written {
                vec![Repair::Undelete(fid(1), vec![DelKey::Client(0)])]
            } else {
                vec![]
            };
            assert_eq!(repairs, want, "{what}");
        }
        // A member of a written group: its `state` is not read.
        let mut s = Snapshot::default();
        let mut keeper = file("img.png", Parent::Root, 1, 0);
        keeper.blob = Some(Blob::after(None, h0, 1));
        let mut member = keeper.clone();
        member.name = Reg::user("img.png".into(), 2, 0);
        member.parent = Reg::user(Parent::Root, 2, 0);
        member.set_state(FileState::Deleted(h0.0.to_vec()));
        member.blob = Some(Blob::after(None, h1, 2));
        s.files.insert(fid(1), keeper);
        s.files.insert(fid(2), member);
        mark(&mut s, fid(2), fid(1));
        let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!((paths(&view), repairs), (vec!["img.png"], vec![]));
        assert!(view.revived.is_empty());
        // A note's resurrection is this device's fact, never its `blob`'s.
        let mut s = Snapshot::default();
        let mut note = file("Draft.md", Parent::Root, 1, 0);
        note.set_state(FileState::Deleted(vec![1]));
        s.files.insert(fid(3), note);
        let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!((paths(&view), repairs), (vec![], vec![]));
        let mut f = facts(CaseMode::Exact);
        f.past_gone.insert((fid(3), DelKey::Client(0)));
        let (view, repairs) = compute(&s, &f);
        assert_eq!(
            repairs,
            vec![Repair::Undelete(fid(3), vec![DelKey::Client(0)])]
        );
        assert_eq!(view.revived, BTreeSet::from([fid(3)]));
    }

    /// An entry brought back whose folder is not known yet shows nowhere, but is in
    /// `revived`, so this device keeps its file (the advisor's B1).
    #[test]
    fn a_byte_entry_brought_back_in_a_folder_not_arrived() {
        let (h0, h1) = (Hash::of(b"h0"), Hash::of(b"h1"));
        let mut s = Snapshot::default();
        let mut rec = file("plot.png", Parent::Folder(did(9)), 1, 0);
        rec.set_state(FileState::Deleted(h0.0.to_vec()));
        rec.blob = Some(Blob::after(Some(&Blob::after(None, h0, 1)), h1, 2));
        s.files.insert(fid(1), rec);
        let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
        assert!(view.files.is_empty());
        assert_eq!(view.revived, BTreeSet::from([fid(1)]));
        assert_eq!(
            repairs,
            vec![Repair::Undelete(fid(1), vec![DelKey::Client(0)])]
        );
        s.folders.insert(did(9), folder("Pics", Parent::Root, 1));
        let (view, _) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!(paths(&view), vec!["Pics", "Pics/plot.png"]);
    }

    /// A delete of the version `blob` names, for good.
    fn del_of(blob: &Blob) -> Delete {
        Delete::of_bytes(true, Some(blob), blob.hash)
    }

    /// The advisor's B1 (P1-02l), as a property over random version trees of depth at most
    /// 7 (so that no `seen` is cut), with a few hashes that repeat but never twice in a row:
    /// a delete of version `u` applies to version `v` exactly when they are one version,
    /// and is settled by `v` exactly when `v` descends from a version equal to `u`. Both
    /// sides read the versions as `Blob::after` writes them.
    #[test]
    fn a_delete_applies_to_its_version_and_settles_only_on_proven_descent() {
        let hashes: Vec<Hash> = (0u8..3).map(|i| Hash::of(&[i])).collect();
        let mut rng = Rng(0x02_1c);
        for _ in 0..300 {
            // Each node: its blob and its parent.
            let mut nodes: Vec<(Blob, Option<usize>, usize)> =
                vec![(Blob::after(None, hashes[0], 1), None, 0)];
            for _ in 0..=rng.below(14) {
                let parent = rng.index(nodes.len());
                let (pb, _, depth) = nodes[parent].clone();
                if depth >= 7 {
                    continue;
                }
                let others: Vec<Hash> = hashes.iter().copied().filter(|h| *h != pb.hash).collect();
                let h = others[rng.index(others.len())];
                nodes.push((Blob::after(Some(&pb), h, 1), Some(parent), depth + 1));
            }
            let ancestors = |mut i: usize| {
                let mut out = Vec::new();
                while let Some(p) = nodes[i].1 {
                    out.push(p);
                    i = p;
                }
                out
            };
            for (u, (ub, _, _)) in nodes.iter().enumerate() {
                let d = del_of(ub);
                for (v, (vb, _, _)) in nodes.iter().enumerate() {
                    let same = ub == vb;
                    assert_eq!(d.names(vb), same, "applies: {u} on {v}");
                    let descends = !same && ancestors(v).iter().any(|a| nodes[*a].0 == *ub);
                    assert_eq!(d.settled_by(vb), descends, "settled: {u} by {v}");
                }
            }
        }
        // A `seen` cut at eight still settles a delete whose version it descends from, as far
        // as it goes; a delete more than eight changes back has left `seen` and never settles.
        let mut chain = vec![Blob::after(None, Hash::of(&[100]), 1)];
        for i in 1..12u8 {
            let next = Blob::after(chain.last(), Hash::of(&[100 + i]), 1);
            chain.push(next);
        }
        let last = chain.last().unwrap();
        assert_eq!(last.seen.len(), crate::model::vaultdoc::SEEN_MAX);
        assert!(del_of(&chain[6]).settled_by(last));
        assert!(del_of(&chain[10]).settled_by(last));
        assert!(!del_of(&chain[1]).settled_by(last), "left `seen`");
    }

    /// The scenario of the advisor's B1: A writes `H1` (v1), which reaches C, then `H0` again
    /// (v2), which reaches B only; B deletes v2. C holds v1 and B's delete: the delete does
    /// not apply and is not settled (v1 does not descend from v2), so C shows the entry and
    /// takes nothing away. With v2 the delete applies.
    #[test]
    fn a_delete_of_a_change_back_not_here_yet_is_not_settled() {
        let (h0, h1) = (Hash::of(b"h0"), Hash::of(b"h1"));
        let v0 = Blob::after(None, h0, 1);
        let v1 = Blob::after(Some(&v0), h1, 1);
        let v2 = Blob::after(Some(&v1), h0, 1);
        let mut rec = file("plot.png", Parent::Root, 1, 0);
        rec.deletes.insert(DelKey::Client(7), del_of(&v2));
        rec.blob = Some(v1);
        let mut s = Snapshot::default();
        s.files.insert(fid(1), rec);
        let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!(paths(&view), vec!["plot.png"]);
        assert_eq!(repairs, vec![]);
        s.files.get_mut(&fid(1)).unwrap().blob = Some(v2);
        let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!((paths(&view), repairs), (vec![], vec![]));
        assert_eq!(view.dead.get(&fid(1)), Some(&DeleteMode::Permanent));
    }

    /// Known limit 21's first case, fixed by P1-02l: two deletes, one of the version before
    /// a change and one of the change. The first is settled and taken away while the second
    /// keeps the entry hidden, whatever their keys. Their modes: for good when one that
    /// applies is for good; the mode of a settled delete does not count.
    #[test]
    fn two_deletes_each_read_on_its_own() {
        let (h0, h1) = (Hash::of(b"h0"), Hash::of(b"h1"));
        let v0 = Blob::after(None, h0, 1);
        let v1 = Blob::after(Some(&v0), h1, 1);
        for (before, after) in [(1, 2), (2, 1)] {
            for (p_before, p_after, mode) in [
                (true, true, DeleteMode::Permanent),
                (true, false, DeleteMode::Trash),
                (false, true, DeleteMode::Permanent),
            ] {
                let mut rec = file("plot.png", Parent::Root, 1, 0);
                let mut d0 = del_of(&v0);
                d0.permanent = p_before;
                let mut d1 = del_of(&v1);
                d1.permanent = p_after;
                rec.deletes.insert(DelKey::Client(before), d0);
                rec.deletes.insert(DelKey::Client(after), d1);
                rec.blob = Some(v1.clone());
                let mut s = Snapshot::default();
                s.files.insert(fid(1), rec);
                let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
                assert!(view.files.is_empty());
                assert!(view.revived.is_empty());
                assert_eq!(view.dead.get(&fid(1)), Some(&mode));
                assert_eq!(
                    repairs,
                    vec![Repair::Undelete(fid(1), vec![DelKey::Client(before)])]
                );
            }
        }
        // Two deletes that both apply, one to the trash and one for good: for good.
        let mut rec = file("plot.png", Parent::Root, 1, 0);
        let mut trash = del_of(&v1);
        trash.permanent = false;
        rec.deletes.insert(DelKey::Client(1), trash);
        rec.deletes.insert(DelKey::Client(2), del_of(&v1));
        rec.blob = Some(v1);
        let mut s = Snapshot::default();
        s.files.insert(fid(1), rec);
        let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!(view.dead.get(&fid(1)), Some(&DeleteMode::Permanent));
        assert_eq!(repairs, vec![]);
    }

    /// The same for a note (change 8): each delete is answered by this device's facts on its
    /// own. Answered ones are taken away; the note comes back only when every one is.
    #[test]
    fn a_notes_deletes_each_read_on_its_own() {
        let mut rec = file("Draft.md", Parent::Root, 1, 0);
        rec.deletes
            .insert(DelKey::Client(1), Delete::new(true, vec![1]));
        rec.deletes
            .insert(DelKey::Client(2), Delete::new(false, vec![2]));
        let mut s = Snapshot::default();
        s.files.insert(fid(1), rec);
        let mut f = facts(CaseMode::Exact);
        f.past_gone.insert((fid(1), DelKey::Client(1)));
        let (view, repairs) = compute(&s, &f);
        assert_eq!(view.dead.get(&fid(1)), Some(&DeleteMode::Trash));
        assert_eq!(
            repairs,
            vec![Repair::Undelete(fid(1), vec![DelKey::Client(1)])]
        );
        f.past_gone.insert((fid(1), DelKey::Client(2)));
        let (view, repairs) = compute(&s, &f);
        assert_eq!(paths(&view), vec!["Draft.md"]);
        assert_eq!(view.revived, BTreeSet::from([fid(1)]));
        assert_eq!(
            repairs,
            vec![Repair::Undelete(
                fid(1),
                vec![DelKey::Client(1), DelKey::Client(2)]
            )]
        );
    }

    fn twin(name: &str, born: u64) -> FileRec {
        let mut rec = file(name, Parent::Root, born, 0);
        rec.genesis = Some(77);
        rec
    }

    fn mark(s: &mut Snapshot, loser: FileId, keeper: FileId) {
        let m = Mark::new(s.files[&loser].rev(), s.files[&keeper].rev());
        s.files.get_mut(&loser).unwrap().marks.insert(keeper, m);
    }

    /// E5a: `f:c` was merged into `f:b` on B and into `f:a` on A; `f:b` was then renamed.
    /// The three are one group, its keeper the first by `(born, id)`, and the group shows
    /// at the keeper's path; had `f:b` come first, at `f:b`'s new name.
    #[test]
    fn e05a_three_twins_decided_apart_are_one_group() {
        for b_first in [false, true] {
            let mut s = Snapshot::default();
            let (a, b, c) = (fid(0xa), fid(0xb), fid(0xc));
            s.files.insert(a, twin("a.md", if b_first { 2 } else { 1 }));
            s.files.insert(b, twin("a.md", if b_first { 1 } else { 2 }));
            s.files.insert(c, twin("a.md", 3));
            mark(&mut s, c, b);
            mark(&mut s, c, a);
            // B renames its note after the merge: its `rev` moves, its `born` does not.
            let born_b = s.files[&b].rev();
            s.files.get_mut(&b).unwrap().name = Reg::user("c.md".into(), 9, born_b);
            let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
            assert_eq!(repairs, []);
            let keeper = if b_first { b } else { a };
            let path = if b_first { "c.md" } else { "a.md" };
            assert_eq!(paths(&view), vec![path]);
            assert_eq!(view.files[&keeper].as_str(), path);
            for member in [a, b, c] {
                assert_eq!(view.resolve(member), keeper);
                assert_eq!(view.written(member), keeper);
            }
        }
    }

    /// E5b: a member's own `state` is not read. A trashed or restored member stays in its
    /// group, and no resurrection is written for it; the keeper's state is the group's.
    #[test]
    fn e05b_a_members_state_is_not_read() {
        let mut s = Snapshot::default();
        let (x, y) = (fid(0xb), fid(0xa));
        s.files.insert(x, twin("b.md", 1));
        s.files.insert(y, twin("b.md", 1));
        mark(&mut s, x, y);
        for state in [FileState::Trashed(vec![1]), FileState::Live] {
            s.files.get_mut(&x).unwrap().set_state(state);
            let mut f = facts(CaseMode::Exact);
            f.past_gone.insert((x, DelKey::Client(0)));
            let (view, repairs) = compute(&s, &f);
            assert_eq!(repairs, []);
            assert_eq!(paths(&view), vec!["b.md"]);
            assert_eq!(view.resolve(x), y);
        }
        // The keeper trashed: the group is in the trash, until an edit past its `gone`.
        s.files
            .get_mut(&y)
            .unwrap()
            .set_state(FileState::Trashed(vec![1]));
        let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!((paths(&view), repairs), (vec![], vec![]));
        let mut f = facts(CaseMode::Exact);
        f.past_gone.insert((y, DelKey::Client(0)));
        let (view, repairs) = compute(&s, &f);
        assert_eq!(repairs, vec![Repair::Undelete(y, vec![DelKey::Client(0)])]);
        assert_eq!(paths(&view), vec!["b.md"]);
    }

    /// The advisor's point 10: a mark can arrive before the entry it names. It joins
    /// nothing yet: the file carrying it stays visible, and nothing shows twice. Once the
    /// keeper's entry arrives, the two are one group.
    #[test]
    fn a_mark_to_an_unknown_entry_joins_nothing() {
        let mut s = Snapshot::default();
        let (k, l, m) = (fid(1), fid(2), fid(3));
        s.files.insert(l, twin("t.md", 2));
        s.files.insert(m, twin("t.md", 3));
        s.files
            .get_mut(&l)
            .unwrap()
            .marks
            .insert(k, Mark::new(2, 1));
        mark(&mut s, m, l);
        let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!(repairs, []);
        assert_eq!(paths(&view), vec!["t.md"]);
        assert_eq!(view.resolve(m), l);
        assert_eq!(view.resolve(l), l);
        s.files.insert(k, twin("t.md", 1));
        let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!(repairs, []);
        assert_eq!(view.files.keys().copied().collect::<Vec<_>>(), vec![k]);
        assert_eq!((view.resolve(l), view.resolve(m)), (k, k));
    }

    /// A group that meets a twin that comes first: the clash's keeper is the keeper of the
    /// group the merge makes, and the old keeper becomes a member. For text the written
    /// group still has its old keeper until the mark is written.
    #[test]
    fn the_clash_keeper_is_the_group_keeper() {
        let mut s = Snapshot::default();
        let (a, b, c) = (fid(0xc), fid(0xb), fid(0xa));
        s.files.insert(a, twin("t.md", 1));
        s.files.insert(b, twin("t.md", 2));
        s.files.insert(c, twin("t.md", 3));
        mark(&mut s, c, b);
        let (view, repairs) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!(
            repairs,
            vec![Repair::NoteMerge {
                loser: b,
                keeper: a,
                mark: Mark::new(2, 1),
            }]
        );
        assert_eq!((view.resolve(b), view.resolve(c)), (a, a));
        assert_eq!(view.written(c), b);
        assert_eq!(view.written(b), b);
        // Unknown `born` (a format-1 merge) orders after every known one, then by id.
        let mut s = Snapshot::default();
        s.files.insert(a, twin("t.md", 1));
        s.files.insert(b, twin("t.md", 1));
        s.files.get_mut(&a).unwrap().marks.insert(b, Mark::UNKNOWN);
        let (view, _) = compute(&s, &facts(CaseMode::Exact));
        assert_eq!(view.resolve(a), b, "by id: {b} < {a}");
    }

    /// A small deterministic random source for the property test.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (z ^ (z >> 31)) % n
        }

        /// An index below `n`.
        fn index(&mut self, n: usize) -> usize {
            usize::try_from(self.below(u64::try_from(n).unwrap_or(u64::MAX))).unwrap_or(0)
        }
    }

    /// The rules of twin groups on one snapshot: the groups are those the marks make, each
    /// with its smallest `(born, id)` as keeper; a merge's clash keeper is the keeper of
    /// the group it makes; no keeper carries a mark to an entry here; members never show;
    /// and the repairs reach a fixed point.
    fn check_groups(s: &Snapshot, born: &BTreeMap<FileId, u64>) {
        let (view, repairs) = compute(s, &facts(CaseMode::Exact));
        let mut s2 = s.clone();
        for r in &repairs {
            apply(&mut s2, r);
        }
        let mut adj: BTreeMap<FileId, Vec<FileId>> = BTreeMap::new();
        for (id, rec) in &s2.files {
            for to in rec.marks.keys() {
                if to != id && s2.files.contains_key(to) {
                    adj.entry(*id).or_default().push(*to);
                    adj.entry(*to).or_default().push(*id);
                }
            }
        }
        let mut expect = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for start in adj.keys() {
            if !seen.insert(*start) {
                continue;
            }
            let mut group = vec![*start];
            let mut i = 0;
            while i < group.len() {
                for next in &adj[&group[i]] {
                    if seen.insert(*next) {
                        group.push(*next);
                    }
                }
                i += 1;
            }
            let keeper = *group
                .iter()
                .min_by_key(|x| (born[x], x.to_string()))
                .unwrap();
            for member in group.into_iter().filter(|m| *m != keeper) {
                expect.insert(member, keeper);
            }
        }
        assert_eq!(view.merged_into, expect, "{s2:#?}");
        for r in &repairs {
            if let Repair::NoteMerge { loser, keeper, .. } = r {
                assert_eq!(view.resolve(*loser), *keeper, "{s2:#?}");
            }
        }
        for keeper in expect.values() {
            assert!(
                s2.files[keeper]
                    .marks
                    .keys()
                    .all(|t| !s2.files.contains_key(t)),
                "a keeper carries a mark: {s2:#?}"
            );
        }
        assert!(view.files.keys().all(|id| !expect.contains_key(id)));
        let (again, more) = compute(&s2, &facts(CaseMode::Exact));
        assert_eq!(more, [], "{s2:#?}");
        assert_eq!(
            (again.files, again.merged_into),
            (view.files, view.merged_into)
        );
    }

    /// The advisor's point 19: random twins, marks, renames and deletes, each written as
    /// its own update of the vault document on its own device, applied in two random
    /// orders. After every update the group rules hold (`check_groups`), and both orders
    /// end with the same snapshot and the same view.
    #[test]
    fn twin_groups_hold_in_any_arrival_order() {
        use crate::env::ManualEnv;
        use crate::model::client::{apply as apply_update, load};
        use crate::model::vaultdoc::VaultDoc;
        use yrs::Transact;

        let mut grouped = 0;
        for seed in 0..300 {
            let env = ManualEnv::new(seed);
            let mut rng = Rng(seed);
            let n = 2 + rng.below(5);
            let names = ["a.md", "b.md", "c.md"];
            let mut born = BTreeMap::new();
            let mut made: Vec<(FileId, FileRec, Vec<u8>)> = Vec::new();
            let mut updates: Vec<Vec<u8>> = Vec::new();
            let encode = |f: &dyn Fn(&VaultDoc, &mut yrs::TransactionMut<'_>), base: &[&[u8]]| {
                let doc = load(&env, "v", base.iter().copied()).unwrap();
                let vd = VaultDoc::new(&doc);
                let mut txn = doc.transact_mut();
                f(&vd, &mut txn);
                txn.encode_update_v1()
            };
            for i in 0..n {
                let id = fid(u8::try_from(i + 1).unwrap());
                let b = 1 + rng.below(3);
                let mut rec = file(names[rng.index(2)], Parent::Root, b, 0);
                rec.genesis = Some(1 + rng.below(2));
                let created = encode(&|vd, txn| vd.insert_file(txn, id, &rec), &[]);
                born.insert(id, b);
                updates.push(created.clone());
                made.push((id, rec, created));
            }
            // Marks go downhill, between untouched twins at one path.
            for (l, lrec, lup) in &made {
                for (k, krec, kup) in &made {
                    let downhill = (born[k], k.to_string()) < (born[l], l.to_string());
                    if downhill
                        && lrec.name.value == krec.name.value
                        && lrec.genesis == krec.genesis
                        && rng.below(3) == 0
                    {
                        let merge = Repair::NoteMerge {
                            loser: *l,
                            keeper: *k,
                            mark: Mark::new(born[l], born[k]),
                        };
                        updates.push(encode(
                            &|vd, txn| {
                                vd.repair(txn, &merge);
                            },
                            &[lup, kup],
                        ));
                    }
                }
            }
            // Renames and deletes, on devices that saw only the entry.
            for (id, _, up) in &made {
                if rng.below(4) == 0 {
                    let reg = Reg::user(
                        names[rng.index(3)].to_owned(),
                        born[id] + 1 + rng.below(3),
                        born[id],
                    );
                    updates.push(encode(&|vd, txn| vd.set_file_name(txn, *id, &reg), &[up]));
                }
                if rng.below(5) == 0 {
                    let del = Delete::new(false, vec![1]);
                    updates.push(encode(&|vd, txn| vd.delete_file(txn, *id, &del), &[up]));
                }
            }
            let mut ends = Vec::new();
            for _ in 0..2 {
                let mut order = updates.clone();
                for i in (1..order.len()).rev() {
                    let j = rng.index(i + 1);
                    order.swap(i, j);
                }
                let doc = load(&env, "v", []).unwrap();
                let vd = VaultDoc::new(&doc);
                for update in &order {
                    apply_update(&doc, update, "sync").unwrap();
                    check_groups(&vd.snapshot(&doc.transact()), &born);
                }
                let end = vd.snapshot(&doc.transact());
                let view = compute(&end, &facts(CaseMode::Exact));
                ends.push((end, view));
            }
            assert_eq!(ends[0], ends[1], "seed {seed}");
            grouped += usize::from(ends[0].1.0.merged_into.len() > 1);
        }
        assert!(
            grouped > 30,
            "only {grouped} runs made a group of three or more"
        );
    }

    #[test]
    fn free_names() {
        let taken: BTreeSet<String> = ["plan.md", "plan 1.md"].map(String::from).into();
        assert_eq!(free_name("Plan.md", false, &taken), "Plan 2.md");
        assert_eq!(free_name("Projects", true, &BTreeSet::new()), "Projects 1");
        assert_eq!(free_name("a.tar.gz", false, &BTreeSet::new()), "a.tar 1.gz");
        assert_eq!(
            conflict_name("Plan.md", "(conflict 2026-12-02)"),
            "Plan (conflict 2026-12-02).md"
        );
    }
}

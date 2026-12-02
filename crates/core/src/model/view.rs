//! The view (the note's "The view" and "When a clash is merged"): paths computed from the
//! vault document, the same on every device with the same state and case mode, and the
//! repairs that take it to its fixed point.

use std::collections::{BTreeMap, BTreeSet};

use super::FolderId;
use super::vaultdoc::{FileRec, FileState, FolderState, Parent, Reg, Repair, Snapshot};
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
    /// Trashed or deleted notes whose stored document has edits past `gone`.
    pub(crate) past_gone: BTreeSet<FileId>,
}

/// Paths of the visible entries, and where merged entries went.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(crate) struct View {
    pub(crate) files: BTreeMap<FileId, VaultPath>,
    pub(crate) folders: BTreeMap<FolderId, VaultPath>,
    /// Each merged file (written, or an eligible note or attachment twin) to its keeper.
    pub(crate) merged_into: BTreeMap<FileId, FileId>,
    /// Each merged folder to its keeper.
    pub(crate) folder_into: BTreeMap<FolderId, FolderId>,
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

    /// Follows merges to the end.
    pub(crate) fn resolve(&self, id: FileId) -> FileId {
        let mut cur = id;
        for _ in 0..64 {
            match self.merged_into.get(&cur) {
                Some(next) if *next != cur => cur = *next,
                _ => break,
            }
        }
        cur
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

fn resolve_folder(s: &Snapshot, id: FolderId) -> FolderId {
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

fn resolve_file(s: &Snapshot, id: FileId) -> FileId {
    let mut seen: Vec<FileId> = Vec::new();
    let mut cur = id;
    loop {
        match s.files.get(&cur).map(|f| &f.state) {
            Some(FileState::Merged(into)) if s.files.contains_key(into) => {
                if let Some(at) = seen.iter().position(|x| *x == cur) {
                    return seen[at..]
                        .iter()
                        .copied()
                        .min_by_key(|x| (s.files[x].rev(), *x))
                        .unwrap_or(cur);
                }
                seen.push(cur);
                cur = *into;
            }
            _ => return cur,
        }
    }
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

/// Breaks every folder cycle at its greatest `(rev, id)`. Returns whether it changed
/// anything.
fn break_cycles(s: &mut Snapshot, rev: u64, repairs: &mut Vec<Repair>) -> bool {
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
    for id in &breaks {
        let rec = s.folders.get_mut(id).expect("a node");
        let reg = Reg::repair(Parent::Root, rev, rec.parent.rev);
        rec.parent = reg.clone();
        repairs.push(Repair::FolderParent(*id, reg));
    }
    !breaks.is_empty()
}

/// The chain of folder nodes from `parent` to the root, or `None` when a parent is not
/// known yet or the chain does not end.
fn chain(s: &Snapshot, parent: Parent) -> Option<Vec<FolderId>> {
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
    let mut files = BTreeMap::new();
    for (id, rec) in &s.files {
        if rec.state == FileState::Live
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

fn merge_kind(keeper: &FileRec, loser: &FileRec) -> Option<FileKind> {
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
                        match merge_kind(&s.files[&k], &s.files[&l]) {
                            Some(FileKind::Attachment) => Some(Repair::AttachmentMerge {
                                loser: l,
                                keeper: k,
                            }),
                            Some(_) => Some(Repair::NoteMerge {
                                loser: l,
                                keeper: k,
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
                changes.push(match loser {
                    Node::Folder(id) => {
                        Repair::FolderName(id, Reg::repair(new, rev, s.folders[&id].name.rev))
                    }
                    Node::File(id) => {
                        Repair::FileName(id, Reg::repair(new, rev, s.files[&id].name.rev))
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
        Repair::AttachmentMerge { loser, keeper } | Repair::NoteMerge { loser, keeper } => {
            if let Some(rec) = s.files.get_mut(loser) {
                rec.state = FileState::Merged(*keeper);
            }
        }
        Repair::Resurrect(id) => {
            if let Some(rec) = s.files.get_mut(id) {
                rec.state = FileState::Live;
            }
        }
    }
}

fn path_of(s: &Snapshot, name: &str, up: &[FolderId]) -> Option<VaultPath> {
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
    for id in &facts.past_gone {
        if let Some(rec) = s.files.get_mut(id)
            && matches!(rec.state, FileState::Trashed(_) | FileState::Deleted(_))
        {
            rec.state = FileState::Live;
            repairs.push(Repair::Resurrect(*id));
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
        let to = resolve_file(&s, *id);
        if to != *id {
            view.merged_into.insert(*id, to);
        }
    }
    (view, repairs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Hash;
    use crate::model::vaultdoc::{Blob, FolderRec};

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
            state: FileState::Live,
            genesis: Some(rev * 1000 + 7),
            blob: None,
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
                keeper: fid(0xda)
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
        a.state = FileState::Trashed(vec![0]);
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
        gone.state = FileState::Trashed(vec![1]);
        s.files.insert(fid(3), gone);
        let mut f = facts(CaseMode::Exact);
        f.past_gone.insert(fid(3));
        let (view, repairs) = compute(&s, &f);
        assert_eq!(
            repairs,
            vec![
                Repair::Resurrect(fid(3)),
                Repair::AttachmentMerge {
                    loser: fid(2),
                    keeper: fid(1)
                }
            ]
        );
        assert_eq!(paths(&view), vec!["Draft.md", "img.png"]);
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

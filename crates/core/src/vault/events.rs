//! The view diff as events: `Entry*`, `Folder*` and `FileIdReplaced`, with the change's
//! origin. A folder event covers everything under the folder, so the entry and folder
//! events it implies are not sent again. Events are applied in order, so a path in an
//! event after a `FolderRenamed` is given as it is once that rename is applied: a
//! client's tree never holds the old spelling of a renamed folder's contents.

use std::collections::BTreeSet;

use super::model::Model;
use crate::api::{Event, Origin, VaultPath};
use crate::model::view::View;

fn under(path: &VaultPath, dir: &VaultPath) -> bool {
    path.as_str()
        .strip_prefix(dir.as_str())
        .is_some_and(|rest| rest.starts_with('/'))
}

/// `path` as a folder rename `from` to `to` moves it.
fn moved(path: &VaultPath, from: &VaultPath, to: &VaultPath) -> Option<VaultPath> {
    let rest = path.as_str().strip_prefix(from.as_str())?;
    if !rest.starts_with('/') {
        return None;
    }
    VaultPath::new(format!("{}{rest}", to.as_str())).ok()
}

/// `path` once the folder renames before it are applied (the deepest one that holds it
/// gives its new place).
fn rebased(path: &VaultPath, renames: &[(VaultPath, VaultPath)]) -> VaultPath {
    renames
        .iter()
        .filter_map(|(from, to)| Some((from.as_str().len(), moved(path, from, to)?)))
        .max_by_key(|(len, _)| *len)
        .map_or_else(|| path.clone(), |(_, p)| p)
}

/// The events from `old` to the model's view, in order: folders created (shallowest
/// first), folders renamed, entries, folders deleted.
pub(crate) fn diff(m: &Model, old: &View, origin: &Origin) -> Vec<Event> {
    let new = &m.vault.view;
    let mut events = Vec::new();
    let old_paths: BTreeSet<&VaultPath> = old.folders.values().collect();
    let new_paths: BTreeSet<&VaultPath> = new.folders.values().collect();
    let outer = folder_renames(old, new);

    // Folders created, shallowest first.
    let mut created: Vec<&VaultPath> = new
        .folders
        .iter()
        .filter(|(id, path)| !old.folders.contains_key(id) && !old_paths.contains(path))
        .map(|(_, p)| p)
        .collect();
    created.sort_by_key(|p| (p.as_str().matches('/').count(), p.as_str().to_owned()));
    for path in created {
        events.push(Event::FolderCreated {
            path: path.clone(),
            origin: origin.clone(),
        });
    }
    for (i, (from, to)) in outer.iter().enumerate() {
        events.push(Event::FolderRenamed {
            from: rebased(from, &outer[..i]),
            to: to.clone(),
            origin: origin.clone(),
        });
    }

    // Folders deleted, outermost only.
    let mut deleted: Vec<&VaultPath> = old
        .folders
        .iter()
        .filter(|(id, path)| !new.folders.contains_key(id) && !new_paths.contains(path))
        .map(|(_, p)| p)
        .collect();
    deleted.sort_by_key(|p| p.as_str().matches('/').count());
    let mut gone_dirs: Vec<&VaultPath> = Vec::new();
    for path in deleted {
        if !gone_dirs.iter().any(|d| under(path, d)) {
            gone_dirs.push(path);
        }
    }

    entry_events(m, old, origin, &outer, &gone_dirs, &mut events);
    for path in gone_dirs {
        events.push(Event::FolderDeleted {
            path: rebased(path, &outer),
            origin: origin.clone(),
        });
    }
    events
}

/// The folders renamed from `old` to `new`, outermost only: a rename a parent's rename
/// implies is left out.
fn folder_renames(old: &View, new: &View) -> Vec<(VaultPath, VaultPath)> {
    let mut renames: Vec<(VaultPath, VaultPath)> = old
        .folders
        .iter()
        .filter_map(|(id, from)| {
            let to = new.folders.get(id)?;
            (to != from).then(|| (from.clone(), to.clone()))
        })
        .collect();
    renames.sort_by_key(|(from, _)| from.as_str().matches('/').count());
    let mut outer: Vec<(VaultPath, VaultPath)> = Vec::new();
    for (from, to) in renames {
        let implied = outer
            .iter()
            .any(|(f, t)| moved(&from, f, t).as_ref() == Some(&to));
        if !implied {
            outer.push((from, to));
        }
    }
    outer
}

/// The entry events: replacements first, so the new id is known before it moves; then
/// renames and creations; then deletions not covered by a deleted folder.
fn entry_events(
    m: &Model,
    old: &View,
    origin: &Origin,
    outer: &[(VaultPath, VaultPath)],
    gone_dirs: &[&VaultPath],
    events: &mut Vec<Event>,
) {
    let new = &m.vault.view;
    let implied_by_rename = |from: &VaultPath, to: &VaultPath| {
        outer
            .iter()
            .any(|(f, t)| moved(from, f, t).as_ref() == Some(to))
    };
    // An id resolves through its local alias first (the join), then its twin group.
    let resolve = |id: crate::api::FileId| new.resolve(m.unalias(id));
    for id in old.files.keys() {
        let keeper = resolve(*id);
        if !new.files.contains_key(id) && keeper != *id && new.files.contains_key(&keeper) {
            events.push(Event::FileIdReplaced {
                old: *id,
                new: keeper,
            });
        }
    }
    for (id, path) in &new.files {
        let Ok(entry) = super::ops::entry(m, *id) else {
            continue;
        };
        // A keeper that takes a merged loser's place is sent as a replacement.
        let from = old.files.get(id).or_else(|| {
            old.files
                .iter()
                .find(|(l, _)| !new.files.contains_key(l) && resolve(**l) == *id)
                .map(|(_, from)| from)
        });
        match from {
            Some(from) if from == path => {}
            Some(from) => {
                if !implied_by_rename(from, path) {
                    events.push(Event::EntryRenamed {
                        entry,
                        from: rebased(from, outer),
                        origin: origin.clone(),
                    });
                }
            }
            None => events.push(Event::EntryCreated {
                entry,
                origin: origin.clone(),
            }),
        }
    }
    for (id, path) in &old.files {
        if new.files.contains_key(id) {
            continue;
        }
        let keeper = resolve(*id);
        if keeper != *id && new.files.contains_key(&keeper) {
            continue;
        }
        if gone_dirs.iter().any(|d| under(path, d)) {
            continue;
        }
        events.push(Event::EntryDeleted {
            id: *id,
            path: rebased(path, outer),
            origin: origin.clone(),
        });
    }
}

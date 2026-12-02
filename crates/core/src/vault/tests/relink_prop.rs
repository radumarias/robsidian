//! The row's check (P1-08a): "no link breaks after random renames and moves". Random
//! vaults with notes linking each other in every syntax, random sequences of file renames
//! and moves (case-only renames and name collisions among them) and folder moves, all
//! with `update_links`, through the vault. After each step every link that named a file
//! names the same file, and nothing but link paths changed in any note.

use std::collections::BTreeMap;

use proptest::prelude::*;

use super::*;
use crate::api::FileId;
use crate::links::Resolution;
use crate::links::tests::generate::{
    FOLDER_NAMES, FOLDERS, FileSpec, MoveSpec, files, move_spec, moves, paths, render, skeleton,
};

const LINKS: RenameOptions = RenameOptions { update_links: true };

/// Each note's text, and where each of its links resolves, by id.
type State = BTreeMap<FileId, (String, Vec<Option<FileId>>)>;

fn state(d: &Device) -> State {
    let view = d.view();
    let ids: BTreeMap<&String, FileId> = view.iter().map(|(id, p)| (p, *id)).collect();
    let mut out: State = view
        .iter()
        .filter(|(_, p)| Device::path(p).is_note())
        .map(|(id, _)| (*id, (d.text(*id), Vec::new())))
        .collect();
    for row in d.run(d.vault.resolve_all_links()).unwrap() {
        let id = ids[&row.from.as_str().to_owned()];
        let to = match row.resolution {
            Resolution::Resolved { id, .. } => Some(id),
            _ => None,
        };
        out.get_mut(&id).unwrap().1.push(to);
    }
    out
}

fn run(specs: &[FileSpec], steps: &[MoveSpec], colocated: bool) -> Result<(), TestCaseError> {
    let env = env(808);
    let backend = if colocated {
        Backend::Colocated
    } else {
        Backend::Memory
    };
    let d = Device::new(&env, backend);
    let kept = paths(specs);
    let all: Vec<_> = kept.iter().map(|(_, p)| p.clone()).collect();
    for (i, path) in &kept {
        if path.is_note() {
            d.create(path.as_str(), &render(&specs[*i].links, path, &all));
        } else {
            d.run(d.vault.write_file(path.clone(), vec![1, 2, 3], false, None))
                .unwrap();
        }
    }
    d.settle();
    for step in steps {
        let view = d.view();
        let current: Vec<_> = view.values().map(|p| Device::path(p)).collect();
        let Some(planned) = moves(&current, step) else {
            continue;
        };
        let before = state(&d);
        let done = match step {
            MoveSpec::File { .. } => {
                let (from, to) = &planned[0];
                let id = d.id(from.as_str());
                d.run(d.vault.rename(id, to.clone(), LINKS)).map(|_| ())
            }
            MoveSpec::Folder {
                folder,
                parent,
                name,
            } => {
                let from = Device::path(FOLDERS[*folder]);
                let to = match FOLDERS[*parent] {
                    "" => FOLDER_NAMES[*name].to_owned(),
                    dir => format!("{dir}/{}", FOLDER_NAMES[*name]),
                };
                d.run(d.vault.rename_folder(from, Device::path(&to), LINKS))
            }
        };
        d.settle();
        let after = state(&d);
        if done.is_err() {
            prop_assert_eq!(&before, &after);
            continue;
        }
        for (id, (text, links)) in &before {
            let (new_text, new_links) = &after[id];
            prop_assert_eq!(
                skeleton(text),
                skeleton(new_text),
                "{} -> {}",
                text,
                new_text
            );
            prop_assert_eq!(links.len(), new_links.len());
            for (old, new) in links.iter().zip(new_links) {
                if old.is_some() {
                    prop_assert_eq!(old, new, "{:?}: {} -> {}", step, text, new_text);
                }
            }
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    #[test]
    fn no_link_breaks_after_random_renames_and_moves(
        specs in files(),
        steps in prop::collection::vec(move_spec(), 1..7),
        colocated in any::<bool>(),
    ) {
        run(&specs, &steps, colocated)?;
    }
}

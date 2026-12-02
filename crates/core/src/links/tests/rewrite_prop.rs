//! Property test of the pure rewriter (P1-08a): random vaults, one random move, and every
//! link that named a file before names the same file after, with nothing else changed.
#![allow(clippy::unwrap_used, reason = "tests")]

use proptest::prelude::*;

use super::generate::{
    FileSpec, MoveSpec, files, link_paths, move_spec, moves, paths, render, skeleton,
};
use crate::api::VaultPath;
use crate::links::{LinkIndex, Relinker};

fn check(specs: &[FileSpec], spec: &MoveSpec) -> Result<(), TestCaseError> {
    let kept = paths(specs);
    let all: Vec<VaultPath> = kept.iter().map(|(_, p)| p.clone()).collect();
    let Some(moves) = moves(&all, spec) else {
        return Ok(());
    };
    let relinker = Relinker::new(&all, moves.clone());
    let after_paths: Vec<VaultPath> = all.iter().map(|p| relinker.moved_to(p).clone()).collect();
    let before = LinkIndex::new(&all);
    let after = LinkIndex::new(&after_paths);
    for (i, from) in &kept {
        if !from.is_note() {
            continue;
        }
        let text = render(&specs[*i].links, from, &all);
        let out = relinker.rewrite(from, &text);
        prop_assert_eq!(out.stranded, 0, "{}", text);
        let new = out.apply(&text);
        prop_assert_eq!(skeleton(&text), skeleton(&new), "{} -> {}", text, new);
        let to = relinker.moved_to(from);
        let (old_links, new_links) = (link_paths(&text), link_paths(&new));
        prop_assert_eq!(old_links.len(), new_links.len());
        for (o, n) in old_links.iter().zip(&new_links) {
            if let Some(target) = before.resolve(from, o) {
                prop_assert_eq!(
                    after.resolve(to, n),
                    Some(relinker.moved_to(target)),
                    "{:?} -> {:?} in {} -> {}",
                    o,
                    n,
                    text,
                    new
                );
            } else {
                prop_assert_eq!(o, n);
            }
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, ..ProptestConfig::default() })]

    #[test]
    fn no_link_breaks_after_a_random_move(specs in files(), spec in move_spec()) {
        check(&specs, &spec)?;
    }
}

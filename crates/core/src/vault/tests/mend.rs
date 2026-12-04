//! L3 and the journal (P1-08c; document-model.md, "Links and renames"): E37, E38 and a
//! rename of the repaired note, a twin's dropped rename (E5a, Known limit 10), a link
//! rewritten in two twins before their mark (Known limit 12), the carry-forward, a
//! restart, and random concurrent renames on two devices.

use std::collections::BTreeSet;

use super::*;
use crate::api::FileId;
use crate::vault::testkit::{assert_converged, exchange, exchange_vault_only, probes, send};

const LINKS: RenameOptions = RenameOptions { update_links: true };

fn rename(d: &Device, id: FileId, to: &str) {
    d.run(d.vault.rename(id, Device::path(to), LINKS)).unwrap();
    d.settle();
}

/// The name the vault document holds for `id`.
fn name_of(d: &Device, id: FileId) -> String {
    d.snapshot().0.files[&id].name.value.clone()
}

/// The journal's entries on `d`.
fn journal_len(d: &Device) -> usize {
    d.run(async { d.vault.inner().model.lock().await.journal.entries.len() })
}

/// The stem of a note's file name.
fn stem(name: &str) -> &str {
    name.strip_suffix(".md").unwrap_or(name)
}

/// E37: A and B rename `Foo.md` at once and both rewrite `X`; B has not received `Z`. The
/// loser waits for the winner's rewrite in `X` (it is not there after the vault documents
/// alone), then deletes its own name there and puts the winner's in `Z`.
#[test]
fn e37_concurrent_renames_that_both_rewrote_one_link() {
    let env = env(0x08C1);
    let (a, b) = pair(&env, Backend::Memory);
    let foo = a.create("Foo.md", "foo\n");
    let x = a.create("X.md", "See [[Foo]].\n");
    a.settle();
    exchange(&a, &b);
    let z = a.create("Z.md", "[[Foo]]\n");
    a.settle();
    probes();
    rename(&a, foo, "Bar.md");
    rename(&b, foo, "Baz.md");
    assert_eq!(a.text(x), "See [[Bar]].\n");
    assert_eq!(b.text(x), "See [[Baz]].\n");
    assert_eq!(journal_len(&a), 1);
    // The vault documents alone: the loser sees the winner's register, not its rewrite.
    exchange_vault_only(&a, &b);
    let winner = stem(&name_of(&a, foo)).to_owned();
    assert_eq!(name_of(&b, foo), name_of(&a, foo));
    let (loser, mine) = if winner == "Bar" {
        (&b, "Baz")
    } else {
        (&a, "Bar")
    };
    assert_eq!(
        loser.text(x),
        format!("See [[{mine}]].\n"),
        "the loser waits"
    );
    for _ in 0..2 {
        exchange(&a, &b);
    }
    assert_converged(&a, &b);
    for d in [&a, &b] {
        assert_eq!(d.text(x), format!("See [[{winner}]].\n"));
        assert_eq!(d.text(z), format!("[[{winner}]]\n"));
    }
    let seen = probes();
    assert!(
        seen.contains_key("L3 met the winner's rewrite in the link"),
        "{seen:?}"
    );
    if winner == "Baz" {
        // A held `Z` alone: its own name there is replaced.
        assert!(seen.contains_key("L3 rewrote a link alone"), "{seen:?}");
    }
}

/// E37 with the loser restarted before the exchange: the journal is read back at open.
#[test]
fn the_journal_survives_a_restart() {
    let env = env(0x08C2);
    let (mut a, mut b) = pair(&env, Backend::Memory);
    let foo = a.create("Foo.md", "foo\n");
    let x = a.create("X.md", "See [[Foo]].\n");
    a.settle();
    exchange(&a, &b);
    rename(&a, foo, "Bar.md");
    rename(&b, foo, "Baz.md");
    a.restart();
    b.restart();
    assert_eq!(journal_len(&a), 1);
    assert_eq!(journal_len(&b), 1);
    for _ in 0..2 {
        exchange(&a, &b);
    }
    assert_converged(&a, &b);
    let winner = stem(&name_of(&a, foo)).to_owned();
    assert_eq!(a.text(x), format!("See [[{winner}]].\n"));
}

/// E38: B renames `Draft.md` to `Roadmap.md`, which A created at the same time. A's note
/// keeps the name and a repair renames B's; B's rewrite in `Y` follows the repair.
#[test]
fn e38_a_clash_repair_moves_a_renamed_note() {
    let env = env(0x08C3);
    let (a, b) = pair(&env, Backend::Memory);
    let draft = a.create("Draft.md", "draft\n");
    let y = a.create("Y.md", "[[Draft]]\n");
    a.settle();
    exchange(&a, &b);
    let roadmap = a.create("Roadmap.md", "plan\n");
    a.settle();
    // B's rename comes later than A's create: A's note keeps the name.
    b.create("pad1.md", "\n");
    b.create("pad2.md", "\n");
    b.settle();
    probes();
    rename(&b, draft, "Roadmap.md");
    assert_eq!(b.text(y), "[[Roadmap]]\n");
    for _ in 0..2 {
        exchange(&a, &b);
    }
    assert_converged(&a, &b);
    let view = a.view();
    assert_eq!(view[&roadmap], "Roadmap.md");
    assert_eq!(view[&draft], "Roadmap 1.md");
    for d in [&a, &b] {
        assert_eq!(d.text(y), "[[Roadmap 1]]\n");
    }
    let seen = probes();
    assert!(
        seen.contains_key("L3 rewrote a rename a repair carries"),
        "{seen:?}"
    );
}

/// E38, then A renames the repaired note before B's mend arrives, and then the clash's
/// keeper. A's first rename replaces the repair's register, so its journal entry keeps the
/// rewrite that register lists: A's second rename leaves B's characters alone, though
/// they name the keeper here, and B's mend gives the link the note's new name. Without
/// that, both devices rewrite those characters and the link holds two names.
#[test]
fn a_rename_of_a_repaired_note_keeps_the_repairs_rewrite_guarded() {
    let env = env(0x08C4);
    let (a, b) = pair(&env, Backend::Memory);
    let draft = a.create("Draft.md", "draft\n");
    let y = a.create("Y.md", "[[Draft]]\n");
    a.settle();
    exchange(&a, &b);
    let roadmap = a.create("Roadmap.md", "plan\n");
    a.settle();
    // B's rename comes later than A's create: A's note keeps the name.
    b.create("pad1.md", "\n");
    b.create("pad2.md", "\n");
    b.settle();
    rename(&b, draft, "Roadmap.md");
    send(&b, &a, false);
    assert_eq!(name_of(&a, draft), "Roadmap 1.md");
    assert_eq!(a.text(y), "[[Roadmap]]\n");
    rename(&a, draft, "Plan.md");
    send(&a, &b, true);
    assert_eq!(b.text(y), "[[Plan]]\n");
    rename(&a, roadmap, "Goals.md");
    assert_eq!(a.text(y), "[[Roadmap]]\n");
    for _ in 0..2 {
        exchange(&a, &b);
    }
    assert_converged(&a, &b);
    let view = a.view();
    assert_eq!(view[&draft], "Plan.md");
    assert_eq!(view[&roadmap], "Goals.md");
    for d in [&a, &b] {
        assert_eq!(d.text(y), "[[Plan]]\n");
    }
}

/// Three devices whose twins at `a.md` are decided apart (E5a), each created from `text`:
/// A's `fa` comes first. B merges C's twin into its own (`fb`) and renames it `c.md`.
/// Returns the devices and the three ids.
fn decided_apart(seed: u64, text: &str) -> ([Device; 3], [FileId; 3]) {
    let env = env(seed);
    let a = Device::new(&env, Backend::Memory);
    let b = Device::new(&env, Backend::Memory);
    let c = Device::new(&env, Backend::Memory);
    for d in [&a, &b, &c] {
        d.run(d.vault.attach_as_creator()).unwrap();
    }
    // `rev` 1 on A, 2 on B, 3 on C: A's twin comes first.
    let fa = a.create("a.md", text);
    b.create("y.md", "y\n");
    let fb = b.create("a.md", text);
    c.create("x1.md", "x\n");
    c.create("x2.md", "x\n");
    let fc = c.create("a.md", text);
    for d in [&a, &b, &c] {
        d.settle();
    }
    send(&c, &b, false);
    assert_eq!(b.snapshot().1.resolve(fc), fb);
    ([a, b, c], [fa, fb, fc])
}

/// Every device exchanges with every other, twice, and all agree.
fn all_exchange(ds: &[Device; 3]) {
    let [a, b, c] = ds;
    for _ in 0..2 {
        for (p, q) in [(a, b), (b, c), (a, c)] {
            exchange(p, q);
        }
    }
    assert_converged(a, b);
    assert_converged(a, c);
}

/// E5a, Known limit 10: B renames its twin to `c.md` and rewrites `L`'s link. The group's
/// keeper is A's twin, so the rename is dropped and the note is `a.md`: B's own name in
/// `L` is replaced with the keeper's.
#[test]
fn e05a_a_dropped_renames_links_take_the_keepers_name() {
    let (ds, [fa, fb, _]) = decided_apart(0x08C4, "#\n");
    let [a, b, c] = &ds;
    let l = b.create("L.md", "[[a]]\n");
    b.settle();
    probes();
    rename(b, fb, "c.md");
    assert_eq!(b.text(l), "[[c]]\n");
    exchange(c, a);
    all_exchange(&ds);
    assert_eq!(a.view()[&fa], "a.md");
    for d in &ds {
        assert_eq!(d.text(l), "[[a]]\n");
    }
    let seen = probes();
    assert!(seen.contains_key("L3 rewrote a link alone"), "{seen:?}");
}

/// Known limit 12: B shows A's twin and its own as two notes (its own renamed away before
/// A's arrived, the mark that joins them not here yet) and renames `F.md`: the link in
/// both is rewritten. Once the group forms, the link holds one name.
#[test]
fn a_link_rewritten_in_two_twins_before_their_mark_holds_one_name() {
    let (ds, [fa, fb, _]) = decided_apart(0x08C5, "[[F]]\n");
    let [a, b, c] = &ds;
    rename_plain(b, fb, "c.md");
    // A's twin, before A merged C's: B shows it at `a.md` and its own at `c.md`.
    send(a, b, false);
    let view = b.view();
    assert_eq!(view[&fa], "a.md");
    assert_eq!(view[&fb], "c.md");
    let f = b.create("F.md", "f\n");
    b.settle();
    probes();
    rename(b, f, "G.md");
    assert_eq!(b.text(fa), "[[G]]\n");
    assert_eq!(b.text(fb), "[[G]]\n");
    // A merges C's twin: its mark joins the three.
    exchange(c, a);
    all_exchange(&ds);
    assert_eq!(a.view()[&fa], "a.md");
    for d in &ds {
        assert_eq!(d.text(fa), "[[G]]\n");
    }
    let seen = probes();
    assert!(
        seen.contains_key("L3 deleted a twin's duplicate rewrite"),
        "{seen:?}"
    );
}

fn rename_plain(d: &Device, id: FileId, to: &str) {
    d.run(
        d.vault
            .rename(id, Device::path(to), RenameOptions::default()),
    )
    .unwrap();
    d.settle();
}

/// The winner renames again before the loser's mend arrives: its standing rewrite, in a
/// link that holds both names, is carried to the new name, and the loser's mend then
/// deletes its own.
#[test]
fn a_second_rename_carries_the_first_ones_rewrite_forward() {
    let env = env(0x08C6);
    let (a, b) = pair(&env, Backend::Memory);
    let foo = a.create("Foo.md", "foo\n");
    let x = a.create("X.md", "See [[Foo]].\n");
    a.settle();
    exchange(&a, &b);
    rename(&a, foo, "Bar.md");
    rename(&b, foo, "Baz.md");
    // The loser waits for the winner's rewrite; the winner gets the loser's.
    exchange_vault_only(&a, &b);
    let winner = stem(&name_of(&a, foo)).to_owned();
    let (won, lost) = if winner == "Bar" { (&a, &b) } else { (&b, &a) };
    send(lost, won, false);
    // The winner has both names in `X` and renames again.
    let both = won.text(x);
    assert!(both.contains("Bar") && both.contains("Baz"), "{both}");
    rename(won, foo, "Qux.md");
    assert_eq!(
        won.text(x),
        both.replace(winner.as_str(), "Qux"),
        "the winner's own name is carried"
    );
    for _ in 0..2 {
        exchange(won, lost);
    }
    assert_converged(&a, &b);
    assert_eq!(a.text(x), "See [[Qux]].\n");
}

/// The loser renames again while it waits for the winner's rewrite: its own rewrite is
/// carried to the new name, which stands, and the first winner's mend deletes its own.
#[test]
fn a_rename_while_waiting_carries_the_lost_rewrite_forward() {
    let env = env(0x08C7);
    let (a, b) = pair(&env, Backend::Memory);
    let foo = a.create("Foo.md", "foo\n");
    let x = a.create("X.md", "See [[Foo]].\n");
    a.settle();
    exchange(&a, &b);
    rename(&a, foo, "Bar.md");
    rename(&b, foo, "Baz.md");
    exchange_vault_only(&a, &b);
    let winner = stem(&name_of(&a, foo)).to_owned();
    let (won, lost) = if winner == "Bar" { (&a, &b) } else { (&b, &a) };
    rename(lost, foo, "Qux.md");
    for _ in 0..2 {
        exchange(won, lost);
    }
    assert_converged(&a, &b);
    assert_eq!(name_of(&a, foo), "Qux.md");
    assert_eq!(a.text(x), "See [[Qux]].\n");
}

/// A small random source for the random runs.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_10EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(n).unwrap()).unwrap()
    }
}

/// The paths of the wikilinks in `text`.
fn wikilinks(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("[[") {
        let Some(len) = rest[start + 2..].find("]]") else {
            break;
        };
        out.push(&rest[start + 2..start + 2 + len]);
        rest = &rest[start + 2 + len + 2..];
    }
    out
}

/// Whether `link` is one name: `T` or `N` and a number, with clash suffixes (` 1`, a
/// repair of a repaired name ` 1 1`) or not.
fn one_name(link: &str) -> bool {
    let mut base = link;
    while let Some((head, n)) = base.rsplit_once(' ')
        && !n.is_empty()
        && n.chars().all(|c| c.is_ascii_digit())
    {
        base = head;
    }
    let mut chars = base.chars();
    matches!(chars.next(), Some('T' | 'N'))
        && !chars.as_str().is_empty()
        && chars.as_str().chars().all(|c| c.is_ascii_digit())
}

/// The names `d`'s vault document gives its files now, and the names the links in
/// `notes` hold there.
fn names_on(d: &Device, notes: &[FileId]) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = d
        .snapshot()
        .0
        .files
        .values()
        .map(|r| r.name.value.clone())
        .collect();
    for x in notes {
        names.extend(wikilinks(&d.text(*x)).iter().map(|l| format!("{l}.md")));
    }
    names
}

/// One random run: two devices rename three linked notes at random, with link updates,
/// and exchange at random, whole or the vault documents alone. A rename takes a new name,
/// or one the other device used that this device has not seen, so that renames meet on
/// one name (the same file, or two files that clash). A device never takes a name it has
/// seen, as a file's or in a link: a link to a name that another file then takes is
/// Known limit 4 (L4).
/// Returns the texts of the notes that link.
fn random_run(seed: u64) -> Vec<String> {
    let trace = std::env::var("ROBSIDIAN_MEND_TRACE").is_ok();
    let env = env(0x08C0_0000 + seed);
    let (a, b) = pair(&env, Backend::Memory);
    let mut rng = Rng(seed);
    let targets: Vec<FileId> = (0..3)
        .map(|i| a.create(&format!("T{i}.md"), &format!("t{i}\n")))
        .collect();
    let notes: Vec<FileId> = (0..2)
        .map(|i| a.create(&format!("X{i}.md"), "[[T0]] and [[T1]], [[T2]].\n"))
        .collect();
    a.settle();
    exchange(&a, &b);
    let mut fresh = 0;
    // The names each device used, and those it has seen.
    let mut used: [Vec<String>; 2] = [Vec::new(), Vec::new()];
    let mut known: [BTreeSet<String>; 2] = [names_on(&a, &notes), names_on(&b, &notes)];
    for _ in 0..12 {
        let who = rng.below(2);
        let (d, other) = if who == 0 { (&a, &b) } else { (&b, &a) };
        let op = rng.below(6);
        match op {
            0..=2 => {
                let t = targets[rng.below(3)];
                let theirs: Vec<&String> = used[1 - who]
                    .iter()
                    .filter(|n| !known[who].contains(*n))
                    .collect();
                let to = if theirs.is_empty() || rng.below(2) == 0 {
                    fresh += 1;
                    format!("N{fresh}.md")
                } else {
                    theirs[rng.below(theirs.len())].clone()
                };
                // A taken name is refused: nothing happens.
                let done = d.run(d.vault.rename(t, Device::path(&to), LINKS)).is_ok();
                d.settle();
                if trace {
                    eprintln!("{who} renames {t} to {to}: {done}");
                }
                used[who].push(to.clone());
                known[who].insert(to);
            }
            3 => exchange(&a, &b),
            4 => send(d, other, false),
            _ => send(d, other, true),
        }
        known[0].extend(names_on(&a, &notes));
        known[1].extend(names_on(&b, &notes));
        if trace {
            for d in [&a, &b] {
                let texts: Vec<String> = notes.iter().map(|x| d.text(*x)).collect();
                let names: Vec<String> = targets
                    .iter()
                    .map(|t| d.snapshot().0.files[t].name.value.clone())
                    .collect();
                eprintln!("  op {op}: {texts:?} {names:?}");
            }
        }
    }
    for _ in 0..3 {
        exchange(&a, &b);
    }
    assert_converged(&a, &b);
    notes.iter().map(|n| a.text(*n)).collect()
}

/// The row's random check: concurrent renames on two devices leave no link holding two
/// names. `ROBSIDIAN_MEND_RUNS` sets the number of runs.
#[test]
fn random_concurrent_renames_leave_no_link_with_two_names() {
    let runs = std::env::var("ROBSIDIAN_MEND_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(200u64);
    probes();
    let first = std::env::var("ROBSIDIAN_MEND_START")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0u64);
    for seed in first..first + runs {
        for text in random_run(seed) {
            for link in wikilinks(&text) {
                assert!(one_name(link), "seed {seed}: [[{link}]] in {text:?}");
            }
        }
    }
    let seen = probes();
    assert!(
        seen.contains_key("L3 met the winner's rewrite in the link"),
        "{seen:?}"
    );
}

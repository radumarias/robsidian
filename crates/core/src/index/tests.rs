#![allow(clippy::unwrap_used, clippy::expect_used, reason = "tests")]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::synthetic::synthetic_vault;
use super::*;
use crate::env::ManualEnv;

fn p(s: &str) -> VaultPath {
    VaultPath::new(s).unwrap()
}

struct Fixture {
    index: Index,
    env: ManualEnv,
    ids: BTreeMap<String, FileId>,
}

impl Fixture {
    fn new() -> Self {
        Self {
            index: Index::memory(Arc::new(ObsidianResolver)).unwrap(),
            env: ManualEnv::new(7),
            ids: BTreeMap::new(),
        }
    }

    fn id(&mut self, path: &str) -> FileId {
        let env = &self.env;
        *self
            .ids
            .entry(path.to_owned())
            .or_insert_with(|| FileId::generate(env))
    }

    fn put(&mut self, path: &str, text: &str) -> BTreeSet<FileId> {
        let id = self.id(path);
        self.index
            .apply(vec![Change::Put {
                id,
                path: p(path),
                text: Some(text.to_owned()),
            }])
            .unwrap()
    }

    fn links(&self, path: &str) -> Vec<(String, Option<String>)> {
        let id = self.ids[path].to_string();
        self.index
            .read(|c| {
                c.prepare(
                    "SELECT link.target, d.path FROM link JOIN file s ON s.id = link.note
                     LEFT JOIN file d ON d.id = link.dst
                     WHERE s.file_id = ?1 ORDER BY link.start, link.target",
                )?
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
            })
            .unwrap()
    }

    fn backlinks(&self, path: &str) -> Vec<String> {
        let id = self.ids[path].to_string();
        self.index
            .read(|c| {
                c.prepare(
                    "SELECT DISTINCT s.path FROM link JOIN file s ON s.id = link.note
                     JOIN file d ON d.id = link.dst WHERE d.file_id = ?1 ORDER BY s.path",
                )?
                .query_map([id], |r| r.get(0))?
                .collect()
            })
            .unwrap()
    }
}

#[test]
fn a_note_is_indexed_with_every_kind_of_row() {
    let mut f = Fixture::new();
    f.put("B.md", "# B\n");
    f.put(
        "A.md",
        "---\naliases: [Ay]\ntags: [Top]\nrelated: \"[[B]]\"\n---\n# Title é\n\n\
         See [[B#Title|b]] and [[Nowhere]] #inline/tag and [[#Title]].\n\n\
         - [ ] open task\n- [x] done\n\n![[B]]\n",
    );
    let c = f.index.counts().unwrap();
    assert_eq!(c.files, 2);
    assert_eq!(c.notes, 2);
    // [[B#Title|b]], [[Nowhere]], [[#Title]], ![[B]], related.
    assert_eq!(c.links, 5);
    assert_eq!(c.resolved, 4);
    assert_eq!(c.tags, 2);
    assert_eq!(c.aliases, 1);
    assert_eq!(c.headings, 2);
    assert_eq!(c.tasks, 2);
    assert_eq!(f.backlinks("B.md"), vec!["A.md"]);
    let tag_keys: Vec<String> = f
        .index
        .read(|c| {
            c.prepare("SELECT key FROM tag ORDER BY key")?
                .query_map([], |r| r.get(0))?
                .collect()
        })
        .unwrap();
    assert_eq!(tag_keys, vec!["inline/tag", "top"]);
    // Positions are UTF-16: "é" is one unit, so the heading ends one unit after its bytes do.
    let (start, end): (i64, i64) = f
        .index
        .read(|c| {
            c.query_row(
                "SELECT start, end FROM heading WHERE level = 1 AND text = 'Title é'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
        })
        .unwrap();
    assert_eq!(
        usize::try_from(end - start).unwrap(),
        "# Title é".encode_utf16().count()
    );
    // Full text: substring match, without case or accents, and in CJK.
    f.put("C.md", "東京の会議メモ and a Café");
    let hits = |q: &str| -> Vec<String> {
        f.index
            .read(|c| {
                c.prepare("SELECT file.path FROM fts JOIN file ON file.id = fts.rowid WHERE fts MATCH ?1 ORDER BY file.path")?
                    .query_map([q], |r| r.get(0))?
                    .collect()
            })
            .unwrap()
    };
    assert_eq!(hits("cafe"), vec!["C.md"]);
    assert_eq!(hits("titl*"), vec!["A.md"]);
    // A word inside a CJK run: through the trigram table, by MATCH from three
    // characters and by LIKE below that.
    assert_eq!(hits("会議"), Vec::<String>::new());
    let cjk = |sql: &str, q: &str| -> Vec<String> {
        f.index
            .read(|c| {
                c.prepare(&format!(
                    "SELECT file.path FROM fts_cjk JOIN file ON file.id = fts_cjk.rowid WHERE {sql}"
                ))?
                .query_map([q], |r| r.get(0))?
                .collect()
            })
            .unwrap()
    };
    assert_eq!(cjk("fts_cjk MATCH ?1", "\"の会議\""), vec!["C.md"]);
    assert_eq!(cjk("fts_cjk.text LIKE ?1", "%会議%"), vec!["C.md"]);
    assert_eq!(cjk("fts_cjk.text LIKE ?1", "%大阪%"), Vec::<String>::new());
}

#[test]
fn an_edit_writes_only_its_own_rows() {
    let mut f = Fixture::new();
    let vault = synthetic_vault(300, 1);
    let changes: Vec<Change> = vault
        .notes
        .iter()
        .map(|(path, text)| Change::Put {
            id: f.id(path.as_str()),
            path: path.clone(),
            text: Some(text.clone()),
        })
        .collect();
    f.index.apply(changes).unwrap();
    f.index.log_writes().unwrap();
    let before = f.index.dump().unwrap();

    let (path, text) = &vault.notes[17];
    let id = f.ids[path.as_str()];
    let edited = format!("{text}\nMore text with [[Note 3]] and #newtag.\n- [ ] new task\n");
    let updated = f.put(path.as_str(), &edited);
    let writes = f.index.take_writes().unwrap();
    assert_ne!(writes, Vec::new());
    assert!(
        writes.iter().all(|(_, w)| *w == Some(id)),
        "only the edited note's rows are written: {writes:?}"
    );
    // Appending at the end leaves every earlier row in place: one file update, one link,
    // one tag, one task.
    let mut tables: Vec<&str> = writes.iter().map(|(t, _)| t.as_str()).collect();
    tables.sort_unstable();
    assert_eq!(tables, vec!["file", "link", "tag", "task"]);

    let after = f.index.dump().unwrap();
    for (other, rows) in &before {
        if *other != id {
            assert_eq!(rows, &after[other], "another note's rows changed");
        }
    }
    assert_ne!(before[&id], after[&id]);
    // The event names the note and the note its new link points to.
    let n3 = f.ids["Folder 3/Note 3.md"];
    assert!(updated.contains(&id) && updated.contains(&n3));

    // The same text again writes nothing.
    assert!(f.put(path.as_str(), &edited).is_empty());
    assert_eq!(f.index.take_writes().unwrap(), Vec::new());
}

#[test]
fn renames_and_removals_resolve_links_again() {
    let mut f = Fixture::new();
    f.put("A.md", "[[Target]] [[Other]]");
    f.put("x/Target.md", "# T");
    assert_eq!(
        f.links("A.md"),
        vec![
            ("Target".to_owned(), Some("x/Target.md".to_owned())),
            ("Other".to_owned(), None)
        ]
    );
    // A note named like the unresolved link appears: only that link changes.
    f.index.log_writes().unwrap();
    let changed = f.put("Other.md", "");
    assert_eq!(f.links("A.md")[1].1.as_deref(), Some("Other.md"));
    let a = f.ids["A.md"];
    let other = f.ids["Other.md"];
    assert_eq!(changed, BTreeSet::from([a, other]));
    let writes = f.index.take_writes().unwrap();
    assert_eq!(
        writes,
        vec![
            ("file".to_owned(), Some(other)),
            ("file".to_owned(), Some(other)),
            ("link".to_owned(), Some(a))
        ]
    );

    // Renamed: the link to the old name is unresolved, the text is not parsed again.
    let target = f.ids["x/Target.md"];
    let changed = f
        .index
        .apply(vec![Change::Put {
            id: target,
            path: p("x/Renamed.md"),
            text: Some("# T".to_owned()),
        }])
        .unwrap();
    assert_eq!(changed, BTreeSet::from([a, target]));
    assert_eq!(f.links("A.md")[0].1, None);
    let writes = f.index.take_writes().unwrap();
    assert!(
        writes.iter().all(|(t, _)| t == "file" || t == "link"),
        "{writes:?}"
    );

    // Moved into another folder under the old name again: resolves.
    f.index
        .apply(vec![Change::Put {
            id: target,
            path: p("y/Target.md"),
            text: Some("# T".to_owned()),
        }])
        .unwrap();
    assert_eq!(f.links("A.md")[0].1.as_deref(), Some("y/Target.md"));

    // Removed: its links go, links to it are unresolved.
    let changed = f.index.apply(vec![Change::Remove { id: other }]).unwrap();
    assert_eq!(changed, BTreeSet::from([a, other]));
    assert_eq!(f.links("A.md")[1].1, None);
    assert!(!f.index.contains(other).unwrap());
    // Removing what is not there does nothing.
    assert!(
        f.index
            .apply(vec![Change::Remove { id: other }])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn attachments_are_link_targets_without_text() {
    let mut f = Fixture::new();
    f.put("A.md", "![[pic.png]] ![[Pic.PNG]] [[missing.png]]");
    let pic = f.id("img/pic.png");
    f.index
        .apply(vec![Change::Put {
            id: pic,
            path: p("img/pic.png"),
            text: None,
        }])
        .unwrap();
    let links = f.links("A.md");
    assert_eq!(links[0].1.as_deref(), Some("img/pic.png"));
    assert_eq!(links[1].1.as_deref(), Some("img/pic.png"));
    assert_eq!(links[2].1, None);
    let c = f.index.counts().unwrap();
    assert_eq!((c.files, c.notes), (2, 1));
    // A note that lost its text (held as bytes) keeps its file row and loses its rows.
    let a = f.ids["A.md"];
    f.index
        .apply(vec![Change::Put {
            id: a,
            path: p("A.md"),
            text: None,
        }])
        .unwrap();
    let c = f.index.counts().unwrap();
    assert_eq!((c.files, c.notes, c.links), (2, 0, 0));
}

/// The budgets of docs/design/index.md, natively: a 5,000-note vault indexes within
/// `NATIVE_BUILD_MS`, an edit of a 20 KB note within `NATIVE_EDIT_MS`. A timing test: run
/// alone, optimized (`cargo test --release -p robsidian-core --lib --
/// --test-threads=1 five_thousand`).
#[cfg(not(target_family = "wasm"))]
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: run alone with --release")]
fn five_thousand_notes_index_within_the_budget() {
    use std::time::Instant;

    use super::synthetic::SyntheticVault;

    const NATIVE_BUILD_MS: u128 = 1_500;
    const NATIVE_EDIT_MS: u128 = 4;

    let mut f = Fixture::new();
    let vault = synthetic_vault(5_000, 42);
    let bytes: usize = vault.notes.iter().map(|(_, t)| t.len()).sum();
    // As the vault builds it (docs/design/index.md, "Building"): every path first, then
    // the texts in batches.
    let paths: Vec<Change> = vault
        .attachments
        .iter()
        .chain(vault.notes.iter().map(|(p, _)| p))
        .map(|path| Change::Put {
            id: f.id(path.as_str()),
            path: path.clone(),
            text: None,
        })
        .collect();
    let texts: Vec<Change> = vault
        .notes
        .iter()
        .map(|(path, text)| Change::Put {
            id: f.ids[path.as_str()],
            path: path.clone(),
            text: Some(text.clone()),
        })
        .collect();
    let start = Instant::now();
    f.index.apply(paths).unwrap();
    for batch in texts.chunks(200) {
        f.index.apply(batch.to_vec()).unwrap();
    }
    let build = start.elapsed();
    let c = f.index.counts().unwrap();
    assert_eq!(c.notes, 5_000);

    let bytes_db: i64 = f
        .index
        .read(|c| {
            c.query_row(
                "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    eprintln!("index: database {} MB", bytes_db / 1_000_000);
    let path = vault.notes[2_500].0.as_str();
    let long = vault.long_text(2_500, 20 * 1024);
    f.put(path, &long);
    let edited = SyntheticVault::edit(&long);
    let start = Instant::now();
    f.put(path, &edited);
    let edit = start.elapsed();
    eprintln!(
        "index: 5,000 notes ({} KB) built in {} ms; an edit of a {} KB note in {} us; {c:?}",
        bytes / 1024,
        build.as_millis(),
        long.len() / 1024,
        edit.as_micros()
    );
    assert!(build.as_millis() <= NATIVE_BUILD_MS, "build took {build:?}");
    assert!(edit.as_millis() <= NATIVE_EDIT_MS, "edit took {edit:?}");
}

/// The fixture vault indexes: every note and every kind of row. Each link's file is
/// checked against `expected-links.json` in
/// `links::tests::fixture::the_index_resolves_the_fixture_as_obsidian_does`.
#[cfg(not(target_family = "wasm"))]
#[test]
fn the_fixture_vault_indexes() {
    fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<(String, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if rel.split('/').any(|s| s.starts_with('.')) {
                continue;
            }
            if path.is_dir() {
                walk(&path, root, out);
            } else {
                out.push((rel, std::fs::read(&path).unwrap()));
            }
        }
    }
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/vaults/sample");
    let mut files = Vec::new();
    walk(&root, &root, &mut files);
    let mut f = Fixture::new();
    let changes: Vec<Change> = files
        .iter()
        .map(|(rel, bytes)| {
            let path = p(rel);
            Change::Put {
                id: f.id(rel),
                text: path
                    .is_note()
                    .then(|| String::from_utf8(bytes.clone()).unwrap()),
                path,
            }
        })
        .collect();
    let notes = changes
        .iter()
        .filter(|c| matches!(c, Change::Put { text: Some(_), .. }))
        .count();
    f.index.apply(changes).unwrap();
    let c = f.index.counts().unwrap();
    assert_eq!(usize::try_from(c.notes).unwrap(), notes);
    assert!(
        c.links > 0 && c.tags > 0 && c.headings > 0 && c.tasks > 0,
        "{c:?}"
    );
    let unresolved: Vec<(String, String)> = f
        .index
        .read(|c| {
            c.prepare(
                "SELECT file.path, link.target FROM link JOIN file ON file.id = link.note
                 WHERE link.dst IS NULL ORDER BY file.path, link.target",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
        })
        .unwrap();
    eprintln!(
        "fixture vault: {} files; {c:?}; unresolved: {unresolved:?}",
        files.len()
    );
}

/// Row P5-09h: no statement the index runs is prepared again after its first run. A build in
/// batches, edits, renames and removals, and the vault's queries, each many times, with the
/// statements' `sqlite3_stmt_status(SQLITE_STMTSTATUS_REPREPARE)` read after every run.
///
/// The log starts after a first run of each kind: a note written and the queries run once.
/// FTS5 prepares some statements of its own while `CREATE VIRTUAL TABLE` runs, and SQLite
/// prepares each of them again, once, at its next run; and the first query creates the
/// executor's table in `temp`, after which SQLite prepares every statement of the connection
/// again, once (any change to the `temp` schema does that).
#[test]
fn the_index_prepares_each_statement_once() {
    use crate::query::{QueryOrder, QueryRequest};

    fn queries(index: &Index, id: FileId) {
        index
            .read(|c| {
                query::backlinks(c, id)?;
                query::outgoing_links(c, id)?;
                query::unresolved_links(c, Some(id))?;
                query::outline(c, id)?;
                query::tasks(c, Some(id))?;
                query::aliases(c, Some(id))?;
                query::unlinked_mentions(c, id)?;
                query::tags(c)?;
                query::files_with_tag(c, "moved")?;
                query::search(c, "note", 20)?;
                for query in ["tag:#moved", "path:Moved", "task:task", "note -moved"] {
                    let request = QueryRequest {
                        query: query.to_owned(),
                        match_case: false,
                        order: QueryOrder::Best,
                        limit: 10,
                    };
                    crate::query::exec::run(c, &request)?;
                }
                Ok(())
            })
            .unwrap();
    }

    let mut f = Fixture::new();
    f.put("Warm.md", "# Warm\n\n会議 [[Note 1]] #moved\n- [ ] task\n");
    queries(&f.index, f.ids["Warm.md"]);
    let log = f.index.record_statements().unwrap();
    let vault = synthetic_vault(300, 42);
    let paths: Vec<Change> = vault
        .attachments
        .iter()
        .chain(vault.notes.iter().map(|(p, _)| p))
        .map(|path| Change::Put {
            id: f.id(path.as_str()),
            path: path.clone(),
            text: None,
        })
        .collect();
    f.index.apply(paths).unwrap();
    let texts: Vec<Change> = vault
        .notes
        .iter()
        .map(|(path, text)| Change::Put {
            id: f.ids[path.as_str()],
            path: path.clone(),
            text: Some(text.clone()),
        })
        .collect();
    for batch in texts.chunks(50) {
        f.index.apply(batch.to_vec()).unwrap();
    }
    for (i, (path, text)) in vault.notes.iter().enumerate().take(40) {
        let path = path.as_str();
        f.put(
            path,
            &format!("{text}\n\nEdited #tag{i} [[{path}]] - [ ] task {i}\n"),
        );
    }
    for (path, _) in vault.notes.iter().skip(40).take(10) {
        let id = f.ids[path.as_str()];
        f.index
            .apply(vec![Change::Put {
                id,
                path: p(&format!("Moved/{}", path.as_str())),
                text: Some("# Moved\n[[Hub]] #moved".to_owned()),
            }])
            .unwrap();
    }
    for (path, _) in vault.notes.iter().skip(50).take(10) {
        let id = f.ids[path.as_str()];
        f.index.apply(vec![Change::Remove { id }]).unwrap();
    }
    for (path, _) in vault.notes.iter().skip(60).take(20) {
        queries(&f.index, f.ids[path.as_str()]);
    }
    assert_eq!(log.reprepared(), Vec::new());
    let statements = log.statements();
    assert!(
        statements.len() >= 20 && log.repeated_runs() >= 5_000,
        "{} statements, {} runs",
        statements.len(),
        log.repeated_runs()
    );
}

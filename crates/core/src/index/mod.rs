//! The vault index: notes, links and backlinks, tags, aliases, headings, tasks and the
//! full text, in an in-memory SQLite database with FTS5 (docs/design/index.md, P1-04a).
//!
//! The index is derived data. It is built from the notes' texts when a vault opens and
//! kept current by [`Index::apply`], which the vault calls after every change with the
//! files that changed: a note's rows are diffed against its new metadata, so an edit
//! writes only the rows of the note that changed, and links are re-resolved only under
//! the name keys whose files appeared, moved or went.
//!
//! The queries (P1-04b) are in [`query`]; `Vault`'s public methods run them on the
//! connection through `Vault::query_index`.

pub(crate) mod cjk;
pub(crate) mod graph;
mod keys;
pub(crate) mod query;
mod resolve;
mod rows;
mod schema;
#[cfg(any(test, feature = "test-util"))]
pub mod synthetic;
#[cfg(test)]
mod tests;

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rusqlite::{Connection, OptionalExtension, Transaction, params};

pub(crate) use keys::loose;
pub use keys::{link_key, name_key, tag_key, text_key};
pub use resolve::{LinkResolver, ObsidianResolver};

use crate::api::{FileId, VaultPath};
use crate::error::Result;
use crate::markdown::parse_note;
use crate::model::Hash;
use rows::{Cell, DST, NoteRows, note_rows, sync_table};
use schema::NOTE_TABLES;

/// One change to apply: what a file is now, or that it is gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// The file `id` is visible at `path`. `text` is the text of a note held as text;
    /// `None` for an attachment or a note held as bytes, which are indexed by name only
    /// (links can resolve to them).
    Put {
        /// The file.
        id: FileId,
        /// Where it is now.
        path: VaultPath,
        /// The note's text, if it has one.
        text: Option<String>,
    },
    /// The file is not visible any more: deleted, trashed or merged away.
    Remove {
        /// The file.
        id: FileId,
    },
}

/// The vault's index. Cheap to clone; every clone is the same database.
#[derive(Clone)]
pub struct Index {
    inner: Arc<Inner>,
}

struct Inner {
    /// Never held across an `.await`: taken only inside blocking work.
    conn: Mutex<Connection>,
    resolver: Arc<dyn LinkResolver>,
    /// Files by name key, sorted by path, as far as runs have looked them up. Kept
    /// between runs; a run that fails drops it.
    candidates: Mutex<Candidates>,
}

type Candidates = HashMap<String, Vec<(i64, VaultPath)>>;

/// How many rows each table holds (tests, benchmarks, the design note's numbers).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Files, notes and attachments.
    pub files: u64,
    /// Notes with a text.
    pub notes: u64,
    /// Links, embeds and property links.
    pub links: u64,
    /// Links that resolve to a file.
    pub resolved: u64,
    /// Tags, frontmatter and inline.
    pub tags: u64,
    /// Aliases.
    pub aliases: u64,
    /// Headings.
    pub headings: u64,
    /// Tasks.
    pub tasks: u64,
}

/// Prepared statements kept per connection: every statement the index runs, with room.
const STATEMENT_CACHE: usize = 64;

impl Index {
    /// An empty index in memory, resolving links with `resolver`.
    ///
    /// # Errors
    ///
    /// SQLite could not open a database or build the schema (FTS5 missing).
    pub fn memory(resolver: Arc<dyn LinkResolver>) -> Result<Index> {
        let conn = Connection::open_in_memory()?;
        // More distinct statements than rusqlite's default cache of 16 run on every apply
        // (three for each table of `NOTE_TABLES`, and the file and FTS ones), so the cache
        // evicted and prepared them again for each note: 11 percent of a build (P5-09b).
        conn.set_prepared_statement_cache_capacity(STATEMENT_CACHE);
        crate::sqlite_conn::configure(&conn)?;
        conn.execute_batch(schema::SCHEMA)?;
        conn.execute_batch(&format!("PRAGMA user_version = {};", schema::VERSION))?;
        #[allow(
            clippy::arc_with_non_send_sync,
            reason = "Connection is Send; on Wasm nothing is"
        )]
        Ok(Index {
            inner: Arc::new(Inner {
                conn: Mutex::new(conn),
                resolver,
                candidates: Mutex::new(HashMap::new()),
            }),
        })
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.inner
            .conn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Applies `changes` in one transaction and returns the files whose index rows
    /// changed or whose backlinks changed: what an `IndexUpdated` event names. Blocking:
    /// the vault runs it through `Env::spawn_blocking`.
    ///
    /// # Errors
    ///
    /// A SQLite failure; nothing is applied then.
    pub fn apply(&self, changes: Vec<Change>) -> Result<BTreeSet<FileId>> {
        let mut conn = self.conn();
        let cached = core::mem::take(
            &mut *self
                .inner
                .candidates
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let tx = conn.transaction()?;
        let mut run = Run {
            tx: &tx,
            resolver: &*self.inner.resolver,
            candidates: cached,
            keys: BTreeSet::new(),
            moved: BTreeSet::new(),
            fresh: BTreeSet::new(),
            touched: BTreeSet::new(),
            removed: BTreeSet::new(),
        };
        // Paths first, so that the links parsed below resolve against every file of the
        // change; then the texts; then the links the paths changed.
        let mut texts = Vec::new();
        for change in changes {
            match change {
                Change::Put { id, path, text } => {
                    if let Some((row, hash, new)) = run.put(id, &path, text.as_deref())? {
                        texts.push((row, path, text, hash, new));
                    }
                }
                Change::Remove { id } => run.remove(id)?,
            }
        }
        for (row, path, text, hash, new) in texts {
            run.content(row, &path, text.as_deref(), hash.as_deref(), new)?;
        }
        run.resolve_again()?;
        let out = run.ids()?;
        let cached = run.candidates;
        tx.commit()?;
        *self
            .inner
            .candidates
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = cached;
        Ok(out)
    }

    /// Watches every statement the index runs from now on (feature `test-util`, row
    /// P5-09h): runs and re-prepares, by SQL text.
    ///
    /// # Errors
    ///
    /// When SQLite refuses the trace callback.
    #[cfg(any(test, feature = "test-util"))]
    pub fn record_statements(&self) -> Result<crate::storage::StatementLog> {
        let log = crate::storage::StatementLog::default();
        log.attach(&mut self.conn())?;
        Ok(log)
    }

    /// Runs `f` on the index's connection. Blocking.
    ///
    /// # Errors
    ///
    /// What `f` returns.
    pub(crate) fn read<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T> {
        Ok(f(&self.conn())?)
    }

    /// Whether the index holds `id`.
    ///
    /// # Errors
    ///
    /// A SQLite failure.
    pub fn contains(&self, id: FileId) -> Result<bool> {
        self.read(|c| {
            c.query_row(
                "SELECT 1 FROM file WHERE file_id = ?1",
                [id.to_string()],
                |_| Ok(()),
            )
            .optional()
            .map(|r| r.is_some())
        })
    }

    /// How many rows each table holds.
    ///
    /// # Errors
    ///
    /// A SQLite failure.
    pub fn counts(&self) -> Result<Counts> {
        self.read(|c| {
            let n = |sql: &str| -> rusqlite::Result<u64> {
                c.query_row(sql, [], |r| r.get::<_, i64>(0))
                    .map(|v| u64::try_from(v).unwrap_or(0))
            };
            Ok(Counts {
                files: n("SELECT count(*) FROM file")?,
                notes: n("SELECT count(*) FROM file WHERE hash IS NOT NULL")?,
                links: n("SELECT count(*) FROM link")?,
                resolved: n("SELECT count(*) FROM link WHERE dst IS NOT NULL")?,
                tags: n("SELECT count(*) FROM tag")?,
                aliases: n("SELECT count(*) FROM alias")?,
                headings: n("SELECT count(*) FROM heading")?,
                tasks: n("SELECT count(*) FROM task")?,
            })
        })
    }
}

/// One `apply`: its transaction and what it learned along the way.
struct Run<'a> {
    tx: &'a Transaction<'a>,
    resolver: &'a dyn LinkResolver,
    /// Files by name key, sorted by path, as far as runs have looked them up.
    candidates: Candidates,
    /// Name keys whose files appeared, moved or went: their links are resolved again.
    keys: BTreeSet<String>,
    /// Notes that moved: their own links are resolved again.
    moved: BTreeSet<i64>,
    /// Notes whose links were parsed and resolved in this run, after every path change.
    fresh: BTreeSet<i64>,
    /// `file.id`s whose rows or backlinks changed.
    touched: BTreeSet<i64>,
    /// Files removed, which `touched` can no longer name.
    removed: BTreeSet<FileId>,
}

/// A file whose text changed: its row, the text's hash, and whether the row is new.
type Retext = (i64, Option<Vec<u8>>, bool);

/// A file's row as stored.
struct Stored {
    id: i64,
    path: String,
    key: String,
    hash: Option<Vec<u8>>,
}

impl Run<'_> {
    fn stored(&self, id: FileId) -> rusqlite::Result<Option<Stored>> {
        self.tx
            .prepare_cached("SELECT id, path, name_key, hash FROM file WHERE file_id = ?1")?
            .query_row([id.to_string()], |r| {
                Ok(Stored {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    key: r.get(2)?,
                    hash: r.get(3)?,
                })
            })
            .optional()
    }

    /// A key whose set of files changed.
    fn key_changed(&mut self, key: String) {
        self.candidates.remove(&key);
        self.keys.insert(key);
    }

    /// Brings the file's row to `path`. Returns the row, the text's hash and whether the
    /// row is new when the text changed, for [`Run::content`].
    fn put(&mut self, id: FileId, path: &VaultPath, text: Option<&str>) -> Result<Option<Retext>> {
        let key = name_key(path);
        let name = keys::display_name(path);
        let hash = text.map(|t| Hash::of(t.as_bytes()).0.to_vec());
        let (row, content_changed, new) = match self.stored(id)? {
            None => {
                self.tx
                    .prepare_cached(
                        "INSERT INTO file (file_id, path, name, name_key, is_note)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                    )?
                    .execute(params![
                        id.to_string(),
                        path.as_str(),
                        name,
                        key,
                        path.is_note()
                    ])?;
                let row = self.tx.last_insert_rowid();
                self.touched.insert(row);
                self.key_changed(key);
                (row, true, true)
            }
            Some(old) => {
                if old.path != path.as_str() {
                    self.tx
                        .prepare_cached(
                            "UPDATE file SET path = ?2, name = ?3, name_key = ?4, is_note = ?5
                             WHERE id = ?1",
                        )?
                        .execute(params![old.id, path.as_str(), name, key, path.is_note()])?;
                    if old.hash.is_some() && old.hash == hash {
                        self.tx
                            .prepare_cached("UPDATE fts SET title = ?2 WHERE rowid = ?1")?
                            .execute(params![old.id, name])?;
                    }
                    self.touched.insert(old.id);
                    self.moved.insert(old.id);
                    self.key_changed(old.key);
                    self.key_changed(key);
                }
                let changed = old.hash != hash;
                (old.id, changed, false)
            }
        };
        Ok(content_changed.then_some((row, hash, new)))
    }

    /// A note's text changed (or it lost or gained one): its rows are diffed.
    fn content(
        &mut self,
        row: i64,
        path: &VaultPath,
        text: Option<&str>,
        hash: Option<&[u8]>,
        new: bool,
    ) -> Result<()> {
        let (title, rows) = match text {
            Some(text) => {
                let mut meta = parse_note(text);
                meta.to_utf16(text);
                (meta.title.clone(), note_rows(&meta))
            }
            None => (
                None,
                NoteRows {
                    links: Vec::new(),
                    others: Default::default(),
                },
            ),
        };
        self.tx
            .prepare_cached("UPDATE file SET hash = ?2, title = ?3 WHERE id = ?1")?
            .execute(params![row, hash, title])?;
        self.tx
            .prepare_cached("DELETE FROM fts WHERE rowid = ?1")?
            .execute([row])?;
        self.tx
            .prepare_cached("DELETE FROM fts_cjk WHERE rowid = ?1")?
            .execute([row])?;
        if let Some(text) = text {
            self.tx
                .prepare_cached("INSERT INTO fts (rowid, title, body) VALUES (?1, ?2, ?3)")?
                .execute(params![row, keys::display_name(path), text])?;
            let runs = cjk::runs(text);
            if !runs.is_empty() {
                self.tx
                    .prepare_cached("INSERT INTO fts_cjk (rowid, text) VALUES (?1, ?2)")?
                    .execute(params![row, runs])?;
            }
        }
        self.touched.insert(row);
        self.fresh.insert(row);

        let mut links = Vec::with_capacity(rows.links.len());
        for pending in rows.links {
            let mut link = pending.row;
            let dst = if pending.target.trim().is_empty() {
                Some(row)
            } else {
                self.resolve(path, &pending.target)?
            };
            link[DST] = dst.map_or(Cell::Null, Cell::Int);
            links.push(link);
        }
        let written = sync_table(self.tx, 0, row, links, new)?;
        for link in written.deleted.iter().chain(&written.inserted) {
            if let Cell::Int(dst) = link[DST] {
                self.touched.insert(dst);
            }
        }
        for (i, table_rows) in rows.others.into_iter().enumerate() {
            sync_table(self.tx, i + 1, row, table_rows, new)?;
        }
        Ok(())
    }

    fn remove(&mut self, id: FileId) -> Result<()> {
        let Some(old) = self.stored(id)? else {
            return Ok(());
        };
        let dsts: Vec<i64> = self
            .tx
            .prepare_cached("SELECT dst FROM link WHERE note = ?1 AND dst IS NOT NULL")?
            .query_map([old.id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        self.touched.extend(dsts);
        for (table, _) in NOTE_TABLES {
            self.tx
                .prepare_cached(&format!("DELETE FROM {table} WHERE note = ?1"))?
                .execute([old.id])?;
        }
        self.tx
            .prepare_cached("DELETE FROM fts WHERE rowid = ?1")?
            .execute([old.id])?;
        self.tx
            .prepare_cached("DELETE FROM fts_cjk WHERE rowid = ?1")?
            .execute([old.id])?;
        self.tx
            .prepare_cached("DELETE FROM file WHERE id = ?1")?
            .execute([old.id])?;
        self.touched.remove(&old.id);
        self.moved.remove(&old.id);
        self.fresh.remove(&old.id);
        self.removed.insert(id);
        self.key_changed(old.key);
        Ok(())
    }

    /// The `file.id` a link from `from` to `target` resolves to.
    fn resolve(&mut self, from: &VaultPath, target: &str) -> Result<Option<i64>> {
        let key = link_key(target);
        if !self.candidates.contains_key(&key) {
            let found: Vec<(i64, VaultPath)> = self
                .tx
                .prepare_cached("SELECT id, path FROM file WHERE name_key = ?1 ORDER BY path")?
                .query_map([&key], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))?
                .filter_map(|r| match r {
                    Ok((id, p)) => VaultPath::new(p).ok().map(|p| Ok((id, p))),
                    Err(e) => Some(Err(e)),
                })
                .collect::<rusqlite::Result<_>>()?;
            self.candidates.insert(key.clone(), found);
        }
        let found = &self.candidates[&key];
        if found.is_empty() {
            return Ok(None);
        }
        let paths: Vec<&VaultPath> = found.iter().map(|(_, p)| p).collect();
        Ok(self
            .resolver
            .resolve(from, target, &paths)
            .and_then(|i| found.get(i))
            .map(|(id, _)| *id))
    }

    /// Resolves again the links under every changed key and the links of every note that
    /// moved, writing only the `dst`s that differ.
    fn resolve_again(&mut self) -> Result<()> {
        let mut links: Vec<(i64, i64, String, Option<i64>, String)> = Vec::new();
        let by_key = "SELECT link.rowid, link.note, link.target, link.dst, file.path
                      FROM link JOIN file ON file.id = link.note WHERE link.key = ?1";
        for key in core::mem::take(&mut self.keys) {
            if key.is_empty() {
                continue;
            }
            let mut stmt = self.tx.prepare_cached(by_key)?;
            let found = stmt.query_map([&key], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            for link in found {
                links.push(link?);
            }
        }
        let by_note = "SELECT link.rowid, link.note, link.target, link.dst, file.path
                       FROM link JOIN file ON file.id = link.note
                       WHERE link.note = ?1 AND trim(link.target) != ''";
        for note in core::mem::take(&mut self.moved) {
            if self.fresh.contains(&note) {
                continue;
            }
            let mut stmt = self.tx.prepare_cached(by_note)?;
            let found = stmt.query_map([note], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            for link in found {
                links.push(link?);
            }
        }
        links.retain(|l| !self.fresh.contains(&l.1));
        links.sort_unstable_by_key(|l| l.0);
        links.dedup_by_key(|l| l.0);
        for (rowid, note, target, dst, from) in links {
            let Ok(from) = VaultPath::new(from) else {
                continue;
            };
            let now = self.resolve(&from, &target)?;
            if now != dst {
                self.tx
                    .prepare_cached("UPDATE link SET dst = ?2 WHERE rowid = ?1")?
                    .execute(params![rowid, now])?;
                self.touched.insert(note);
                self.touched.extend(dst);
                self.touched.extend(now);
            }
        }
        Ok(())
    }

    /// The ids of every touched file, and of every removed one.
    fn ids(&self) -> Result<BTreeSet<FileId>> {
        let mut out = self.removed.clone();
        let mut stmt = self
            .tx
            .prepare_cached("SELECT file_id FROM file WHERE id = ?1")?;
        for row in &self.touched {
            if let Some(id) = stmt
                .query_row([row], |r| r.get::<_, String>(0))
                .optional()?
                && let Ok(id) = FileId::parse(&id)
            {
                out.insert(id);
            }
        }
        Ok(out)
    }
}

/// Test tools: a log of every row write by note, through temporary triggers.
#[cfg(any(test, feature = "test-util"))]
use core::fmt::Write as _;

#[cfg(any(test, feature = "test-util"))]
impl Index {
    /// Starts logging writes: every insert, update and delete of a row a note owns, and of
    /// its `file` row, is recorded with the note's `file.id`.
    ///
    /// # Errors
    ///
    /// A SQLite failure.
    pub fn log_writes(&self) -> Result<()> {
        let mut sql = String::from(
            "CREATE TEMP TABLE IF NOT EXISTS written (tbl TEXT NOT NULL, note INTEGER NOT NULL);",
        );
        let mut each = |table: &str, col: &str| {
            for (op, row) in [("INSERT", "NEW"), ("UPDATE", "NEW"), ("DELETE", "OLD")] {
                let _ = write!(
                    sql,
                    "CREATE TEMP TRIGGER IF NOT EXISTS log_{table}_{op} AFTER {op} ON main.{table}
                     BEGIN INSERT INTO written VALUES ('{table}', {row}.{col}); END;"
                );
            }
        };
        each("file", "id");
        for (table, _) in NOTE_TABLES {
            each(table, "note");
        }
        self.conn().execute_batch(&sql)?;
        Ok(())
    }

    /// The writes logged since the last call, as (table, file) pairs, and clears the log.
    /// A row of a removed file is named by `None`.
    ///
    /// # Errors
    ///
    /// A SQLite failure.
    pub fn take_writes(&self) -> Result<Vec<(String, Option<FileId>)>> {
        let conn = self.conn();
        let out = conn
            .prepare(
                "SELECT written.tbl, file.file_id FROM written
                 LEFT JOIN file ON file.id = written.note ORDER BY written.rowid",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?)))?
            .map(|r| r.map(|(t, id)| (t, id.and_then(|id| FileId::parse(&id).ok()))))
            .collect::<rusqlite::Result<_>>()?;
        conn.execute_batch("DELETE FROM written;")?;
        Ok(out)
    }

    /// Every row the index holds, per file, as text: what a snapshot test compares. The
    /// full-text row is included; a link's target is named by its file id.
    ///
    /// # Errors
    ///
    /// A SQLite failure.
    pub fn dump(&self) -> Result<std::collections::BTreeMap<FileId, String>> {
        self.read(|c| {
            let mut out = std::collections::BTreeMap::new();
            let files: Vec<(i64, String, String)> = c
                .prepare("SELECT id, file_id, path || '|' || ifnull(title, '') || '|' || ifnull(hex(hash), '') FROM file")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (row, id, head) in files {
                let mut text = head;
                for (table, columns) in NOTE_TABLES {
                    let mut rows = Vec::new();
                    for (_, mut r) in rows::stored(c, table, columns, row)? {
                        // A link's `dst` by file id: rowids differ between builds.
                        if *table == "link"
                            && let Cell::Int(dst) = r[DST]
                        {
                            let id: String = c.query_row(
                                "SELECT file_id FROM file WHERE id = ?1",
                                [dst],
                                |r| r.get(0),
                            )?;
                            r[DST] = Cell::Text(id);
                        }
                        rows.push(format!("{table}{r:?}"));
                    }
                    rows.sort();
                    for r in rows {
                        text.push('\n');
                        text.push_str(&r);
                    }
                }
                let fts: Option<(String, String)> = c
                    .query_row(
                        "SELECT title, body FROM fts WHERE rowid = ?1",
                        [row],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                if let Some((title, body)) = fts {
                    let _ = write!(text, "\nfts[{title:?}, {} bytes]", body.len());
                }
                if let Ok(id) = FileId::parse(&id) {
                    out.insert(id, text);
                }
            }
            Ok(out)
        })
    }
}

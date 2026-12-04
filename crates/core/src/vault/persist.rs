//! The document model's tables in private state, and the one way they are changed: a list
//! of [`Row`]s run in one `StateStore` transaction.
//!
//! Every document commit goes through [`append_update`] inside that transaction, so the
//! update, its record and (in a provisional vault) the note's first text are stored
//! together or not at all (decision 16 of document-model.md).

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::model::DiskRecord;
use crate::api::{FileId, LineageId, Origin, Timestamp, VaultPath};
use crate::error::{Error, Result};
use crate::model::envelope::Envelope;
use crate::model::{FolderId, Hash};
use crate::storage::{EntryKind, FileIdentity, FileStat, SqliteStorage, Version, WriteCondition};

/// Version 2 of the state schema (version 1 is storage.md's `fs_` tables).
const V2: &str = "
CREATE TABLE dm_doc (
  doc        TEXT PRIMARY KEY,
  lineage    TEXT,
  base       BLOB NOT NULL,
  candidate  BLOB,
  cand_upto  INTEGER,
  first_text BLOB
);
CREATE TABLE dm_tail (
  seq  INTEGER PRIMARY KEY AUTOINCREMENT,
  doc  TEXT NOT NULL,
  data BLOB NOT NULL
);
CREATE INDEX dm_tail_doc ON dm_tail (doc, seq);
CREATE TABLE dm_file (
  file_id    TEXT PRIMARY KEY,
  path       TEXT UNIQUE,
  size       INTEGER NOT NULL,
  modified   INTEGER NOT NULL,
  version    BLOB,
  identity   BLOB,
  hash       BLOB NOT NULL,
  envelope   BLOB,
  trash_path TEXT,
  flags      INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE dm_folder (folder_id TEXT PRIMARY KEY, path TEXT NOT NULL);
CREATE TABLE dm_alias (old TEXT PRIMARY KEY, new TEXT NOT NULL);
CREATE TABLE dm_meta (key TEXT PRIMARY KEY, value);
CREATE TABLE op_log (
  seq      INTEGER PRIMARY KEY AUTOINCREMENT,
  op       INTEGER NOT NULL,
  file_id  TEXT,
  path     TEXT NOT NULL,
  to_path  TEXT,
  old_hash BLOB,
  new_hash BLOB,
  files    BLOB
);
CREATE TABLE dm_join (
  seq     INTEGER PRIMARY KEY,
  kind    INTEGER NOT NULL,
  file_id TEXT,
  path    TEXT,
  data    BLOB,
  done    INTEGER NOT NULL DEFAULT 0
);
";

/// Version 3: the link-rewrite journal (P1-08c; document-model.md, "Links and renames"),
/// one row per rename or move whose link rewrites this device made, keyed by its entry
/// and `rev`.
const V3: &str = "
CREATE TABLE dm_journal (
  key  TEXT PRIMARY KEY,
  data BLOB NOT NULL
);
";

/// The vault's migrations, passed to `StateStore::migrate`: `MIGRATIONS[i]` takes the
/// schema from version `i + 1` to `i + 2`. (The index is not in state: P1-04a keeps it
/// in memory, docs/design/index.md.)
pub(crate) const MIGRATIONS: &[&str] = &[V2, V3, super::proposals::V4];

const FLAG_SUSPENDED: i64 = 1;

/// A `dm_join` row's kind: a conflict copy the join made, kept until acknowledged.
const JOIN_COPY: i64 = 1;

/// Which document a row is about.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum DocKey {
    Vault,
    Note(FileId),
}

impl DocKey {
    fn key(self) -> String {
        match self {
            Self::Vault => "vault".to_owned(),
            Self::Note(id) => id.to_string(),
        }
    }
}

/// Where a document change came from. `Received` is what another replica made; the others
/// were made here. The public [`Origin`] is derived from it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Source {
    /// An app edit or an API call.
    Local,
    /// An accepted agent edit (docs/design/agent-tools.md).
    Agent,
    /// An outside change to a file.
    Disk,
    /// A file found by the scan.
    Import,
    /// A repair, a twin merge or a resurrection made here.
    Repair,
    /// The op-log recovery at open.
    Recovery,
    /// An update from another replica.
    Received,
}

impl Source {
    pub(crate) fn origin(self) -> Origin {
        match self {
            Self::Local => Origin::Local,
            Self::Agent => Origin::Agent,
            Self::Disk | Self::Import | Self::Recovery => Origin::Disk,
            Self::Repair | Self::Received => Origin::Sync,
        }
    }

    /// The `yrs` transaction origin.
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Self::Local | Self::Agent => "local",
            Self::Disk | Self::Import | Self::Recovery => "disk",
            Self::Repair | Self::Received => "sync",
        }
    }
}

/// One committed document change.
#[derive(Clone, Debug)]
pub(crate) struct Commit {
    pub(crate) doc: DocKey,
    /// An update v1: the transaction's own, or the bytes as received.
    pub(crate) update: Vec<u8>,
    pub(crate) source: Source,
    /// In a provisional vault, the text a note held at its genesis, when this change is
    /// the one that leaves it.
    pub(crate) first_text: Option<Vec<u8>>,
    /// The vault document's remembered registers, encoded, when this change changed them
    /// (P1-02p): no bytes when none is left. Of several commits in one transaction the
    /// last that carries them wins.
    pub(crate) remembered: Option<Vec<u8>>,
    /// The document session whose editor made the change, so it is not echoed back.
    pub(crate) session: Option<crate::api::SessionId>,
}

/// Which tail rows a new base covers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TailCut {
    /// Every row: the base is the document as it is.
    All,
    /// Rows up to this `seq`: the candidate's.
    Upto(i64),
    /// None: the base moves, the tail stays (the scratch merge).
    Keep,
}

/// One of storage.md's file operations, as an `op_log` row.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum FileOp {
    Write {
        file_id: FileId,
        path: VaultPath,
        old_hash: Option<Hash>,
        new_hash: Hash,
    },
    Rename {
        file_id: FileId,
        from: VaultPath,
        to: VaultPath,
        hash: Hash,
    },
    Remove {
        file_id: FileId,
        path: VaultPath,
        old_hash: Hash,
    },
    RenameDir {
        folder_id: FolderId,
        from: VaultPath,
        to: VaultPath,
    },
}

impl FileOp {
    /// The paths the operation touches.
    pub(crate) fn paths(&self) -> Vec<&VaultPath> {
        match self {
            Self::Write { path, .. } | Self::Remove { path, .. } => vec![path],
            Self::Rename { from, to, .. } | Self::RenameDir { from, to, .. } => vec![from, to],
        }
    }
}

/// One change to private state. A transaction runs a list of them in order.
pub(crate) enum Row {
    Commit(Commit),
    /// A note document's row, when it has none yet.
    EnsureDoc {
        doc: DocKey,
        lineage: Option<LineageId>,
        base: Vec<u8>,
    },
    SetBase {
        doc: DocKey,
        base: Vec<u8>,
        cut: TailCut,
    },
    /// Replaces a note's base and whole tail (a twin keeper taking the loser's base).
    Rebase {
        doc: DocKey,
        base: Vec<u8>,
        tail: Vec<u8>,
    },
    SetCandidate {
        doc: DocKey,
        candidate: Option<(Vec<u8>, i64)>,
    },
    PutFile(FileId, DiskRecord),
    DeleteFile(FileId),
    PutFolder(FolderId, VaultPath),
    DeleteFolder(FolderId),
    SetAttached(bool),
    OpBegin(FileOp),
    OpEnd(i64),
    /// Replaces a document's row and whole tail (the join): no candidate, no first text.
    ReplaceDoc {
        doc: DocKey,
        lineage: Option<LineageId>,
        base: Vec<u8>,
        tail: Vec<Vec<u8>>,
    },
    /// Moves a note document's row and tail to another key (the join's R0).
    RekeyDoc {
        from: FileId,
        to: FileId,
    },
    /// Removes a note document's row and tail (a provisional document the join dropped).
    DropDoc(FileId),
    /// A local alias: an id the join replaced, to the shared entry it now is.
    PutAlias(FileId, FileId),
    /// The conflict copies a join made, kept until acknowledged (`dm_join`).
    JoinCopies(Vec<(FileId, VaultPath)>),
    /// Forgets the join's conflict copies.
    AckJoin,
    /// The vault document's remembered registers, rewritten whole: at open, when some of
    /// the stored ones did not decode (P1-02p). No bytes removes the row.
    SetRemembered(Vec<u8>),
    /// One entry of the link-rewrite journal, written whole (P1-08c).
    PutJournal(String, Vec<u8>),
    /// Removes one entry of the journal.
    DropJournal(String),
    /// Removes every entry of the journal: the join, whose provisional renames no other
    /// device ever receives.
    ClearJournal,
    /// A new proposed edit with its hunks (docs/design/agent-tools.md).
    PutProposal(Box<super::proposals::Record>),
    /// Hunks' new states, and the time the proposal closed when it did.
    ProposalStates {
        id: crate::api::ProposalId,
        states: Vec<(u32, super::proposals::Stored)>,
        closed: Option<Timestamp>,
    },
    /// Removes every proposal of notes deleted for good.
    PurgeProposals(Vec<FileId>),
    /// Removes proposals closed before the time.
    PruneProposals(Timestamp),
    /// Moves every proposal of a note to its new id: the join, next to its alias.
    RekeyProposals(FileId, FileId),
    /// The colocated note write: the file in the same transaction as its record.
    WriteFile {
        files: SqliteStorage,
        id: FileId,
        record: DiskRecord,
        bytes: Vec<u8>,
        when: WriteCondition,
    },
}

/// What a transaction gave back.
#[derive(Default, Debug)]
pub(crate) struct Done {
    /// The `seq` of each commit's tail row, in order.
    pub(crate) tail: Vec<(DocKey, i64)>,
    /// The `seq` of each op-log row begun.
    pub(crate) ops: Vec<i64>,
    /// The record each colocated write stored.
    pub(crate) written: Vec<(FileId, DiskRecord)>,
}

/// The `dm_meta` key of the vault document's remembered registers (P1-02p).
const REMEMBERED: &str = "remembered";

/// Appends a document change to its tail, with its first text when it has one and the
/// vault document's remembered registers when it changed them.
pub(crate) fn append_update(tx: &Transaction<'_>, commit: &Commit) -> Result<i64> {
    let key = commit.doc.key();
    // The vault document's row is made by its first commit (a note's by `EnsureDoc`).
    tx.execute(
        "INSERT OR IGNORE INTO dm_doc (doc, base) VALUES (?1, ?2)",
        params![key, crate::model::client::EMPTY_UPDATE.to_vec()],
    )?;
    if let Some(first) = &commit.first_text {
        tx.execute(
            "UPDATE dm_doc SET first_text = ?2 WHERE doc = ?1",
            params![key, first],
        )?;
    }
    if let Some(bytes) = &commit.remembered {
        set_remembered(tx, bytes)?;
    }
    tx.execute(
        "INSERT INTO dm_tail (doc, data) VALUES (?1, ?2)",
        params![key, commit.update],
    )?;
    Ok(tx.last_insert_rowid())
}

/// Stores the vault document's remembered registers; no bytes removes the row.
fn set_remembered(tx: &Transaction<'_>, bytes: &[u8]) -> Result<()> {
    if bytes.is_empty() {
        tx.execute("DELETE FROM dm_meta WHERE key = ?1", [REMEMBERED])?;
    } else {
        tx.execute(
            "INSERT OR REPLACE INTO dm_meta (key, value) VALUES (?1, ?2)",
            params![REMEMBERED, bytes],
        )?;
    }
    Ok(())
}

fn opt_bytes(b: Option<&[u8]>) -> Option<Vec<u8>> {
    b.map(<[u8]>::to_vec)
}

fn put_file(tx: &Transaction<'_>, id: FileId, r: &DiskRecord) -> Result<()> {
    tx.execute("DELETE FROM dm_file WHERE file_id = ?1", [id.to_string()])?;
    if let Some(path) = &r.path {
        // A path held by another entry's stale record moves to this one.
        tx.execute("DELETE FROM dm_file WHERE path = ?1", [path.as_str()])?;
    }
    tx.execute(
        "INSERT INTO dm_file (file_id, path, size, modified, version, identity, hash, envelope,
                              trash_path, flags)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            id.to_string(),
            r.path.as_ref().map(VaultPath::as_str),
            i64::try_from(r.stat.size).unwrap_or(i64::MAX),
            r.stat.modified.as_millis(),
            opt_bytes(r.stat.version.as_ref().map(|v| &*v.0)),
            opt_bytes(r.stat.identity.as_ref().map(|v| &*v.0)),
            r.hash.0.to_vec(),
            r.envelope.as_ref().map(Envelope::to_bytes),
            r.trash_path.as_ref().map(VaultPath::as_str),
            if r.suspended { FLAG_SUSPENDED } else { 0 },
        ],
    )?;
    Ok(())
}

fn op_code(op: &FileOp) -> i64 {
    match op {
        FileOp::Write { .. } => 1,
        FileOp::Rename { .. } => 2,
        FileOp::Remove { .. } => 3,
        FileOp::RenameDir { .. } => 4,
    }
}

/// An `op_log` row's columns: id, path, `to_path`, `old_hash`, `new_hash`.
type OpCols<'a> = (
    String,
    &'a VaultPath,
    Option<&'a VaultPath>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
);

fn op_begin(tx: &Transaction<'_>, op: &FileOp) -> Result<i64> {
    let hash = |h: &Hash| h.0.to_vec();
    let (id, path, to, old, new): OpCols<'_> = match op {
        FileOp::Write {
            file_id,
            path,
            old_hash,
            new_hash,
        } => (
            file_id.to_string(),
            path,
            None,
            old_hash.as_ref().map(hash),
            Some(hash(new_hash)),
        ),
        FileOp::Rename {
            file_id,
            from,
            to,
            hash: h,
        } => (file_id.to_string(), from, Some(to), Some(hash(h)), None),
        FileOp::Remove {
            file_id,
            path,
            old_hash,
        } => (file_id.to_string(), path, None, Some(hash(old_hash)), None),
        FileOp::RenameDir {
            folder_id,
            from,
            to,
        } => (folder_id.to_string(), from, Some(to), None, None),
    };
    tx.execute(
        "INSERT INTO op_log (op, file_id, path, to_path, old_hash, new_hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            op_code(op),
            id,
            path.as_str(),
            to.map(VaultPath::as_str),
            old,
            new
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

/// A new base for `doc`, its candidate cleared and its tail cut.
fn set_base(tx: &Transaction<'_>, doc: DocKey, base: &[u8], cut: TailCut) -> Result<()> {
    let key = doc.key();
    tx.execute(
        "UPDATE dm_doc SET base = ?2, candidate = NULL, cand_upto = NULL WHERE doc = ?1",
        params![key, base],
    )?;
    match cut {
        TailCut::All => {
            tx.execute("DELETE FROM dm_tail WHERE doc = ?1", [key])?;
        }
        TailCut::Upto(upto) => {
            tx.execute(
                "DELETE FROM dm_tail WHERE doc = ?1 AND seq <= ?2",
                params![key, upto],
            )?;
        }
        TailCut::Keep => {}
    }
    Ok(())
}

/// Runs `rows` in order inside one transaction.
pub(crate) fn run(tx: &Transaction<'_>, rows: Vec<Row>) -> Result<Done> {
    let mut done = Done::default();
    for row in rows {
        match row {
            Row::Commit(commit) => {
                let seq = append_update(tx, &commit)?;
                done.tail.push((commit.doc, seq));
            }
            Row::EnsureDoc { doc, lineage, base } => {
                tx.execute(
                    "INSERT OR IGNORE INTO dm_doc (doc, lineage, base) VALUES (?1, ?2, ?3)",
                    params![doc.key(), lineage.map(|l| l.to_string()), base],
                )?;
            }
            Row::SetBase { doc, base, cut } => set_base(tx, doc, &base, cut)?,
            Row::Rebase { doc, base, tail } => {
                set_base(tx, doc, &base, TailCut::All)?;
                tx.execute(
                    "INSERT INTO dm_tail (doc, data) VALUES (?1, ?2)",
                    params![doc.key(), tail],
                )?;
                done.tail.push((doc, tx.last_insert_rowid()));
            }
            Row::SetCandidate { doc, candidate } => {
                let (data, upto) = match candidate {
                    Some((data, upto)) => (Some(data), Some(upto)),
                    None => (None, None),
                };
                tx.execute(
                    "UPDATE dm_doc SET candidate = ?2, cand_upto = ?3 WHERE doc = ?1",
                    params![doc.key(), data, upto],
                )?;
            }
            Row::PutFile(id, record) => put_file(tx, id, &record)?,
            Row::DeleteFile(id) => {
                tx.execute("DELETE FROM dm_file WHERE file_id = ?1", [id.to_string()])?;
            }
            Row::PutFolder(id, path) => {
                tx.execute(
                    "INSERT OR REPLACE INTO dm_folder (folder_id, path) VALUES (?1, ?2)",
                    params![id.to_string(), path.as_str()],
                )?;
            }
            Row::DeleteFolder(id) => {
                tx.execute(
                    "DELETE FROM dm_folder WHERE folder_id = ?1",
                    [id.to_string()],
                )?;
            }
            Row::SetAttached(attached) => {
                tx.execute(
                    "INSERT OR REPLACE INTO dm_meta (key, value) VALUES ('attached', ?1)",
                    [i64::from(attached)],
                )?;
                if attached {
                    tx.execute("UPDATE dm_doc SET first_text = NULL", [])?;
                }
            }
            row @ (Row::ReplaceDoc { .. }
            | Row::RekeyDoc { .. }
            | Row::DropDoc(_)
            | Row::PutAlias(..)
            | Row::JoinCopies(_)
            | Row::AckJoin) => run_join_row(tx, row)?,
            Row::SetRemembered(bytes) => set_remembered(tx, &bytes)?,
            row @ (Row::PutJournal(..) | Row::DropJournal(_) | Row::ClearJournal) => {
                run_journal_row(tx, row)?;
            }
            Row::PutProposal(record) => super::proposals::put(tx, &record)?,
            Row::ProposalStates { id, states, closed } => {
                super::proposals::set_states(tx, id, &states, closed)?;
            }
            Row::PurgeProposals(files) => super::proposals::purge(tx, &files)?,
            Row::PruneProposals(before) => super::proposals::prune(tx, before)?,
            Row::RekeyProposals(old, new) => super::proposals::rekey(tx, old, new)?,
            Row::OpBegin(op) => done.ops.push(op_begin(tx, &op)?),
            Row::OpEnd(seq) => {
                tx.execute("DELETE FROM op_log WHERE seq = ?1", [seq])?;
            }
            Row::WriteFile {
                files,
                id,
                mut record,
                bytes,
                when,
            } => {
                let path = record.path.clone().ok_or_else(Error::not_yet)?;
                record.stat = files.write_in(tx, &path, &bytes, &when, None)?;
                put_file(tx, id, &record)?;
                done.written.push((id, record));
            }
        }
    }
    let mut compacted: Vec<DocKey> = Vec::new();
    for (doc, _) in &done.tail {
        if !compacted.contains(doc) {
            compacted.push(*doc);
            compact(tx, *doc)?;
        }
    }
    Ok(done)
}

/// The journal's rows (P1-08c); [`run`] sends no other here.
fn run_journal_row(tx: &Transaction<'_>, row: Row) -> Result<()> {
    match row {
        Row::PutJournal(key, data) => {
            tx.execute(
                "INSERT OR REPLACE INTO dm_journal (key, data) VALUES (?1, ?2)",
                params![key, data],
            )?;
        }
        Row::DropJournal(key) => {
            tx.execute("DELETE FROM dm_journal WHERE key = ?1", [key])?;
        }
        Row::ClearJournal => {
            tx.execute("DELETE FROM dm_journal", [])?;
        }
        _ => {}
    }
    Ok(())
}

/// The join's rows (P1-02d); [`run`] sends no other here.
fn run_join_row(tx: &Transaction<'_>, row: Row) -> Result<()> {
    match row {
        Row::ReplaceDoc {
            doc,
            lineage,
            base,
            tail,
        } => {
            let key = doc.key();
            tx.execute("DELETE FROM dm_tail WHERE doc = ?1", [&key])?;
            // The registers remembered were read from the document replaced (P1-02p).
            if doc == DocKey::Vault {
                tx.execute("DELETE FROM dm_meta WHERE key = ?1", [REMEMBERED])?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO dm_doc (doc, lineage, base) VALUES (?1, ?2, ?3)",
                params![key, lineage.map(|l| l.to_string()), base],
            )?;
            for data in tail {
                tx.execute(
                    "INSERT INTO dm_tail (doc, data) VALUES (?1, ?2)",
                    params![key, data],
                )?;
            }
        }
        Row::RekeyDoc { from, to } => {
            let (from, to) = (from.to_string(), to.to_string());
            tx.execute(
                "UPDATE dm_doc SET doc = ?2 WHERE doc = ?1",
                params![from, to],
            )?;
            tx.execute(
                "UPDATE dm_tail SET doc = ?2 WHERE doc = ?1",
                params![from, to],
            )?;
        }
        Row::DropDoc(id) => {
            tx.execute("DELETE FROM dm_doc WHERE doc = ?1", [id.to_string()])?;
            tx.execute("DELETE FROM dm_tail WHERE doc = ?1", [id.to_string()])?;
        }
        Row::PutAlias(old, new) => {
            tx.execute(
                "INSERT OR REPLACE INTO dm_alias (old, new) VALUES (?1, ?2)",
                params![old.to_string(), new.to_string()],
            )?;
        }
        Row::JoinCopies(copies) => {
            for (id, path) in copies {
                tx.execute(
                    "INSERT INTO dm_join (kind, file_id, path) VALUES (?1, ?2, ?3)",
                    params![JOIN_COPY, id.to_string(), path.as_str()],
                )?;
            }
        }
        Row::AckJoin => {
            tx.execute("DELETE FROM dm_join", [])?;
        }
        _ => {}
    }
    Ok(())
}

/// A document's tail is compacted once it passes this many rows...
const COMPACT_ROWS: i64 = 500;
/// ...or this many bytes.
const COMPACT_BYTES: i64 = 1 << 20;

/// Compacts `doc`'s tail when it has grown past [`COMPACT_ROWS`] or [`COMPACT_BYTES`]
/// (rule 3): a note's rows are merged into one row that keeps the last `seq` they covered,
/// so its merge base and `tail_last` stay right; the vault document's tail is folded into
/// its base, since it has no merge base. Skipped while the note has a candidate, so
/// `cand_upto` never points into a merged row. The bytes count leaves out the first row,
/// which is the last compaction's when there was one: a merged row past [`COMPACT_BYTES`]
/// is not merged again on every commit.
fn compact(tx: &Transaction<'_>, doc: DocKey) -> Result<()> {
    let key = doc.key();
    let (rows, bytes, first, candidate): (i64, i64, i64, bool) = tx.query_row(
        "SELECT COUNT(*), COALESCE(SUM(LENGTH(data)), 0),
                COALESCE((SELECT LENGTH(data) FROM dm_tail WHERE doc = ?1 ORDER BY seq LIMIT 1), 0),
                (SELECT candidate IS NOT NULL FROM dm_doc WHERE doc = ?1)
         FROM dm_tail WHERE doc = ?1",
        [&key],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get::<_, Option<bool>>(3)?.unwrap_or(false),
            ))
        },
    )?;
    if candidate || rows < 2 || (rows <= COMPACT_ROWS && bytes - first <= COMPACT_BYTES) {
        return Ok(());
    }
    let tail: Vec<(i64, Vec<u8>)> = tx
        .prepare("SELECT seq, data FROM dm_tail WHERE doc = ?1 ORDER BY seq")?
        .query_map([&key], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let Some(last) = tail.last().map(|(seq, _)| *seq) else {
        return Ok(());
    };
    let updates = tail.iter().map(|(_, data)| data.as_slice());
    tx.execute("DELETE FROM dm_tail WHERE doc = ?1", [&key])?;
    if doc == DocKey::Vault {
        let base: Vec<u8> =
            tx.query_row("SELECT base FROM dm_doc WHERE doc = ?1", [&key], |r| {
                r.get(0)
            })?;
        let merged = yrs::merge_updates_v1(core::iter::once(base.as_slice()).chain(updates))
            .map_err(crate::model::client::corrupt)?;
        tx.execute(
            "UPDATE dm_doc SET base = ?2 WHERE doc = ?1",
            params![key, merged],
        )?;
    } else {
        let merged = yrs::merge_updates_v1(updates).map_err(crate::model::client::corrupt)?;
        tx.execute(
            "INSERT INTO dm_tail (seq, doc, data) VALUES (?1, ?2, ?3)",
            params![last, key, merged],
        )?;
    }
    Ok(())
}

/// A stored document: its row and its tail.
pub(crate) struct StoredDoc {
    pub(crate) lineage: Option<LineageId>,
    pub(crate) base: Vec<u8>,
    pub(crate) candidate: Option<(Vec<u8>, i64)>,
    pub(crate) first_text: Option<Vec<u8>>,
    pub(crate) tail: Vec<(i64, Vec<u8>)>,
}

pub(crate) fn load_doc(conn: &Connection, doc: DocKey) -> Result<Option<StoredDoc>> {
    let key = doc.key();
    let row = conn
        .query_row(
            "SELECT lineage, base, candidate, cand_upto, first_text FROM dm_doc WHERE doc = ?1",
            [&key],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Option<Vec<u8>>>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, Option<Vec<u8>>>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((lineage, base, candidate, upto, first_text)) = row else {
        return Ok(None);
    };
    let tail = conn
        .prepare("SELECT seq, data FROM dm_tail WHERE doc = ?1 ORDER BY seq")?
        .query_map([&key], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(Some(StoredDoc {
        lineage: lineage.and_then(|l| LineageId::parse(&l).ok()),
        base,
        candidate: candidate.zip(upto),
        first_text,
        tail,
    }))
}

/// Everything the vault loads at open, besides the documents.
pub(crate) struct Loaded {
    pub(crate) attached: bool,
    pub(crate) vault: Option<StoredDoc>,
    pub(crate) stored: Vec<FileId>,
    pub(crate) dirty: Vec<FileId>,
    pub(crate) files: Vec<(FileId, DiskRecord)>,
    pub(crate) folders: Vec<(FolderId, VaultPath)>,
    pub(crate) ops: Vec<(i64, FileOp)>,
    /// Local aliases (the join): old id to the shared entry it became.
    pub(crate) aliases: Vec<(FileId, FileId)>,
    /// The vault document's remembered registers, encoded; no bytes when there are none.
    pub(crate) remembered: Vec<u8>,
    /// The link-rewrite journal's entries, by key, as stored.
    pub(crate) journal: Vec<(String, Vec<u8>)>,
    /// Every proposed edit's id, note and closing time (agent-tools.md).
    pub(crate) proposals: Vec<(crate::api::ProposalId, FileId, Option<i64>)>,
}

/// The vault document's remembered registers, encoded; no bytes when there are none. A
/// value that is not bytes reads as bytes that do not decode.
pub(crate) fn load_remembered(conn: &Connection) -> Result<Vec<u8>> {
    let value: Option<rusqlite::types::Value> = conn
        .query_row(
            "SELECT value FROM dm_meta WHERE key = ?1",
            [REMEMBERED],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match value {
        None => Vec::new(),
        Some(rusqlite::types::Value::Blob(bytes)) => bytes,
        Some(_) => vec![0xFF],
    })
}

fn path_of(s: Option<String>) -> Option<VaultPath> {
    s.and_then(|s| VaultPath::new(s).ok())
}

fn hash_of(b: Option<&[u8]>) -> Option<Hash> {
    b.and_then(Hash::from_slice)
}

fn load_files(conn: &Connection) -> Result<Vec<(FileId, DiskRecord)>> {
    Ok(conn
        .prepare(
            "SELECT file_id, path, size, modified, version, identity, hash, envelope,
                    trash_path, flags FROM dm_file",
        )?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<Vec<u8>>>(4)?,
                r.get::<_, Option<Vec<u8>>>(5)?,
                r.get::<_, Vec<u8>>(6)?,
                r.get::<_, Option<Vec<u8>>>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, i64>(9)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter_map(
            |(id, path, size, modified, version, identity, hash, env, trash, flags)| {
                Some((
                    FileId::parse(&id).ok()?,
                    DiskRecord {
                        path: path_of(path),
                        stat: FileStat {
                            kind: EntryKind::File,
                            size: u64::try_from(size).unwrap_or(0),
                            modified: Timestamp::from_millis(modified),
                            version: version.map(|v| Version(v.into())),
                            identity: identity.map(|v| FileIdentity(v.into())),
                        },
                        hash: Hash::from_slice(&hash)?,
                        envelope: env.as_deref().and_then(Envelope::from_bytes),
                        trash_path: path_of(trash),
                        suspended: flags & FLAG_SUSPENDED != 0,
                    },
                ))
            },
        )
        .collect())
}

/// The op-log rows left, in order.
pub(crate) fn load_ops(conn: &Connection) -> Result<Vec<(i64, FileOp)>> {
    Ok(conn
        .prepare(
            "SELECT seq, op, file_id, path, to_path, old_hash, new_hash FROM op_log ORDER BY seq",
        )?
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<Vec<u8>>>(5)?,
                r.get::<_, Option<Vec<u8>>>(6)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter_map(|(seq, op, id, path, to, old, new)| {
            let path = VaultPath::new(path).ok()?;
            let file = || id.as_deref().and_then(|i| FileId::parse(i).ok());
            let op = match op {
                1 => FileOp::Write {
                    file_id: file()?,
                    path,
                    old_hash: hash_of(old.as_deref()),
                    new_hash: hash_of(new.as_deref())?,
                },
                2 => FileOp::Rename {
                    file_id: file()?,
                    from: path,
                    to: path_of(to)?,
                    hash: hash_of(old.as_deref())?,
                },
                3 => FileOp::Remove {
                    file_id: file()?,
                    path,
                    old_hash: hash_of(old.as_deref())?,
                },
                4 => FileOp::RenameDir {
                    folder_id: id.as_deref().and_then(FolderId::parse)?,
                    from: path,
                    to: path_of(to)?,
                },
                _ => return None,
            };
            Some((seq, op))
        })
        .collect())
}

pub(crate) fn load(conn: &Connection) -> Result<Loaded> {
    let attached = conn
        .query_row(
            "SELECT value FROM dm_meta WHERE key = 'attached'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .is_some_and(|v| v != 0);
    let ids = |sql: &str| -> Result<Vec<FileId>> {
        let keys: Vec<String> = conn
            .prepare(sql)?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(keys.iter().filter_map(|k| FileId::parse(k).ok()).collect())
    };
    let stored = ids("SELECT doc FROM dm_doc WHERE doc != 'vault'")?;
    let dirty = ids("SELECT DISTINCT doc FROM dm_tail WHERE doc != 'vault'")?;
    let files = load_files(conn)?;
    let folders = conn
        .prepare("SELECT folder_id, path FROM dm_folder")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter_map(|(id, path)| Some((FolderId::parse(&id)?, VaultPath::new(path).ok()?)))
        .collect();
    let ops = load_ops(conn)?;
    let aliases = conn
        .prepare("SELECT old, new FROM dm_alias")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter_map(|(old, new)| Some((FileId::parse(&old).ok()?, FileId::parse(&new).ok()?)))
        .collect();
    let journal = conn
        .prepare("SELECT key, data FROM dm_journal ORDER BY key")?
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Loaded {
        attached,
        proposals: super::proposals::summary(conn)?,
        vault: load_doc(conn, DocKey::Vault)?,
        remembered: load_remembered(conn)?,
        journal,
        stored,
        dirty,
        files,
        folders,
        ops,
        aliases,
    })
}

/// The conflict copies the join made and nobody acknowledged yet, in path order.
pub(crate) fn join_copies(conn: &Connection) -> Result<Vec<(FileId, VaultPath)>> {
    let mut copies: Vec<(FileId, VaultPath)> = conn
        .prepare("SELECT file_id, path FROM dm_join WHERE kind = ?1 ORDER BY seq")?
        .query_map([JOIN_COPY], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter_map(|(id, path)| Some((FileId::parse(&id?).ok()?, VaultPath::new(path?).ok()?)))
        .collect();
    copies.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(copies)
}

/// The stored updates (base, then the tail in order) of each of `ids` that has a
/// document, read in one transaction with one query per table: the index build reads a
/// whole batch of notes at once (on OPFS a statement per note costs about a millisecond).
pub(crate) fn load_note_updates(
    conn: &Connection,
    ids: &[FileId],
) -> Result<std::collections::HashMap<FileId, Vec<Vec<u8>>>> {
    let mut out: std::collections::HashMap<FileId, Vec<Vec<u8>>> =
        std::collections::HashMap::with_capacity(ids.len());
    if ids.is_empty() {
        return Ok(out);
    }
    let tx = conn.unchecked_transaction()?;
    // Well below SQLite's limit on bound parameters.
    for chunk in ids.chunks(500) {
        let keys: Vec<String> = chunk.iter().map(ToString::to_string).collect();
        let marks = vec!["?"; keys.len()].join(", ");
        let mut stmt = tx.prepare(&format!(
            "SELECT doc, base FROM dm_doc WHERE doc IN ({marks})"
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(&keys), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        for row in rows {
            let (doc, base) = row?;
            if let Ok(id) = FileId::parse(&doc) {
                out.insert(id, vec![base]);
            }
        }
        let mut stmt = tx.prepare(&format!(
            "SELECT doc, data FROM dm_tail WHERE doc IN ({marks}) ORDER BY seq"
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(&keys), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        for row in rows {
            let (doc, data) = row?;
            if let Ok(id) = FileId::parse(&doc)
                && let Some(updates) = out.get_mut(&id)
            {
                updates.push(data);
            }
        }
    }
    tx.commit()?;
    Ok(out)
}

/// The op-log rows left (the tests' check that nothing is left).
#[cfg(test)]
pub(crate) fn op_count(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("SELECT COUNT(*) FROM op_log", [], |r| r.get(0))?)
}

/// A note's first text, if stored (tests).
#[cfg(test)]
pub(crate) fn first_text(conn: &Connection, id: FileId) -> Result<Option<Vec<u8>>> {
    Ok(conn
        .query_row(
            "SELECT first_text FROM dm_doc WHERE doc = ?1",
            [id.to_string()],
            |r| r.get::<_, Option<Vec<u8>>>(0),
        )
        .optional()?
        .flatten())
}

//! The proposal store in private state (docs/design/agent-tools.md, "Where proposals
//! live"): the `ag_proposal` and `ag_hunk` tables of state schema version 4, their rows
//! and their reads. Proposals never sync and are never written into the vault folder.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, Transaction, params};

use crate::api::{FileId, ProposalId, Timestamp, VaultPath};
use crate::error::Result;
use crate::model::proposal::Hunk;

/// Version 4 of the state schema: proposed edits of agent tools and their hunks. It is
/// not behind the `agent` feature, so a build without it opens a database a build with it
/// wrote.
pub(crate) const V4: &str = "
CREATE TABLE ag_proposal (
  id       TEXT PRIMARY KEY,
  kind     TEXT NOT NULL,
  key      TEXT UNIQUE,
  args     BLOB NOT NULL,
  file_id  TEXT NOT NULL,
  path     TEXT NOT NULL,
  created  INTEGER NOT NULL,
  summary  TEXT,
  base     TEXT NOT NULL,
  closed   INTEGER
);
CREATE INDEX ag_proposal_file ON ag_proposal (file_id);
CREATE TABLE ag_hunk (
  proposal TEXT NOT NULL,
  idx      INTEGER NOT NULL,
  start    INTEGER NOT NULL,
  end_at   INTEGER NOT NULL,
  inserted TEXT NOT NULL,
  state    INTEGER NOT NULL,
  PRIMARY KEY (proposal, idx)
);
";

/// What a stored proposal changes: the `kind` column. A create and a move have no hunks of
/// their own: one pseudo-hunk, index 0, holds their state (open, accepted, rejected), so no
/// schema change was needed (docs/design/agent-tools.md, "Create and move").
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    /// A text edit: `base` is the note's text, the hunks are its changes.
    Edit,
    /// A new note: `path` is where, `base` is its text, `file_id` is a placeholder that
    /// names no file.
    Create,
    /// A move: `file_id` is the note, `path` is where it was, `base` is where it goes.
    Move,
}

impl Kind {
    fn column(self) -> &'static str {
        match self {
            Self::Edit => "edit",
            Self::Create => "create",
            Self::Move => "move",
        }
    }

    fn of(column: &str) -> Option<Self> {
        match column {
            "edit" => Some(Self::Edit),
            "create" => Some(Self::Create),
            "move" => Some(Self::Move),
            _ => None,
        }
    }
}

/// How long a closed proposal is kept, so that a replayed tool call finds it.
pub(crate) const KEEP_CLOSED_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// A hunk's stored state. `Stale` is never stored.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Stored {
    Open,
    Accepted,
    Rejected,
}

impl Stored {
    fn code(self) -> i64 {
        match self {
            Self::Open => 0,
            Self::Accepted => 1,
            Self::Rejected => 2,
        }
    }

    fn of(code: i64) -> Self {
        match code {
            1 => Self::Accepted,
            2 => Self::Rejected,
            _ => Self::Open,
        }
    }
}

/// One proposal as stored. Offsets in its hunks are UTF-8 bytes of `base`. The proposed
/// text is not stored: it is `base` with every hunk applied.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Record {
    pub(crate) id: ProposalId,
    pub(crate) kind: Kind,
    pub(crate) key: Option<String>,
    /// SHA-256 of the call's arguments, so a key that comes again with other arguments
    /// is refused instead of answered with another call's proposal.
    pub(crate) args: [u8; 32],
    pub(crate) file_id: FileId,
    pub(crate) path: VaultPath,
    pub(crate) created: Timestamp,
    pub(crate) summary: Option<String>,
    pub(crate) base: String,
    pub(crate) hunks: Vec<Hunk>,
    pub(crate) states: Vec<Stored>,
    pub(crate) closed: Option<Timestamp>,
}

/// What the model keeps in memory of the store: the open proposals, for the caps, and
/// every note that has a row, for the purge when a note is deleted for good.
#[derive(Default, Debug)]
pub(crate) struct Track {
    pub(crate) open: BTreeMap<ProposalId, FileId>,
    pub(crate) files: BTreeSet<FileId>,
    /// Set at open when some closed proposal is older than [`KEEP_CLOSED_MS`]: the first
    /// after-change step removes those before this time.
    pub(crate) prune: Option<Timestamp>,
}

impl Track {
    /// Open proposals whose note, resolved by `resolve`, is `file`. A twin merge after the
    /// proposal leaves its stored id on the member, so ids are compared resolved.
    pub(crate) fn open_for(&self, file: FileId, resolve: impl Fn(FileId) -> FileId) -> usize {
        self.open.values().filter(|f| resolve(**f) == file).count()
    }
}

/// A committed change of the store, mirrored into [`Track`].
#[derive(Debug)]
pub(crate) enum Change {
    /// A new row: its id, its note, whether it is open, and whether the note is a real one
    /// (a create's placeholder is not, and is never purged or re-keyed).
    Put(ProposalId, FileId, bool, bool),
    Closed(ProposalId),
    Purged(Vec<FileId>),
    Rekeyed(FileId, FileId),
}

impl Change {
    /// The change a row makes to the store, if any.
    pub(crate) fn of(row: &super::persist::Row) -> Option<Self> {
        use super::persist::Row;
        match row {
            Row::PutProposal(r) => Some(Self::Put(
                r.id,
                r.file_id,
                r.closed.is_none(),
                r.kind != Kind::Create,
            )),
            Row::ProposalStates {
                id,
                closed: Some(_),
                ..
            } => Some(Self::Closed(*id)),
            Row::PurgeProposals(files) => Some(Self::Purged(files.clone())),
            Row::RekeyProposals(old, new) => Some(Self::Rekeyed(*old, *new)),
            _ => None,
        }
    }
}

impl Track {
    pub(crate) fn mirror(&mut self, change: Change) {
        match change {
            Change::Put(id, file, open, real) => {
                if real {
                    self.files.insert(file);
                }
                if open {
                    self.open.insert(id, file);
                } else {
                    self.open.remove(&id);
                }
            }
            Change::Closed(id) => {
                self.open.remove(&id);
            }
            Change::Purged(files) => {
                for f in &files {
                    self.files.remove(f);
                }
                self.open.retain(|_, f| !files.contains(f));
            }
            Change::Rekeyed(old, new) => {
                if self.files.remove(&old) {
                    self.files.insert(new);
                }
                for f in self.open.values_mut() {
                    if *f == old {
                        *f = new;
                    }
                }
            }
        }
    }
}

fn int(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn uint(n: i64) -> usize {
    usize::try_from(n).unwrap_or(0)
}

/// Inserts a new proposal with its hunks.
pub(crate) fn put(tx: &Transaction<'_>, r: &Record) -> Result<()> {
    let id = r.id.to_string();
    tx.execute(
        "INSERT INTO ag_proposal (id, kind, key, args, file_id, path, created, summary, base,
           closed) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            id,
            r.kind.column(),
            r.key,
            r.args.as_slice(),
            r.file_id.to_string(),
            r.path.as_str(),
            r.created.as_millis(),
            r.summary,
            r.base,
            r.closed.map(Timestamp::as_millis),
        ],
    )?;
    for (i, (h, state)) in r.hunks.iter().zip(&r.states).enumerate() {
        tx.execute(
            "INSERT INTO ag_hunk (proposal, idx, start, end_at, inserted, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id,
                int(i),
                int(h.start),
                int(h.end),
                h.inserted,
                state.code()
            ],
        )?;
    }
    Ok(())
}

/// Sets hunks' states, and closes the proposal when `closed` is given.
pub(crate) fn set_states(
    tx: &Transaction<'_>,
    id: ProposalId,
    states: &[(u32, Stored)],
    closed: Option<Timestamp>,
) -> Result<()> {
    let id = id.to_string();
    for (i, state) in states {
        tx.execute(
            "UPDATE ag_hunk SET state = ?3 WHERE proposal = ?1 AND idx = ?2",
            params![id, i, state.code()],
        )?;
    }
    if let Some(at) = closed {
        tx.execute(
            "UPDATE ag_proposal SET closed = ?2 WHERE id = ?1",
            params![id, at.as_millis()],
        )?;
    }
    Ok(())
}

/// Removes every proposal of these notes, open or closed: they were deleted for good.
pub(crate) fn purge(tx: &Transaction<'_>, files: &[FileId]) -> Result<()> {
    for f in files {
        let f = f.to_string();
        tx.execute(
            "DELETE FROM ag_hunk WHERE proposal IN (SELECT id FROM ag_proposal WHERE file_id = ?1)",
            [&f],
        )?;
        tx.execute("DELETE FROM ag_proposal WHERE file_id = ?1", [&f])?;
    }
    Ok(())
}

/// Moves every proposal of `old` to `new`: the join gave the note a shared id, and `old`
/// is now its local alias.
pub(crate) fn rekey(tx: &Transaction<'_>, old: FileId, new: FileId) -> Result<()> {
    tx.execute(
        "UPDATE ag_proposal SET file_id = ?2 WHERE file_id = ?1",
        params![old.to_string(), new.to_string()],
    )?;
    Ok(())
}

/// Removes proposals closed before `before`.
pub(crate) fn prune(tx: &Transaction<'_>, before: Timestamp) -> Result<()> {
    tx.execute(
        "DELETE FROM ag_hunk WHERE proposal IN
           (SELECT id FROM ag_proposal WHERE closed IS NOT NULL AND closed < ?1)",
        [before.as_millis()],
    )?;
    tx.execute(
        "DELETE FROM ag_proposal WHERE closed IS NOT NULL AND closed < ?1",
        [before.as_millis()],
    )?;
    Ok(())
}

const COLUMNS: &str =
    "id, key, args, file_id, path, created, summary, base, closed, kind FROM ag_proposal";

fn record(conn: &Connection, row: &rusqlite::Row<'_>) -> Result<Option<Record>> {
    let id: String = row.get(0)?;
    let args: Vec<u8> = row.get(2)?;
    let file: String = row.get(3)?;
    let path: String = row.get(4)?;
    let kind: String = row.get(9)?;
    let (Ok(id), Ok(args), Ok(file_id), Ok(path), Some(kind)) = (
        ProposalId::parse(&id),
        <[u8; 32]>::try_from(args.as_slice()),
        FileId::parse(&file),
        VaultPath::new(path),
        Kind::of(&kind),
    ) else {
        return Ok(None);
    };
    let mut hunks = Vec::new();
    let mut states = Vec::new();
    let rows = conn
        .prepare(
            "SELECT start, end_at, inserted, state FROM ag_hunk WHERE proposal = ?1 ORDER BY idx",
        )?
        .query_map([id.to_string()], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (start, end, inserted, state) in rows {
        hunks.push(Hunk {
            start: uint(start),
            end: uint(end),
            inserted,
        });
        states.push(Stored::of(state));
    }
    let base: String = row.get(7)?;
    // A row whose hunks do not fit its base text, in order and apart, is damaged and left
    // out.
    let mut at = 0;
    for h in &hunks {
        if h.start < at
            || h.start > h.end
            || !base.is_char_boundary(h.start)
            || !base.is_char_boundary(h.end)
        {
            return Ok(None);
        }
        at = h.end;
    }
    Ok(Some(Record {
        id,
        kind,
        key: row.get(1)?,
        args,
        file_id,
        path,
        created: Timestamp::from_millis(row.get(5)?),
        summary: row.get(6)?,
        base,
        hunks,
        states,
        closed: row.get::<_, Option<i64>>(8)?.map(Timestamp::from_millis),
    }))
}

/// One proposal by id.
pub(crate) fn load(conn: &Connection, id: ProposalId) -> Result<Option<Record>> {
    let mut stmt = conn.prepare(&format!("SELECT {COLUMNS} WHERE id = ?1"))?;
    let mut rows = stmt.query([id.to_string()])?;
    match rows.next()? {
        Some(row) => record(conn, row),
        None => Ok(None),
    }
}

/// The proposal a tool call's key made, if any.
pub(crate) fn by_key(conn: &Connection, key: &str) -> Result<Option<Record>> {
    let mut stmt = conn.prepare(&format!("SELECT {COLUMNS} WHERE key = ?1"))?;
    let mut rows = stmt.query([key])?;
    match rows.next()? {
        Some(row) => record(conn, row),
        None => Ok(None),
    }
}

/// Every proposal's id and stored note, oldest first. The caller resolves the notes: a
/// twin merge after a proposal leaves its stored id on the member.
pub(crate) fn ids(conn: &Connection) -> Result<Vec<(ProposalId, FileId)>> {
    let list: Vec<(String, String)> = conn
        .prepare("SELECT id, file_id FROM ag_proposal ORDER BY created, id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(list
        .iter()
        .filter_map(|(id, file)| Some((ProposalId::parse(id).ok()?, FileId::parse(file).ok()?)))
        .collect())
}

/// One row of the open-time summary: the proposal, its note, when it closed, and whether
/// its note is a real one (a create's is a placeholder).
pub(crate) type Summary = (ProposalId, FileId, Option<i64>, bool);

/// Every proposal's id, note and closing time: what the vault loads at open.
pub(crate) fn summary(conn: &Connection) -> Result<Vec<Summary>> {
    let rows: Vec<(String, String, Option<i64>, String)> = conn
        .prepare("SELECT id, file_id, closed, kind FROM ag_proposal")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<_, _>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, file, closed, kind)| {
            Some((
                ProposalId::parse(&id).ok()?,
                FileId::parse(&file).ok()?,
                closed,
                kind != Kind::Create.column(),
            ))
        })
        .collect())
}

/// The [`Track`] for what [`summary`] read, at time `now`.
pub(crate) fn track_of(rows: &[Summary], now: Timestamp) -> Track {
    let mut track = Track::default();
    let before = now.as_millis() - KEEP_CLOSED_MS;
    for (id, file, closed, real) in rows {
        if *real {
            track.files.insert(*file);
        }
        match closed {
            None => {
                track.open.insert(*id, *file);
            }
            Some(at) if *at < before => track.prune = Some(Timestamp::from_millis(before)),
            Some(_) => {}
        }
    }
    track
}

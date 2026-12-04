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
  proposed TEXT NOT NULL,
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

/// The only kind in v1. `create` and `move` are reserved for P3-06b, if the owner
/// confirms that they are proposals too.
const KIND_EDIT: &str = "edit";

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

/// One proposal as stored. Offsets in its hunks are UTF-8 bytes of `base`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Record {
    pub(crate) id: ProposalId,
    pub(crate) key: Option<String>,
    /// SHA-256 of the call's arguments, so a key that comes again with other arguments
    /// is refused instead of answered with another call's proposal.
    pub(crate) args: [u8; 32],
    pub(crate) file_id: FileId,
    pub(crate) path: VaultPath,
    pub(crate) created: Timestamp,
    pub(crate) summary: Option<String>,
    pub(crate) base: String,
    pub(crate) proposed: String,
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
    /// Open proposals of `file`.
    pub(crate) fn open_for(&self, file: FileId) -> usize {
        self.open.values().filter(|f| **f == file).count()
    }
}

/// A committed change of the store, mirrored into [`Track`].
#[derive(Debug)]
pub(crate) enum Change {
    Put(ProposalId, FileId, bool),
    Closed(ProposalId),
    Purged(Vec<FileId>),
}

impl Change {
    /// The change a row makes to the store, if any.
    pub(crate) fn of(row: &super::persist::Row) -> Option<Self> {
        use super::persist::Row;
        match row {
            Row::PutProposal(r) => Some(Self::Put(r.id, r.file_id, r.closed.is_none())),
            Row::ProposalStates {
                id,
                closed: Some(_),
                ..
            } => Some(Self::Closed(*id)),
            Row::PurgeProposals(files) => Some(Self::Purged(files.clone())),
            _ => None,
        }
    }
}

impl Track {
    pub(crate) fn mirror(&mut self, change: Change) {
        match change {
            Change::Put(id, file, open) => {
                self.files.insert(file);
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
           proposed, closed) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            id,
            KIND_EDIT,
            r.key,
            r.args.as_slice(),
            r.file_id.to_string(),
            r.path.as_str(),
            r.created.as_millis(),
            r.summary,
            r.base,
            r.proposed,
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
    "id, key, args, file_id, path, created, summary, base, proposed, closed FROM ag_proposal";

fn record(conn: &Connection, row: &rusqlite::Row<'_>) -> Result<Option<Record>> {
    let id: String = row.get(0)?;
    let args: Vec<u8> = row.get(2)?;
    let file: String = row.get(3)?;
    let path: String = row.get(4)?;
    let (Ok(id), Ok(args), Ok(file_id), Ok(path)) = (
        ProposalId::parse(&id),
        <[u8; 32]>::try_from(args.as_slice()),
        FileId::parse(&file),
        VaultPath::new(path),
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
    // A row whose hunks do not fit its base text is damaged and left out.
    if hunks.iter().any(|h| {
        h.start > h.end || !base.is_char_boundary(h.start) || !base.is_char_boundary(h.end)
    }) {
        return Ok(None);
    }
    Ok(Some(Record {
        id,
        key: row.get(1)?,
        args,
        file_id,
        path,
        created: Timestamp::from_millis(row.get(5)?),
        summary: row.get(6)?,
        base,
        proposed: row.get(8)?,
        hunks,
        states,
        closed: row.get::<_, Option<i64>>(9)?.map(Timestamp::from_millis),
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

/// The ids of every proposal, or of one note's, oldest first.
pub(crate) fn ids(conn: &Connection, file: Option<FileId>) -> Result<Vec<ProposalId>> {
    let list: Vec<String> = match file {
        Some(f) => conn
            .prepare("SELECT id FROM ag_proposal WHERE file_id = ?1 ORDER BY created, id")?
            .query_map([f.to_string()], |r| r.get(0))?
            .collect::<Result<_, _>>()?,
        None => conn
            .prepare("SELECT id FROM ag_proposal ORDER BY created, id")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?,
    };
    Ok(list
        .iter()
        .filter_map(|s| ProposalId::parse(s).ok())
        .collect())
}

/// Every proposal's id, note and closing time: what the vault loads at open.
pub(crate) fn summary(conn: &Connection) -> Result<Vec<(ProposalId, FileId, Option<i64>)>> {
    let rows: Vec<(String, String, Option<i64>)> = conn
        .prepare("SELECT id, file_id, closed FROM ag_proposal")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, file, closed)| {
            Some((
                ProposalId::parse(&id).ok()?,
                FileId::parse(&file).ok()?,
                closed,
            ))
        })
        .collect())
}

/// The [`Track`] for what [`summary`] read, at time `now`.
pub(crate) fn track_of(rows: &[(ProposalId, FileId, Option<i64>)], now: Timestamp) -> Track {
    let mut track = Track::default();
    let before = now.as_millis() - KEEP_CLOSED_MS;
    for (id, file, closed) in rows {
        track.files.insert(*file);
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

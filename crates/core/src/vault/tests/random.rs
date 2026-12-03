//! P1-02c: random runs across two to four replicas, checking the invariants I1 to I7 of
//! docs/design/document-model.md.
//!
//! A run is a [`Case`]: a seed, the devices' backends and a list of abstract [`Op`]s. Each op
//! carries raw random numbers and is resolved against the state when it runs (the n-th
//! visible note, the m-th token boundary), so any sub-list of a case is still a valid case.
//! That is what the shrinker relies on: a failing case is cut down by delta debugging to a
//! short list that still fails the same way, and that list is printed with a trace of what
//! each op did. The generator is a `SplitMix64` of its own rather than `proptest`, so a case
//! is the same on every target (the core runs single-threaded on Wasm) and the shrinker
//! can work on ops whose meaning depends on the state.
//!
//! The ops: in-app edits (insert a unique marker token, delete a range of whole tokens),
//! create, rename, move, delete and restore of notes, folder create, rename, move and
//! delete, `write_file` onto a note, changes made outside the app on one device's storage
//! (edit, envelope change, create, remove, new folder), each merged at once with
//! `check_path` or left for a later flush or scan, sync messages that are partial, built
//! against stale or foreign state (so they arrive out of order and duplicated), delivered in
//! any order and sometimes twice, time passing, restarts, and crashes after a random number
//! of changing calls. Joins are P1-02d's and are not modelled; outside changes are events of
//! one device (a folder-sync tool between devices is Known limit 1, E26a d).
//!
//! At the end every message is delivered, every device rescans, and the devices exchange
//! everything until their states stop changing. Then: the same vault document, view and
//! text on every device (I1); every marker at most once among the visible notes and in
//! each document (I2); every marker that was inserted and never deleted present in its
//! note, or in its tombstone's document, or in a conflict copy where Known limit 7 sent it
//! (I3); a file the outside writer left and the core
//! had no reason to edit keeps its bytes (I4); no two visible siblings share a key (I5);
//! every id the core returned is still in the vault document (I6); no `\r` in any document
//! (I7); and each device's files are its visible entries, each note's file decoding to the
//! note's text, with no op-log row left. An entry the mass-delete guard holds
//! (`massDeleteHeld`) is live with no file on that device, as the guard intends.
//!
//! Markers are `U<n>l`: an upper-case letter, a unique number and a lower-case letter, so
//! a text is a sequence of tokens and newlines. An outside change is a diff, and a diff
//! picks one of several equal alignments when an inserted or removed run starts with the
//! character that follows it (or ends with the one before it); a concurrent edit next to it
//! can then split a token without any text being lost. The outside writer therefore only
//! makes changes whose diff is unambiguous.
//!
//! `ROBSIDIAN_PROP_RUNS` sets the number of runs (default 48), `ROBSIDIAN_PROP_START` the
//! first run index, and `ROBSIDIAN_PROP_SEED` replays one seed with its trace. With
//! `ROBSIDIAN_PROP_STRICT=1`, deleted text that comes back, and an outside delete the
//! merge did not apply, fail the run instead of being counted.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::too_many_lines,
    clippy::many_single_char_names,
    clippy::unreadable_literal,
    clippy::single_match_else,
    clippy::needless_range_loop,
    reason = "a test driver: random numbers are cut to indices, the op table is long, \
              replayed cases keep their seeds and random words as the driver prints them, \
              and outcomes read best as matches and devices as indices"
)]

use core::fmt::Write as _;
use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use yrs::updates::decoder::Decode;
use yrs::{GetString, StateVector, Text};

use super::*;
use crate::api::{DeleteMode, ErrorKind, Event, FileId, FileKind};
use crate::model::Hash;
use crate::model::envelope::{self, Decoded};
use crate::model::vaultdoc::{DelKey, Delete, FileState};
use crate::vault::Subscription;
use crate::vault::model::LEFT_OUT_WITH_A_FILE;
use crate::vault::replica::{ReplicaState, SyncItem};

// ---------------------------------------------------------------------------------------
// Cases

/// `SplitMix64`: the same numbers on every target.
#[derive(Clone)]
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

/// What an op does. Its targets are picked when it runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Insert,
    Remove,
    Create,
    Rename,
    Delete,
    Restore,
    MkFolder,
    RenameFolder,
    DeleteFolder,
    WriteFile,
    OutEdit,
    OutCreate,
    OutRemove,
    OutMkdir,
    Check,
    Send,
    Deliver,
    Tick,
    Settle,
    Restart,
    /// `write_file` of an attachment: a new one, or new bytes over a visible one (P1-02h).
    AttachWrite,
    /// An attachment's file overwritten outside the app (P1-02h).
    OutAttach,
}

impl Kind {
    /// Weights of the generator.
    const TABLE: [(Self, u64); 22] = [
        (Self::Insert, 18),
        (Self::Remove, 6),
        (Self::Create, 8),
        (Self::Rename, 6),
        (Self::Delete, 3),
        (Self::Restore, 2),
        (Self::MkFolder, 3),
        (Self::RenameFolder, 3),
        (Self::DeleteFolder, 1),
        (Self::WriteFile, 2),
        (Self::OutEdit, 7),
        (Self::OutCreate, 3),
        (Self::OutRemove, 1),
        (Self::OutMkdir, 1),
        (Self::Check, 2),
        (Self::Send, 12),
        (Self::Deliver, 12),
        (Self::Tick, 6),
        (Self::Settle, 2),
        (Self::Restart, 1),
        (Self::AttachWrite, 5),
        (Self::OutAttach, 2),
    ];

    /// Whether a crash may be armed around it.
    fn crashable(self) -> bool {
        !matches!(self, Self::Send | Self::Restart | Self::OutMkdir)
    }
}

/// One step of a run: its kind, its device, an optional crash after that many changing
/// calls of the device, and raw random numbers for its choices.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Op {
    pub(super) kind: Kind,
    pub(super) dev: usize,
    pub(super) crash: Option<usize>,
    pub(super) r: [u64; 3],
}

/// One run.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Case {
    pub(super) seed: u64,
    pub(super) backends: Vec<Backend>,
    /// Per device: whether its storage reports outside writers (`read_text` then merges
    /// an outside change first).
    pub(super) writers: Vec<bool>,
    pub(super) ops: Vec<Op>,
}

impl Case {
    /// The case as Rust, for a regression test.
    pub(super) fn rust(&self) -> String {
        let mut out = format!(
            "Case {{ seed: {:#x}, backends: vec!{:?}, writers: vec!{:?}, ops: vec![",
            self.seed,
            self.backends
                .iter()
                .map(|b| format!("Backend::{b:?}"))
                .collect::<Vec<_>>(),
            self.writers
        )
        .replace('"', "");
        for op in &self.ops {
            let _ = write!(
                out,
                "Op {{ kind: Kind::{:?}, dev: {}, crash: {:?}, r: [{:#x}, {:#x}, {:#x}] }}, ",
                op.kind, op.dev, op.crash, op.r[0], op.r[1], op.r[2]
            );
        }
        out.push_str("] }");
        out
    }

    /// The case of a seed: two to four devices, a quarter of them colocated, 20 to 80 ops.
    pub(super) fn generate(seed: u64) -> Self {
        let mut rng = Rng(seed);
        let n = 2 + rng.below(3) as usize;
        let backends = (0..n)
            .map(|_| {
                if rng.chance(25) {
                    Backend::Colocated
                } else {
                    Backend::Memory
                }
            })
            .collect();
        let writers = (0..n).map(|_| rng.chance(50)).collect();
        let total: u64 = Kind::TABLE.iter().map(|(_, w)| w).sum();
        let len = 20 + rng.below(61);
        let ops = (0..len)
            .map(|_| {
                let mut x = rng.below(total);
                let mut kind = Kind::Insert;
                for (k, w) in Kind::TABLE {
                    if x < w {
                        kind = k;
                        break;
                    }
                    x -= w;
                }
                let dev = rng.below(n as u64) as usize;
                let crash = (kind.crashable() && rng.chance(5)).then(|| rng.below(30) as usize);
                Op {
                    kind,
                    dev,
                    crash,
                    r: [rng.next(), rng.next(), rng.next()],
                }
            })
            .collect();
        Self {
            seed,
            backends,
            writers,
            ops,
        }
    }
}

// ---------------------------------------------------------------------------------------
// Markers

/// What is known of one marker.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum St {
    /// In a document for sure: it must stay, in its note or its tombstone.
    Live,
    /// Written outside the app and not yet seen merged: it must be there at the end when
    /// its note is visible.
    Lazy,
    /// Its op crashed: decided after the restart.
    Uncertain,
    /// Deleted by an edit for sure: it must not come back.
    Gone,
    /// Never committed, or perhaps deleted: only "at most once" applies.
    Maybe,
}

/// One attachment version: bytes a device wrote (P1-02h). The bytes are unique to the
/// run, except a twin's (two devices may write the same) and a revert's.
#[derive(Clone, Copy, Debug)]
struct Version {
    /// `Live` (its write succeeded), `Lazy` (written outside, left for a scan), `Maybe`
    /// (its op crashed or failed), or `Gone` (removed or replaced on its own device).
    st: St,
    /// The entry it was written to, once known.
    entry: Option<FileId>,
    /// The number of polls of the devices' states before it was written.
    at: u64,
}

#[derive(Clone, Debug)]
struct Mark {
    token: String,
    /// The note whose document it went to.
    home: Option<FileId>,
    st: St,
    /// The device that made it.
    dev: usize,
}

/// The tokens of a text: `(start, end, number)`.
fn tokens(text: &str) -> Vec<(usize, usize, u32)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_uppercase() {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1
                && j < b.len()
                && b[j].is_ascii_lowercase()
                && let Ok(n) = text[i + 1..j].parse()
            {
                out.push((i, j + 1, n));
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// The positions not inside a token.
fn boundaries(text: &str) -> Vec<usize> {
    let toks = tokens(text);
    (0..=text.len())
        .filter(|p| !toks.iter().any(|(s, e, _)| s < p && p < e))
        .collect()
}

/// Whether a change, as runs of kept, removed and inserted text, splits a token: keeps part
/// of one and changes the rest, so the token's characters get another token's identity.
/// Each step of a clean edit is unambiguous against the file before it, but the core diffs
/// against its base, which can lie several lazy edits back, and the merge by hunks aligns
/// its result with the document; both can pick an alignment through coincident
/// characters. A concurrent delete of the old token then takes part of the new one.
fn splits(old: &str, new: &str, ops: &[crate::model::text::Op]) -> bool {
    use crate::model::text::Tag;
    // For each side, the byte ranges of its runs and whether they were kept.
    let mut kept_old = Vec::new();
    let mut kept_new = Vec::new();
    let (mut o, mut n) = (0, 0);
    for op in ops {
        let len = op.text.len();
        match op.tag {
            Tag::Equal => {
                kept_old.push((o, o + len, true));
                kept_new.push((n, n + len, true));
                o += len;
                n += len;
            }
            Tag::Remove => {
                kept_old.push((o, o + len, false));
                o += len;
            }
            Tag::Insert => {
                kept_new.push((n, n + len, false));
                n += len;
            }
        }
    }
    let split = |text: &str, runs: &[(usize, usize, bool)]| {
        tokens(text).into_iter().any(|(s, e, _)| {
            let touched: Vec<bool> = runs
                .iter()
                .filter(|(a, b, _)| *a < e && s < *b)
                .map(|(_, _, k)| *k)
                .collect();
            // Kept whole in one run, or changed whole.
            !(touched == [true] || touched.iter().all(|k| !k))
        })
    };
    split(old, &kept_old) || split(new, &kept_new)
}

/// The runs that `hunks` make of `onto`.
fn hunk_ops(onto: &str, hunks: &[crate::model::text::Hunk]) -> Vec<crate::model::text::Op> {
    use crate::model::text::{Op, Tag};
    let mut ops = Vec::new();
    let mut at = 0;
    let mut run = |tag, text: &str| {
        if !text.is_empty() {
            ops.push(Op {
                tag,
                text: text.to_owned(),
            });
        }
    };
    for h in hunks {
        run(Tag::Equal, &onto[at..h.x_start]);
        run(Tag::Remove, &onto[h.x_start..h.x_end]);
        run(Tag::Insert, &h.y);
        at = h.x_end;
    }
    run(Tag::Equal, &onto[at..]);
    ops
}

/// Bytes as an outside editor writes them.
fn outside_bytes(text: &str, crlf: bool, bom: bool) -> Vec<u8> {
    let mut out = Vec::new();
    if bom {
        out.extend_from_slice(b"\xEF\xBB\xBF");
    }
    if crlf {
        out.extend_from_slice(text.replace('\n', "\r\n").as_bytes());
    } else {
        out.extend_from_slice(text.as_bytes());
    }
    out
}

/// A change to a text whose diff has one alignment. The token goes where the character
/// after it differs from its first and the one before it from its last; a removed range
/// starts with another character than the one after it and ends with another than the one
/// before it.
fn clean_edit(text: &str, insert: Option<&str>, r: u64) -> Option<(String, Vec<u32>)> {
    let b = text.as_bytes();
    let bounds = boundaries(text);
    let n = bounds.len();
    match insert {
        Some(s) => {
            let (first, last) = (s.as_bytes()[0], s.as_bytes()[s.len() - 1]);
            (0..n).find_map(|k| {
                let p = bounds[(r as usize + k) % n];
                let ok = (p == b.len() || b[p] != first) && (p == 0 || b[p - 1] != last);
                ok.then(|| (format!("{}{s}{}", &text[..p], &text[p..]), Vec::new()))
            })
        }
        None => {
            if n < 2 {
                return None;
            }
            let span = 1 + (r >> 32) as usize % 3;
            (0..n - 1).find_map(|k| {
                let i = (r as usize + k) % (n - 1);
                let j = (i + span).min(n - 1);
                let (from, to) = (bounds[i], bounds[j]);
                let ok =
                    (to == b.len() || b[from] != b[to]) && (from == 0 || b[to - 1] != b[from - 1]);
                ok.then(|| {
                    let gone = tokens(text)
                        .into_iter()
                        .filter(|(s, e, _)| from <= *s && *e <= to)
                        .map(|(_, _, m)| m)
                        .collect();
                    (format!("{}{}", &text[..from], &text[to..]), gone)
                })
            })
        }
    }
}

// ---------------------------------------------------------------------------------------
// The world of one run

const NOTE_NAMES: [&str; 3] = ["a.md", "b.md", "c.md"];
const ATTACHMENT_NAMES: [&str; 2] = ["p.png", "q.png"];
const FOLDER_NAMES: [&str; 3] = ["x", "y", "z"];

fn pick<T: Clone>(items: &[T], r: u64) -> Option<T> {
    (!items.is_empty()).then(|| items[r as usize % items.len()].clone())
}

fn join(parent: Option<&String>, name: &str) -> String {
    parent.map_or_else(|| name.to_owned(), |p| format!("{p}/{name}"))
}

fn is_note(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".md")
}

fn is_copy(path: &str) -> bool {
    path.contains("(conflict ")
}

/// A device's state vectors: its vault document's and each note document's.
type States = (StateVector, BTreeMap<FileId, StateVector>);

/// A failure: a stable class (for the shrinker) and what happened.
type Fail = String;

/// Counts of what the runs did.
#[derive(Default)]
pub(super) struct Stats(BTreeMap<String, u64>);

impl Stats {
    fn bump(&mut self, key: impl Into<String>) {
        *self.0.entry(key.into()).or_default() += 1;
    }

    fn add(&mut self, other: &Self) {
        for (k, v) in &other.0 {
            *self.0.entry(k.clone()).or_default() += v;
        }
    }
}

struct World {
    env: Arc<ManualEnv>,
    devs: Vec<Device>,
    subs: Vec<Subscription>,
    marks: BTreeMap<u32, Mark>,
    next: u32,
    /// Messages in flight: the receiver and the items.
    inflight: Vec<(usize, Vec<SyncItem>)>,
    /// Past replica states of each device, for stale messages.
    history: Vec<Vec<ReplicaState>>,
    /// Every id the core returned (I6).
    ids: BTreeSet<FileId>,
    /// The bytes the outside writer last left for an entry on a device, once merged, while
    /// its file holds their text (I4, [`World::rewritten`]).
    written: BTreeMap<(usize, FileId), Vec<u8>>,
    /// Markers whose op crashed: `(marker, the op inserted it)`.
    pending: Vec<(u32, bool)>,
    /// The device a crash is armed on.
    armed: Option<usize>,
    /// Deleted text that must stay deleted is a failure, not a count: see the module note.
    strict: bool,
    /// Markers an outside delete removed from the file but the merge kept.
    kept: Vec<u32>,
    /// A file edit whose call succeeded on a device that crashed meanwhile, checked after
    /// the restart for a conflict copy: `(home, added, gone)`.
    recheck: Vec<(FileId, Vec<u32>, Vec<u32>)>,
    /// Conflict copies and the markers each held when it was made: a copy holds the
    /// whole file (Known limit 7), so those markers may be in its note too, whatever the
    /// copy is renamed to later, and a delete in one of the two leaves the other
    /// ([`World::deleted`]).
    copies: BTreeMap<FileId, BTreeSet<u32>>,
    /// Attachment versions, by the device that wrote them and their hash (P1-02h).
    versions: BTreeMap<(usize, Hash), Version>,
    /// How many times each attachment hash was written, on any device.
    writes: BTreeMap<Hash, u32>,
    /// The bytes of each attachment hash written, for a change back to them.
    bytes_of: BTreeMap<Hash, Vec<u8>>,
    /// Every `(entry, hash)` a delete to the trash named as `gone`, as the run saw it.
    trashed_gones: BTreeSet<(FileId, Hash)>,
    /// Polls of the devices' states so far.
    polls: u64,
    /// Each device's last `state` of each entry.
    states_seen: BTreeMap<(usize, FileId, DelKey), Delete>,
    /// The last poll at which each device saw an entry enter a trashed (`false`) or deleted
    /// (`true`) state naming a hash: `(device, entry, hash, deleted)`.
    gone_seen: BTreeMap<(usize, FileId, Hash, bool), u64>,
    /// Entries restored while the restoring device held a delete for good of them, with the
    /// hash that delete named: a restore brings back bytes that may be in no file (P4-09
    /// fetches them).
    restored_deleted: BTreeSet<(FileId, Hash)>,
    /// The last poll at which each device's `blob` register of an entry named a hash in its
    /// `seen` under another hash: `(device, entry, hash)`.
    replaced_seen: BTreeMap<(usize, FileId, Hash), u64>,
    /// Attachment bytes a device's file held when it was removed or overwritten outside the
    /// app: the user threw them away there.
    removed_outside: BTreeSet<Hash>,
    trace: Vec<String>,
    stats: Stats,
}

/// An error a flow may return without anything being wrong.
fn expected(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::NotFound | ErrorKind::AlreadyExists | ErrorKind::Invalid | ErrorKind::Busy
    )
}

impl World {
    fn new(case: &Case, strict: bool) -> Self {
        let env = Arc::new(ManualEnv::new(case.seed));
        let devs: Vec<Device> = case
            .backends
            .iter()
            .zip(&case.writers)
            .map(|(b, w)| {
                Device::with(
                    &env,
                    *b,
                    crate::storage::MemoryOptions {
                        external_writers: *w,
                        ..crate::storage::MemoryOptions::default()
                    },
                    VaultOptions::default(),
                )
            })
            .collect();
        for d in &devs {
            d.run(d.vault.attach_as_creator()).expect("attach");
        }
        let subs = devs.iter().map(|d| d.vault.subscribe()).collect();
        let n = devs.len();
        Self {
            env,
            devs,
            subs,
            marks: BTreeMap::new(),
            next: 1,
            inflight: Vec::new(),
            history: vec![Vec::new(); n],
            ids: BTreeSet::new(),
            written: BTreeMap::new(),
            pending: Vec::new(),
            armed: None,
            strict,
            kept: Vec::new(),
            recheck: Vec::new(),
            copies: BTreeMap::new(),
            versions: BTreeMap::new(),
            writes: BTreeMap::new(),
            bytes_of: BTreeMap::new(),
            trashed_gones: BTreeSet::new(),
            polls: 0,
            states_seen: BTreeMap::new(),
            gone_seen: BTreeMap::new(),
            restored_deleted: BTreeSet::new(),
            replaced_seen: BTreeMap::new(),
            removed_outside: BTreeSet::new(),
            trace: Vec::new(),
            stats: Stats::default(),
        }
    }

    fn log(&mut self, line: String) {
        self.trace.push(line);
    }

    /// New bytes for an attachment, unique to the run.
    fn fresh_bytes(&mut self) -> Vec<u8> {
        let mut b = format!("bin {}", self.next).into_bytes();
        self.next += 1;
        b.push(0xFF);
        b
    }

    /// Records an attachment version that `d` wrote.
    fn version(&mut self, d: usize, bytes: &[u8], st: St, entry: Option<FileId>) {
        let hash = Hash::of(bytes);
        *self.writes.entry(hash).or_default() += 1;
        self.bytes_of.entry(hash).or_insert_with(|| bytes.to_vec());
        let at = self.polls;
        self.versions.insert((d, hash), Version { st, entry, at });
    }

    /// A version that `d` itself removed or replaced, in the app or outside: it need not
    /// stay. With `maybe`, the op crashed and may or may not have replaced it.
    fn replaced(&mut self, d: usize, bytes: Option<&[u8]>, maybe: bool) {
        if let Some(v) = bytes.and_then(|b| self.versions.get_mut(&(d, Hash::of(b)))) {
            v.st = if maybe { St::Maybe } else { St::Gone };
        }
    }

    /// Notes every `gone` the devices hold now, with the poll at which each device first
    /// held it, and the entries of versions written outside once a scan has recorded them.
    /// Forgets the bytes the outside writer left at a file the core has since written with
    /// another text ([`World::rewritten`]).
    fn poll(&mut self) {
        self.polls += 1;
        for d in 0..self.devs.len() {
            if self.devs[d].crash.crashed() {
                continue;
            }
            self.rewritten(d);
            let (snapshot, _) = self.devs[d].snapshot();
            for (id, rec) in &snapshot.files {
                if let Some(b) = &rec.blob {
                    for h in b.seen.iter().filter(|h| **h != b.hash) {
                        self.replaced_seen.insert((d, *id, *h), self.polls);
                    }
                }
                // Every delete the device holds, each on its own (P1-02l). A key taken away
                // and written again is a new delete.
                self.states_seen
                    .retain(|(sd, sid, k), _| *sd != d || sid != id || rec.deletes.contains_key(k));
                for (key, del) in &rec.deletes {
                    let new = self.states_seen.get(&(d, *id, *key)) != Some(del);
                    if new {
                        self.states_seen.insert((d, *id, *key), del.clone());
                    }
                    if let Ok(h) = <[u8; 32]>::try_from(del.gone.as_slice()) {
                        if !del.permanent {
                            self.trashed_gones.insert((*id, Hash(h)));
                        }
                        if new {
                            self.gone_seen
                                .insert((d, *id, Hash(h), del.permanent), self.polls);
                        }
                    }
                }
            }
            self.find_entries(d);
        }
    }

    /// Notes the entry of each version `d` wrote outside that a scan has recorded since.
    /// Called at every poll, and when `d` restarts: the open scans files written outside,
    /// and an op right after it may delete the entry before the next poll (P1-02t).
    fn find_entries(&mut self, d: usize) {
        let open: Vec<Hash> = self
            .versions
            .iter()
            .filter(|((vd, _), v)| *vd == d && v.entry.is_none())
            .map(|((_, h), _)| *h)
            .collect();
        if open.is_empty() {
            return;
        }
        let dev = &self.devs[d];
        let found: Vec<(Hash, FileId)> = dev.run(async {
            let m = dev.vault.inner().model.lock().await;
            open.iter()
                .filter_map(|h| {
                    m.files
                        .iter()
                        .find(|(_, r)| r.hash == *h)
                        .map(|(id, _)| (*h, *id))
                })
                .collect()
        });
        for (h, id) in found {
            if let Some(v) = self.versions.get_mut(&(d, h)) {
                v.entry = Some(id);
            }
        }
    }

    /// I4 holds a note's file to the bytes the outside writer left only until the core
    /// writes another text there, for an edit made here or on another device: it then had
    /// a reason to edit the file, and every later write takes its line endings from the
    /// file as it is then (E21), not from those bytes. A text that comes back to theirs
    /// does not bring their envelope back. Strict run 16164 (P1-02j): a CRLF note's only
    /// line break is deleted and the file written as `N1w`; a line break added back by
    /// another device is written with `\n`, since a file with no line break records `\n`.
    fn rewritten(&mut self, d: usize) {
        let ids: Vec<FileId> = self
            .written
            .keys()
            .filter(|(wd, _)| *wd == d)
            .map(|(_, id)| *id)
            .collect();
        if ids.is_empty() {
            return;
        }
        let dev = &self.devs[d];
        let files: Vec<(FileId, Vec<u8>)> = dev.run(async {
            let m = dev.vault.inner().model.lock().await;
            let mut out = Vec::new();
            for id in ids {
                if let Some(path) = m.vault.view.files.get(&id)
                    && let Ok(bytes) = dev.files().read(path).await
                {
                    out.push((id, bytes));
                }
            }
            out
        });
        let text = |bytes: &[u8]| match envelope::decode(bytes) {
            Decoded::Text { text, .. } => Some(text),
            Decoded::NotUtf8 => None,
        };
        for (id, bytes) in files {
            if text(&bytes) != text(&self.written[&(d, id)]) {
                self.written.remove(&(d, id));
                self.stats.bump(REWRITTEN);
            }
        }
    }

    fn new_mark(&mut self, dev: usize, r: u64) -> (u32, String) {
        let n = self.next;
        self.next += 1;
        let upper = char::from(b'A' + (r % 26) as u8);
        let lower = char::from(b'a' + ((r >> 8) % 26) as u8);
        let token = format!("{upper}{n}{lower}");
        self.marks.insert(
            n,
            Mark {
                token: token.clone(),
                home: None,
                st: St::Uncertain,
                dev,
            },
        );
        (n, token)
    }

    fn set(&mut self, marks: &[u32], st: St, home: Option<FileId>) {
        for m in marks {
            if let Some(mark) = self.marks.get_mut(m) {
                mark.st = st;
                if home.is_some() {
                    mark.home = home;
                }
            }
        }
    }

    /// Markers an edit deleted, for sure, from the document of `from` on `d`. Known limit
    /// 7's conflict copy holds the whole file, so a marker the copy held when it was made
    /// is in two notes: the copy and the note it was copied from. A delete in one of them
    /// leaves the other, and the marker is not gone while the other still holds it: it
    /// keeps its state, and moves its home there when it was the note it left (P1-02g).
    /// Every other marker is gone. A device that crashed cannot be read: a marker a copy
    /// shares is then left undecided.
    fn deleted(&mut self, d: usize, from: FileId, gone: &[u32]) {
        let shared = |w: &Self, m: u32| w.copies.values().any(|held| held.contains(&m));
        if !gone.iter().any(|m| shared(self, *m)) {
            self.set(gone, St::Gone, None);
            return;
        }
        let docs = if self.devs[d].crash.crashed() {
            None
        } else {
            self.devs[d].doc_texts().ok()
        };
        let Some(docs) = docs else {
            for m in gone {
                let st = if shared(self, *m) {
                    St::Maybe
                } else {
                    St::Gone
                };
                self.set(&[*m], st, None);
            }
            return;
        };
        let from = self.target(d, from);
        // The notes a copy's markers were copied into or from, each as the document an
        // edit of it goes to.
        let copied: Vec<(FileId, BTreeSet<u32>)> = self
            .copies
            .iter()
            .map(|(id, held)| (self.target(d, *id), held.clone()))
            .collect();
        let held_by = |id: FileId, m: u32| copied.iter().any(|(c, h)| *c == id && h.contains(&m));
        let targets: BTreeSet<FileId> = docs.keys().map(|id| self.target(d, *id)).collect();
        for m in gone {
            let token = self.marks[m].token.clone();
            let other = targets.iter().copied().find(|id| {
                *id != from
                    && docs.get(id).is_some_and(|t| t.contains(&token))
                    && (held_by(*id, *m) || held_by(from, *m))
            });
            let Some(other) = other else {
                self.set(&[*m], St::Gone, None);
                continue;
            };
            let home = self.marks[m].home.map(|h| self.target(d, h));
            if home == Some(from) {
                self.marks.get_mut(m).expect("mark").home = Some(other);
            }
            self.stats
                .bump("known limit 7: deleted from one of two notes");
            self.log(format!(
                "    {token} is still in {other}, where Known limit 7 copied it"
            ));
        }
    }

    /// Visible files on a device, notes or all.
    fn files(&self, d: usize, notes_only: bool) -> Vec<(FileId, String)> {
        self.devs[d]
            .view()
            .into_iter()
            .filter(|(_, p)| !notes_only || is_note(p))
            .collect()
    }

    /// The root (`None`) and every visible folder.
    fn parents(&self, d: usize) -> Vec<Option<String>> {
        core::iter::once(None)
            .chain(self.devs[d].folders().into_iter().map(Some))
            .collect()
    }

    /// The device of an outside op: one whose files can be changed from outside.
    fn outside_dev(&self, d: usize) -> Option<usize> {
        let devs: Vec<usize> = (0..self.devs.len())
            .filter(|i| self.devs[*i].has_outside())
            .collect();
        pick(&devs, d as u64)
    }

    /// Non-hidden files on a device's storage.
    fn stored_files(&self, d: usize) -> BTreeMap<String, Vec<u8>> {
        self.devs[d]
            .tree()
            .into_iter()
            .filter(|(p, _)| !Device::path(p).is_hidden())
            .collect()
    }

    fn arm(&mut self, d: usize, crash: Option<usize>) {
        if let Some(n) = crash {
            self.devs[d].crash_after(n);
            self.armed = Some(d);
        }
    }

    /// The result of a flow: `Some` on success, `None` for an error a flow may return (or
    /// any error once the device has crashed), a failure otherwise.
    fn outcome<T>(
        &mut self,
        d: usize,
        what: &str,
        r: crate::error::Result<T>,
    ) -> Result<Option<T>, Fail> {
        match r {
            Ok(v) => {
                self.stats.bump(format!("{what} ok"));
                Ok(Some(v))
            }
            Err(e) => {
                let crashed = self.devs[d].crash.crashed();
                self.stats.bump(format!("{what} {:?}", e.kind()));
                if !crashed && !expected(e.kind()) {
                    return Err(format!("error: {what} on d{d} failed: {e:?}"));
                }
                self.log(format!(
                    "    -> {e:?}{}",
                    if crashed { " (crashed)" } else { "" }
                ));
                Ok(None)
            }
        }
    }

    /// The entry an untracked file became: the import may have been renamed by a clash at
    /// once, so it is found by its bytes.
    fn imported(&self, d: usize, bytes: &[u8]) -> Option<FileId> {
        let hash = Hash::of(bytes);
        let dev = &self.devs[d];
        dev.run(async {
            let m = dev.vault.inner().model.lock().await;
            m.files
                .iter()
                .find(|(id, r)| r.hash == hash && !self.ids.contains(*id))
                .map(|(id, _)| *id)
        })
    }

    /// The note whose document an edit of `id` goes to.
    fn target(&self, d: usize, id: FileId) -> FileId {
        let dev = &self.devs[d];
        dev.run(async {
            let m = dev.vault.inner().model.lock().await;
            crate::vault::ops::resolve_for_doc(&m, id)
        })
    }

    fn doc_text(&self, d: usize, id: FileId) -> Option<String> {
        self.devs[d].doc_texts().ok()?.remove(&id)
    }

    /// [`World::settle`] before the end: tasks that keep running are a failure only if
    /// they still do once every update is in, since a device may retry while it waits
    /// for one (a file whose entry is not complete yet, say).
    fn wait(&mut self, watch: Option<usize>) {
        if let Err(fail) = self.settle(watch) {
            self.stats.bump("busy while waiting for updates");
            self.log(format!("    {fail}"));
        }
    }

    /// Runs every task; with `watch`, stops early once that device has crashed.
    fn settle(&self, watch: Option<usize>) -> Result<(), Fail> {
        for _ in 0..400 {
            let mut left = 0;
            for _ in 0..50 {
                left = self.env.run_pending();
                if watch.is_some_and(|d| self.devs[d].crash.crashed()) {
                    return Ok(());
                }
                if left == 0 {
                    break;
                }
            }
            if left == 0 {
                return Ok(());
            }
            self.env.advance(Duration::from_millis(50));
        }
        Err(format!(
            "stuck: tasks still running after settling{}",
            self.diag()
        ))
    }

    /// What each device holds, for a failure report.
    fn diag(&self) -> String {
        let mut out = String::new();
        for (d, dev) in self.devs.iter().enumerate() {
            let line = dev.run(async {
                let m = dev.vault.inner().model.lock().await;
                let view: Vec<_> = m.vault.view.files.iter().map(|(id, p)| (*id, p.as_str().to_owned())).collect();
                let files: Vec<_> = m
                    .files
                    .iter()
                    .map(|(id, r)| (*id, r.path.as_ref().map(|p| p.as_str().to_owned())))
                    .collect();
                let hidden: Vec<_> = m
                    .files
                    .keys()
                    .filter(|id| !m.vault.view.files.contains_key(id))
                    .map(|id| (*id, m.vault.snapshot.files.get(id).cloned()))
                    .collect();
                format!(
                    "\n d{d}: view {view:?}\n   records {files:?}\n   dirty {:?} stored {:?}\n   recorded but not in the view {hidden:?}",
                    m.dirty, m.stored
                )
            });
            out.push_str(&line);
            let _ = write!(
                out,
                "\n   storage {:?}",
                dev.tree().keys().collect::<Vec<_>>()
            );
        }
        out
    }

    /// Reads every device's events; a warning of damage or a bug is a failure.
    fn drain(&mut self) -> Result<(), Fail> {
        self.poll();
        for d in 0..self.devs.len() {
            let crashed = self.devs[d].crash.crashed();
            let mut copied = false;
            while let Some(Some(event)) = self.env.run_until(self.subs[d].next(), 1) {
                if let Event::Warning { error } = event {
                    let code = error.fields().code;
                    copied |= code == crate::api::ErrorCode::ConflictCopy;
                    self.stats.bump(format!("warning {code:?}"));
                    self.log(format!(
                        "    d{d} warning {code:?}: {}",
                        error.fields().message
                    ));
                    let bad = matches!(error.kind(), ErrorKind::Corrupt | ErrorKind::Internal)
                        || (error.kind() == ErrorKind::Storage && !crashed);
                    if bad {
                        return Err(format!(
                            "warning: d{d} {code:?}: {}",
                            error.fields().message
                        ));
                    }
                }
            }
            if copied && !crashed {
                self.note_copies(d);
            }
        }
        Ok(())
    }

    /// Records the conflict copies visible on a device that were not known yet.
    fn note_copies(&mut self, d: usize) {
        let new: Vec<FileId> = self.devs[d]
            .view()
            .into_iter()
            .filter(|(id, path)| is_copy(path) && !self.copies.contains_key(id))
            .map(|(id, _)| id)
            .collect();
        if new.is_empty() {
            return;
        }
        let Ok(docs) = self.devs[d].doc_texts() else {
            return;
        };
        for id in new {
            let held = docs
                .get(&id)
                .map_or_default(|t| tokens(t).into_iter().map(|(_, _, m)| m).collect());
            self.copies.insert(id, held);
        }
    }

    fn restart(&mut self, d: usize) {
        self.devs[d].revive();
        self.devs[d].restart();
        self.subs[d] = self.devs[d].vault.subscribe();
        self.find_entries(d);
    }

    /// After a crash op: restart the device if it died, and decide its markers.
    fn after_crash(&mut self, d: usize) -> Result<(), Fail> {
        if self.devs[d].crash.crashed() {
            self.stats.bump("crash fired");
            self.log(format!("    d{d} crashed; restart"));
            self.restart(d);
            let docs = self.devs[d]
                .doc_texts()
                .map_err(|e| format!("error: d{d} reads its documents after a restart: {e:?}"))?;
            for (m, inserted) in core::mem::take(&mut self.pending) {
                let token = self.marks[&m].token.clone();
                let found: Vec<FileId> = docs
                    .iter()
                    .filter(|(_, t)| t.contains(&token))
                    .map(|(id, _)| *id)
                    .collect();
                let mark = self.marks.get_mut(&m).expect("mark");
                if inserted {
                    if let Some(home) = mark
                        .home
                        .filter(|h| found.contains(h))
                        .or(found.first().copied())
                    {
                        mark.st = St::Live;
                        mark.home = Some(home);
                    } else {
                        mark.st = St::Maybe;
                    }
                } else if found.is_empty() {
                    mark.st = St::Gone;
                }
                let st = mark.st;
                self.log(format!("    marker {token} after the restart: {st:?}"));
            }
            for (home, added, gone) in core::mem::take(&mut self.recheck) {
                if let Some(copy) = self.copy_of(d, &docs, home, &added, &gone) {
                    self.set(&added, St::Live, Some(copy));
                    self.set(&gone, St::Maybe, None);
                }
            }
        } else {
            self.recheck.clear();
            self.devs[d].crash.clear();
            self.devs[d].revive();
            for (m, inserted) in core::mem::take(&mut self.pending) {
                // The op failed without a crash: nothing was committed.
                if inserted {
                    self.set(&[m], St::Maybe, None);
                }
            }
        }
        Ok(())
    }

    // -----------------------------------------------------------------------------------
    // Ops

    fn step(&mut self, i: usize, op: Op) -> Result<(), Fail> {
        let n = self.devs.len();
        let d = op.dev % n;
        let [r0, r1, r2] = op.r;
        let crash = op.crash;
        let tag = if crash.is_some() {
            " [crash armed]"
        } else {
            ""
        };
        match op.kind {
            Kind::Insert => {
                let Some((id, path)) = pick(&self.files(d, true), r0) else {
                    return Ok(());
                };
                let (m, token) = self.new_mark(d, r1);
                let s = if r2 & 1 == 0 {
                    token.clone()
                } else {
                    format!("{token}\n")
                };
                let at_r = r2 >> 1;
                let mut at = 0;
                self.arm(d, crash);
                let res = self.devs[d].try_edit(id, |t, txn| {
                    let text = t.get_string(txn);
                    let b = boundaries(&text);
                    at = b[at_r as usize % b.len()];
                    t.insert(txn, at as u32, &s);
                    true
                });
                self.log(format!("#{i} d{d} insert {s:?} into {path} at {at}{tag}"));
                match self.outcome(d, "insert", res)? {
                    Some(target) => self.set(&[m], St::Live, target),
                    None => {
                        self.marks.get_mut(&m).expect("mark").home = Some(self.target(d, id));
                        self.pending.push((m, true));
                    }
                }
            }
            Kind::Remove => {
                let Some((id, path)) = pick(&self.files(d, true), r0) else {
                    return Ok(());
                };
                let mut gone = Vec::new();
                let mut range = (0, 0);
                self.arm(d, crash);
                let res = self.devs[d].try_edit(id, |t, txn| {
                    let text = t.get_string(txn);
                    let b = boundaries(&text);
                    if b.len() < 2 {
                        return false;
                    }
                    let i = r1 as usize % (b.len() - 1);
                    let j = (i + 1 + r2 as usize % 3).min(b.len() - 1);
                    range = (b[i], b[j]);
                    gone = tokens(&text)
                        .into_iter()
                        .filter(|(s, e, _)| b[i] <= *s && *e <= b[j])
                        .map(|(_, _, m)| m)
                        .collect();
                    t.remove_range(txn, b[i] as u32, (b[j] - b[i]) as u32);
                    true
                });
                self.log(format!(
                    "#{i} d{d} remove {}..{} of {path} (markers {gone:?}){tag}",
                    range.0, range.1
                ));
                match self.outcome(d, "remove", res)? {
                    Some(Some(target)) => self.deleted(d, target, &gone),
                    Some(None) => {}
                    None => self.pending.extend(gone.iter().map(|m| (*m, false))),
                }
            }
            Kind::Create => {
                let parent = pick(&self.parents(d), r0).flatten();
                let path = join(parent.as_ref(), NOTE_NAMES[r1 as usize % 3]);
                let mut marks = Vec::new();
                let text = match r2 % 5 {
                    0 => String::new(),
                    1 | 2 => "#\n".to_owned(),
                    _ => {
                        let mut text = String::new();
                        for k in 0..=(r2 >> 8) % 2 {
                            let (m, token) = self.new_mark(d, r2 >> (16 + 8 * k));
                            marks.push(m);
                            text.push_str(&token);
                            text.push('\n');
                        }
                        text
                    }
                };
                self.log(format!("#{i} d{d} create {path} {text:?}{tag}"));
                self.arm(d, crash);
                let res =
                    self.devs[d].run(self.devs[d].vault.create_note(Device::path(&path), text));
                match self.outcome(d, "create", res)? {
                    Some(entry) => {
                        self.ids.insert(entry.id);
                        self.set(&marks, St::Live, Some(entry.id));
                    }
                    None => self.pending.extend(marks.iter().map(|m| (*m, true))),
                }
            }
            Kind::Rename => {
                let Some((id, path)) = pick(&self.files(d, false), r0) else {
                    return Ok(());
                };
                let parent = pick(&self.parents(d), r1).flatten();
                let name = if is_note(&path) {
                    NOTE_NAMES[r2 as usize % 3]
                } else {
                    ATTACHMENT_NAMES[r2 as usize % 2]
                };
                let to = join(parent.as_ref(), name);
                if to == path {
                    return Ok(());
                }
                self.log(format!("#{i} d{d} rename {path} -> {to}{tag}"));
                self.arm(d, crash);
                let res = self.devs[d].run(self.devs[d].vault.rename(
                    id,
                    Device::path(&to),
                    RenameOptions::default(),
                ));
                self.outcome(d, "rename", res)?;
            }
            Kind::Delete => {
                let Some((id, path)) = pick(&self.files(d, false), r0) else {
                    return Ok(());
                };
                let mode = if r1 % 3 == 0 {
                    DeleteMode::Permanent
                } else {
                    DeleteMode::Trash
                };
                self.log(format!("#{i} d{d} delete {path} {mode:?}{tag}"));
                self.arm(d, crash);
                let res = self.devs[d].run(self.devs[d].vault.delete(id, mode));
                if self.outcome(d, "delete", res)?.is_some() && mode == DeleteMode::Permanent {
                    // The file is gone: a restore writes it anew.
                    self.written.retain(|(_, w), _| *w != id);
                }
            }
            Kind::Restore => {
                let (snapshot, _) = self.devs[d].snapshot();
                let dead: Vec<FileId> = snapshot
                    .files
                    .iter()
                    .filter(|(_, f)| {
                        matches!(f.state(), FileState::Trashed(_) | FileState::Deleted(_))
                    })
                    .map(|(id, _)| *id)
                    .collect();
                let Some(id) = pick(&dead, r0) else {
                    return Ok(());
                };
                let name = snapshot.files[&id].name.value.clone();
                let deleted: Vec<Hash> = snapshot.files[&id]
                    .deletes
                    .values()
                    .filter(|del| del.permanent)
                    .filter_map(|del| Hash::from_slice(&del.gone))
                    .collect();
                self.log(format!("#{i} d{d} restore {name} ({id}){tag}"));
                self.arm(d, crash);
                let res = self.devs[d].run(self.devs[d].vault.restore(id));
                if let Some(entry) = self.outcome(d, "restore", res)? {
                    self.ids.insert(entry.id);
                    for h in deleted {
                        self.restored_deleted.insert((entry.id, h));
                    }
                }
            }
            Kind::MkFolder => {
                let parent = pick(&self.parents(d), r0).flatten();
                let path = join(parent.as_ref(), FOLDER_NAMES[r1 as usize % 3]);
                self.log(format!("#{i} d{d} create folder {path}{tag}"));
                self.arm(d, crash);
                let res = self.devs[d].run(self.devs[d].vault.create_folder(Device::path(&path)));
                self.outcome(d, "create folder", res)?;
            }
            Kind::RenameFolder => {
                let folders: Vec<String> = self.devs[d].folders().into_iter().collect();
                let Some(from) = pick(&folders, r0) else {
                    return Ok(());
                };
                let parent = pick(&self.parents(d), r1).flatten();
                let to = join(parent.as_ref(), FOLDER_NAMES[r2 as usize % 3]);
                if to == from {
                    return Ok(());
                }
                self.log(format!("#{i} d{d} rename folder {from} -> {to}{tag}"));
                self.arm(d, crash);
                let res = self.devs[d].run(self.devs[d].vault.rename_folder(
                    Device::path(&from),
                    Device::path(&to),
                    RenameOptions::default(),
                ));
                self.outcome(d, "rename folder", res)?;
            }
            Kind::DeleteFolder => {
                let folders: Vec<String> = self.devs[d].folders().into_iter().collect();
                let Some(path) = pick(&folders, r0) else {
                    return Ok(());
                };
                let mode = if r1 % 3 == 0 {
                    DeleteMode::Permanent
                } else {
                    DeleteMode::Trash
                };
                self.log(format!("#{i} d{d} delete folder {path} {mode:?}{tag}"));
                self.arm(d, crash);
                let res =
                    self.devs[d].run(self.devs[d].vault.delete_folder(Device::path(&path), mode));
                if self.outcome(d, "delete folder", res)?.is_some() && mode == DeleteMode::Permanent
                {
                    self.written.clear();
                }
            }
            Kind::WriteFile => {
                let Some((id, path)) = pick(&self.files(d, true), r0) else {
                    return Ok(());
                };
                self.file_edit(i, d, &path, Some(id), op)?;
            }
            Kind::OutEdit => {
                let Some(d) = self.outside_dev(d) else {
                    return Ok(());
                };
                let files: Vec<String> = self
                    .stored_files(d)
                    .into_keys()
                    .filter(|p| is_note(p))
                    .collect();
                let Some(path) = pick(&files, r0) else {
                    return Ok(());
                };
                self.file_edit(i, d, &path, None, op)?;
            }
            Kind::OutCreate => {
                let Some(d) = self.outside_dev(d) else {
                    return Ok(());
                };
                let stored = self.stored_files(d);
                let dirs: Vec<Option<String>> = core::iter::once(None)
                    .chain(self.devs[d].dirs().into_iter().map(Some))
                    .chain(core::iter::once(Some("o".to_owned())))
                    .collect();
                let parent = pick(&dirs, r0).flatten();
                let attachment = r1 % 6 == 0;
                let name = if attachment {
                    ATTACHMENT_NAMES[(r1 >> 8) as usize % 2]
                } else {
                    NOTE_NAMES[(r1 >> 8) as usize % 3]
                };
                let path = join(parent.as_ref(), name);
                if stored.contains_key(&path) || self.devs[d].dirs().contains(&path) {
                    return Ok(());
                }
                // A file removed without a check is still the core's: the new one is a
                // change to that note (as from an editor that saves by delete and create).
                // So is the file of an entry the mass-delete guard holds at the path.
                let prior = self.devs[d]
                    .disk_id(&path)
                    .or_else(|| self.devs[d].held().get(&path).copied())
                    .map(|id| self.target(d, id));
                let mut marks = Vec::new();
                let bytes = if attachment {
                    self.fresh_bytes()
                } else {
                    let mut text = String::new();
                    for k in 0..=r2 % 2 {
                        let (m, token) = self.new_mark(d, r2 >> (8 + 8 * k));
                        marks.push(m);
                        text.push_str(&token);
                        text.push('\n');
                    }
                    outside_bytes(&text, r2 & 0x100_0000 != 0, r2 & 0x7000_0000 == 0)
                };
                if let Some(prior) = prior
                    && !attachment
                {
                    let text = String::from_utf8_lossy(&bytes).replace('\r', "");
                    let base = self.base_text(d, prior);
                    if base.is_some_and(|b| splits(&b, &text, &crate::model::text::diff(&b, &text)))
                    {
                        self.stats.bump("file edit skipped: ambiguous alignment");
                        self.set(&marks, St::Maybe, None);
                        return Ok(());
                    }
                }
                let check = r2 >> 40 & 3 != 0;
                self.log(format!(
                    "#{i} d{d} outside create {path} {:?}{}{tag}",
                    String::from_utf8_lossy(&bytes),
                    if check { " + check" } else { " (lazy)" }
                ));
                self.devs[d].write_outside(&path, &bytes);
                if !check {
                    self.set(&marks, St::Lazy, None);
                    if attachment {
                        self.version(d, &bytes, St::Lazy, None);
                    }
                    return Ok(());
                }
                self.arm(d, crash);
                let res = self.devs[d].run(self.devs[d].vault.check_path(Device::path(&path)));
                match self.outcome(d, "outside create check", res)? {
                    Some(()) => {
                        let Some(home) = self.imported(d, &bytes).or(prior) else {
                            return Err(format!("import: d{d} did not import {path}"));
                        };
                        self.ids.insert(home);
                        if attachment {
                            self.version(d, &bytes, St::Live, Some(home));
                        }
                        if !attachment {
                            let home = self.verify(d, home, &marks, &[])?.unwrap_or(home);
                            self.set(&marks, St::Live, Some(home));
                            self.written.insert((d, home), bytes);
                        }
                    }
                    None => {
                        self.pending.extend(marks.iter().map(|m| (*m, true)));
                        if attachment {
                            self.version(d, &bytes, St::Maybe, None);
                        }
                    }
                }
            }
            Kind::OutRemove => {
                let Some(d) = self.outside_dev(d) else {
                    return Ok(());
                };
                let tracked: Vec<(String, Vec<u8>)> = self
                    .stored_files(d)
                    .into_iter()
                    .filter(|(p, _)| self.devs[d].disk_id(p).is_some())
                    .collect();
                let Some((path, bytes)) = pick(&tracked, r0) else {
                    return Ok(());
                };
                let check = r1 % 4 != 0;
                self.log(format!(
                    "#{i} d{d} outside remove {path}{}{tag}",
                    if check { " + check" } else { " (lazy)" }
                ));
                // Changes in it not merged yet go with it. Unchecked, a file created later
                // at the path makes the core see one change that removes all of it.
                let text = String::from_utf8_lossy(&bytes).into_owned();
                let lost: Vec<u32> = tokens(&text)
                    .into_iter()
                    .map(|(_, _, m)| m)
                    .filter(|m| {
                        self.marks
                            .get(m)
                            .is_some_and(|k| k.st == St::Lazy || (!check && k.st == St::Live))
                    })
                    .collect();
                self.set(&lost, St::Maybe, None);
                self.devs[d].remove_outside(&path);
                if !is_note(&path) {
                    self.replaced(d, Some(&bytes), false);
                    self.removed_outside.insert(Hash::of(&bytes));
                }
                if let Some(home) = self.devs[d].disk_id(&path) {
                    self.written.remove(&(d, home));
                }
                if check {
                    self.arm(d, crash);
                    let res = self.devs[d].run(self.devs[d].vault.check_path(Device::path(&path)));
                    self.outcome(d, "outside remove check", res)?;
                }
            }
            Kind::AttachWrite => self.attach_write(i, d, op)?,
            Kind::OutAttach => {
                let Some(d) = self.outside_dev(d) else {
                    return Ok(());
                };
                self.out_attach(i, d, op)?;
            }
            Kind::OutMkdir => {
                let Some(d) = self.outside_dev(d) else {
                    return Ok(());
                };
                let parent = pick(&self.parents(d), r0).flatten();
                let path = join(parent.as_ref(), FOLDER_NAMES[r1 as usize % 3]);
                if self.stored_files(d).contains_key(&path) {
                    return Ok(());
                }
                self.log(format!("#{i} d{d} outside mkdir {path}"));
                let outside = self.devs[d].outside();
                self.devs[d]
                    .run(outside.create_dir_all(&Device::path(&path)))
                    .map_err(|e| format!("error: outside mkdir {path}: {e:?}"))?;
                if r2 % 2 == 0 {
                    let res = self.devs[d].run(self.devs[d].vault.check_path(Device::path(&path)));
                    self.outcome(d, "outside mkdir check", res)?;
                }
            }
            Kind::Check => {
                if r0 % 3 == 0 {
                    self.log(format!("#{i} d{d} rescan{tag}"));
                    self.arm(d, crash);
                    let res = self.devs[d].run(self.devs[d].vault.rescan());
                    self.outcome(d, "rescan", res)?;
                } else {
                    let paths: Vec<String> = self.stored_files(d).into_keys().collect();
                    let Some(path) = pick(&paths, r1) else {
                        return Ok(());
                    };
                    self.log(format!("#{i} d{d} check {path}{tag}"));
                    self.arm(d, crash);
                    let res = self.devs[d].run(self.devs[d].vault.check_path(Device::path(&path)));
                    self.outcome(d, "check", res)?;
                }
            }
            Kind::Send => {
                let to = (d + 1 + r0 as usize % (n - 1)) % n;
                let now = self.devs[to]
                    .run(self.devs[to].vault.replica_state())
                    .map_err(|e| format!("error: replica_state: {e:?}"))?;
                let (since, how) = match r1 % 4 {
                    2 if !self.history[to].is_empty() => {
                        (pick(&self.history[to], r1 >> 8).expect("history"), "stale")
                    }
                    3 => {
                        let k = (r1 >> 8) as usize % n;
                        let state = self.devs[k]
                            .run(self.devs[k].vault.replica_state())
                            .map_err(|e| format!("error: replica_state: {e:?}"))?;
                        (state, "foreign")
                    }
                    _ => (now.clone(), "current"),
                };
                self.history[to].push(now);
                if self.history[to].len() > 6 {
                    self.history[to].remove(0);
                }
                let mut items = self.devs[d]
                    .run(self.devs[d].vault.export_since(since))
                    .map_err(|e| format!("error: export_since: {e:?}"))?;
                let partial = r2 % 3 == 0;
                if partial {
                    let mut bits = Rng(r2);
                    items.retain(|_| bits.chance(70));
                }
                items.retain(|item| match item {
                    SyncItem::Vault(u) | SyncItem::Note(_, u) => u.len() > 2,
                });
                self.log(format!(
                    "#{i} d{d} send to d{to}: {} items ({how}{})",
                    items.len(),
                    if partial { ", partial" } else { "" }
                ));
                if !items.is_empty() {
                    self.inflight.push((to, items));
                }
            }
            Kind::Deliver => {
                if self.inflight.is_empty() {
                    return Ok(());
                }
                let k = r0 as usize % self.inflight.len();
                let keep = r1 % 4 == 0;
                let (to, mut items) = if keep {
                    self.inflight[k].clone()
                } else {
                    self.inflight.remove(k)
                };
                if r2 & 1 == 1 {
                    items.reverse();
                }
                self.log(format!(
                    "#{i} deliver {} items to d{to}{}{}{tag}",
                    items.len(),
                    if keep { " (kept for a duplicate)" } else { "" },
                    if r2 & 1 == 1 { ", reversed" } else { "" }
                ));
                self.arm(to, crash);
                let res = self.devs[to].run(self.devs[to].vault.apply_remote(items));
                self.outcome(to, "deliver", res)?;
            }
            Kind::Tick => {
                let ms = r0 % 3000;
                self.log(format!("#{i} tick {ms} ms{tag}"));
                self.arm(d, crash);
                self.env.advance(Duration::from_millis(ms));
                for _ in 0..20 {
                    if self.env.run_pending() == 0 || self.devs[d].crash.crashed() {
                        break;
                    }
                }
            }
            Kind::Settle => {
                self.log(format!("#{i} settle{tag}"));
                self.arm(d, crash);
            }
            Kind::Restart => {
                self.log(format!("#{i} d{d} restart"));
                self.restart(d);
                return self.drain();
            }
        }
        if let Some(d) = self.armed.take() {
            // Background work (the flush, repairs) may meet the crash too.
            self.wait(Some(d));
            self.drain()?;
            return self.after_crash(d);
        }
        if op.kind == Kind::Settle {
            self.wait(None);
        }
        self.drain()
    }

    /// An edit of a note's file: through `write_file` (`id` given) or by an outside editor,
    /// merged at once (`check_path`) or left for later.
    /// The text the core last wrote or read at a note's file.
    /// The bytes of an earlier version of `id`, when the run knows them: the newest hash its
    /// `blob` on `d` replaced.
    fn earlier_bytes(&self, d: usize, id: FileId) -> Option<Vec<u8>> {
        let (snapshot, _) = self.devs[d].snapshot();
        let blob = snapshot.files.get(&id)?.blob.clone()?;
        blob.seen.iter().find_map(|h| self.bytes_of.get(h).cloned())
    }

    /// `Kind::AttachWrite`: `write_file` of an attachment. Two in three times, when one is
    /// visible, new bytes over it, a quarter of them an earlier version's (a change back);
    /// otherwise a new attachment, a quarter of them with bytes another device may write
    /// at the same path too (`twin 0` or `twin 1`, in the root), so that twins form.
    fn attach_write(&mut self, i: usize, d: usize, op: Op) -> Result<(), Fail> {
        let [r0, r1, r2] = op.r;
        let tag = if op.crash.is_some() {
            " [crash armed]"
        } else {
            ""
        };
        let attachments: Vec<(FileId, String)> = self
            .files(d, false)
            .into_iter()
            .filter(|(_, p)| !is_note(p))
            .collect();
        let over = if r1 % 3 == 0 {
            None
        } else {
            pick(&attachments, r0)
        };
        let target = over.as_ref().map(|(id, _)| *id);
        let (path, bytes, overwrite, what) = if let Some((id, path)) = over {
            let back = if (r1 >> 8) % 4 == 0 {
                self.earlier_bytes(d, id)
            } else {
                None
            };
            let what = if back.is_some() { "back" } else { "over" };
            let bytes = back.unwrap_or_else(|| self.fresh_bytes());
            (path, bytes, true, what)
        } else if (r1 >> 8) % 4 == 0 {
            let mut bytes = format!("twin {}", r2 % 2).into_bytes();
            bytes.push(0xFF);
            let path = ATTACHMENT_NAMES[(r2 >> 8) as usize % 2].to_owned();
            (path, bytes, false, "twin")
        } else {
            let parent = pick(&self.parents(d), r2).flatten();
            let path = join(parent.as_ref(), ATTACHMENT_NAMES[(r2 >> 8) as usize % 2]);
            (path, self.fresh_bytes(), false, "new")
        };
        let old = if overwrite {
            self.devs[d].bytes(&path)
        } else {
            None
        };
        self.log(format!(
            "#{i} d{d} write attachment {path} ({what}) {:?}{tag}",
            Hash::of(&bytes)
        ));
        self.arm(d, op.crash);
        let res = self.devs[d].run(self.devs[d].vault.write_file(
            Device::path(&path),
            bytes.clone(),
            overwrite,
            None,
        ));
        // An overwrite of a file changed or removed outside and not scanned yet is refused
        // (`changedInStorage`): the caller reads the file again.
        if let Err(e) = &res
            && overwrite
            && e.kind() == ErrorKind::Conflict
            && !self.devs[d].crash.crashed()
        {
            self.stats.bump("write attachment over an outside change");
            self.log(format!("    -> {e:?}"));
            return Ok(());
        }
        match self.outcome(d, "write attachment", res)? {
            Some(entry) => {
                self.ids.insert(entry.id);
                self.replaced(d, old.as_deref(), false);
                self.version(d, &bytes, St::Live, Some(entry.id));
            }
            None if self.devs[d].crash.crashed() => {
                self.replaced(d, old.as_deref(), true);
                self.version(d, &bytes, St::Maybe, None);
            }
            // Failed, but the entry's register names the bytes: the write was committed
            // (its entry left the view after it, say), and the bytes must stay.
            None if target.is_some_and(|id| self.blob_is(d, id, &bytes)) => {
                self.stats.bump("write attachment committed, then failed");
                self.replaced(d, old.as_deref(), false);
                self.version(d, &bytes, St::Live, target);
            }
            None => {}
        }
        Ok(())
    }

    /// Whether `id`'s `blob` register on `d` names `bytes`.
    fn blob_is(&self, d: usize, id: FileId, bytes: &[u8]) -> bool {
        let (snapshot, _) = self.devs[d].snapshot();
        snapshot
            .files
            .get(&id)
            .and_then(|f| f.blob.as_ref())
            .is_some_and(|b| b.hash == Hash::of(bytes))
    }

    /// `Kind::OutAttach`: an attachment's file overwritten outside the app, merged at once
    /// three times in four, else left for a later scan; one in four times with an earlier
    /// version's bytes.
    fn out_attach(&mut self, i: usize, d: usize, op: Op) -> Result<(), Fail> {
        let [r0, r1, r2] = op.r;
        let tag = if op.crash.is_some() {
            " [crash armed]"
        } else {
            ""
        };
        let files: Vec<(String, Vec<u8>)> = self
            .stored_files(d)
            .into_iter()
            .filter(|(p, _)| !is_note(p))
            .collect();
        let Some((path, old)) = pick(&files, r0) else {
            return Ok(());
        };
        let id = self.devs[d].disk_id(&path);
        let back = if r1 % 4 == 0 {
            id.and_then(|id| self.earlier_bytes(d, id))
                .filter(|b| *b != old)
        } else {
            None
        };
        let what = if back.is_some() { "back" } else { "new" };
        let bytes = back.unwrap_or_else(|| self.fresh_bytes());
        let check = r2 % 4 != 0;
        self.log(format!(
            "#{i} d{d} outside attachment {path} ({what}) {:?}{}{tag}",
            Hash::of(&bytes),
            if check { " + check" } else { " (lazy)" }
        ));
        self.replaced(d, Some(&old), false);
        self.removed_outside.insert(Hash::of(&old));
        self.devs[d].write_outside(&path, &bytes);
        if !check {
            self.version(d, &bytes, St::Lazy, id);
            return Ok(());
        }
        self.arm(d, op.crash);
        let res = self.devs[d].run(self.devs[d].vault.check_path(Device::path(&path)));
        // A file written outside stays on storage whatever the merge did: a later scan
        // merges it if this one did not.
        let st = if self.outcome(d, "outside attachment check", res)?.is_some() {
            St::Live
        } else {
            St::Lazy
        };
        self.version(d, &bytes, st, id);
        Ok(())
    }

    fn base_text(&self, d: usize, id: FileId) -> Option<String> {
        let dev = &self.devs[d];
        dev.run(async {
            let mut m = dev.vault.inner().model.lock().await;
            let base = m.note(id).await.ok()?.base.clone();
            // Its own env: one of the run's would take from the run's random numbers.
            crate::model::client::load(&ManualEnv::new(0), "base", [base.as_slice()])
                .ok()
                .map(|d| crate::model::client::text_of(&d))
        })
    }

    fn file_edit(
        &mut self,
        i: usize,
        d: usize,
        path: &str,
        id: Option<FileId>,
        op: Op,
    ) -> Result<(), Fail> {
        let [_, r1, r2] = op.r;
        let tag = if op.crash.is_some() {
            " [crash armed]"
        } else {
            ""
        };
        // Both work on the file as it is on storage: `write_file` onto a note is a new
        // version of its file, merged like an outside change (core-api.md, E23).
        let Some(bytes) = self.devs[d].bytes(path) else {
            return Ok(());
        };
        let Decoded::Text { text, envelope } = envelope::decode(&bytes) else {
            return Ok(());
        };
        let crlf = bytes.windows(2).any(|w| w == b"\r\n");
        let mut added = Vec::new();
        let (new_text, gone) = match r1 % 5 {
            0..=2 => {
                let (m, token) = self.new_mark(d, r1 >> 8);
                added.push(m);
                match clean_edit(&text, Some(&token), r2) {
                    Some(edit) => edit,
                    None => {
                        self.set(&added, St::Maybe, None);
                        return Ok(());
                    }
                }
            }
            3 => match clean_edit(&text, None, r2) {
                Some(edit) => edit,
                None => return Ok(()),
            },
            // The envelope alone.
            _ => (text.clone(), Vec::new()),
        };
        let (crlf, bom) = if id.is_some() {
            (crlf, envelope.bom)
        } else {
            (
                crlf ^ ((r1 >> 40).trailing_zeros() >= 2),
                envelope.bom ^ ((r1 >> 44).trailing_zeros() >= 3),
            )
        };
        let new_bytes = outside_bytes(&new_text, crlf, bom);
        if new_bytes == bytes {
            self.set(&added, St::Maybe, None);
            return Ok(());
        }
        let check = id.is_some() || r1 >> 48 & 3 != 0;
        let how = if id.is_some() {
            "write_file"
        } else if check {
            "outside edit + check"
        } else {
            "outside edit (lazy)"
        };
        let tokens_of = |ms: &[u32], marks: &BTreeMap<u32, Mark>| -> Vec<String> {
            ms.iter().map(|m| marks[m].token.clone()).collect()
        };
        self.log(format!(
            "#{i} d{d} {how} {path}: +{:?} -{:?} crlf {crlf} bom {bom}: {text:?} -> {new_text:?}{tag}",
            tokens_of(&added, &self.marks),
            tokens_of(&gone, &self.marks),
        ));
        let home = match id {
            Some(id) => Some(self.target(d, id)),
            None => self.devs[d].disk_id(path),
        };
        if let Some(home) = home {
            let dev = &self.devs[d];
            let (doc, base, union, dirty, recorded) = dev.run(async {
                let mut m = dev.vault.inner().model.lock().await;
                let recorded = m.files.get(&home).map(|r| r.hash);
                let Ok(note) = m.note(home).await else {
                    return (None, None, None, false, recorded);
                };
                let doc = crate::model::client::text_of(&note.doc);
                let state = crate::model::client::full_state(&note.doc);
                let base = note.base.clone();
                let dirty = note.tail_last.is_some();
                let union = crate::model::client::load(
                    &ManualEnv::new(0),
                    "u",
                    [base.as_slice(), state.as_slice()],
                )
                .ok()
                .map(|d| crate::model::client::text_of(&d));
                (
                    Some(doc),
                    m.base_text(home).await.ok(),
                    union,
                    dirty,
                    recorded,
                )
            });
            // `write_file` merges the file as it is first (a change made outside the app
            // and not merged yet), without writing the result, then its bytes against the
            // file's text (E23).
            let (doc, base) = match (id, doc, base) {
                (Some(_), Some(doc), Some(base)) => {
                    let first = if doc == text || recorded == Some(Hash::of(&bytes)) {
                        Some(doc)
                    } else if !dirty {
                        Some(text.clone())
                    } else {
                        crate::model::text::merge_text(&base, &doc, &text)
                            .ok()
                            .map(|h| crate::model::text::merged_string(&doc, &h))
                    };
                    if first.is_none() {
                        self.log("    skipped: its file's merge is a scratch merge".to_owned());
                        self.stats.bump("file edit skipped: ambiguous alignment");
                        self.set(&added, St::Maybe, None);
                        return Ok(());
                    }
                    (first, Some(text.clone()))
                }
                (_, doc, base) => (doc, base),
            };
            let hunks = match (&base, &doc) {
                (Some(b), Some(d)) => Some(crate::model::text::merge_text(b, d, &new_text)),
                _ => None,
            };
            self.log(format!(
                "    its document {doc:?}, base {base:?}, the two merged {union:?}, hunks {hunks:?}"
            ));
            // The core diffs the file against its base, and the merge by hunks aligns its
            // result with the document: an alignment through coincident characters would
            // give a new token an old one's characters (see `splits`).
            let ambiguous = base
                .as_ref()
                .is_some_and(|b| splits(b, &new_text, &crate::model::text::diff(b, &new_text)))
                || matches!((&doc, &hunks), (Some(d), Some(Ok(h))) if {
                    let merged = crate::model::text::merged_string(d, h);
                    splits(d, &merged, &hunk_ops(d, h))
                });
            if ambiguous {
                self.log("    skipped: the core's alignment of it is ambiguous".to_owned());
                self.stats.bump("file edit skipped: ambiguous alignment");
                self.set(&added, St::Maybe, None);
                return Ok(());
            }
        }
        if let Some(home) = home {
            self.set(&added, St::Uncertain, Some(home));
        }
        if id.is_none() {
            self.devs[d].write_outside(path, &new_bytes);
            if let Some(home) = home {
                self.written.insert((d, home), new_bytes.clone());
            }
            if !check {
                self.set(&added, St::Lazy, None);
                let maybe: Vec<u32> = gone
                    .iter()
                    .copied()
                    .filter(|m| self.marks[m].st != St::Gone)
                    .collect();
                self.set(&maybe, St::Maybe, None);
                return Ok(());
            }
        }
        self.arm(d, op.crash);
        let res = match id {
            Some(_) => self.devs[d]
                .run(self.devs[d].vault.write_file(
                    Device::path(path),
                    new_bytes.clone(),
                    true,
                    None,
                ))
                .map(|_| ()),
            None => self.devs[d].run(self.devs[d].vault.check_path(Device::path(path))),
        };
        if let Some(home) = home {
            let after = self.doc_text(d, home);
            let file = self.devs[d].file(path);
            self.log(format!("    after: document {after:?}, file {file:?}"));
        }
        match self.outcome(d, how, res)? {
            Some(()) => {
                let Some(home) = home.or_else(|| self.imported(d, &new_bytes)) else {
                    return Err(format!("import: d{d} did not import {path}"));
                };
                match self.verify(d, home, &added, &gone)? {
                    None => {
                        self.set(&added, St::Live, Some(home));
                        let kept = core::mem::take(&mut self.kept);
                        let gone: Vec<u32> =
                            gone.iter().copied().filter(|m| !kept.contains(m)).collect();
                        self.deleted(d, home, &gone);
                    }
                    Some(copy) => {
                        self.set(&added, St::Live, Some(copy));
                        self.set(&gone, St::Maybe, None);
                    }
                }
                if id.is_none() {
                    self.written.insert((d, home), new_bytes);
                } else {
                    self.written.remove(&(d, home));
                }
            }
            None => {
                self.pending.extend(added.iter().map(|m| (*m, true)));
                self.pending.extend(gone.iter().map(|m| (*m, false)));
            }
        }
        Ok(())
    }

    /// The change of a file is in its note's document on that device.
    /// Returns the conflict copy the change went to instead, when it did: Known limit 7
    /// (a second outside change before the core's own write, whose merge conflicts).
    /// The conflict copy a file edit went to, when its note's document did not take it and
    /// a copy holds it (Known limit 7).
    fn copy_of(
        &mut self,
        d: usize,
        docs: &BTreeMap<FileId, String>,
        home: FileId,
        added: &[u32],
        gone: &[u32],
    ) -> Option<FileId> {
        let holds = |t: &str| {
            added.iter().all(|m| t.contains(&self.marks[m].token))
                && gone.iter().all(|m| !t.contains(&self.marks[m].token))
        };
        if docs.get(&home).is_some_and(|t| holds(t)) {
            return None;
        }
        let (copy, path) = self
            .files(d, true)
            .into_iter()
            .find(|(id, path)| is_copy(path) && docs.get(id).is_some_and(|t| holds(t)))?;
        self.stats.bump("known limit 7: conflict copy");
        self.log(format!(
            "    the change went to the conflict copy {path} (Known limit 7)"
        ));
        Some(copy)
    }

    fn verify(
        &mut self,
        d: usize,
        home: FileId,
        added: &[u32],
        gone: &[u32],
    ) -> Result<Option<FileId>, Fail> {
        if self.devs[d].crash.crashed() {
            // Committed, since the call succeeded; checked at the end, and for a conflict
            // copy after the restart.
            self.recheck.push((home, added.to_vec(), gone.to_vec()));
            return Ok(None);
        }
        let docs = self.devs[d]
            .doc_texts()
            .map_err(|e| format!("error: d{d} reads its documents: {e:?}"))?;
        let Some(text) = docs.get(&home) else {
            return Err(format!("merge: d{d} has no document for {home}"));
        };
        if let Some(copy) = self.copy_of(d, &docs, home, added, gone) {
            return Ok(Some(copy));
        }
        for m in added {
            if !text.contains(&self.marks[m].token) {
                return Err(format!(
                    "merge: d{d} did not take {} into {home}: {text:?}",
                    self.marks[m].token
                ));
            }
        }
        let mut kept = Vec::new();
        for m in gone {
            if text.contains(&self.marks[m].token) {
                let fail = format!(
                    "merge: d{d} did not delete {} from {home}: {text:?}",
                    self.marks[m].token
                );
                if self.strict {
                    return Err(fail);
                }
                self.stats.bump("deletes: an outside delete not applied");
                self.log(format!(
                    "    {fail} (the merge by hunks; checked with ROBSIDIAN_PROP_STRICT)"
                ));
                kept.push(*m);
            }
        }
        self.kept = kept;
        Ok(None)
    }

    // -----------------------------------------------------------------------------------
    // The end

    fn states(&self) -> Result<Vec<States>, Fail> {
        let decode =
            |b: &[u8]| StateVector::decode_v1(b).map_err(|e| format!("error: state vector: {e}"));
        self.devs
            .iter()
            .map(|d| {
                let s = d
                    .run(d.vault.replica_state())
                    .map_err(|e| format!("error: replica_state: {e:?}"))?;
                let notes = s
                    .notes
                    .iter()
                    .map(|(id, sv)| Ok((*id, decode(sv)?)))
                    .filter(|r| {
                        r.as_ref()
                            .map_or(true, |(_, sv)| *sv != StateVector::default())
                    })
                    .collect::<Result<_, Fail>>()?;
                Ok((decode(&s.vault)?, notes))
            })
            .collect()
    }

    /// Delivers what is in flight, then exchanges everything until nothing changes.
    fn sync_all(&mut self) -> Result<(), Fail> {
        for (to, items) in core::mem::take(&mut self.inflight) {
            let what: Vec<String> = items
                .iter()
                .map(|i| match i {
                    SyncItem::Vault(u) => format!("vault {}", u.len()),
                    SyncItem::Note(id, u) => format!("{id} {}", u.len()),
                })
                .collect();
            self.log(format!("deliver to d{to}: {what:?}"));
            let res = self.devs[to].run(self.devs[to].vault.apply_remote(items));
            self.outcome(to, "deliver", res)?;
            self.poll();
            let view = self.devs[to].view();
            self.log(format!("    view {view:?}"));
        }
        self.wait(None);
        let n = self.devs.len();
        let mut last = None;
        for _ in 0..30 {
            for d in 0..n {
                let res = self.devs[d].run(self.devs[d].vault.rescan());
                self.outcome(d, "final rescan", res)?;
            }
            for from in 0..n {
                for to in 0..n {
                    if from == to {
                        continue;
                    }
                    let since = self.devs[to]
                        .run(self.devs[to].vault.replica_state())
                        .map_err(|e| format!("error: replica_state: {e:?}"))?;
                    let items = self.devs[from]
                        .run(self.devs[from].vault.export_since(since))
                        .map_err(|e| format!("error: export_since: {e:?}"))?;
                    let res = self.devs[to].run(self.devs[to].vault.apply_remote(items));
                    self.outcome(to, "final sync", res)?;
                    // A state a device holds only between two of these steps counts too: a
                    // delete it applied may have removed a file before another replaced it.
                    self.poll();
                }
            }
            self.wait(None);
            self.drain()?;
            let states = self.states()?;
            let same = states.iter().all(|s| *s == states[0]);
            if same && last.as_ref() == Some(&states) {
                self.settle(None)?;
                return self.drain();
            }
            last = Some(states);
        }
        let states = self.states()?;
        let mut why = String::new();
        for (d, s) in states.iter().enumerate() {
            let _ = write!(why, "\n d{d}: vault {:?}", s.0);
            for (id, sv) in &s.1 {
                if states[0].1.get(id) != Some(sv)
                    || last.as_ref().is_some_and(
                        |l: &Vec<(StateVector, BTreeMap<FileId, StateVector>)>| {
                            l[d].1.get(id) != Some(sv)
                        },
                    )
                {
                    let _ = write!(why, "\n   {id}: {sv:?}");
                }
            }
        }
        Err(format!(
            "convergence: the states still change after 30 rounds{why}"
        ))
    }

    fn check(&mut self) -> Result<(), Fail> {
        let n = self.devs.len();
        // I1: the vault document, the view, the folders.
        let snaps: Vec<_> = self.devs.iter().map(Device::snapshot).collect();
        for d in 1..n {
            if snaps[d].0 != snaps[0].0 {
                return Err(format!(
                    "convergence: the vault documents of d0 and d{d} differ"
                ));
            }
            if snaps[d].1.files != snaps[0].1.files || snaps[d].1.folders != snaps[0].1.folders {
                return Err(format!(
                    "convergence: the views of d0 and d{d} differ: {:?} vs {:?}",
                    snaps[0].1.files, snaps[d].1.files
                ));
            }
        }
        let view = snaps[0].1.clone();
        let snapshot = snaps[0].0.clone();
        // I5: no two visible siblings share a key.
        let mut keys = BTreeSet::new();
        for path in view.files.values().chain(view.folders.values()) {
            if !keys.insert(path.key()) {
                return Err(format!(
                    "I5: two visible entries share the key of {}",
                    path.as_str()
                ));
            }
        }
        // I6.
        for id in &self.ids {
            if !snapshot.files.contains_key(id) {
                return Err(format!("I6: {id} is not in the vault document"));
            }
        }
        // Every write has arrived everywhere: no device remembers a register, in memory or
        // in private state (P1-02p).
        for (d, dev) in self.devs.iter().enumerate() {
            let (memory, stored) = dev.remembered();
            if !memory.is_empty() || !stored.is_empty() {
                return Err(format!(
                    "remembered: d{d} still remembers {memory:?} (stored: {stored:?})"
                ));
            }
        }
        // Texts.
        let mut docs = Vec::new();
        for d in 0..n {
            let texts = self.devs[d]
                .doc_texts()
                .map_err(|e| format!("error: d{d} reads its documents: {e:?}"))?;
            docs.push(texts);
        }
        let mut visible: Vec<BTreeMap<FileId, String>> = Vec::new();
        for d in 0..n {
            let mut texts = BTreeMap::new();
            for (id, path) in &view.files {
                if !is_note(path.as_str()) {
                    continue;
                }
                let text = self.devs[d]
                    .run(self.devs[d].vault.read_text(*id))
                    .map_err(|e| format!("error: d{d} reads {}: {e:?}", path.as_str()))?;
                texts.insert(*id, text);
            }
            if d > 0 && texts != visible[0] {
                let diff: Vec<_> = texts
                    .iter()
                    .filter(|(id, t)| visible[0].get(id) != Some(t))
                    .map(|(id, t)| {
                        (
                            view.files[id].as_str().to_owned(),
                            t.clone(),
                            visible[0].get(id).cloned(),
                        )
                    })
                    .collect();
                return Err(format!(
                    "convergence: texts of d0 and d{d} differ: {diff:?}"
                ));
            }
            visible.push(texts);
        }
        for d in 0..n {
            // I7.
            for (id, text) in &docs[d] {
                if text.contains('\r') {
                    return Err(format!("I7: d{d}'s document {id} holds a carriage return"));
                }
            }
            // I2: at most once among the visible notes (conflict copies aside), and in
            // each document; no token that is not a marker's.
            let mut seen: BTreeMap<u32, String> = BTreeMap::new();
            for (id, text) in &visible[d] {
                let path = view.files[id].as_str();
                for (s, e, m) in tokens(text) {
                    let Some(mark) = self.marks.get(&m) else {
                        return Err(format!("mangled: {path} on d{d} holds {:?}", &text[s..e]));
                    };
                    if mark.token != text[s..e] {
                        return Err(format!("mangled: {path} on d{d} holds {:?}", &text[s..e]));
                    }
                    if is_copy(path) || self.copies.get(id).is_some_and(|held| held.contains(&m)) {
                        self.stats.bump("marker in a conflict copy");
                        continue;
                    }
                    if let Some(other) = seen.insert(m, path.to_owned()) {
                        return Err(format!(
                            "doubled: {} in {other} and {path} on d{d}",
                            mark.token
                        ));
                    }
                }
            }
            for (id, text) in &docs[d] {
                let mut once = BTreeSet::new();
                for (_, _, m) in tokens(text) {
                    if !once.insert(m) {
                        return Err(format!(
                            "doubled: marker {m} twice in document {id} on d{d}: {text:?}"
                        ));
                    }
                }
            }
            // I3, and deleted text that stays deleted.
            let mut copied = 0;
            for (m, mark) in &self.marks {
                let in_visible =
                    |id: FileId| visible[d].get(&id).is_some_and(|t| t.contains(&mark.token));
                match mark.st {
                    St::Live | St::Lazy => {
                        let Some(home) = mark.home else {
                            if mark.st == St::Lazy
                                && !docs[d].values().any(|t| t.contains(&mark.token))
                            {
                                return Err(format!(
                                    "lost: {} (written outside on d{}) on d{d}",
                                    mark.token, mark.dev
                                ));
                            }
                            continue;
                        };
                        let keeper = view.resolve(home);
                        if view.files.contains_key(&keeper) {
                            // Known limit 7: an outside change merged by a later scan, after
                            // a merge by hunks whose write had not happened yet, whose merge
                            // conflicts, goes to a conflict copy.
                            let in_copy = || {
                                visible[d].iter().any(|(id, t)| {
                                    is_copy(view.files[id].as_str()) && t.contains(&mark.token)
                                })
                            };
                            if !in_visible(keeper) && mark.st == St::Lazy && in_copy() {
                                copied += 1;
                            } else if !in_visible(keeper) {
                                return Err(format!(
                                    "lost: {} ({:?}, from d{}) missing from {} on d{d}: {:?}",
                                    mark.token,
                                    mark.st,
                                    mark.dev,
                                    view.files[&keeper].as_str(),
                                    visible[d].get(&keeper)
                                ));
                            }
                        } else if mark.st == St::Live
                            && !docs[d]
                                .get(&keeper)
                                .is_some_and(|t| t.contains(&mark.token))
                        {
                            return Err(format!(
                                "lost: {} (from d{}) missing from the tombstone {keeper} on d{d}",
                                mark.token, mark.dev
                            ));
                        }
                    }
                    St::Gone => {
                        // A conflict copy is known by its path or, renamed, by its id, as
                        // for I2: it holds the whole file (Known limit 7), text deleted in
                        // the app and not written yet included.
                        if let Some((id, _)) = visible[d].iter().find(|(id, t)| {
                            t.contains(&mark.token)
                                && !is_copy(view.files[*id].as_str())
                                && !self.copies.get(id).is_some_and(|held| held.contains(m))
                        }) {
                            let fail = format!(
                                "zombie: deleted {} is back in {} on d{d}",
                                mark.token,
                                view.files[id].as_str()
                            );
                            if self.strict {
                                return Err(fail);
                            }
                            self.stats.bump("deletes: deleted text back");
                        }
                    }
                    St::Uncertain | St::Maybe => {}
                }
            }
            for _ in 0..copied {
                self.stats.bump("known limit 7: conflict copy");
            }
            // Files: the visible entries, each note's file decoding to its text.
            let files = self.stored_files(d);
            for path in files.keys() {
                if !view.files.values().any(|p| p.as_str() == path) {
                    return Err(format!(
                        "files: d{d} holds {path}, which is not in the view"
                    ));
                }
            }
            for (id, path) in &view.files {
                let rec = &snapshot.files[id];
                match (rec.kind, files.get(path.as_str())) {
                    (FileKind::Note, None) if self.devs[d].held().contains_key(path.as_str()) => {
                        // The mass-delete guard holds it (`massDeleteHeld`): live, with no
                        // file here and nothing written here, until a scan lets it go.
                        // Writing a dirty one back would make the listing look less
                        // emptied, and the next scan trash the rest.
                        self.stats.bump("mass delete held");
                    }
                    (FileKind::Note, None) => {
                        return Err(format!("files: d{d} has no file for {}", path.as_str()));
                    }
                    (FileKind::Note, Some(bytes)) => match envelope::decode(bytes) {
                        Decoded::Text { text, .. } if text == visible[d][id] => {}
                        other => {
                            return Err(format!(
                                "files: d{d}'s {} is {other:?}, its note {:?}",
                                path.as_str(),
                                visible[d][id]
                            ));
                        }
                    },
                    (FileKind::Attachment, Some(bytes)) => {
                        // The register's bytes, or an older version this device keeps until
                        // P4-09 fetches the newer (the harness does not fetch). Bytes that
                        // are neither lost a change and should be a conflict copy.
                        let h = Hash::of(bytes);
                        if rec
                            .blob
                            .as_ref()
                            .is_none_or(|b| b.hash != h && !b.seen.contains(&h))
                        {
                            return Err(format!(
                                "files: d{d}'s attachment {} has other bytes",
                                path.as_str()
                            ));
                        }
                    }
                    (FileKind::Attachment, None) => {}
                }
            }
            let dirs = self.devs[d].dirs();
            for folder in view.folders.values() {
                if !dirs.contains(folder.as_str()) {
                    return Err(format!("files: d{d} has no folder {}", folder.as_str()));
                }
            }
            if self.devs[d].op_rows() != 0 {
                return Err(format!("files: d{d} has op-log rows left"));
            }
            // I4: bytes the outside writer left, for a note whose file the core has not
            // written with another text since, and whose text is theirs.
            for ((wd, id), bytes) in &self.written {
                if *wd != d {
                    continue;
                }
                let (Some(path), Some(text)) = (view.files.get(id), visible[d].get(id)) else {
                    continue;
                };
                let Decoded::Text { text: written, .. } = envelope::decode(bytes) else {
                    continue;
                };
                if written == *text && files.get(path.as_str()) != Some(bytes) {
                    return Err(format!(
                        "I4: d{d}'s {} was {:?} and is now {:?}",
                        path.as_str(),
                        String::from_utf8_lossy(bytes),
                        files
                            .get(path.as_str())
                            .map(|b| String::from_utf8_lossy(b).into_owned())
                    ));
                }
            }
        }
        self.check_versions(&view, &snapshot)?;
        for (id, path) in &view.files {
            if is_copy(path.as_str()) {
                self.stats.bump("conflict copy");
            }
            let _ = id;
        }
        self.stats
            .bump(format!("visible files {}", view.files.len().min(9)));
        Ok(())
    }
}

impl World {
    /// P1-02h: attachment bytes. Every version a device wrote is in one of its visible
    /// files at the end, unless that device replaced or removed it itself, a change of its
    /// entry (or of that entry's keeper) that saw it replaced it (it is in that `blob`'s
    /// `seen`), or a permanent delete of that entry named it; one a delete to the trash
    /// named may be in that device's `.trash/` instead. Then two checks that do not lean on
    /// those rules: a hash written once is the `blob` of at most one visible entry, and a
    /// conflict copy's file holds a version the device holding it wrote; every visible
    /// attachment's bytes were written by some device.
    fn check_versions(
        &mut self,
        view: &crate::model::view::View,
        snapshot: &crate::model::vaultdoc::Snapshot,
    ) -> Result<(), Fail> {
        let n = self.devs.len();
        let blob = |id: &FileId| snapshot.files.get(id).and_then(|r| r.blob.as_ref());
        let in_a_trash: BTreeSet<Hash> = (0..n)
            .flat_map(|d| self.devs[d].tree())
            .filter(|(p, _)| p.starts_with(".trash/"))
            .map(|(_, b)| Hash::of(&b))
            .collect();
        for d in 0..n {
            let tree = self.devs[d].tree();
            let visible: BTreeSet<Hash> =
                self.stored_files(d).values().map(|b| Hash::of(b)).collect();
            let trash: BTreeSet<Hash> = tree
                .iter()
                .filter(|(p, _)| p.starts_with(".trash/"))
                .map(|(_, b)| Hash::of(b))
                .collect();
            let versions: Vec<((usize, Hash), Version)> = self
                .versions
                .iter()
                .filter(|((vd, _), _)| *vd == d)
                .map(|(k, v)| (*k, *v))
                .collect();
            for ((_, h), v) in versions {
                match v.st {
                    St::Live | St::Lazy => {}
                    St::Gone => {
                        self.stats.bump("attachment version replaced on its device");
                        continue;
                    }
                    _ => continue,
                }
                if visible.contains(&h) {
                    self.stats.bump("attachment version kept");
                    continue;
                }
                let mut entries: Vec<FileId> =
                    v.entry.map_or_else(Vec::new, |e| vec![e, view.resolve(e)]);
                // A conflict copy of these bytes (E34) holds them under an entry of its own,
                // which may since have been changed, trashed or deleted.
                entries.extend(
                    snapshot
                        .files
                        .iter()
                        .filter(|(_, r)| {
                            is_copy(&r.name.value)
                                && r.blob
                                    .as_ref()
                                    .is_some_and(|b| b.hash == h || b.seen.last() == Some(&h))
                        })
                        .map(|(id, _)| *id),
                );
                // Replaced: its device's register named it in the `seen` of another hash
                // after the write. Not the register's `seen` now: a change back to `h` puts
                // `h` in its own `seen`, and that write must stay.
                let replaced = entries.iter().any(|e| {
                    self.replaced_seen
                        .get(&(d, *e, h))
                        .is_some_and(|at| *at > v.at)
                });
                if replaced {
                    self.stats.bump("attachment version replaced by a change");
                    continue;
                }
                // A delete excuses a version only when its device saw it come after the
                // write: a write made on an entry this device already held as deleted (one
                // the view brought back) must stay (the advisor's B3).
                let after = |deleted: bool| {
                    entries.iter().any(|e| {
                        self.gone_seen
                            .get(&(d, *e, h, deleted))
                            .is_some_and(|at| *at > v.at)
                    })
                };
                if after(true) {
                    self.stats.bump("attachment version deleted");
                    continue;
                }
                if trash.contains(&h) && after(false) {
                    self.stats.bump("attachment version in the trash");
                    continue;
                }
                // Known limit 19: a twin member's file is removed, not trashed, when its
                // keeper is trashed; the keeper's bytes, the same, are in another trash.
                let keeper = v
                    .entry
                    .map(|e| view.resolve(e))
                    .filter(|k| Some(*k) != v.entry);
                if in_a_trash.contains(&h)
                    && keeper.is_some_and(|k| self.trashed_gones.contains(&(k, h)))
                {
                    self.stats
                        .bump("known limit 19: a member's file under a trashed keeper");
                    continue;
                }
                return Err(format!(
                    "lost: attachment bytes {h:?} written on d{d} (to {:?}) are in no file there",
                    v.entry
                ));
            }
        }
        let mut holders: BTreeMap<Hash, Vec<&str>> = BTreeMap::new();
        for (id, path) in &view.files {
            let Some(b) = blob(id) else { continue };
            if snapshot.files[id].kind != FileKind::Attachment {
                continue;
            }
            if !self.writes.contains_key(&b.hash) {
                return Err(format!(
                    "copy: {} holds bytes no device wrote",
                    path.as_str()
                ));
            }
            if self.writes.get(&b.hash) == Some(&1) {
                holders.entry(b.hash).or_default().push(path.as_str());
            }
        }
        if let Some((h, paths)) = holders.iter().find(|(_, p)| p.len() > 1) {
            return Err(format!("doubled: attachment bytes {h:?} in {paths:?}"));
        }
        // Every attachment shown has its bytes in a visible file of some device, unless they
        // went for good: the entry was restored while a delete for good of it named them (a
        // restore brings back bytes P4-09 fetches), or the user removed or overwrote them
        // outside the app. This does not read the version excuses above. Known limit 21's
        // excuse is gone (P1-02l).
        let shown: BTreeSet<Hash> = (0..n)
            .flat_map(|d| self.stored_files(d).into_values())
            .map(|b| Hash::of(&b))
            .collect();
        for (id, path) in &view.files {
            let Some(b) = blob(id) else { continue };
            if snapshot.files[id].kind != FileKind::Attachment || shown.contains(&b.hash) {
                continue;
            }
            let restored = self
                .restored_deleted
                .iter()
                .any(|(e, h)| *h == b.hash && (*e == *id || view.resolve(*e) == *id));
            if restored {
                self.stats
                    .bump("shown after a restore over a delete for good of its bytes");
                continue;
            }
            if self.removed_outside.contains(&b.hash) {
                self.stats
                    .bump("shown after its bytes were removed outside");
                continue;
            }
            return Err(format!(
                "unheld: {} shows bytes {:?} in no visible file",
                path.as_str(),
                b.hash
            ));
        }
        for d in 0..n {
            let files = self.stored_files(d);
            for (id, path) in &view.files {
                if !is_copy(path.as_str()) || is_note(path.as_str()) {
                    continue;
                }
                let _ = id;
                if let Some(bytes) = files.get(path.as_str())
                    && !self.versions.contains_key(&(d, Hash::of(bytes)))
                {
                    return Err(format!(
                        "copy: d{d}'s {} holds bytes d{d} did not write",
                        path.as_str()
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Runs a case: its ops, then the full sync and the checks; strict as
/// `ROBSIDIAN_PROP_STRICT` says.
fn run_case(case: &Case, trace: bool) -> (Result<(), Fail>, Stats, Vec<String>) {
    run_strict(
        case,
        trace,
        env_number("ROBSIDIAN_PROP_STRICT").is_some_and(|v| v != 0),
    )
}

/// [`run_case`], strict or not whatever the environment says.
fn run_strict(case: &Case, trace: bool, strict: bool) -> (Result<(), Fail>, Stats, Vec<String>) {
    crate::vault::testkit::probes();
    let mut world = None;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let w = world.insert(World::new(case, strict));
        for (i, op) in case.ops.iter().enumerate() {
            w.step(i, *op)?;
        }
        w.log("-- final sync".into());
        w.sync_all()?;
        w.check()
    }));
    let result = match result {
        Ok(r) => r,
        Err(payload) => {
            let msg = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                .unwrap_or_default();
            Err(format!("panic: {msg}"))
        }
    };
    let (mut stats, lines) = world.map_or_else(
        || (Stats::default(), Vec::new()),
        |w| (w.stats, if trace { w.trace } else { Vec::new() }),
    );
    let probes = crate::vault::testkit::probes();
    // The advisor's B1 on P1-02p: an entry left out with nothing remembered never showed
    // here, so no file or folder of the device is at its path.
    let result = match probes.get(LEFT_OUT_WITH_A_FILE) {
        Some(n) if result.is_ok() => Err(format!(
            "left out: {n} reads left out an entry with nothing remembered whose file or \
             folder this device holds"
        )),
        _ => result,
    };
    for (what, n) in probes {
        *stats.0.entry(format!("core: {what}")).or_default() += n;
    }
    (result, stats, lines)
}

/// Paths that a run of at least [`REACHED_RUNS`] must take: the races the attachment
/// oracle is about happened, not only passed (P1-02h, P1-02l), and a `state` (P1-02k) and a
/// `name` or `parent` (P1-02p) register read while a write that replaced it had not
/// arrived.
const REACHED: [&str; 10] = [
    "core: settled delete taken away while another hides the entry",
    "core: delete of an entry brought back",
    "core: attachment resurrected",
    "core: attachment shown, not written back",
    "core: copy of a trashed or deleted entry",
    "core: copy of a member",
    "attachment version deleted",
    "attachment version in the trash",
    ABSENT_STATE,
    REMEMBERED,
];

/// A `name` or `parent` register a write replaced, read before that write arrived as the
/// register the device read last (P1-02p).
const REMEMBERED: &str = "core: absent name or parent read as remembered";

/// A `state` register a write replaced, read before that write arrived: Yjs applied the
/// write's delete set on its own (P1-02k).
const ABSENT_STATE: &str = "core: absent state read as live";

/// The number of random runs from which [`REACHED`] is asserted.
const REACHED_RUNS: u64 = 10_000;

/// Counts bytes the outside writer left that I4 no longer holds a file to, because the core
/// wrote another text there since ([`World::rewritten`]).
const REWRITTEN: &str = "outside bytes forgotten: file written with another text";

/// The class of a failure, which the shrinker keeps.
fn class(fail: &str) -> &str {
    fail.split(':').next().unwrap_or(fail)
}

/// Delta debugging: drops runs of ops while the case still fails the same way.
fn shrink(case: &Case, fail: &str) -> Case {
    let want = class(fail).to_owned();
    let fails = |c: &Case| run_case(c, false).0.is_err_and(|f| class(&f) == want);
    let mut best = case.clone();
    let mut budget = 600;
    let mut chunk = best.ops.len().div_ceil(2);
    while chunk >= 1 && budget > 0 {
        let mut i = 0;
        let mut cut = false;
        while i < best.ops.len() && budget > 0 {
            let mut c = best.clone();
            c.ops.drain(i..(i + chunk).min(c.ops.len()));
            budget -= 1;
            if fails(&c) {
                best = c;
                cut = true;
            } else {
                i += chunk;
            }
        }
        if !cut {
            chunk /= 2;
        }
    }
    // Then without each crash.
    for i in 0..best.ops.len() {
        if best.ops[i].crash.is_some() {
            let mut c = best.clone();
            c.ops[i].crash = None;
            if fails(&c) {
                best = c;
            }
        }
    }
    best
}

/// Reports a failing case: shrinks it, and prints its trace and its ops.
fn report(case: &Case, fail: &str) -> String {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let small = shrink(case, fail);
    std::panic::set_hook(hook);
    let (result, _, trace) = run_case(&small, true);
    let mut out = String::new();
    let _ = writeln!(out, "seed {:#x} failed: {fail}", case.seed);
    let _ = writeln!(
        out,
        "shrunk to {} of {} ops, which fail with: {}",
        small.ops.len(),
        case.ops.len(),
        result.err().unwrap_or_default()
    );
    for line in trace {
        let _ = writeln!(out, "  {line}");
    }
    let _ = writeln!(out, "replay with check_case(&{});", small.rust());
    out
}

/// Runs one case and panics with its report when it fails.
pub(super) fn check_case(case: &Case) {
    let (result, _, trace) = run_case(case, true);
    if let Err(fail) = result {
        panic!("{fail}\n{}", trace.join("\n"));
    }
}

/// [`check_case`] in strict mode: deleted text that comes back fails the case.
fn check_case_strict(case: &Case) {
    let (result, _, trace) = run_strict(case, true, true);
    if let Err(fail) = result {
        panic!("{fail}\n{}", trace.join("\n"));
    }
}

fn env_number(name: &str) -> Option<u64> {
    let s = std::env::var(name).ok()?;
    let s = s.trim();
    match s.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => s.parse().ok(),
    }
}

/// The seed of run `i`.
fn seed_of(i: u64) -> u64 {
    Rng(i).next()
}

#[test]
fn random_runs_converge() {
    if let Some(seed) = env_number("ROBSIDIAN_PROP_SEED") {
        let case = Case::generate(seed);
        let (result, _, trace) = run_case(&case, true);
        for line in &trace {
            eprintln!("  {line}");
        }
        if let Err(fail) = result {
            panic!("{}", report(&case, &fail));
        }
        return;
    }
    let runs = env_number("ROBSIDIAN_PROP_RUNS").unwrap_or(48);
    let start = env_number("ROBSIDIAN_PROP_START").unwrap_or(0);
    let threads = std::thread::available_parallelism().map_or(1, usize::from) as u64;
    let begun = std::time::Instant::now();
    let next = std::sync::atomic::AtomicU64::new(start);
    let failures = std::sync::Mutex::new(Vec::new());
    let stats = std::sync::Mutex::new(Stats::default());
    std::thread::scope(|scope| {
        for _ in 0..threads.min(runs.max(1)) {
            scope.spawn(|| {
                let mut mine = Stats::default();
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if i >= start + runs {
                        break;
                    }
                    let case = Case::generate(seed_of(i));
                    let (result, s, _) = run_case(&case, false);
                    mine.add(&s);
                    if let Err(fail) = result {
                        failures
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .push((i, case, fail));
                    }
                }
                stats
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .add(&mine);
            });
        }
    });
    let stats = stats
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut failures = failures
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    failures.sort_by_key(|(i, _, _)| *i);
    eprintln!(
        "{runs} random runs from {start} in {:.1} s, {} failed",
        begun.elapsed().as_secs_f64(),
        failures.len()
    );
    for (k, v) in &stats.0 {
        eprintln!("  {k}: {v}");
    }
    for (i, case, fail) in &failures {
        eprintln!("run {i} (seed {:#x}): {fail}", case.seed);
    }
    if let Some((_, case, fail)) = failures.first() {
        panic!("{}", report(case, fail));
    }
    if runs >= REACHED_RUNS {
        let missing: Vec<&str> = REACHED
            .iter()
            .copied()
            .filter(|k| stats.0.get(*k).copied().unwrap_or(0) == 0)
            .collect();
        assert!(missing.is_empty(), "{runs} runs never reached {missing:?}");
    }
}

#[test]
fn tokens_and_clean_edits() {
    assert_eq!(tokens("A1b\nC22d"), vec![(0, 3, 1), (4, 8, 22)]);
    assert_eq!(boundaries("A1b\n"), vec![0, 3, 4]);
    // Before `A1b` a token starting with `A` would align two ways: the next spot is taken.
    let (text, _) = clean_edit("A1b", Some("A2c"), 0).unwrap();
    assert_eq!(text, "A1bA2c");
    // Removing `A1b` from `A1bA2c` is ambiguous at its start; `A2c` is not.
    let (text, gone) = clean_edit("A1bA2c", None, 0).unwrap();
    assert_eq!((text.as_str(), gone), ("A1b", vec![2]));
}

// ---------------------------------------------------------------------------------------
// Regressions found by the random runs

/// A note created empty has a document with no update (its genesis is null), so the
/// replica seam had nothing to send for it: the other device showed the entry but never
/// stored a document, and `read_text` and `delete` failed there for good.
#[test]
fn empty_note_reaches_the_other_device() {
    let env = env(0x02C1);
    let (a, b) = pair(&env, Backend::Memory);
    let id = a.create("e.md", "");
    a.settle();
    crate::vault::testkit::exchange(&a, &b);
    assert_eq!(b.text(id), "");
    assert_eq!(b.file("e.md").as_deref(), Some(""));
    b.run(b.vault.delete(id, DeleteMode::Trash)).unwrap();
}

/// A file moved by the core while it held a change made outside the app took the moved
/// file's stat into its record with the old hash. The scan then saw nothing to merge, and
/// the flush of an in-app edit found the bytes changed, merged nothing, and retried for
/// ever.
#[test]
fn outside_change_survives_a_move() {
    let env = env(0x02C2);
    let (a, _b) = pair(&env, Backend::Memory);
    // Dirty: the flush must merge the change.
    let id = a.create("b.md", "");
    a.settle();
    a.insert(id, 0, "H1u");
    a.write_outside("b.md", b"N2f");
    a.run(
        a.vault
            .rename(id, Device::path("c.md"), RenameOptions::default()),
    )
    .unwrap();
    a.settle();
    let text = a.text(id);
    assert!(text.contains("H1u") && text.contains("N2f"), "{text:?}");
    assert_eq!(a.file("c.md"), Some(text));
    // Clean: the scan must merge it.
    let id = a.create("d.md", "A1b\n");
    a.settle();
    a.write_outside("d.md", b"A1b\nC3d\n");
    a.run(
        a.vault
            .rename(id, Device::path("e.md"), RenameOptions::default()),
    )
    .unwrap();
    a.run(a.vault.rescan()).unwrap();
    a.settle();
    assert_eq!(a.text(id), "A1b\nC3d\n");
}

/// I2: a twin merge put the loser's text into the keeper's document at once, but wrote
/// the loser's `merged` state only with the repairs, after the 0 to 2 s jitter, and only
/// if the clash was still there. A rename of the keeper in between (here on the same
/// device; on another device it can be concurrent) ended the clash: the loser stayed live,
/// and its text was in both notes. The same happened when a third note at the path, not a
/// twin, arrived before the mark (the twins are then renamed apart). The text merge and the
/// mark are now one commit, and text follows only a written mark.
#[test]
fn twin_merge_then_rename_doubles() {
    let env = env(0x02C3);
    let (a, b) = pair(&env, Backend::Memory);
    let mine = a.create("b.md", "#\n");
    let twin = b.create("b.md", "#\n");
    a.settle();
    a.insert(mine, 0, "R2b\n");
    b.insert(twin, 0, "S1a\n");
    b.settle();
    // A takes B's twin and merges its text into the keeper; the repair is not written yet.
    crate::vault::testkit::try_send(&b, &a, false).unwrap();
    let keeper = a.id("b.md");
    a.run(
        a.vault
            .rename(keeper, Device::path("c.md"), RenameOptions::default()),
    )
    .unwrap();
    crate::vault::testkit::exchange(&a, &b);
    crate::vault::testkit::exchange(&a, &b);
    let texts: Vec<String> = a.view().keys().map(|id| a.text(*id)).collect();
    for marker in ["R2b", "S1a"] {
        let total: usize = texts.iter().map(|t| t.matches(marker).count()).sum();
        assert_eq!(total, 1, "{marker} in {texts:?}");
    }
}

/// I3, seed runs 11453 (0x1a647153711bd963) and 12888 (0x7bef3edf1a2060d4): a new note
/// (created here, or arriving through sync) whose path a file the core does not track
/// holds. The flush began a `Write` row and met that file; a crash before the row ended
/// left it, and recovery took the file, which matched neither of the row's hashes, for
/// the note's own write changed outside: merged as an outside change, its text replaced
/// the note's. The flush now looks for a file at a new file's path before it begins a row.
#[test]
fn crash_sweep_create_over_an_untracked_file() {
    for n in 0..200 {
        let env = env(0x02CF);
        let mut d = Device::new(&env, Backend::Memory);
        d.write_outside("a.md", b"F1k\r\nK2n\r\n");
        d.crash_after(n);
        let created = d
            .run(
                d.vault
                    .create_note(Device::path("a.md"), "T3r\nR4h\n".to_owned()),
            )
            .is_ok();
        d.settle();
        let crashed = d.crash.crashed();
        d.revive();
        d.restart();
        d.settle();
        let texts: Vec<String> = d.view().keys().map(|id| d.text(*id)).collect();
        let count = |marker: &str| texts.iter().filter(|t| t.contains(marker)).count();
        assert_eq!(count("F1k"), 1, "after a crash at {n}: {texts:?}");
        if created {
            assert_eq!(count("T3r"), 1, "after a crash at {n}: {texts:?}");
        } else {
            assert!(count("T3r") <= 1, "after a crash at {n}: {texts:?}");
        }
        assert_eq!(d.op_rows(), 0, "op-log rows left after a crash at {n}");
        if !crashed {
            return;
        }
    }
    panic!("the sweep never finished");
}

/// I2, seed run 17417 (0xd8d7159e7d965137): a note's file changed outside the app, not
/// merged yet, and the note moved. A crash after the file's rename and before the move's
/// record left the `Rename` row; recovery found the file at the new path, but with bytes
/// that matched neither the record's hash nor anything else it knew, so it ended the row
/// and left the record at the old path. The scan then imported the moved file as a new
/// note, holding the note's text a second time (or, as here, the note went to the trash
/// as gone and the import took its place). The file moved is the note's: it is recorded
/// at the new path with its old stat, so the outside change is merged.
#[test]
fn crash_sweep_move_of_a_file_changed_outside() {
    for n in 0..200 {
        let env = env(0x02D0);
        let mut d = Device::new(&env, Backend::Memory);
        let id = d.create("a.md", "A1a\n");
        d.settle();
        d.write_outside("a.md", b"A1aI8r\n");
        d.crash_after(n);
        let moved = d
            .run(
                d.vault
                    .rename(id, Device::path("b.md"), RenameOptions::default()),
            )
            .is_ok();
        d.settle();
        let crashed = d.crash.crashed();
        d.revive();
        d.restart();
        d.settle();
        let texts: Vec<String> = d.view().keys().map(|id| d.text(*id)).collect();
        let count = |marker: &str| texts.iter().filter(|t| t.contains(marker)).count();
        assert_eq!(count("A1a"), 1, "after a crash at {n}: {texts:?}");
        assert_eq!(count("I8r"), 1, "after a crash at {n}: {texts:?}");
        if moved {
            let view = d.view();
            assert_eq!(
                view.get(&id).map(String::as_str),
                Some("b.md"),
                "after a crash at {n}: {view:?}"
            );
        }
        assert_eq!(d.op_rows(), 0, "op-log rows left after a crash at {n}");
        if !crashed {
            return;
        }
    }
    panic!("the sweep never finished");
}

/// I2, seed runs 11677 (0x887f655178f0a8d5) and 16775 (0xbd1006d3ac0d9004): three notes
/// created at one path on three devices. B merges C's into its own, writes the mark and
/// renames its note; A, which has not seen B's mark, merges C's note into its own and
/// writes another mark. Each device chose the keeper among the twins it knew, so C's text
/// went into two notes, and B's rename kept them apart: C's marker was in both (Known
/// limit 8 until P1-02e). C now keeps both marks, the three are one twin group, and the
/// marker shows once (E5a).
#[test]
fn three_twins_decided_apart_double() {
    let mut doubled = 0;
    for seed in 0..8 {
        let env = env(0x02D1_0000 + seed);
        let a = Device::new(&env, Backend::Memory);
        let b = Device::new(&env, Backend::Memory);
        let c = Device::new(&env, Backend::Memory);
        for d in [&a, &b, &c] {
            d.run(d.vault.attach_as_creator()).unwrap();
        }
        a.create("a.md", "#\n");
        b.create("a.md", "#\n");
        let mine = c.create("a.md", "#\n");
        crate::vault::testkit::try_send(&c, &b, false).unwrap();
        c.insert(mine, 0, "J1t");
        b.settle();
        let keeper = b.id("a.md");
        b.run(
            b.vault
                .rename(keeper, Device::path("c.md"), RenameOptions::default()),
        )
        .unwrap();
        for _ in 0..2 {
            for (p, q) in [(&c, &a), (&b, &a), (&b, &c)] {
                crate::vault::testkit::exchange(p, q);
            }
        }
        let texts: Vec<String> = a.view().keys().map(|id| a.text(*id)).collect();
        let total: usize = texts.iter().map(|t| t.matches("J1t").count()).sum();
        if total > 1 {
            doubled += 1;
        }
    }
    assert_eq!(doubled, 0, "J1t doubled in {doubled} of 8 seeds");
}

/// I2, seed runs 10651 (0xc830cef34133a1a) and 11384 (0x6448157efcbd755f): B merges A's
/// twin into its own note (the mark and the text in one commit) while A, which has not
/// seen it, trashes its note and restores it (or deletes it and a concurrent edit brings
/// it back). The `state` register kept one value: when A's `live` won over the `merged`
/// mark, A's note was visible again while its text was in B's note too, and a rename
/// kept the two apart (Known limit 9 until P1-02e). The mark is now a key of its own,
/// which no `state` write touches (E5b).
#[test]
fn twin_mark_overwritten_by_a_restore_doubles() {
    let mut doubled = 0;
    for seed in 0..8 {
        let env = env(0x02D2_0000 + seed);
        let (a, b) = pair(&env, Backend::Memory);
        let x = a.create("b.md", "#\n");
        a.insert(x, 1, "Q1s");
        b.create("b.md", "#\n");
        a.settle();
        b.settle();
        crate::vault::testkit::try_send(&a, &b, false).unwrap();
        b.settle();
        a.run(a.vault.delete(x, DeleteMode::Trash)).unwrap();
        a.run(a.vault.restore(x)).unwrap();
        let keeper = b.id("b.md");
        b.run(
            b.vault
                .rename(keeper, Device::path("c.md"), RenameOptions::default()),
        )
        .unwrap();
        crate::vault::testkit::exchange(&a, &b);
        crate::vault::testkit::exchange(&a, &b);
        let texts: Vec<String> = a.view().keys().map(|id| a.text(*id)).collect();
        let total: usize = texts.iter().map(|t| t.matches("Q1s").count()).sum();
        if total > 1 {
            doubled += 1;
        }
    }
    assert_eq!(doubled, 0, "Q1s doubled in {doubled} of 8 seeds");
}

/// I3 (deleted text back), seed run 1257 (0x4a4d1685ad114474) in strict mode: a twin
/// loser's edits reach its keeper as the loser's diff against the keeper's state vector,
/// made only when that state vector did not cover the loser's. A delete adds nothing to a
/// state vector, so the loser's deletes were not carried: of the genesis text both twins
/// share, before they met, and of its own text after the merge, from a device that had
/// not seen the mark yet. Run both ways round, so that the deleting device's note is the
/// loser once.
#[test]
fn twin_loser_deletes_reach_its_keeper() {
    for deleter_is_a in [true, false] {
        let env = env(0x02CD);
        let (a, b) = pair(&env, Backend::Memory);
        let x = a.create("x.md", "G1g\nH2h\nJ3j\n");
        let y = b.create("x.md", "G1g\nH2h\nJ3j\n");
        a.settle();
        b.settle();
        let (d, o, id) = if deleter_is_a {
            (&a, &b, x)
        } else {
            (&b, &a, y)
        };
        d.edit(id, |t, txn| t.remove_range(txn, 0, 4));
        d.settle();
        crate::vault::testkit::try_send(d, o, false).unwrap();
        o.settle();
        d.edit(id, |t, txn| t.remove_range(txn, 0, 4));
        d.settle();
        crate::vault::testkit::try_send(d, o, false).unwrap();
        o.settle();
        let texts: Vec<String> = o.view().keys().map(|k| o.text(*k)).collect();
        assert_eq!(texts, ["J3j\n"], "deleter a: {deleter_is_a}");
        crate::vault::testkit::exchange(&a, &b);
        crate::vault::testkit::assert_converged(&a, &b);
    }
}

/// I3 (deleted text back), seed run 7290 (0x4aacb1fbf3be3923) in strict mode: C merges A's
/// note into B's twin while A's note still holds `U2h`; A, which has not seen the twin,
/// deletes `U2h` and then the note. Before P1-02e the `state` register kept one of the
/// concurrent `merged` and `deleted`; when the delete won, the loser's edits were no
/// longer carried, and `U2h` stayed in the keeper. A member's edits are now carried
/// whatever its `state`. Run with several seeds, so that A's note is the deleted member
/// at least once.
#[test]
fn twin_mark_overwritten_by_a_delete_still_carries_deletes() {
    let mut overwritten = 0;
    for seed in 0..8 {
        let env = env(0x02CE_0000 + seed);
        let a = Device::new(&env, Backend::Memory);
        let b = Device::new(&env, Backend::Memory);
        let c = Device::new(&env, Backend::Memory);
        for d in [&a, &b, &c] {
            d.run(d.vault.attach_as_creator()).unwrap();
        }
        let x = a.create("x.md", "G1g\n");
        a.insert(x, 4, "U2h\n");
        b.create("x.md", "G1g\n");
        a.settle();
        b.settle();
        crate::vault::testkit::try_send(&a, &c, false).unwrap();
        crate::vault::testkit::try_send(&b, &c, false).unwrap();
        c.settle();
        a.edit(x, |t, txn| t.remove_range(txn, 4, 4));
        a.run(a.vault.delete(x, DeleteMode::Permanent)).unwrap();
        a.settle();
        for _ in 0..2 {
            for (p, q) in [(&a, &c), (&b, &c), (&a, &b)] {
                crate::vault::testkit::exchange(p, q);
            }
        }
        crate::vault::testkit::assert_converged(&a, &b);
        crate::vault::testkit::assert_converged(&a, &c);
        let (snapshot, view) = c.snapshot();
        if matches!(snapshot.files[&x].state(), FileState::Deleted(_))
            && view.files.keys().any(|id| *id != x)
        {
            overwritten += 1;
        }
        for d in [&a, &b, &c] {
            let texts: Vec<String> = d.view().keys().map(|id| d.text(*id)).collect();
            assert!(
                texts.iter().all(|t| !t.contains("U2h")),
                "seed {seed}: {texts:?}"
            );
        }
    }
    assert!(overwritten > 0, "no seed had the delete overwrite the mark");
}

/// I2, seed run 1692 (0x1f1ae2faa4dca82b) and five like it: twins merged on a device that
/// had not yet seen a third note at their path, with another first text and a smaller
/// `rev`. That note is the keeper of the three, the twins are not merged into it but
/// renamed apart, and before the fix the loser's text, already in the other twin's
/// document, was then in both.
#[test]
fn twins_then_a_third_note_at_their_path() {
    let env = env(0x02C9);
    let a = Device::new(&env, Backend::Memory);
    let b = Device::new(&env, Backend::Memory);
    let c = Device::new(&env, Backend::Memory);
    for d in [&a, &b, &c] {
        d.run(d.vault.attach_as_creator()).unwrap();
    }
    // The twins get `rev` 2, the third note `rev` 1.
    a.run(a.vault.create_folder(Device::path("x"))).unwrap();
    b.run(b.vault.create_folder(Device::path("y"))).unwrap();
    let ta = a.create("c.md", "#\n");
    let tb = b.create("c.md", "#\n");
    let third = c.create("c.md", "C3c\n");
    a.insert(ta, 0, "A1a\n");
    b.insert(tb, 0, "B2b\n");
    for d in [&a, &b, &c] {
        d.settle();
    }
    // A merges the twins, then hears of the third note before anything else.
    crate::vault::testkit::try_send(&b, &a, false).unwrap();
    crate::vault::testkit::try_send(&c, &a, false).unwrap();
    for _ in 0..2 {
        for (x, y) in [(&a, &b), (&b, &c), (&a, &c)] {
            crate::vault::testkit::exchange(x, y);
        }
    }
    crate::vault::testkit::assert_converged(&a, &b);
    crate::vault::testkit::assert_converged(&a, &c);
    assert_eq!(a.view()[&third], "c.md");
    let texts: Vec<String> = a.view().keys().map(|id| a.text(*id)).collect();
    for marker in ["A1a", "B2b", "C3c"] {
        let total: usize = texts.iter().map(|t| t.matches(marker).count()).sum();
        assert_eq!(total, 1, "{marker} in {texts:?}");
    }
}

/// I2: `write_file` onto a note took its bytes as the file's new content, without first
/// merging a change made outside the app that the core had not seen yet. A caller that
/// built the bytes from the file (`read_bytes` of a clean note returns the file as it is)
/// carries the outside change in them; the core's own write then met the changed file and
/// merged that change a second time. The file as it is now is merged first.
#[test]
fn write_file_over_an_unseen_outside_change_doubles() {
    let env = env(0x02C4);
    let (a, _b) = pair(&env, Backend::Memory);
    let id = a.create("b.md", "P1o\nO2k\n");
    a.settle();
    a.write_outside("b.md", b"P1o\nO2kN3r\n");
    let mut bytes = a.run(a.vault.read_bytes(id)).unwrap();
    assert_eq!(bytes, b"P1o\nO2kN3r\n");
    bytes.pop();
    a.run(a.vault.write_file(Device::path("b.md"), bytes, true, None))
        .unwrap();
    a.settle();
    assert_eq!(a.text(id), "P1o\nO2kN3r");
}

/// The same with an in-app edit not written yet, and bytes that replace the outside
/// change's text. The outside change merges by hunks and its write is pending, so the base
/// is behind the file: merged against that base, the replaced text came back (the scratch
/// merge brings the outside change again); flushed first, the in-app edit would look like
/// text the caller removed. The write merges against the file's text.
#[test]
fn write_file_over_an_unseen_outside_change_keeps_in_app_edits() {
    let env = env(0x02CC);
    let (a, _b) = pair(&env, Backend::Memory);
    let id = a.create("b.md", "P1o\nO2k\nQ5w\n");
    a.settle();
    a.edit(id, |t, txn| t.insert(txn, 0, "A4a\n"));
    a.write_outside("b.md", b"P1o\nO2kN3r\nQ5w\n");
    let bytes = a.bytes("b.md").unwrap();
    assert_eq!(bytes, b"P1o\nO2kN3r\nQ5w\n");
    let bytes = String::from_utf8(bytes).unwrap().replace("N3r", "M7q");
    a.run(
        a.vault
            .write_file(Device::path("b.md"), bytes.into_bytes(), true, None),
    )
    .unwrap();
    a.settle();
    assert_eq!(a.text(id), "A4a\nP1o\nO2kM7q\nQ5w\n");
    assert_eq!(a.file("b.md").as_deref(), Some("A4a\nP1o\nO2kM7q\nQ5w\n"));
}

/// The merge by hunks decides each hunk of `diff(onto, other)` from the hunk's ranges
/// alone. When one side has a change right at a hunk's edge, the two sides of the hunk can
/// stand for different places of the base, and a delete is lost: (a) the file removed
/// `S2r` while the document replaced what follows it, the file's side looked unchanged and
/// the document's was kept, so the outside delete was dropped; (b) the document removed
/// `D7fV4c` and inserted `#` before the end, the end point looked unchanged, and the file's
/// side, which still held the deleted text plus an addition, was taken, so the deleted text
/// came back. No text is lost or doubled, but a delete is undone. Making such hunks
/// conflict breaks E26a (b) and (c), whose fetched change must merge by hunks to be kept
/// once, so the fix belongs to the merge itself (an alignment through the base). (c), from
/// seed run 7079 (0xc8842c6756b5deda), doubles text: the file only appended `J6t`, its
/// hunk was the line `E1l\n` made `E1l\nJ6t`, the document's diff had that line removed
/// (its `E1l` sits inside a changed line), and the hunk went in whole at the end, so `E1l`
/// is there twice (I2).
#[test]
fn merge_by_hunks_keeps_deletes_next_to_a_hunk() {
    use crate::model::text::{merge_text, merged_string};
    for (base, onto, other, want) in [
        ("S2rA1fB3j", "C4sS2r", "A1fB3j", "C4s"),
        ("#D7fV4c\n\n", "J10b\n#", "#D7fV4c\n\nY11h", "J10b\n#Y11h"),
        (
            "T2u\nE1l\n",
            "T2uX5k\n\nK4dE1lN3z\n\n",
            "T2u\nE1l\nJ6t",
            "T2uX5k\n\nK4dE1lN3z\n\nJ6t",
        ),
    ] {
        // A conflict is fine: the scratch merge then applies both sides.
        if let Ok(hunks) = merge_text(base, onto, other) {
            assert_eq!(
                merged_string(onto, &hunks),
                want,
                "{base:?} {onto:?} {other:?}"
            );
        }
    }
}

/// A folder renamed away and a new folder at its old path, arriving together (seed run
/// 3727): the new folder waited for the old one to move, was not created in that pass, and
/// the new note under it failed to write with "not found" and left its op-log row.
#[test]
fn new_folder_at_a_moved_folders_path() {
    let env = env(0x02C5);
    let (a, b) = pair(&env, Backend::Memory);
    a.write_outside("o/c.md", b"c\n");
    a.run(a.vault.check_path(Device::path("o/c.md"))).unwrap();
    a.run(a.vault.create_folder(Device::path("y"))).unwrap();
    crate::vault::testkit::exchange(&a, &b);
    a.run(a.vault.rename_folder(
        Device::path("o"),
        Device::path("y/y"),
        RenameOptions::default(),
    ))
    .unwrap();
    a.write_outside("o/a.md", b"a\n");
    a.run(a.vault.check_path(Device::path("o/a.md"))).unwrap();
    a.settle();
    crate::vault::testkit::try_send(&a, &b, false).unwrap();
    b.settle();
    assert!(b.dirs().contains("o"), "{:?}", b.dirs());
    assert_eq!(
        b.tree().keys().map(String::as_str).collect::<Vec<_>>(),
        ["o/a.md", "y/y/c.md"]
    );
    assert_eq!(b.op_rows(), 0);
}

/// Two concurrent folder moves, each into the other (seed run 9429, 0xae3f64d836a7633d).
/// The view breaks the cycle (E10), but on B, whose storage has `z` at `y/y`, following
/// the view moves a folder under itself on the way: storage rejected the rename
/// (`PathRejected`), nothing tried another way, and the folder stayed at `y/y` while the
/// view said `y/z`. Also seed run 6608 (0x2bed59cdc2c0f5ff).
#[test]
fn folders_moved_into_each_other() {
    let env = env(0x02C6);
    let (a, b) = pair(&env, Backend::Memory);
    a.run(a.vault.create_folder(Device::path("z"))).unwrap();
    a.run(a.vault.create_folder(Device::path("y"))).unwrap();
    a.settle();
    crate::vault::testkit::exchange(&a, &b);
    b.run(b.vault.rename_folder(
        Device::path("z"),
        Device::path("y/y"),
        RenameOptions::default(),
    ))
    .unwrap();
    a.run(a.vault.rename_folder(
        Device::path("y"),
        Device::path("z/z"),
        RenameOptions::default(),
    ))
    .unwrap();
    crate::vault::testkit::exchange(&a, &b);
    crate::vault::testkit::exchange(&a, &b);
    assert_eq!(a.folders(), b.folders());
    assert_eq!(a.dirs(), a.folders());
    assert_eq!(b.dirs(), b.folders());
}

/// A folder whose path another folder takes, while it moves under that folder (seed run
/// 2766, 0x439516b7ff65a6d2). On B, `y` is at `x` and must go to `x/x`, while `o` takes
/// `x`: files.rs `folder_to` renamed `x` to `x/x` in one step, a move into itself that
/// storage rejects, and `o` waited for `x` to be free for good. Notes created there were
/// never written, and the flush retried without end. The folder now steps aside to a free
/// hidden name first.
#[test]
fn folder_moves_under_the_folder_that_takes_its_path() {
    let env = env(0x02C7);
    let (a, b) = pair(&env, Backend::Memory);
    a.run(a.vault.create_folder(Device::path("o"))).unwrap();
    a.run(a.vault.create_folder(Device::path("y"))).unwrap();
    a.settle();
    crate::vault::testkit::exchange(&a, &b);
    a.run(a.vault.rename_folder(
        Device::path("o"),
        Device::path("x"),
        RenameOptions::default(),
    ))
    .unwrap();
    a.run(a.vault.rename_folder(
        Device::path("y"),
        Device::path("x/y"),
        RenameOptions::default(),
    ))
    .unwrap();
    b.run(b.vault.rename_folder(
        Device::path("y"),
        Device::path("x"),
        RenameOptions::default(),
    ))
    .unwrap();
    crate::vault::testkit::exchange(&a, &b);
    crate::vault::testkit::exchange(&a, &b);
    assert_eq!(a.folders(), b.folders());
    assert_eq!(a.dirs(), a.folders());
    assert_eq!(b.dirs(), b.folders());
}

/// The same move with a note in the folder, crashed after each changing call on B: the
/// step aside and the step on are each one op-log row, so every crash ends as the run
/// without one, the note's file under its folder and no row left.
#[test]
fn crash_sweep_folder_move_under_its_own_path() {
    super::extra::crash_sweep_by(
        || {
            let env = env(0x02CA);
            let (a, b) = pair(&env, Backend::Memory);
            a.run(a.vault.create_folder(Device::path("o"))).unwrap();
            a.create("y/n.md", "N1n\n");
            a.settle();
            crate::vault::testkit::exchange(&a, &b);
            a.run(a.vault.rename_folder(
                Device::path("o"),
                Device::path("x"),
                RenameOptions::default(),
            ))
            .unwrap();
            a.run(a.vault.rename_folder(
                Device::path("y"),
                Device::path("x/y"),
                RenameOptions::default(),
            ))
            .unwrap();
            b.run(b.vault.rename_folder(
                Device::path("y"),
                Device::path("x"),
                RenameOptions::default(),
            ))
            .unwrap();
            a.settle();
            b.settle();
            let since = b.run(b.vault.replica_state()).unwrap();
            let items = a.run(a.vault.export_since(since)).unwrap();
            (a, b, items)
        },
        |s| &mut s.1,
        |s| {
            let _ = s.1.run(s.1.vault.apply_remote(s.2.clone()));
        },
        |_| {},
        &["N1n"],
        |d| (d.view(), d.folders(), d.dirs(), d.tree()),
    );
}

/// I3: a flush whose write failed (a storage error, not a crash) left its op-log row, with
/// the candidate it wrote from, although the file still held the old bytes. Recovered
/// later, after the file had changed outside the app, the row matched neither hash; the
/// candidate was nearer the file than the base, so it became the base, and the merge then
/// took the in-app edit for one the file had deleted: `b` was lost. A storage error now
/// ends the row (the write did not happen), as every other file operation's does; a crash
/// still leaves it, since the commit fails with it.
#[test]
fn failed_write_ends_its_row() {
    let env = env(0x02CB);
    let mut d = Device::new(&env, Backend::Memory);
    let id = d.create("x.md", "a\n");
    d.settle();
    d.memory.as_ref().unwrap().fail_next(
        crate::storage::OpKind::Write,
        crate::storage::StorageErrorKind::Io,
    );
    d.append(id, "b\n");
    // One try of the flush, which fails; the next is seconds away.
    for step in [0, 600] {
        env.advance(Duration::from_millis(step));
        for _ in 0..50 {
            env.run_pending();
        }
    }
    assert_eq!(d.file("x.md").as_deref(), Some("a\n"));
    assert_eq!(d.op_rows(), 0);
    d.write_outside("x.md", b"a\nc\n");
    d.restart();
    let text = d.text(id);
    assert!(text.contains("b\n") && text.contains("c\n"), "{text:?}");
    assert_eq!(d.file("x.md"), Some(text));
    assert_eq!(d.op_rows(), 0);
}

/// A merge loser waiting for its keeper's document keeps its file at the path it was made
/// at (E5), standing for the keeper. Its keeper renamed meanwhile and a new note at that
/// path: the new note's file could never be written there, and the flush tried again
/// every debounce for ever (what kept the restart of seed run 4340 from settling). The
/// loser's file now follows its keeper's path, and a note whose path another entry's
/// file still holds waits without keeping the flush busy.
#[test]
fn waiting_twin_file_follows_its_renamed_keeper() {
    let env = env(0x02C8);
    let (a, b) = pair(&env, Backend::Memory);
    let ka = a.create("c.md", "#\n");
    let kb = b.create("c.md", "#\n");
    // The vault documents only: each sees both twins and holds one document.
    crate::vault::testkit::exchange_vault_only(&a, &b);
    let keeper = a.id("c.md");
    let (y, x, loser) = if keeper == ka {
        (&a, &b, kb)
    } else {
        (&b, &a, ka)
    };
    x.insert(loser, 0, "L1p\n");
    x.settle();
    // Y made the keeper; it takes the loser's document and merges it.
    crate::vault::testkit::send(x, y, false);
    assert_eq!(y.text(keeper), "L1p\n#\n");
    // Y renames the keeper and makes a new note at the path, from the same first text.
    y.run(
        y.vault
            .rename(keeper, Device::path("b.md"), RenameOptions::default()),
    )
    .unwrap();
    let new = y.create("c.md", "#\n");
    y.settle();
    // X gets all of it but the keeper's document.
    let since = x.run(x.vault.replica_state()).unwrap();
    let mut items = y.run(y.vault.export_since(since)).unwrap();
    items.retain(|i| !matches!(i, SyncItem::Note(id, _) if *id == keeper));
    x.run(x.vault.apply_remote(items)).unwrap();
    x.settle();
    assert_eq!(x.file("c.md").as_deref(), Some("#\n"));
    assert_eq!(x.file("b.md").as_deref(), Some("L1p\n#\n"));
    assert_eq!(x.text(new), "#\n");
    crate::vault::testkit::exchange(&a, &b);
    crate::vault::testkit::assert_converged(&a, &b);
    for d in [&a, &b] {
        assert_eq!(d.text(keeper), "L1p\n#\n");
        assert_eq!(d.file("b.md").as_deref(), Some("L1p\n#\n"));
        assert_eq!(d.file("c.md").as_deref(), Some("#\n"));
        assert_eq!(d.op_rows(), 0);
    }
}

/// Seed run 4340 (0x5662392fa8941dc3), shrunk: twin notes `c.md` (one first text on both
/// devices), the keeper renamed to `b.md` once the merge was written, a third note `c.md`
/// with the same first text, and a partial message that brought d1 all of it but the
/// keeper's document. On d1 the loser, waiting for that document, kept its file at `c.md`
/// (E5), which the view now gave to the third note: that note's file could never be
/// written, and the flush tried again every debounce, so the restart that ends the case
/// never settled. `waiting_twin_file_follows_its_renamed_keeper` is the same case made
/// deterministic. (The twin fix changes the random draws, so this replay no longer reaches
/// that state by itself; it stays as a regression.)
#[test]
fn twins_rename_and_third_twin_settle_after_restart() {
    check_case(&Case {
        seed: 0x5662392fa8941dc3,
        backends: vec![Backend::Memory, Backend::Memory],
        writers: vec![true, false],
        ops: vec![
            Op {
                kind: Kind::Create,
                dev: 1,
                crash: None,
                r: [0xdfa002f8deb9bfbc, 0x302ebeecaa0def4d, 0xa994cfe6855c3f9],
            },
            Op {
                kind: Kind::Send,
                dev: 1,
                crash: None,
                r: [0x413b7194a5fb477e, 0xcbdf0cdeff9ea281, 0xd374543914126395],
            },
            Op {
                kind: Kind::Create,
                dev: 0,
                crash: None,
                r: [0xd7dec775ed0a1b, 0x40f12a3413935a25, 0xcb0a69ad3a30a258],
            },
            Op {
                kind: Kind::Deliver,
                dev: 0,
                crash: None,
                r: [0xdc0de3b3de1453e2, 0xb69aeaab33bc6f8, 0x98e90d266c609cd],
            },
            Op {
                kind: Kind::Insert,
                dev: 0,
                crash: Some(27),
                r: [0xbe2ad26c000a2661, 0x778f04b47d17977b, 0xdce8566dbbc25e61],
            },
            Op {
                kind: Kind::Rename,
                dev: 0,
                crash: None,
                r: [0xc163694edde10853, 0x6078c6579a2bf1d0, 0x18cf19f539a08c3a],
            },
            Op {
                kind: Kind::Insert,
                dev: 0,
                crash: None,
                r: [0x18285d09fcfdb28f, 0x414285b71c1b7897, 0xf9e7f5fc6ba0029d],
            },
            Op {
                kind: Kind::Create,
                dev: 0,
                crash: None,
                r: [0x798921a1c43ce26a, 0x5e1c5138a8ecd3df, 0x362bd9e4206bf55f],
            },
            Op {
                kind: Kind::Send,
                dev: 0,
                crash: None,
                r: [0x5baa8ff6dfe81fdb, 0x42d8f8aec5dda19d, 0x95bfea58f8523e41],
            },
            Op {
                kind: Kind::Deliver,
                dev: 1,
                crash: None,
                r: [0x29322a3b0dca11a3, 0x96b85f7ba296df9e, 0x7515a19fcb4cd158],
            },
            Op {
                kind: Kind::Restart,
                dev: 0,
                crash: None,
                r: [0x689b5cc0f741c55a, 0xc54f68ca6856acff, 0xbf6df7f85f28aa06],
            },
        ],
    });
}

/// I3 (deleted text back), strict seed run 11631 (0xb2b7cb4a84dd9668), shrunk (P1-02g):
/// on one device `a.md` holds `T1tY2q` on disk, with `H3a` typed and not written. An
/// outside edit left for later adds `L4m`; a permanent delete finds the file changed,
/// merges it by hunks and so brings the note back (E7), and the write of that merge waits
/// for the flush. A second outside edit (`T1t`) arrives first, conflicts, and goes to a
/// conflict copy holding the whole file (Known limit 7), so `T1t` is in `a.md` and in the
/// copy. An outside edit then deletes `T1t` from the copy. The test took that for a delete
/// of `T1t` everywhere and called `a.md`'s own `T1t` deleted text come back; nothing was
/// deleted from `a.md`. The test was wrong, not the model.
#[test]
fn delete_in_a_conflict_copy_leaves_its_note() {
    check_case_strict(&Case {
        seed: 0xb2b7cb4a84dd9668,
        backends: vec![
            Backend::Colocated,
            Backend::Memory,
            Backend::Colocated,
            Backend::Memory,
        ],
        writers: vec![true, true, true, true],
        ops: vec![
            Op {
                kind: Kind::Create,
                dev: 3,
                crash: None,
                r: [0xc585579448cee67b, 0xf5b3dd566d8de4e7, 0xbcea00d15f66a6f1],
            },
            Op {
                kind: Kind::Insert,
                dev: 3,
                crash: None,
                r: [0x69c57f16ccfb6cd, 0x4300d1a55f338b93, 0xef98f144fc199998],
            },
            Op {
                kind: Kind::Insert,
                dev: 3,
                crash: None,
                r: [0xd8827adca65b8b9d, 0xc42e72983f974cc0, 0x340b21c3c96bef0a],
            },
            Op {
                kind: Kind::Tick,
                dev: 3,
                crash: None,
                r: [0x39405d42e241e929, 0x2a5bc48b5a51afd3, 0xc8495ca1ceb06f1a],
            },
            Op {
                kind: Kind::Insert,
                dev: 3,
                crash: None,
                r: [0xf84376b22c6d2dbc, 0x28d56c6c54a32021, 0x396e6d6fca85ae4],
            },
            Op {
                kind: Kind::OutEdit,
                dev: 3,
                crash: None,
                r: [0x2b7429847980821a, 0x8a60c1650fded734, 0xaf4821c686e8ecac],
            },
            Op {
                kind: Kind::Delete,
                dev: 3,
                crash: None,
                r: [0xf12a4c9ead057ff2, 0xbf6f365c13324c70, 0xea5c0fe277ba1eaa],
            },
            Op {
                kind: Kind::OutEdit,
                dev: 3,
                crash: None,
                r: [0x8126c9aee7b4c865, 0x2dcd5dd0547197d1, 0x7b2c6119ac511b14],
            },
            Op {
                kind: Kind::OutEdit,
                dev: 3,
                crash: None,
                r: [0xa037a04d7afd6bc2, 0xaf1c60d81cc13f9, 0xf2e60720ebac8331],
            },
        ],
    });
}

/// I3 (deleted text back), strict seed run 16981 (0x1e6c317dafd51c72), shrunk (P1-02g):
/// as `delete_in_a_conflict_copy_leaves_its_note`, with an in-app delete. `o/a.md` holds
/// `O1k`, `K2r` and, from an outside edit a permanent delete merged and brought back,
/// `A3a`; a second outside edit goes to a conflict copy, which holds all three. Deleting
/// `A3a` and `O1k` in the copy leaves them in `o/a.md`.
#[test]
fn in_app_delete_in_a_conflict_copy_leaves_its_note() {
    check_case_strict(&Case {
        seed: 0x1e6c317dafd51c72,
        backends: vec![Backend::Memory, Backend::Colocated],
        writers: vec![false, true],
        ops: vec![
            Op {
                kind: Kind::OutCreate,
                dev: 1,
                crash: None,
                r: [0x50ed1c363b416f5f, 0x3a7e291dfc5c8ffb, 0x2c0f4e9df7346a41],
            },
            Op {
                kind: Kind::Remove,
                dev: 0,
                crash: None,
                r: [0x29141b20862be9d5, 0x5ac9e03068fab3f, 0x36fc30b76a6ec0e2],
            },
            Op {
                kind: Kind::OutEdit,
                dev: 0,
                crash: None,
                r: [0xc2a9080c6aaa11c8, 0x84c06284847800b8, 0x7b2bb862620f489d],
            },
            Op {
                kind: Kind::Delete,
                dev: 0,
                crash: None,
                r: [0x64d72c8cfb9ff379, 0xda322e4784469f46, 0x75db80510c10aba9],
            },
            Op {
                kind: Kind::OutEdit,
                dev: 1,
                crash: None,
                r: [0xbb2a0aff6d0bfde1, 0xc997ebe500b498fd, 0xc5d356fe2df3f26b],
            },
            Op {
                kind: Kind::Remove,
                dev: 0,
                crash: None,
                r: [0x2af558c05b63feec, 0x1c8660e0a91b9822, 0x87c0e7eef25d077e],
            },
        ],
    });
}

// ---------------------------------------------------------------------------------------
// P1-02h: attachments changed and deleted at once. The first seven fail the attachment
// oracle on the code before P1-02h (checked): five are failing runs of 3,000 on that code,
// shrunk; two were found on the code after it by its statistics. The eighth is Known limit
// 21, the ninth a false failure of an earlier oracle. The last two are made by hand for the
// advisor's B1 and B3, and each fails "lost" with its fix taken out (checked).

/// [`check_case`], and the paths of the core the case must take (its statistics).
fn check_reaching(case: &Case, paths: &[&str]) {
    let (result, stats, trace) = run_case(case, true);
    if let Err(fail) = result {
        panic!("{fail}\n{}", trace.join("\n"));
    }
    for path in paths {
        assert!(
            stats.0.contains_key(*path),
            "{path} not reached\n{}",
            trace.join("\n")
        );
    }
}

/// E34a, seed run 163 (0xc565002c28b5b3f4): d2 creates `p.png`; d0, which has it, deletes
/// it for good while d2 saves new bytes. Before P1-02h, d2 found its record unchanged when
/// the delete arrived and removed the new bytes, the only copy; now the change brings the
/// entry back.
#[test]
fn attachment_delete_racing_a_change() {
    check_reaching(
        &Case {
            seed: 0xc565002c28b5b3f4,
            backends: vec![
                Backend::Memory,
                Backend::Colocated,
                Backend::Memory,
                Backend::Memory,
            ],
            writers: vec![false, false, true, true],
            ops: vec![
                Op {
                    kind: Kind::AttachWrite,
                    dev: 2,
                    crash: None,
                    r: [0xb0f05f8814454367, 0xb31152f5139b55d, 0xa630d7d2f27e088a],
                },
                Op {
                    kind: Kind::Send,
                    dev: 2,
                    crash: None,
                    r: [0x196a9f2a76a27cf9, 0x170f81c75ca4691d, 0xba9cdd2b8e513560],
                },
                Op {
                    kind: Kind::Deliver,
                    dev: 2,
                    crash: None,
                    r: [0x2877c64926df046b, 0x4d812417e3491a61, 0xcb1593c065d126ed],
                },
                Op {
                    kind: Kind::Delete,
                    dev: 0,
                    crash: None,
                    r: [0xc2cc77efff918564, 0x1d3a2d29f069335b, 0x190e65164979e0c6],
                },
                Op {
                    kind: Kind::AttachWrite,
                    dev: 2,
                    crash: None,
                    r: [0x43422ed724f6577, 0x88b57de7f45c7126, 0xaa72815231c78ee],
                },
            ],
        },
        &["core: attachment resurrected"],
    );
}

/// E34a with a delete to the trash, seed run 407 (0x9594102a9df23538): d2's new bytes went
/// to its `.trash/` under a `gone` that named the bytes before them.
#[test]
fn attachment_trash_racing_a_change() {
    check_reaching(
        &Case {
            seed: 0x9594102a9df23538,
            backends: vec![Backend::Memory, Backend::Colocated, Backend::Memory],
            writers: vec![true, true, true],
            ops: vec![
                Op {
                    kind: Kind::AttachWrite,
                    dev: 2,
                    crash: None,
                    r: [0x57e43c6155cd03d5, 0x1d3234a4854dd615, 0x677264363defdd47],
                },
                Op {
                    kind: Kind::Send,
                    dev: 2,
                    crash: None,
                    r: [0xcc23a04b55d9e9dc, 0x94514836b40cbb4c, 0xba4f52e37b9b3326],
                },
                Op {
                    kind: Kind::Deliver,
                    dev: 0,
                    crash: None,
                    r: [0x671bbe2de0461d9a, 0x6cdf630e4602b9b5, 0xdddd6b66dec6d49a],
                },
                Op {
                    kind: Kind::Delete,
                    dev: 0,
                    crash: None,
                    r: [0x3d2d87efaf97e89f, 0x964243daef8a3c2c, 0x2738b00e083fa165],
                },
                Op {
                    kind: Kind::AttachWrite,
                    dev: 2,
                    crash: None,
                    r: [0xde13ab4ae772ed4f, 0xb2acca0d057e5821, 0x441eb658f065cf03],
                },
            ],
        },
        &["core: attachment resurrected"],
    );
}

/// E34a through `delete_folder`, seed run 347 (0xd11252be6d410fee): d0 moves `q.png` into a
/// new folder `x` and saves new bytes while d1 deletes `x` for good.
#[test]
fn attachment_folder_delete_racing_a_change() {
    check_reaching(
        &Case {
            seed: 0xd11252be6d410fee,
            backends: vec![Backend::Colocated, Backend::Memory],
            writers: vec![false, false],
            ops: vec![
                Op {
                    kind: Kind::AttachWrite,
                    dev: 0,
                    crash: None,
                    r: [0xe7d01d52c65fde45, 0xc083cff5cce9b501, 0xc3b8455081b7ada9],
                },
                Op {
                    kind: Kind::MkFolder,
                    dev: 0,
                    crash: None,
                    r: [0xbf1c439b4b1c75b1, 0xf575e0979ef07ee6, 0x7d3ffda39ade715b],
                },
                Op {
                    kind: Kind::Rename,
                    dev: 0,
                    crash: None,
                    r: [0xb2add4e0af5607d1, 0xdaac98cbfc9243e7, 0x5574bb9ec597a49e],
                },
                Op {
                    kind: Kind::Send,
                    dev: 0,
                    crash: None,
                    r: [0x53f6e667df0a9c56, 0x4a400194daa4c29d, 0xe95d9fafd85eab8e],
                },
                Op {
                    kind: Kind::Deliver,
                    dev: 1,
                    crash: None,
                    r: [0x81d47ff1189b8349, 0xc4561c79aa233d6f, 0xd9fe41a7e5695474],
                },
                Op {
                    kind: Kind::AttachWrite,
                    dev: 0,
                    crash: None,
                    r: [0x7dd6430dc089e25f, 0x775de2b173ebd739, 0x72392c7efa51e63c],
                },
                Op {
                    kind: Kind::DeleteFolder,
                    dev: 1,
                    crash: None,
                    r: [0x84fca0a3283e194e, 0xb4f773a8ee1fde5c, 0x34db96a2737c3ed2],
                },
            ],
        },
        &["core: attachment resurrected"],
    );
}

/// E34a through an outside delete found by a check, seed run 1031 (0x5b45a4a7152f9b41):
/// d0's file goes outside the app while d1 saves new bytes.
#[test]
fn attachment_outside_delete_racing_a_change() {
    check_reaching(
        &Case {
            seed: 0x5b45a4a7152f9b41,
            backends: vec![Backend::Memory, Backend::Memory],
            writers: vec![false, false],
            ops: vec![
                Op {
                    kind: Kind::OutCreate,
                    dev: 0,
                    crash: None,
                    r: [0x64830bfac816e367, 0x38f4faf806c1c71c, 0x71d7a7ddfd081319],
                },
                Op {
                    kind: Kind::Send,
                    dev: 0,
                    crash: None,
                    r: [0x15c478b902e57cd7, 0xafd6fd02f672562e, 0x23be4acfe22e0e65],
                },
                Op {
                    kind: Kind::OutRemove,
                    dev: 0,
                    crash: None,
                    r: [0x97b55d80a9f2803b, 0xcad9e6e2a7db11, 0x45e2f38eaf6d9f67],
                },
                Op {
                    kind: Kind::Deliver,
                    dev: 0,
                    crash: None,
                    r: [0x8d4a2897e08348cb, 0x8e1a9c9572d4c827, 0x3dc0c68f5efe591c],
                },
                Op {
                    kind: Kind::AttachWrite,
                    dev: 1,
                    crash: None,
                    r: [0xd363e8446b35f8e4, 0x52b0b43309912ffb, 0x6d5b099494335e68],
                },
            ],
        },
        &["core: attachment resurrected"],
    );
}

/// The advisor's N2, seed run 719 (0xb5127398348a336b): d0 deletes `q.png` in the app while
/// its file holds bytes written outside and not scanned. Before P1-02h, the delete named
/// the bytes before them and removed the file; the outside change is now merged first, so
/// the delete names it.
#[test]
fn attachment_delete_over_an_outside_change_not_scanned() {
    check_reaching(
        &Case {
            seed: 0xb5127398348a336b,
            backends: vec![Backend::Memory, Backend::Memory],
            writers: vec![false, true],
            ops: vec![
                Op {
                    kind: Kind::AttachWrite,
                    dev: 0,
                    crash: None,
                    r: [0xd5a1ef130d72ae59, 0xc43018c2ea32722e, 0x71223f9ea037a360],
                },
                Op {
                    kind: Kind::OutAttach,
                    dev: 0,
                    crash: None,
                    r: [0xa94dcbe51930ba96, 0x3ce1155943a6cced, 0x2510b0dc1dcf2574],
                },
                Op {
                    kind: Kind::Delete,
                    dev: 0,
                    crash: None,
                    r: [0x9656041508f32123, 0xa78e15f84be60acd, 0x7b8de894037d04bc],
                },
            ],
        },
        &["core: outside change merged before a delete"],
    );
}

/// E34b with a delete to the trash, found on the code after P1-02h by its statistics (seed
/// 0x514333d15cecb873, shrunk): d0 changes `o/p.png` outside; d1 saves other bytes, which
/// win the register, and trashes it. d0's bytes lost to a write that had not seen them, so
/// d0 keeps them as a copy; before P1-02h they went to d0's `.trash/` under a `gone` that
/// did not name them.
#[test]
fn attachment_change_lost_to_a_trashed_change() {
    check_reaching(
        &Case {
            seed: 0x514333d15cecb873,
            backends: vec![Backend::Memory, Backend::Memory, Backend::Memory],
            writers: vec![false, true, true],
            ops: vec![
                Op {
                    kind: Kind::OutCreate,
                    dev: 0,
                    crash: None,
                    r: [0x6475d21752e72937, 0x235f632deabc643e, 0xf1661b50b4428f8e],
                },
                Op {
                    kind: Kind::Send,
                    dev: 0,
                    crash: None,
                    r: [0xf82f91415144ecd4, 0x70fbb20882744360, 0x1509c838c09cb22c],
                },
                Op {
                    kind: Kind::Deliver,
                    dev: 0,
                    crash: None,
                    r: [0x1bdc4ea98246b242, 0x17e4895eeab3e55a, 0x8be8f316f9b663a3],
                },
                Op {
                    kind: Kind::OutAttach,
                    dev: 0,
                    crash: None,
                    r: [0x49e663929a6c7787, 0x6e3ce4d692586d77, 0x847b712b956ede0b],
                },
                Op {
                    kind: Kind::AttachWrite,
                    dev: 1,
                    crash: None,
                    r: [0x3e329a9e87b92c8d, 0xa2bf2ee90ac9ab55, 0x43408ca5b3efebf2],
                },
                Op {
                    kind: Kind::Delete,
                    dev: 1,
                    crash: None,
                    r: [0x616c05bceb7d8e53, 0xd53322c1daee77d3, 0xff4815f38d978077],
                },
            ],
        },
        &["core: copy of a trashed or deleted entry"],
    );
}

/// E34c with a delete to the trash, found on the code after P1-02h by its statistics (seed
/// 0xba7808ef17aca8e2, shrunk): d0 and d1 add the same `p.png`, which become twins; d0
/// changes its file outside, not scanned, and d1 trashes the group. d0's bytes are neither
/// the keeper's nor in its `seen`, so d0 keeps them as a copy at the root; before P1-02h,
/// the copy needed the keeper's path in the view, and the file was removed.
#[test]
fn attachment_member_changed_while_its_keeper_is_trashed() {
    check_reaching(
        &Case {
            seed: 0xba7808ef17aca8e2,
            backends: vec![
                Backend::Memory,
                Backend::Memory,
                Backend::Colocated,
                Backend::Memory,
            ],
            writers: vec![true, false, true, true],
            ops: vec![
                Op {
                    kind: Kind::AttachWrite,
                    dev: 0,
                    crash: None,
                    r: [0xe475ab6255263cc9, 0x5d543515ebe61ce1, 0x5ad2fe91ac30bc50],
                },
                Op {
                    kind: Kind::AttachWrite,
                    dev: 1,
                    crash: None,
                    r: [0x8b85eab6e5b2025c, 0x2bbaeba631afc859, 0xeedf4c24687c2c8],
                },
                Op {
                    kind: Kind::OutAttach,
                    dev: 0,
                    crash: None,
                    r: [0x28c0a4697e08abe0, 0x1818db5044331509, 0x45ea5ba643c90c74],
                },
                Op {
                    kind: Kind::Send,
                    dev: 1,
                    crash: None,
                    r: [0x712f3cab76f86adf, 0x45af6a3105929217, 0xafced9216c98e8a9],
                },
                Op {
                    kind: Kind::Send,
                    dev: 0,
                    crash: None,
                    r: [0xca13471fa82ad1c, 0xabdd8b294adec4dc, 0x83afb586d7a015c],
                },
                Op {
                    kind: Kind::Delete,
                    dev: 1,
                    crash: None,
                    r: [0x93849fbde97c79e4, 0xdfb7cc40d69b7104, 0xdedd1b7ccd6836f2],
                },
            ],
        },
        &["core: copy of a member of a hidden keeper"],
    );
}

/// Known limit 21 until P1-02l, found by the 10,000 runs once a delete counted only when the
/// writer saw it after the write (seed 0x44805950558191a7, shrunk): d1 changes `q.png` to
/// h1; d2, which has only h0, removes its file outside; d0, which has the register's h1 and
/// no bytes, deletes it for good. In the final sync d1 applies d0's delete first and
/// removes h1, which that delete named. Before P1-02l d2's delete then won the `state`
/// register, its `gone` h0, and the entry came back on every device with its bytes in no
/// file. Now both deletes are kept: d2's is settled and taken away, d0's applies, and the
/// entry stays deleted, with no excuse left for it in the oracle.
#[test]
fn attachment_two_deletes_one_before_the_change() {
    check_reaching(
        &Case {
            seed: 0x44805950558191a7,
            backends: vec![Backend::Memory, Backend::Memory, Backend::Memory],
            writers: vec![false, false, false],
            ops: vec![
                op(
                    Kind::AttachWrite,
                    2,
                    [0xc5dd43761f9dbe7b, 0xd5d6150646003a30, 0x3aedd44e44f2d5be],
                ),
                op(
                    Kind::Send,
                    2,
                    [0xdaaf4971e87193f7, 0x6bc668a30eaedfe6, 0xb6761b85b1563402],
                ),
                op(
                    Kind::Deliver,
                    2,
                    [0x102a632a3576fa36, 0xbf4f81f512b2892c, 0xe54bdf73e80485a1],
                ),
                op(
                    Kind::AttachWrite,
                    1,
                    [0x453574fd2acf9cbb, 0x8ea7da485df34aa2, 0xd2db5db932c99d79],
                ),
                op(
                    Kind::OutRemove,
                    2,
                    [0xe704aa5992529022, 0x418fc646dbb969f2, 0x4e85fc5973a5658a],
                ),
                op(
                    Kind::Send,
                    1,
                    [0xa57d3070d3b04901, 0xe8e5e8b6b1a52b4, 0x368a07e39237ef90],
                ),
                op(
                    Kind::Deliver,
                    0,
                    [0x3c8ffa2a59d91d45, 0xd222d1624580c208, 0xf5208145aa4cdbb],
                ),
                op(
                    Kind::Delete,
                    0,
                    [0xb142b821aaf16d03, 0xb157377fe626f39, 0x9a9a5cab323c6fc1],
                ),
            ],
        },
        &[
            "attachment version deleted",
            "core: settled delete taken away while another hides the entry",
        ],
    );
}

/// A false failure of the oracle, found by the strict runs (run 14558, seed
/// 0xb49ac92570f627c7, shrunk): d1 adds `p.png` (h0); d0 changes it to h1 and deletes it
/// for good; d2, which had h1 and no bytes, changes it back to h0. In the final sync d1
/// gets d0's change and delete first and removes its h0, which h1 replaced; d2's change
/// then brings the entry back with h0, which d2 holds. d1's h0 was replaced by a change
/// that saw it, though the register's hash is h0 again.
#[test]
fn attachment_change_back_on_another_device() {
    check_reaching(
        &Case {
            seed: 0xb49ac92570f627c7,
            backends: vec![Backend::Memory, Backend::Memory, Backend::Memory],
            writers: vec![false, true, false],
            ops: vec![
                op(
                    Kind::AttachWrite,
                    1,
                    [0x43c2f4d97f41901, 0x9df67519fd574181, 0xdd77b51c2b2b0c84],
                ),
                op(
                    Kind::Send,
                    1,
                    [0xbb93580c6d5963c1, 0x55aad78b451a662f, 0x89659b497bac7577],
                ),
                op(
                    Kind::Deliver,
                    1,
                    [0xdebeff36a23e57d2, 0x58566e2221dfc08, 0xaaa20f6d82627c5e],
                ),
                op(
                    Kind::AttachWrite,
                    0,
                    [0x4ffada584fcea303, 0x36c8a0a85a320735, 0x95ee090ec7a02cd3],
                ),
                op(
                    Kind::Send,
                    0,
                    [0xb4f47ab01df9fb21, 0xfeea22103d38e5f8, 0x9f830e26be2a53d2],
                ),
                op(
                    Kind::Deliver,
                    0,
                    [0x2436a1bea2376edf, 0x2bde5f002af44e4d, 0xebf1d608a05f1e19],
                ),
                op(
                    Kind::Delete,
                    0,
                    [0x7d68dd69db46d027, 0x17579b135b174264, 0x63a3dd09a5cb866e],
                ),
                op(
                    Kind::AttachWrite,
                    2,
                    [0x186d1dba923c780c, 0x3024516500354896, 0x3ce994e4cac10114],
                ),
            ],
        },
        &[
            "attachment version replaced by a change",
            "core: attachment resurrected",
        ],
    );
}

/// An op with no crash, for the hand-made cases below.
fn op(kind: Kind, dev: usize, r: [u64; 3]) -> Op {
    Op {
        kind,
        dev,
        crash: None,
        r,
    }
}

/// B3 of the advisor's review, made by hand: d0 adds `p.png` (h0) and changes it (h1);
/// d1, which has only h0, deletes it for good. When the delete reaches d0, d0's view brings
/// the entry back, and before the `live` write runs d0 writes h0 again (a change back).
/// Without `live` in the same write, the blob is h0 again, equal to `gone`: the entry left
/// the view and d0 removed the file for good, bytes written after the delete was seen.
/// Since P1-02l the change back is a version of its own, `(h0, [h1, h0])`, which the delete
/// (`(h0, [])`) does not name, and its write takes the delete away (it settles it).
#[test]
fn attachment_change_back_before_its_live_write() {
    check_reaching(
        &Case {
            seed: 0xb3,
            backends: vec![Backend::Memory, Backend::Memory],
            writers: vec![false, false],
            ops: vec![
                op(Kind::AttachWrite, 0, [0, 0x102, 0]),
                op(Kind::Send, 0, [0, 0, 1]),
                op(Kind::Deliver, 0, [0, 1, 0]),
                op(Kind::AttachWrite, 0, [0, 0x101, 0]),
                op(Kind::Delete, 1, [0, 0, 0]),
                op(Kind::Send, 1, [0, 0, 1]),
                op(Kind::Deliver, 1, [0, 1, 0]),
                op(Kind::AttachWrite, 0, [0, 2, 0]),
            ],
        },
        &["core: change of bytes settles a delete"],
    );
}

/// B1 of the advisor's review, made by hand: d2 makes folder `x`, d1 moves `p.png` into it
/// and deletes it for good, while d0 changes it. d0 gets the move and the delete but not
/// the folder (a send from d2's state). The change brings the entry back, but its folder
/// is not there yet, so it is not in d0's view: d0 must keep the file, its record and the
/// register naming the same bytes, until the folder comes.
#[test]
fn attachment_brought_back_in_a_folder_not_arrived() {
    check_reaching(
        &Case {
            seed: 0xb1,
            backends: vec![Backend::Memory, Backend::Memory, Backend::Memory],
            writers: vec![false, false, false],
            ops: vec![
                op(Kind::AttachWrite, 0, [0, 0x102, 0]),
                op(Kind::Send, 0, [0, 0, 1]),
                op(Kind::Deliver, 0, [0, 1, 0]),
                op(Kind::Send, 0, [1, 0, 1]),
                op(Kind::Deliver, 0, [0, 1, 0]),
                op(Kind::MkFolder, 2, [0, 0, 0]),
                op(Kind::Send, 2, [1, 0, 1]),
                op(Kind::Deliver, 0, [0, 1, 0]),
                op(Kind::Rename, 1, [0, 1, 0]),
                op(Kind::Delete, 1, [0, 0, 0]),
                op(Kind::AttachWrite, 0, [0, 0x101, 0]),
                op(Kind::Send, 1, [1, 0x203, 1]),
                op(Kind::Deliver, 0, [0, 1, 0]),
            ],
        },
        &["core: brought-back attachment keeps its file while hidden"],
    );
}

/// I4, strict seed run 16164 (0xe325088dee312fd7), shrunk (P1-02j). d2's `c.md`, written
/// by the app as `N1w\n`, gets an outside change of its line endings alone (`N1w\r\n`),
/// merged with no edit and no write: its envelope is CRLF. d2 then deletes the note's only
/// line break and writes `N1w`, a file with no line break, whose envelope is `\n` (E21).
/// d0's edits bring a line break back, and d2 writes `N1w\n`. The text is the outside
/// writer's again, and the test took the file for one the core had no reason to edit,
/// although the core wrote it for an edit in between. The test was wrong, not the model;
/// the case fails with the old oracle (checked).
#[test]
fn crlf_note_left_with_no_line_break_is_written_with_lf() {
    let case = Case {
        seed: 0xe325088dee312fd7,
        backends: vec![Backend::Memory, Backend::Memory, Backend::Memory],
        writers: vec![false, false, false],
        ops: vec![
            Op {
                kind: Kind::Create,
                dev: 2,
                crash: None,
                r: [0xa75d9d5f5a28ad81, 0x8aa470a4fe8b9d, 0xe0b2acb3920d453b],
            },
            Op {
                kind: Kind::Insert,
                dev: 2,
                crash: None,
                r: [0xab6a392fd31c4f43, 0x5e76f0bd0f072a4b, 0x233c298f43ccd72b],
            },
            Op {
                kind: Kind::Rename,
                dev: 2,
                crash: None,
                r: [0xbe92efadd4956388, 0xb495ca809f862559, 0xa09bd82ade531cfe],
            },
            Op {
                kind: Kind::AttachWrite,
                dev: 2,
                crash: None,
                r: [0xd1b4e4378ae65e9f, 0xc6eef2bd06c4496d, 0x7f10065938b934e4],
            },
            Op {
                kind: Kind::MkFolder,
                dev: 0,
                crash: None,
                r: [0x7064a839d45126ca, 0xa0eae84c8d6e30d2, 0xa2e210dd6c6d38ef],
            },
            Op {
                kind: Kind::OutCreate,
                dev: 2,
                crash: Some(21),
                r: [0xdbd3ea4ba48352e8, 0xf42edc78e0a97d8, 0x32d823e59ebf1489],
            },
            Op {
                kind: Kind::Send,
                dev: 2,
                crash: None,
                r: [0xd8ca8a3a242f52ac, 0xf389a1163ab24c, 0xa7a9df80b66321ef],
            },
            Op {
                kind: Kind::MkFolder,
                dev: 2,
                crash: None,
                r: [0x4ea8160e2b3e06ff, 0x5056c7ce73d6c0a7, 0xfce50ee425f451e2],
            },
            Op {
                kind: Kind::OutEdit,
                dev: 2,
                crash: None,
                r: [0x74e875954a438b1f, 0x237a58a786a41797, 0x10a90dce07206a70],
            },
            Op {
                kind: Kind::Deliver,
                dev: 0,
                crash: None,
                r: [0x1fd9bc6d62794727, 0x3dd9c9befe7aed1, 0x6e6d270ef3b63954],
            },
            Op {
                kind: Kind::OutCreate,
                dev: 0,
                crash: None,
                r: [0xe8cd0c835d468d29, 0xac8050f5fee80069, 0x1f9e634fda4b2b1c],
            },
            Op {
                kind: Kind::Rename,
                dev: 0,
                crash: None,
                r: [0xbf1ba6f27855024e, 0xd3f4b9592e9e558f, 0x241a6d0dd8f12dc1],
            },
            Op {
                kind: Kind::Remove,
                dev: 2,
                crash: None,
                r: [0xd2d35dd1b96eab4, 0x477a80d19f91d07d, 0x350b237fa3d468ed],
            },
            Op {
                kind: Kind::Insert,
                dev: 0,
                crash: None,
                r: [0x6967551e3c1e387b, 0xfe15608f5745f245, 0xec8885f608bf5215],
            },
            Op {
                kind: Kind::Settle,
                dev: 2,
                crash: None,
                r: [0x90836765e4a6915, 0x74af5af38ffa6a9e, 0x46220b158acfb968],
            },
            Op {
                kind: Kind::OutEdit,
                dev: 0,
                crash: None,
                r: [0x62c371d9c899d5da, 0x1f6862990561183d, 0xe89ce951263bd26d],
            },
        ],
    };
    let (result, stats, trace) = run_strict(&case, true, true);
    if let Err(fail) = result {
        panic!("{fail}\n{}", trace.join("\n"));
    }
    assert!(
        stats.0.contains_key(REWRITTEN),
        "{REWRITTEN} not reached\n{}",
        trace.join("\n")
    );
    // The whole run, as the random test makes it.
    check_case_strict(&Case::generate(0xe325088dee312fd7));
}

/// I2, strict seed run 19564 (0x17035bf104326fab), shrunk (P1-02k). d1 creates `a.md`,
/// sends it to d0 and trashes it; d0 edits it. d0 then gets, from d2, an update made against
/// a state vector ahead of d0's: it has none of the structs d0 lacks, but it carries d2's
/// whole delete set, which deletes the `live` item of the note's `state` while the `trashed`
/// item that replaced it never comes. The key read as absent, and the entry was left out of
/// d0's snapshot: `a.md` was free in d0's view while the note's file was still there. d0
/// created a new note at `a.md`, and `write_file` of the file's bytes went into the new
/// note. When the trash arrived, d0's edit brought the old note back, the clash renamed it
/// `a 1.md`, and its markers were in both. The model was wrong, not the test: an absent
/// `state` now reads as `live`, so the note keeps `a.md` until the trash arrives, the
/// create is refused and the write goes to the note. The case fails on the code before
/// P1-02k (checked). Since P1-02l the trash adds a `del:` key and replaces no `state`, so
/// no key reads as absent here: the case must still pass, with the create refused.
#[test]
fn absent_state_keeps_a_note_at_its_path() {
    let case = Case {
        seed: 0x17035bf104326fab,
        backends: vec![Backend::Memory, Backend::Colocated, Backend::Memory],
        writers: vec![false, false, true],
        ops: vec![
            op(
                Kind::Create,
                1,
                [0x32a44660d6e5227a, 0x1dbba805ae3005d7, 0x16d0e5cfd35d6d31],
            ),
            op(
                Kind::Send,
                1,
                [0x8bc96ed741daa6a1, 0x78b7372dc2355ecb, 0xb363c87d40574c84],
            ),
            op(
                Kind::Delete,
                1,
                [0x98eedafe377c7a5, 0x456eac181a1df0f0, 0x4e53cd1abeb43ea2],
            ),
            op(
                Kind::Deliver,
                0,
                [0x26c5c94823d30b7, 0xdec8724fe456286e, 0x3af43bacc9d65e0],
            ),
            op(
                Kind::Send,
                1,
                [0x7d21bc851d114c6e, 0xb61212e564f4ed67, 0xf3d8e74b88a094a4],
            ),
            op(
                Kind::Deliver,
                1,
                [0xde0835e2b10b3b06, 0xd22a87ccee21ef4, 0x194f0ae1ee99f07d],
            ),
            op(
                Kind::Insert,
                0,
                [0xf1a3921b47b9280a, 0x6a567434d9b3eb69, 0xfd8988095922e460],
            ),
            op(
                Kind::Send,
                2,
                [0xc8de90d89b0c6d7c, 0x6504914cf964da2f, 0xd64f27adbe9675af],
            ),
            op(
                Kind::Deliver,
                0,
                [0x36b36c1d212f89a2, 0x30573b7bd139003a, 0xaed97cb9d7f58b77],
            ),
            op(
                Kind::Deliver,
                1,
                [0xa154e11c24f20d80, 0x89d531114a0bd759, 0xcf7560369427f796],
            ),
            op(
                Kind::Create,
                0,
                [0x67a10c401f9d330a, 0x827d00ce2f86b7ff, 0x23c338509c602b59],
            ),
            op(
                Kind::WriteFile,
                0,
                [0xf6cb2a48712987c6, 0x16ed6f133b39fb11, 0x6bdf122ef55bda59],
            ),
        ],
    };
    let (result, stats, trace) = run_strict(&case, true, true);
    if let Err(fail) = result {
        panic!("{fail}\n{}", trace.join("\n"));
    }
    for path in ["create AlreadyExists", "warning Resurrected"] {
        assert!(
            stats.0.contains_key(path),
            "{path} not reached\n{}",
            trace.join("\n")
        );
    }
    // The whole run, as the random test makes it.
    check_case_strict(&Case::generate(0x17035bf104326fab));
}

/// P1-02p's Done when: [`absent_state_keeps_a_note_at_its_path`] with d1's delete made a
/// rename of `a.md` to `b.md` (its third word ends in `a1`). d0 gets d2's update made
/// against a state vector ahead of its own, whose delete set deletes the note's `name`
/// while the register that replaced it never comes: the key reads as absent. Before
/// P1-02p the entry was left out of d0's snapshot, `a.md` was free in d0's view while the
/// note's file was there, d0's create of `a.md` made a new note that took the file's bytes,
/// and the marker was in both notes ("doubled: J1v in a.md and b.md on d0", checked). Now
/// the `name` reads as the one d0 read last, so the note keeps `a.md` until the rename
/// arrives, the create is refused and the write goes to the note. The same with d0
/// restarted before the create: the register is remembered in private state (with it in
/// memory only, the run fails as before, checked).
#[test]
fn absent_name_keeps_a_note_at_its_path() {
    for restart in [false, true] {
        let mut ops = vec![
            op(
                Kind::Create,
                1,
                [0x32a44660d6e5227a, 0x1dbba805ae3005d7, 0x16d0e5cfd35d6d31],
            ),
            op(
                Kind::Send,
                1,
                [0x8bc96ed741daa6a1, 0x78b7372dc2355ecb, 0xb363c87d40574c84],
            ),
            op(
                Kind::Rename,
                1,
                [0x98eedafe377c7a5, 0x456eac181a1df0f0, 0x4e53cd1abeb43ea1],
            ),
            op(
                Kind::Deliver,
                0,
                [0x26c5c94823d30b7, 0xdec8724fe456286e, 0x3af43bacc9d65e0],
            ),
            op(
                Kind::Send,
                1,
                [0x7d21bc851d114c6e, 0xb61212e564f4ed67, 0xf3d8e74b88a094a4],
            ),
            op(
                Kind::Deliver,
                1,
                [0xde0835e2b10b3b06, 0xd22a87ccee21ef4, 0x194f0ae1ee99f07d],
            ),
            op(
                Kind::Insert,
                0,
                [0xf1a3921b47b9280a, 0x6a567434d9b3eb69, 0xfd8988095922e460],
            ),
            op(
                Kind::Send,
                2,
                [0xc8de90d89b0c6d7c, 0x6504914cf964da2f, 0xd64f27adbe9675af],
            ),
            op(
                Kind::Deliver,
                0,
                [0x36b36c1d212f89a2, 0x30573b7bd139003a, 0xaed97cb9d7f58b77],
            ),
            op(
                Kind::Deliver,
                1,
                [0xa154e11c24f20d80, 0x89d531114a0bd759, 0xcf7560369427f796],
            ),
            op(
                Kind::Create,
                0,
                [0x67a10c401f9d330a, 0x827d00ce2f86b7ff, 0x23c338509c602b59],
            ),
            op(
                Kind::WriteFile,
                0,
                [0xf6cb2a48712987c6, 0x16ed6f133b39fb11, 0x6bdf122ef55bda59],
            ),
        ];
        if restart {
            ops.insert(10, op(Kind::Restart, 0, [0, 0, 0]));
        }
        let case = Case {
            seed: 0x17035bf104326fab,
            backends: vec![Backend::Memory, Backend::Colocated, Backend::Memory],
            writers: vec![false, false, true],
            ops,
        };
        let (result, stats, trace) = run_strict(&case, true, true);
        if let Err(fail) = result {
            panic!("restart {restart}: {fail}\n{}", trace.join("\n"));
        }
        for path in ["create AlreadyExists", REMEMBERED] {
            assert!(
                stats.0.contains_key(path),
                "restart {restart}: {path} not reached\n{}",
                trace.join("\n")
            );
        }
    }
}

/// P1-02t: the shrunk case of strict run 19474 under a first version of P1-02p's restart
/// check. d1 creates `o/q.png` outside and leaves it for a scan. A delivery to d1 crashes,
/// and the open after the restart scans the file into a new entry. Right after, with no
/// poll in between, d1 deletes `o/q.png` for good. The oracle learned the entry of
/// outside bytes only at a poll, so the delete did not excuse them: "lost: attachment
/// bytes ... written on d1 (to None) are in no file there" (checked). Now it looks up
/// the entry when the device restarts.
#[test]
fn outside_file_deleted_right_after_a_restart() {
    let case = Case {
        seed: 0x25f1bd95cdd5b46b,
        backends: vec![Backend::Memory, Backend::Memory],
        writers: vec![false, false],
        ops: vec![
            op(
                Kind::Create,
                0,
                [0xd274ed0400e799bc, 0x969b7f47137475d7, 0xd1a71af3ed48ebf0],
            ),
            op(
                Kind::Send,
                0,
                [0x540dd10ac619d37c, 0xe42718c0d40c6917, 0x966bdc9b44237ef2],
            ),
            op(
                Kind::Deliver,
                1,
                [0xf39aab882aa264d0, 0x66d270a223eade7d, 0xf1782f228a13b2f9],
            ),
            op(
                Kind::Remove,
                0,
                [0x855a7c754ca244e0, 0x2ac52d73d9828532, 0x7a227a20d21a4939],
            ),
            op(
                Kind::Delete,
                0,
                [0xcc058a61efa6b989, 0x84b17152ef42acc8, 0x391bce59688cbc5b],
            ),
            op(
                Kind::Send,
                0,
                [0x7c9ba67328a04cee, 0x7c01e0183fbda90f, 0xc9511eaa0e45c159],
            ),
            op(
                Kind::OutCreate,
                1,
                [0xe6f7f4e29bb7f94b, 0x969a9441a08335cc, 0x9f6a3c883413dfcb],
            ),
            Op {
                kind: Kind::Deliver,
                dev: 0,
                crash: Some(6),
                r: [0x48836f9c18b72ac2, 0xf99c6494cd30bbb5, 0xd700a12a2e395f2a],
            },
            op(
                Kind::Delete,
                1,
                [0x2f1dd23271abbd3f, 0x3bed6be830012d15, 0xaf37b3fb34a6a0db],
            ),
        ],
    };
    let (result, stats, trace) = run_strict(&case, true, true);
    if let Err(fail) = result {
        panic!("{fail}\n{}", trace.join("\n"));
    }
    for path in ["crash fired", "attachment version deleted"] {
        assert!(
            stats.0.contains_key(path),
            "{path} not reached\n{}",
            trace.join("\n")
        );
    }
}

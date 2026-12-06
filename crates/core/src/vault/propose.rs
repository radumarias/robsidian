//! The agent's proposed edits (docs/design/agent-tools.md): [`propose`] makes one on a
//! copy of the note's document and stores it, [`accept`] merges it into the note,
//! [`reject`] closes it. Only `accept` changes the note.
//!
//! Each flow merges an outside change to the file first, as a read does, and then does
//! its work in one hold of the model lock: the proposal's row, the note's text, the merge
//! and the commit are read and written under that one hold (the advisor's B4).

use std::collections::BTreeSet;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use yrs::{GetString, Text, Transact};

use super::model::Model;
use super::persist::{Row, Source};
use super::proposals::{self, Kind, Record, Stored};
use super::{VaultInner, ops, outside};
use crate::api::{
    DeleteMode, EditHunk, ErrorCode, Event, FileId, FileKind, HunkState, Origin, ProposalId,
    ProposedChange, ProposedEdit, VaultPath,
};
use crate::error::{Error, Result, Target};
use crate::model::client::{self, full_state, text_of};
use crate::model::envelope::canonical_breaks;
use crate::model::proposal::{self as pure, EditError, Replacement};
use crate::model::text::{self, merge_text};
use crate::model::{TEXT_ROOT, utf16_len};

/// At most this many replacements in one call.
pub const MAX_EDITS: usize = 64;
/// At most this many bytes of new text (every `new` and the `append`) in one call.
pub const MAX_NEW_BYTES: usize = 64 * 1024;
/// A note whose text is longer than this many bytes takes no proposal.
pub const MAX_NOTE_BYTES: usize = 1024 * 1024;
/// At most this many hunks in one proposal.
pub const MAX_HUNKS: usize = 256;
/// At most this many characters of summary.
pub const MAX_SUMMARY_CHARS: usize = 500;
/// At most this many open proposals in a vault.
pub const MAX_OPEN_PER_VAULT: usize = 64;
/// At most this many open proposals for one note.
pub const MAX_OPEN_PER_NOTE: usize = 8;
/// At most this many bytes of idempotency key.
pub const MAX_KEY_BYTES: usize = 256;

pub use crate::api::{EditRequest, TextEdit};

/// A tool call's idempotency key. A tool that derives its edits from its own arguments (a
/// tag, a link) gives the hash of those arguments too, so that a replay looks the proposal
/// up by the arguments the model wrote and not by edits made from the note as it is now.
#[derive(Clone, Debug)]
pub(crate) struct CallKey {
    pub(crate) key: String,
    pub(crate) args: Option<[u8; 32]>,
}

impl CallKey {
    pub(crate) fn plain(key: Option<String>) -> Option<Self> {
        key.map(|key| Self { key, args: None })
    }
}

fn out_of_reach() -> Error {
    Error::Denied {
        code: ErrorCode::OutOfReach,
        target: Target::None,
    }
}

/// SHA-256 of a proposal kind's checked arguments, each length-prefixed.
fn hash_parts(domain: &str, parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Sha256::new();
    let mut put = |bytes: &[u8]| {
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    };
    put(domain.as_bytes());
    for p in parts {
        put(p);
    }
    h.finalize().into()
}

fn key_ok(key: Option<&CallKey>) -> Result<()> {
    if key.is_some_and(|k| k.key.is_empty() || k.key.len() > MAX_KEY_BYTES) {
        return Err(invalid(ErrorCode::BadMessage, Vec::new()));
    }
    Ok(())
}

fn invalid(code: ErrorCode, indexes: Vec<u32>) -> Error {
    Error::Invalid {
        code,
        target: Target::Indexes(indexes),
    }
}

fn too_large() -> Error {
    invalid(ErrorCode::EditTooLarge, Vec::new())
}

fn no_proposal() -> Error {
    Error::NotFound {
        code: ErrorCode::Proposal,
        target: Target::None,
    }
}

/// A stored proposal whose hunks do not fit its base text.
fn damaged(_: pure::Unordered) -> Error {
    Error::Corrupt {
        code: ErrorCode::StateStore,
        target: Target::None,
        source: None,
    }
}

fn edit_error(e: EditError) -> Error {
    match e {
        EditError::NotFound(i) => invalid(ErrorCode::EditNotFound, vec![i]),
        EditError::Ambiguous(i) => invalid(ErrorCode::EditAmbiguous, vec![i]),
        EditError::Overlap(a, b) => invalid(ErrorCode::EditOverlap, vec![a, b]),
    }
}

/// The arguments, line breaks made `\n` and sizes checked, and their hash.
struct Args {
    edits: Vec<Replacement>,
    append: String,
    summary: Option<String>,
    hash: [u8; 32],
}

fn check_args(file: FileId, request: EditRequest) -> Result<Args> {
    // Sizes first, before any copy is made: making line breaks `\n` never makes a text
    // longer.
    let new_bytes: usize = request.edits.iter().map(|e| e.new.len()).sum::<usize>()
        + request.append.as_ref().map_or(0, String::len);
    let old_bytes: usize = request.edits.iter().map(|e| e.old.len()).sum();
    if request.edits.len() > MAX_EDITS
        || new_bytes > MAX_NEW_BYTES
        || old_bytes > MAX_NOTE_BYTES
        || request
            .summary
            .as_ref()
            .is_some_and(|s| s.chars().count() > MAX_SUMMARY_CHARS)
    {
        return Err(too_large());
    }
    let edits: Vec<Replacement> = request
        .edits
        .into_iter()
        .map(|e| Replacement {
            old: canonical_breaks(&e.old),
            new: canonical_breaks(&e.new),
        })
        .collect();
    let append = canonical_breaks(request.append.as_deref().unwrap_or(""));
    let summary = request.summary.filter(|s| !s.is_empty());
    if edits.is_empty() && append.is_empty() {
        return Err(invalid(ErrorCode::EditNoChange, Vec::new()));
    }
    let mut h = Sha256::new();
    let mut put = |bytes: &[u8]| {
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    };
    put(b"robsidian/proposal/v1");
    put(file.to_string().as_bytes());
    for e in &edits {
        put(e.old.as_bytes());
        put(e.new.as_bytes());
    }
    put(append.as_bytes());
    put(summary.as_deref().unwrap_or("\u{0}none").as_bytes());
    Ok(Args {
        edits,
        append,
        summary,
        hash: h.finalize().into(),
    })
}

/// The note a proposal for `file` goes to, and its path: a note with a document that is
/// not suspended, at a path agent tools may reach.
fn resolve(m: &Model, file: FileId) -> Result<(FileId, VaultPath)> {
    let target = ops::resolve_for_doc(m, file);
    ops::readable(m, target)?;
    if m.files.get(&target).is_some_and(|r| r.suspended) {
        return Err(outside::not_editable(target));
    }
    let path = ops::entry(m, target)
        .or_else(|_| ops::entry(m, m.resolve(file)))?
        .path;
    if path.is_hidden() {
        return Err(Error::Denied {
            code: ErrorCode::OutOfReach,
            target: Target::None,
        });
    }
    Ok((target, path))
}

/// The note's current text, when it can take an edit.
async fn current_text(m: &mut Model, file: FileId) -> Option<String> {
    let (target, _) = resolve(m, file).ok()?;
    Some(text_of(&m.note(target).await.ok()?.doc))
}

/// The proposal as the API shows it, with stale hunks worked out against the note's text.
async fn view(m: &mut Model, r: &Record) -> ProposedEdit {
    if r.kind != Kind::Edit {
        return whole_view(m, r);
    }
    let accepted = |i: usize| r.states[i] == Stored::Accepted;
    let open: Vec<usize> = (0..r.hunks.len())
        .filter(|&i| r.states[i] == Stored::Open)
        .collect();
    let mut stale = vec![false; r.hunks.len()];
    if r.closed.is_none()
        && !open.is_empty()
        && let Some(current) = current_text(m, r.file_id).await
        && let Ok(b_prime) = pure::apply_hunks(&r.base, &r.hunks, accepted)
    {
        let ranges: Vec<_> = open
            .iter()
            .map(|&i| pure::shifted(&r.hunks, accepted, i))
            .collect();
        for (k, s) in pure::stale(&b_prime, &current, &ranges)
            .into_iter()
            .enumerate()
        {
            stale[open[k]] = s;
        }
    }
    let path = ops::entry(m, ops::resolve_for_doc(m, r.file_id))
        .map_or_else(|_| r.path.clone(), |e| e.path);
    let hunks = r
        .hunks
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let (line, lead) = pure::line_and_lead(&r.base, h.start);
            EditHunk {
                index: u32::try_from(i).unwrap_or(u32::MAX),
                line,
                start: utf16_len(&r.base[..h.start]),
                end: utf16_len(&r.base[..h.end]),
                removed: r.base[h.start..h.end].to_owned(),
                inserted: h.inserted.clone(),
                lead: lead.to_owned(),
                trail: pure::trail(&r.base, h.end).to_owned(),
                state: match r.states[i] {
                    Stored::Open if stale[i] => HunkState::Stale,
                    Stored::Open => HunkState::Open,
                    Stored::Accepted => HunkState::Accepted,
                    Stored::Rejected => HunkState::Rejected,
                },
            }
        })
        .collect();
    ProposedEdit {
        id: r.id,
        file_id: r.file_id,
        path,
        created: r.created,
        summary: r.summary.clone(),
        hunks,
        closed: r.closed.is_some(),
        change: ProposedChange::Edit,
    }
}

/// Where the move a proposal asks for would go, and where the note is now.
fn move_to(r: &Record) -> Option<VaultPath> {
    VaultPath::new(&r.base).ok()
}

/// Whether a create or a move cannot be accepted as it is: the new path is taken, or the
/// note is no longer where the move was proposed from.
fn blocked(m: &Model, r: &Record) -> bool {
    match r.kind {
        Kind::Edit => false,
        Kind::Create => ops::check_free(
            m,
            r.path.parent().as_ref(),
            r.path.file_name(),
            ops::Except::None,
        )
        .is_err(),
        Kind::Move => {
            let Some(to) = move_to(r) else {
                return true;
            };
            let id = m.resolve(r.file_id);
            match ops::entry(m, id) {
                Err(_) => true,
                Ok(e) => {
                    e.path != r.path
                        || ops::check_free(
                            m,
                            to.parent().as_ref(),
                            to.file_name(),
                            ops::Except::File(id),
                        )
                        .is_err()
                }
            }
        }
    }
}

/// A create or a move as the API shows it: no hunks, one state.
fn whole_view(m: &Model, r: &Record) -> ProposedEdit {
    let state = match r.states.first().copied().unwrap_or(Stored::Rejected) {
        Stored::Open if blocked(m, r) => HunkState::Stale,
        Stored::Open => HunkState::Open,
        Stored::Accepted => HunkState::Accepted,
        Stored::Rejected => HunkState::Rejected,
    };
    let (path, change) = if r.kind == Kind::Create {
        (
            r.path.clone(),
            ProposedChange::Create {
                text: r.base.clone(),
                state,
            },
        )
    } else {
        let now = ops::entry(m, m.resolve(r.file_id)).map_or_else(|_| r.path.clone(), |e| e.path);
        (
            now,
            ProposedChange::Move {
                from: r.path.clone(),
                to: move_to(r).unwrap_or_else(|| r.path.clone()),
                state,
            },
        )
    };
    ProposedEdit {
        id: r.id,
        file_id: r.file_id,
        path,
        created: r.created,
        summary: r.summary.clone(),
        hunks: Vec::new(),
        closed: r.closed.is_some(),
        change,
    }
}

async fn load(m: &Model, id: ProposalId) -> Result<Option<Record>> {
    m.state.read(move |conn| proposals::load(conn, id)).await
}

/// The proposal a key made before: the same proposal for the same arguments, an error
/// for others.
async fn replayed(
    m: &mut Model,
    key: Option<&str>,
    hash: &[u8; 32],
) -> Result<Option<ProposedEdit>> {
    let Some(key) = key.map(str::to_owned) else {
        return Ok(None);
    };
    let Some(found) = m
        .state
        .read(move |conn| proposals::by_key(conn, &key))
        .await?
    else {
        return Ok(None);
    };
    if &found.args != hash {
        return Err(invalid(ErrorCode::KeyReused, Vec::new()));
    }
    Ok(Some(view(m, &found).await))
}

/// `vault_propose_edit`: the edit made on a copy of the note's document, stored as a
/// proposal. The note, its file, its sessions and the index are not changed, apart from
/// the outside-change merge any read makes first.
pub(crate) async fn propose(
    cx: &Arc<VaultInner>,
    file: FileId,
    request: EditRequest,
    key: Option<CallKey>,
) -> Result<ProposedEdit> {
    let args = check_args(file, request)?;
    key_ok(key.as_ref())?;
    let hash = key.as_ref().and_then(|k| k.args).unwrap_or(args.hash);
    let key = key.map(|k| k.key);
    let target = {
        let mut m = cx.lock_model().await;
        if let Some(found) = replayed(&mut m, key.as_deref(), &hash).await? {
            return Ok(found);
        }
        resolve(&m, file)?.0
    };
    if cx.caps.external_writers {
        super::scan::merge_with_fetch(cx, target, Source::Disk).await?;
    }
    let mut m = cx.lock_model().await;
    cx.check_writable(&m)?;
    if let Some(found) = replayed(&mut m, key.as_deref(), &hash).await? {
        return Ok(found);
    }
    let (target, path) = resolve(&m, file)?;
    let track = &m.track.proposals;
    if track.open.len() >= MAX_OPEN_PER_VAULT
        || track.open_for(target, |f| ops::resolve_for_doc(&m, f)) >= MAX_OPEN_PER_NOTE
    {
        return Err(Error::Denied {
            code: ErrorCode::TooManyProposals,
            target: Target::None,
        });
    }
    let state = full_state(&m.note(target).await?.doc);
    // The copy: the note's whole state in a new document with a fresh client id and its own
    // guid. Never `Doc::clone`, which is a second handle to the same store.
    let copy = client::load(cx.env(), "proposal", [state.as_slice()])?;
    let base = text_of(&copy);
    if base.len() > MAX_NOTE_BYTES {
        return Err(too_large());
    }
    let ranges = pure::locate(&base, &args.edits).map_err(edit_error)?;
    {
        let root = copy.get_or_insert_text(TEXT_ROOT);
        let mut txn = copy.transact_mut();
        let mut order: Vec<usize> = (0..ranges.len()).collect();
        order.sort_by_key(|&i| core::cmp::Reverse(ranges[i].start));
        for i in order {
            let at = utf16_len(&base[..ranges[i].start]);
            root.remove_range(&mut txn, at, utf16_len(&args.edits[i].old));
            root.insert(&mut txn, at, &args.edits[i].new);
        }
        let now = root.get_string(&txn);
        let tail = pure::appended(&now, &args.append);
        if !tail.is_empty() {
            let end = root.len(&txn);
            root.insert(&mut txn, end, &tail);
        }
    }
    let proposed = text_of(&copy);
    drop(copy);
    if proposed == base {
        return Err(invalid(ErrorCode::EditNoChange, Vec::new()));
    }
    let hunks = pure::hunks(&base, &proposed);
    if hunks.len() > MAX_HUNKS {
        return Err(too_large());
    }
    let record = Record {
        id: ProposalId::generate(cx.env()),
        kind: Kind::Edit,
        key,
        args: hash,
        file_id: target,
        path,
        created: cx.env().now(),
        summary: args.summary,
        base,
        states: vec![Stored::Open; hunks.len()],
        hunks,
        closed: None,
    };
    m.commit(vec![Row::PutProposal(Box::new(record.clone()))])
        .await?;
    cx.emit(&Event::ProposalChanged {
        id: record.id,
        file_id: target,
    });
    Ok(view(&mut m, &record).await)
}

/// The proposal a key made before, looked up by the hash of the tool's own arguments: the
/// same proposal for the same arguments, `keyReused` for others, `None` for a new key.
#[cfg(feature = "agent")]
pub(crate) async fn replay(
    cx: &Arc<VaultInner>,
    key: &str,
    args: [u8; 32],
) -> Result<Option<ProposedEdit>> {
    let mut m = cx.lock_model().await;
    replayed(&mut m, Some(key), &args).await
}

/// A note's path and text for an agent tool: the note a path argument names must be
/// readable, in reach and held as text; the text is read as any read does, after an outside
/// change is merged.
#[cfg(feature = "agent")]
pub(crate) async fn read_in_reach(
    cx: &Arc<VaultInner>,
    file: FileId,
) -> Result<(VaultPath, String)> {
    {
        let m = cx.lock_model().await;
        resolve(&m, file)?;
    }
    let text = ops::read_text(cx, file).await?;
    // The path after the merge: a note that moved into a hidden folder meanwhile is out of
    // reach.
    let m = cx.lock_model().await;
    let path = resolve(&m, file)?.1;
    Ok((path, text))
}

/// Checks the summary and the cap on open proposals in the vault.
fn check_summary(summary: Option<String>) -> Result<Option<String>> {
    if summary
        .as_ref()
        .is_some_and(|s| s.chars().count() > MAX_SUMMARY_CHARS)
    {
        return Err(too_large());
    }
    Ok(summary.filter(|s| !s.is_empty()))
}

fn vault_full(m: &Model) -> Result<()> {
    if m.track.proposals.open.len() >= MAX_OPEN_PER_VAULT {
        return Err(Error::Denied {
            code: ErrorCode::TooManyProposals,
            target: Target::None,
        });
    }
    Ok(())
}

/// A proposal of a whole change (a create or a move): one pseudo-hunk holds its state.
#[allow(clippy::too_many_arguments, reason = "the row's fields")]
fn whole_record(
    cx: &Arc<VaultInner>,
    kind: Kind,
    key: Option<String>,
    args: [u8; 32],
    file_id: FileId,
    path: VaultPath,
    summary: Option<String>,
    base: String,
) -> Record {
    Record {
        id: ProposalId::generate(cx.env()),
        kind,
        key,
        args,
        file_id,
        path,
        created: cx.env().now(),
        summary,
        base,
        hunks: vec![pure::Hunk {
            start: 0,
            end: 0,
            inserted: String::new(),
        }],
        states: vec![Stored::Open],
        closed: None,
    }
}

/// `vault_create_note`: a new note, stored as a proposal. Nothing is created until the
/// user accepts.
pub(crate) async fn propose_create(
    cx: &Arc<VaultInner>,
    path: VaultPath,
    text: String,
    summary: Option<String>,
    key: Option<CallKey>,
) -> Result<ProposedEdit> {
    if path.is_hidden() {
        return Err(out_of_reach());
    }
    if !path.is_note() {
        return Err(Error::Invalid {
            code: ErrorCode::NotANote,
            target: Target::Path(path),
        });
    }
    if text.len() > MAX_NEW_BYTES {
        return Err(too_large());
    }
    let summary = check_summary(summary)?;
    key_ok(key.as_ref())?;
    let text = canonical_breaks(&text);
    let hash = key.as_ref().and_then(|k| k.args).unwrap_or_else(|| {
        hash_parts(
            "robsidian/proposal/create/v1",
            &[
                path.as_str().as_bytes(),
                text.as_bytes(),
                summary.as_deref().unwrap_or("\u{0}none").as_bytes(),
            ],
        )
    });
    let key = key.map(|k| k.key);
    let mut m = cx.lock_model().await;
    if let Some(found) = replayed(&mut m, key.as_deref(), &hash).await? {
        return Ok(found);
    }
    cx.check_writable(&m)?;
    ops::check_free(
        &m,
        path.parent().as_ref(),
        path.file_name(),
        ops::Except::None,
    )?;
    vault_full(&m)?;
    let record = whole_record(
        cx,
        Kind::Create,
        key,
        hash,
        // The note does not exist yet: the row names no file.
        FileId::generate(cx.env()),
        path,
        summary,
        text,
    );
    m.commit(vec![Row::PutProposal(Box::new(record.clone()))])
        .await?;
    cx.emit(&Event::ProposalChanged {
        id: record.id,
        file_id: record.file_id,
    });
    Ok(view(&mut m, &record).await)
}

/// `vault_move_note`: a move of one note, stored as a proposal. The note stays where it
/// is until the user accepts.
pub(crate) async fn propose_move(
    cx: &Arc<VaultInner>,
    file: FileId,
    to: VaultPath,
    summary: Option<String>,
    key: Option<CallKey>,
) -> Result<ProposedEdit> {
    if to.is_hidden() {
        return Err(out_of_reach());
    }
    if !to.is_note() {
        return Err(Error::Invalid {
            code: ErrorCode::NotANote,
            target: Target::Path(to),
        });
    }
    let summary = check_summary(summary)?;
    key_ok(key.as_ref())?;
    let hash = key.as_ref().and_then(|k| k.args).unwrap_or_else(|| {
        hash_parts(
            "robsidian/proposal/move/v1",
            &[
                file.to_string().as_bytes(),
                to.as_str().as_bytes(),
                summary.as_deref().unwrap_or("\u{0}none").as_bytes(),
            ],
        )
    });
    let key = key.map(|k| k.key);
    let mut m = cx.lock_model().await;
    if let Some(found) = replayed(&mut m, key.as_deref(), &hash).await? {
        return Ok(found);
    }
    cx.check_writable(&m)?;
    let id = m.resolve(file);
    let entry = ops::entry(&m, id)?;
    if entry.kind != FileKind::Note {
        return Err(Error::Invalid {
            code: ErrorCode::NotANote,
            target: Target::File(id),
        });
    }
    if entry.path.is_hidden() {
        return Err(out_of_reach());
    }
    if entry.path == to {
        return Err(invalid(ErrorCode::EditNoChange, Vec::new()));
    }
    ops::check_free(
        &m,
        to.parent().as_ref(),
        to.file_name(),
        ops::Except::File(id),
    )?;
    vault_full(&m)?;
    if m.track
        .proposals
        .open_for(id, |f| ops::resolve_for_doc(&m, f))
        >= MAX_OPEN_PER_NOTE
    {
        return Err(Error::Denied {
            code: ErrorCode::TooManyProposals,
            target: Target::None,
        });
    }
    let record = whole_record(
        cx,
        Kind::Move,
        key,
        hash,
        id,
        entry.path,
        summary,
        to.as_str().to_owned(),
    );
    m.commit(vec![Row::PutProposal(Box::new(record.clone()))])
        .await?;
    cx.emit(&Event::ProposalChanged {
        id: record.id,
        file_id: id,
    });
    Ok(view(&mut m, &record).await)
}

/// Accepts a create or a move: the note is made (or moved) through the vault's own path,
/// and the proposal's new state is committed in the same transaction. All or nothing. A
/// path taken, or a source that moved since, refuses with `proposalStale` and writes
/// nothing.
async fn accept_whole(
    cx: &Arc<VaultInner>,
    id: ProposalId,
    chosen: Option<Vec<u32>>,
) -> Result<ProposedEdit> {
    let mut m = cx.lock_model().await;
    cx.check_writable(&m)?;
    let r = load(&m, id).await?.ok_or_else(no_proposal)?;
    if r.closed.is_some() {
        return Ok(view(&mut m, &r).await);
    }
    // The one decision is hunk 0.
    if let Some(list) = &chosen {
        if list.iter().any(|&i| i != 0) {
            return Err(invalid(ErrorCode::BadMessage, Vec::new()));
        }
        if list.is_empty() {
            return Ok(view(&mut m, &r).await);
        }
    }
    let stale = || Error::Conflict {
        code: ErrorCode::ProposalStale,
        target: Target::Indexes(vec![0]),
    };
    let record = vec![Row::ProposalStates {
        id,
        states: vec![(0, Stored::Accepted)],
        closed: Some(cx.env().now()),
    }];
    match r.kind {
        Kind::Create => {
            if blocked(&m, &r) {
                return Err(stale());
            }
            ops::create_note(
                cx,
                &mut m,
                r.path.clone(),
                r.base.clone(),
                ops::Via::accepted(record),
            )
            .await?;
        }
        Kind::Move => {
            let file = m.resolve(r.file_id);
            let entry = ops::entry(&m, file)?;
            if entry.path.is_hidden() {
                return Err(out_of_reach());
            }
            let to = move_to(&r).ok_or_else(damaged_row)?;
            if blocked(&m, &r) {
                return Err(stale());
            }
            ops::rename(cx, &mut m, file, to, true, ops::Via::accepted(record)).await?;
        }
        Kind::Edit => return Err(damaged_row()),
    }
    cx.emit(&Event::ProposalChanged {
        id,
        file_id: r.file_id,
    });
    let r = load(&m, id).await?.ok_or_else(no_proposal)?;
    Ok(view(&mut m, &r).await)
}

fn damaged_row() -> Error {
    Error::Corrupt {
        code: ErrorCode::StateStore,
        target: Target::None,
        source: None,
    }
}

/// Accepts the hunks in `chosen` that are still open, or every open hunk. The note's text
/// `C` is merged with `T`, the base with the accepted and the chosen hunks applied, against
/// `B'`, the base with the accepted hunks applied. When `C` is `B'`, the hunks are applied
/// as they are. All or nothing: one stale hunk refuses the whole call.
pub(crate) async fn accept(
    cx: &Arc<VaultInner>,
    id: ProposalId,
    chosen: Option<Vec<u32>>,
) -> Result<ProposedEdit> {
    let kind = {
        let m = cx.lock_model().await;
        load(&m, id).await?.ok_or_else(no_proposal)?.kind
    };
    if kind != Kind::Edit {
        return accept_whole(cx, id, chosen).await;
    }
    let file = {
        let mut m = cx.lock_model().await;
        let r = load(&m, id).await?.ok_or_else(no_proposal)?;
        if r.closed.is_some() {
            return Ok(view(&mut m, &r).await);
        }
        resolve(&m, r.file_id)?.0
    };
    if cx.caps.external_writers {
        super::scan::merge_with_fetch(cx, file, Source::Disk).await?;
    }
    // One hold from here: the row read again, the note's text, the merge and the commit.
    let mut m = cx.lock_model().await;
    cx.check_writable(&m)?;
    let r = load(&m, id).await?.ok_or_else(no_proposal)?;
    if r.closed.is_some() {
        return Ok(view(&mut m, &r).await);
    }
    let (target, _) = resolve(&m, r.file_id)?;
    let open: BTreeSet<usize> = (0..r.hunks.len())
        .filter(|&i| r.states[i] == Stored::Open)
        .collect();
    let chosen: BTreeSet<usize> = match chosen {
        None => open.clone(),
        Some(list) => {
            let list: Vec<usize> = list
                .into_iter()
                .map(|i| usize::try_from(i).unwrap_or(usize::MAX))
                .collect();
            if list.iter().any(|&i| i >= r.hunks.len()) {
                return Err(invalid(ErrorCode::BadMessage, Vec::new()));
            }
            list.into_iter().filter(|i| open.contains(i)).collect()
        }
    };
    if chosen.is_empty() {
        return Ok(view(&mut m, &r).await);
    }
    let current = text_of(&m.note(target).await?.doc);
    let apply = merge_into(&r, &chosen, &current)?;
    let (_, commit) = m
        .change_note(target, Source::Agent, |root, txn| {
            text::apply_hunks(root, txn, &current, &apply)
        })
        .await?;
    let changed = commit.is_some();
    let still_open = open.iter().any(|i| !chosen.contains(i));
    let mut rows: Vec<Row> = commit.into_iter().map(Row::Commit).collect();
    rows.push(Row::ProposalStates {
        id,
        states: indexes(&chosen.iter().copied().collect::<Vec<_>>())
            .into_iter()
            .map(|i| (i, Stored::Accepted))
            .collect(),
        closed: (!still_open).then(|| cx.env().now()),
    });
    m.commit(rows).await?;
    if changed {
        after_accept(cx, &mut m, target).await?;
    }
    cx.emit(&Event::ProposalChanged {
        id,
        file_id: r.file_id,
    });
    let r = load(&m, id).await?.ok_or_else(no_proposal)?;
    Ok(view(&mut m, &r).await)
}

/// The hunks that put the chosen ones into the note's text `current`, in its offsets.
fn merge_into(r: &Record, chosen: &BTreeSet<usize>, current: &str) -> Result<Vec<text::Hunk>> {
    let accepted = |i: usize| r.states[i] == Stored::Accepted;
    let b_prime = pure::apply_hunks(&r.base, &r.hunks, accepted).map_err(damaged)?;
    let stale_error = |set: &[usize]| Error::Conflict {
        code: ErrorCode::ProposalStale,
        target: Target::Indexes(indexes(set)),
    };
    let list: Vec<usize> = chosen.iter().copied().collect();
    let ranges: Vec<_> = list
        .iter()
        .map(|&i| pure::shifted(&r.hunks, accepted, i))
        .collect();
    if current == b_prime {
        return Ok(list
            .iter()
            .zip(&ranges)
            .map(|(&i, range)| {
                text::Hunk::replace(range.start, range.end, r.hunks[i].inserted.clone())
            })
            .collect());
    }
    let t = pure::apply_hunks(&r.base, &r.hunks, |i| accepted(i) || chosen.contains(&i))
        .map_err(damaged)?;
    merge_text(&b_prime, current, &t).map_err(|_| {
        // The merge decides. The quick rule only names the hunks in the error.
        let stale: Vec<usize> = pure::stale(&b_prime, current, &ranges)
            .into_iter()
            .zip(&list)
            .filter_map(|(s, &i)| s.then_some(i))
            .collect();
        stale_error(if stale.is_empty() { &list } else { &stale })
    })
}

fn indexes(set: &[usize]) -> Vec<u32> {
    set.iter()
        .map(|&i| u32::try_from(i).unwrap_or(u32::MAX))
        .collect()
}

/// After an accept changed the note: the event, the index, the write.
async fn after_accept(cx: &Arc<VaultInner>, m: &mut Model, target: FileId) -> Result<()> {
    cx.emit(&crate::api::Event::FileChanged {
        id: target,
        origin: Origin::Agent,
    });
    let gone = m
        .vault
        .snapshot
        .files
        .get(&target)
        .is_some_and(crate::model::vaultdoc::FileRec::has_deletes);
    if gone || m.vault.view.merged_into.contains_key(&target) {
        super::after::after_change(cx, m, Origin::Agent).await?;
    } else if let Err(error) = super::indexing::sync(cx, m).await {
        cx.warn(&error);
    }
    cx.arm_flush();
    Ok(())
}

/// Rejects every hunk still open and closes the proposal. The note is not touched.
pub(crate) async fn reject(cx: &Arc<VaultInner>, id: ProposalId) -> Result<ProposedEdit> {
    let mut m = cx.lock_model().await;
    cx.check_writable(&m)?;
    let r = load(&m, id).await?.ok_or_else(no_proposal)?;
    if r.closed.is_none() {
        let states = (0..r.hunks.len())
            .filter(|&i| r.states[i] == Stored::Open)
            .map(|i| (u32::try_from(i).unwrap_or(u32::MAX), Stored::Rejected))
            .collect();
        m.commit(vec![Row::ProposalStates {
            id,
            states,
            closed: Some(cx.env().now()),
        }])
        .await?;
        cx.emit(&Event::ProposalChanged {
            id,
            file_id: r.file_id,
        });
    }
    let r = load(&m, id).await?.ok_or_else(no_proposal)?;
    Ok(view(&mut m, &r).await)
}

/// One proposal.
pub(crate) async fn get(cx: &Arc<VaultInner>, id: ProposalId) -> Result<ProposedEdit> {
    let mut m = cx.lock_model().await;
    let r = load(&m, id).await?.ok_or_else(no_proposal)?;
    Ok(view(&mut m, &r).await)
}

/// Every proposal, or one note's, oldest first.
pub(crate) async fn list(cx: &Arc<VaultInner>, file: Option<FileId>) -> Result<Vec<ProposedEdit>> {
    let mut m = cx.lock_model().await;
    let file = file.map(|f| ops::resolve_for_doc(&m, f));
    let ids = m.state.read(proposals::ids).await?;
    let mut out = Vec::with_capacity(ids.len());
    for (id, stored) in ids {
        // Compared resolved: a twin merge after the proposal leaves its stored id on the
        // member.
        if file.is_some_and(|f| ops::resolve_for_doc(&m, stored) != f) {
            continue;
        }
        if let Some(r) = load(&m, id).await? {
            out.push(view(&mut m, &r).await);
        }
    }
    Ok(out)
}

/// Removes the proposals of notes deleted for good, with their texts (the advisor's B2):
/// a note the user deleted for good does not live on in private state. Run after every
/// change of the view. The first run after open also removes proposals closed more than a
/// week ago.
pub(crate) async fn purge_deleted(m: &mut Model) -> Result<()> {
    if let Some(before) = m.track.proposals.prune {
        m.commit(vec![Row::PruneProposals(before)]).await?;
        m.track.proposals.prune = None;
    }
    if m.track.proposals.files.is_empty() {
        return Ok(());
    }
    let dead = |m: &Model, id: FileId| m.vault.view.dead.get(&id) == Some(&DeleteMode::Permanent);
    let gone: Vec<FileId> = m
        .track
        .proposals
        .files
        .iter()
        .copied()
        .filter(|&f| {
            !m.vault.snapshot.files.contains_key(&f) || dead(m, f) || dead(m, m.resolve(f))
        })
        .collect();
    if gone.is_empty() {
        return Ok(());
    }
    m.commit(vec![Row::PurgeProposals(gone)]).await.map(|_| ())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;
    use crate::api::Timestamp;

    /// A stored proposal of `base` to `proposed`, every hunk open.
    pub(super) fn record(base: &str, proposed: &str) -> Record {
        let hunks = pure::hunks(base, proposed);
        Record {
            id: ProposalId::parse("6f1c0b9f-6a2e-4d0e-9a51-2c7f3e8b1d44").unwrap(),
            kind: Kind::Edit,
            key: None,
            args: [0; 32],
            file_id: FileId::parse("0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44").unwrap(),
            path: VaultPath::new("a.md").unwrap(),
            created: Timestamp::from_millis(0),
            summary: None,
            base: base.to_owned(),
            states: vec![Stored::Open; hunks.len()],
            hunks,
            closed: None,
        }
    }

    /// Accepts `chosen` into `current` as `accept` does, and marks them accepted.
    pub(super) fn accept_into(r: &mut Record, chosen: &[usize], current: &str) -> Result<String> {
        let set: BTreeSet<usize> = chosen.iter().copied().collect();
        let apply = merge_into(r, &set, current)?;
        for &i in chosen {
            r.states[i] = Stored::Accepted;
        }
        Ok(text::merged_string(current, &apply))
    }

    /// The advisor's B3 (review 2): a user edit inside a hunk accepted before is a change
    /// on the note's side only. Accepting the rest keeps it.
    #[test]
    fn a_user_edit_inside_an_accepted_hunk_survives_the_next_accept() {
        let base = "a\nb\nc\n";
        let mut r = record(base, "A\nb\nC\n");
        assert_eq!(r.hunks.len(), 2);
        let after_first = accept_into(&mut r, &[0], base).unwrap();
        assert_eq!(after_first, "A\nb\nc\n");
        // The user edits the line hunk 0 wrote.
        let edited = "AX\nb\nc\n";
        assert_eq!(accept_into(&mut r, &[1], edited).unwrap(), "AX\nb\nC\n");
    }

    /// In the other order: the second hunk first, then the first, with a user edit in
    /// between on a line no hunk touches.
    #[test]
    fn hunks_accepted_in_reverse_order_with_an_edit_elsewhere() {
        let base = "a\nb\nc\nd\n";
        let mut r = record(base, "A\nb\nC\nd\n");
        let one = accept_into(&mut r, &[1], base).unwrap();
        assert_eq!(one, "a\nb\nC\nd\n");
        let edited = "a\nb\nC\nD\n";
        assert_eq!(accept_into(&mut r, &[0], edited).unwrap(), "A\nb\nC\nD\n");
    }

    /// A user edit on the line a chosen hunk replaces refuses, naming that hunk.
    #[test]
    fn a_user_edit_on_a_chosen_hunk_is_stale_with_its_index() {
        let base = "a\nb\nc\n";
        let mut r = record(base, "A\nb\nC\n");
        accept_into(&mut r, &[0], base).unwrap();
        let err = accept_into(&mut r, &[1], "A\nb\ncc\n").unwrap_err();
        assert_eq!(err.code(), ErrorCode::ProposalStale);
        assert!(matches!(
            err,
            Error::Conflict { target: Target::Indexes(ref i), .. } if i == &[1]
        ));
        assert_eq!(r.states[1], Stored::Open);
    }

    /// Damaged hunks are an error, not a panic.
    #[test]
    fn damaged_hunks_are_corrupt() {
        let mut r = record("a\nb\n", "A\nB\n");
        r.hunks.swap(0, 1);
        let err = accept_into(&mut r, &[0], "a\nb\n").unwrap_err();
        assert_eq!(err.code(), ErrorCode::StateStore);
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
#[allow(clippy::unwrap_used, reason = "tests")]
mod props {
    use proptest::prelude::*;

    use super::tests::{accept_into, record};
    use crate::model::proposal::props::text;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        /// The advisor's B3 (review 2): on a note nobody else edits, the hunks accepted in
        /// any grouping and any order are never stale, and end at the proposed text.
        #[test]
        fn any_grouping_in_any_order_ends_at_the_proposed_text(
            base in text(),
            proposed in text(),
            groups in prop::collection::vec(0usize..4, 1..16),
            order in Just(vec![0usize, 1, 2, 3]).prop_shuffle(),
        ) {
            let mut r = record(&base, &proposed);
            let mut current = base.clone();
            for g in order {
                let chosen: Vec<usize> = (0..r.hunks.len())
                    .filter(|i| groups[i % groups.len()] == g)
                    .collect();
                if chosen.is_empty() {
                    continue;
                }
                let next = accept_into(&mut r, &chosen, &current);
                prop_assert!(next.is_ok(), "stale: {:?}", next.err());
                current = next.unwrap();
            }
            prop_assert_eq!(current, proposed);
        }
    }
}

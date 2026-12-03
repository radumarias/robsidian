//! Document sessions (P1-05a): one editor's live binding to one note document.
//!
//! The editor keeps a `yjs` document and the core a `yrs` document; they exchange Yjs v1
//! updates (core-api.md, "Document sessions"). A session is a listener on the note's
//! signals ([`NoteSignal`]); its event stream turns them into [`DocEvent`]s as it is read,
//! so a session runs no task of its own:
//!
//! - an update the session's own editor made is not echoed back to it;
//! - every other committed update (another session on the same note, an outside change, a
//!   received update, a repair) is forwarded with its origin, and a run of updates with one
//!   origin is merged into one;
//! - after a reload from state, a lineage change or a move to another document (a merged
//!   id), the session sends a [`DocEvent::Reset`] with a fresh snapshot, and the editor
//!   resyncs (same lineage) or rebuilds (another lineage).
//!
//! Signals are sent while the vault's model lock is held, right after their commit, so a
//! session's events are in commit order and none is lost between the snapshot and the
//! first event: the listener is registered under the same lock the snapshot is read under.
//! Updates are merged over whatever is queued when the stream is read, so a reader that
//! falls behind gets fewer, larger updates.

use core::pin::Pin;
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::{Context, Poll};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, Weak};

use futures_core::Stream;
use yrs::updates::decoder::Decode;
use yrs::updates::encoder::Encode;
use yrs::{ReadTxn, Transact, Update};

use super::model::{Model, NoteSignal};
use super::{Vault, VaultInner, lock, ops};
use crate::api::{DocEvent, DocSnapshot, ErrorCode, FileId, LineageId, Origin, SessionId};
use crate::env::BoxFuture;
use crate::error::{Error, Result, Target};
use crate::model::client::{full_state, merge};

/// What a session's editor was last told: the document it is on and that document's
/// lineage.
struct Binding {
    /// The note document the session listens to (a merged loser's, until the keeper's
    /// arrives).
    doc: FileId,
    /// The id the editor knows the note by: the keeper once an id was replaced.
    file: FileId,
    lineage: LineageId,
}

/// What a session and its event streams share.
struct Shared {
    vault: Weak<VaultInner>,
    session: SessionId,
    /// The id the session was opened with.
    file_id: FileId,
    binding: Mutex<Binding>,
    /// The session's listener on its note. Also used to move it to another document and
    /// to ask itself for a `Reset`.
    signals: async_channel::Sender<NoteSignal>,
    signal_rx: async_channel::Receiver<NoteSignal>,
    /// Events made from signals and not read yet.
    buffer: Mutex<VecDeque<DocEvent>>,
    ended: AtomicBool,
}

impl Shared {
    fn end(&self) {
        self.ended.store(true, Ordering::SeqCst);
        self.signals.close();
        lock(&self.buffer).clear();
    }

    /// The session was closed, or its vault was.
    fn ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
            || self
                .vault
                .upgrade()
                .is_none_or(|cx| cx.check_open().is_err())
    }

    /// The next event: from the buffer, or made from the next signals.
    async fn next(&self) -> Option<DocEvent> {
        loop {
            if self.ended() {
                return None;
            }
            if let Some(event) = lock(&self.buffer).pop_front() {
                return Some(event);
            }
            let first = self.signal_rx.recv().await.ok()?;
            let mut batch = vec![first];
            while let Ok(more) = self.signal_rx.try_recv() {
                batch.push(more);
            }
            let events = self.convert(batch).await?;
            if self.ended() {
                return None;
            }
            lock(&self.buffer).extend(events);
        }
    }

    /// Turns signals into events. `None` once the vault is gone.
    async fn convert(&self, batch: Vec<NoteSignal>) -> Option<Vec<DocEvent>> {
        let file = lock(&self.binding).file;
        let mut events: Vec<DocEvent> = Vec::new();
        // `Some(true)`: always send a `Reset`; `Some(false)`: only when the binding changed.
        let mut resync: Option<bool> = None;
        for signal in batch {
            match signal {
                NoteSignal::Update { by, .. } if by == Some(self.session) => {}
                NoteSignal::Update { update, origin, .. } => {
                    push_update(&mut events, file, update, origin);
                }
                NoteSignal::Reloaded { .. } => resync = Some(true),
                NoteSignal::Retarget => resync = Some(resync.unwrap_or(false)),
            }
        }
        if let Some(force) = resync {
            let cx = self.vault.upgrade()?;
            let mut m = cx.lock_model().await;
            // A note that cannot be loaded any more (deleted for good) keeps its session
            // until the editor closes it; there is nothing to resync to.
            if let Ok(Some(snapshot)) = self.rebind(&mut m, force).await {
                // The snapshot holds every update committed before it.
                events.clear();
                events.push(DocEvent::Reset { snapshot });
            }
        }
        Some(events)
    }

    /// Checks which document the session belongs on. Returns a snapshot to send as a
    /// `Reset` when `force` is set or the document or its lineage changed.
    async fn rebind(&self, m: &mut Model, force: bool) -> Result<Option<DocSnapshot>> {
        let target = ops::resolve_for_doc(m, self.file_id);
        let lineage = m.note(target).await?.lineage;
        let (doc, told) = {
            let b = lock(&self.binding);
            (b.doc, b.lineage)
        };
        if !force && target == doc && lineage == told {
            return Ok(None);
        }
        if self.ended() {
            return Ok(None);
        }
        if target != doc {
            if let Some(list) = m.listeners.get_mut(&doc) {
                list.retain(|tx| !tx.same_channel(&self.signals));
            }
            let list = m.listeners.entry(target).or_default();
            if !list.iter().any(|tx| tx.same_channel(&self.signals)) {
                list.push(self.signals.clone());
            }
        }
        let file = m.resolve(self.file_id);
        if !force && lineage == told {
            // The same document under a new key (the join's R0 keeps the joiner's document
            // under the shared id): the editor's document is right as it is, and
            // `FileIdReplaced` tells the client the new id.
            *lock(&self.binding) = Binding {
                doc: target,
                file,
                lineage,
            };
            return Ok(None);
        }
        let snapshot = snapshot(m, self.session, file, target).await?;
        *lock(&self.binding) = Binding {
            doc: target,
            file,
            lineage: snapshot.lineage,
        };
        Ok(Some(snapshot))
    }
}

/// One editor's session on one note. The editor keeps a `yjs` document and the core a
/// `yrs` document; they exchange Yjs v1 updates. Made by [`Vault::open_doc`].
///
/// Dropping the session ends it, as [`DocSession::close`] does.
pub struct DocSession {
    vault: Vault,
    id: SessionId,
    file_id: FileId,
    shared: Arc<Shared>,
    /// One `apply_update` at a time, in the order the calls began, so one session's
    /// updates are applied in order (worker-protocol.md, ordering rule 4).
    applying: Turns,
    /// Updates waiting for their turn. Whoever gets the turn applies every one waiting,
    /// merged, in one commit (a group commit), and answers each.
    waiting: Mutex<Vec<Queued>>,
}

/// An update waiting in [`DocSession::waiting`], with where its answer goes.
struct Queued {
    lineage: LineageId,
    update: Vec<u8>,
    answer: async_channel::Sender<Result<()>>,
}

/// The same error again, for each update of a group (`Error` is not `Clone`: its sources
/// are kept as their text).
fn copy_of(error: &Error) -> Error {
    let source = |s: &Option<crate::error::BoxError>| {
        s.as_ref()
            .map(|s| -> crate::error::BoxError { s.to_string().into() })
    };
    match error {
        Error::NotFound { code, target } => Error::NotFound {
            code: *code,
            target: target.clone(),
        },
        Error::AlreadyExists { code, target } => Error::AlreadyExists {
            code: *code,
            target: target.clone(),
        },
        Error::Invalid { code, target } => Error::Invalid {
            code: *code,
            target: target.clone(),
        },
        Error::Conflict { code, target } => Error::Conflict {
            code: *code,
            target: target.clone(),
        },
        Error::Unsupported { code } => Error::Unsupported { code: *code },
        Error::Denied { code, target } => Error::Denied {
            code: *code,
            target: target.clone(),
        },
        Error::Closed => Error::Closed,
        Error::Busy => Error::Busy,
        Error::Interrupted { code } => Error::Interrupted { code: *code },
        Error::Cancelled => Error::Cancelled,
        Error::Storage {
            code,
            target,
            source: s,
        } => Error::Storage {
            code: *code,
            target: target.clone(),
            source: source(s),
        },
        Error::Corrupt {
            code,
            target,
            source: s,
        } => Error::Corrupt {
            code: *code,
            target: target.clone(),
            source: source(s),
        },
        Error::Internal { code, source: s } => Error::Internal {
            code: *code,
            source: source(s),
        },
    }
}

/// Turns taken strictly in the order they were asked for. `async_lock::Mutex` is not
/// enough: on Wasm it has no starvation guard, so a waiter woken by an unlock can lose the
/// lock to a newer caller and go to the back of the line. An editor sends each edit at once,
/// without waiting for the reply before (P1-15a), so several updates of one session wait
/// here together and must not overtake each other.
#[derive(Default)]
struct Turns {
    state: Mutex<TurnState>,
}

#[derive(Default)]
struct TurnState {
    busy: bool,
    /// Callers waiting, oldest first. A send hands the turn over.
    queue: VecDeque<async_channel::Sender<()>>,
}

impl Turns {
    /// Waits for this caller's turn. Dropping the future gives up its place, or passes the
    /// turn on when it had just been handed one.
    async fn take(&self) -> Turn<'_> {
        let rx = {
            let mut state = lock(&self.state);
            if state.busy {
                let (tx, rx) = async_channel::bounded(1);
                state.queue.push_back(tx);
                Some(rx)
            } else {
                state.busy = true;
                None
            }
        };
        if let Some(rx) = rx {
            let waiting = Waiting { turns: self, rx };
            let _ = waiting.rx.recv().await;
            core::mem::forget(waiting);
        }
        Turn(self)
    }

    /// Hands the turn to the oldest caller still waiting, or frees it.
    fn pass(&self) {
        let mut state = lock(&self.state);
        while let Some(next) = state.queue.pop_front() {
            if next.try_send(()).is_ok() {
                return;
            }
        }
        state.busy = false;
    }
}

/// A caller in the line; dropped while waiting, it passes on a turn it was handed.
struct Waiting<'a> {
    turns: &'a Turns,
    rx: async_channel::Receiver<()>,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.rx.close();
        if self.rx.try_recv().is_ok() {
            self.turns.pass();
        }
    }
}

/// The turn; dropping it hands the turn on.
struct Turn<'a>(&'a Turns);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.pass();
    }
}

impl DocSession {
    /// The session's id, unique in this epoch.
    #[must_use]
    pub fn id(&self) -> SessionId {
        self.id
    }

    /// The note, as it was asked for.
    #[must_use]
    pub fn file_id(&self) -> FileId {
        self.file_id
    }

    /// Applies a Yjs v1 update made by this session's editor against `lineage`. Every other
    /// session on the note receives it as a [`DocEvent::Update`] with origin `Local`; this
    /// one does not.
    ///
    /// # Errors
    ///
    /// `conflict`/`lineageChanged` for a stale lineage, after which a [`DocEvent::Reset`]
    /// follows unless one was already sent; [`Error::Closed`] once the session or the vault
    /// is closed; `invalid`/`updateMalformed` for bytes that are not an update; `denied`
    /// for a read-only vault or a note held as bytes; a state store error, after which a
    /// `Reset` with the same lineage follows.
    ///
    /// Updates that arrive while one is being applied wait, and are then applied together:
    /// merged into one update and one commit, each answered with its result. An editor that
    /// sends every edit at once therefore costs one commit per round, not one per keystroke,
    /// and an edit waits at most for the commit before its own (P1-15a).
    pub async fn apply_update(&self, lineage: LineageId, update: Vec<u8>) -> Result<()> {
        let (answer, answered) = async_channel::bounded(1);
        lock(&self.waiting).push(Queued {
            lineage,
            update,
            answer,
        });
        let _turn = self.applying.take().await;
        if let Ok(done) = answered.try_recv() {
            // Applied with an earlier caller's group.
            return done;
        }
        let queued = core::mem::take(&mut *lock(&self.waiting));
        let mut group: Vec<Queued> = Vec::new();
        for item in queued {
            if Update::decode_v1(&item.update).is_err() {
                let _ = item.answer.try_send(Err(Error::Invalid {
                    code: ErrorCode::UpdateMalformed,
                    target: Target::File(self.file_id),
                }));
                continue;
            }
            if group
                .first()
                .is_some_and(|first| first.lineage != item.lineage)
            {
                self.apply_group(core::mem::take(&mut group)).await;
            }
            group.push(item);
        }
        self.apply_group(group).await;
        // Nothing answered: an earlier caller took the update and was dropped mid-way.
        answered.try_recv().unwrap_or(Err(Error::Cancelled))
    }

    /// Applies updates of one lineage, merged, and answers each with the result.
    async fn apply_group(&self, group: Vec<Queued>) {
        let Some(first) = group.first() else { return };
        let lineage = first.lineage;
        let result = match merge(group.iter().map(|q| q.update.as_slice())) {
            Ok(update) => self.apply_one(lineage, update).await,
            Err(error) => Err(error),
        };
        for item in &group {
            let _ = item.answer.try_send(match &result {
                Ok(()) => Ok(()),
                Err(error) => Err(copy_of(error)),
            });
        }
    }

    async fn apply_one(&self, lineage: LineageId, update: Vec<u8>) -> Result<()> {
        if self.shared.ended() {
            return Err(Error::Closed);
        }
        self.vault.inner.check_open()?;
        let session = self.id;
        let file_id = self.file_id;
        let signals = self.shared.signals.clone();
        self.vault
            .inner
            .run(move |cx| async move {
                let mut m = cx.lock_model().await;
                let target = ops::resolve_for_doc(&m, file_id);
                let current = m.note(target).await?.lineage;
                if current != lineage {
                    // The stream sends a `Reset` unless the editor was told already.
                    let _ = signals.try_send(NoteSignal::Retarget);
                    return Err(Error::Conflict {
                        code: ErrorCode::LineageChanged,
                        target: Target::File(m.resolve(file_id)),
                    });
                }
                ops::apply_local_update(&cx, &mut m, target, &update, Some(session)).await
            })
            .await
    }

    /// Changes from every other origin, in commit order. Never dropped. Read it from one
    /// place: every stream of a session takes from the same queue.
    #[must_use]
    pub fn events(&self) -> DocEventStream {
        DocEventStream {
            shared: Arc::clone(&self.shared),
            pending: Mutex::new(None),
        }
    }

    /// Ends the session: no event is delivered after it, including any still queued.
    ///
    /// # Errors
    ///
    /// None: closing an ended session, or one on a closed vault, is fine.
    #[allow(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "the signature is the API; a later row may flush here"
    )]
    pub async fn close(self) -> Result<()> {
        self.shared.end();
        Ok(())
    }
}

impl Drop for DocSession {
    fn drop(&mut self) {
        self.shared.end();
    }
}

/// The [`DocEvent`]s of one session. Also a [`Stream`].
pub struct DocEventStream {
    shared: Arc<Shared>,
    /// The read in progress when polled as a `Stream`. In a `Mutex` only so that the
    /// stream is `Sync`; it is reached through `&mut self`.
    pending: Mutex<Option<BoxFuture<'static, Option<DocEvent>>>>,
}

impl DocEventStream {
    /// The next event; `None` once the session or the vault is closed.
    pub async fn next(&self) -> Option<DocEvent> {
        self.shared.next().await
    }
}

impl Stream for DocEventStream {
    type Item = DocEvent;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<DocEvent>> {
        let shared = Arc::clone(&self.shared);
        let slot = self
            .pending
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let pending = slot.get_or_insert_with(|| Box::pin(async move { shared.next().await }));
        let poll = pending.as_mut().poll(cx);
        if poll.is_ready() {
            *slot = None;
        }
        poll
    }
}

/// The note's whole state as a snapshot for `session`.
async fn snapshot(
    m: &mut Model,
    session: SessionId,
    file: FileId,
    doc: FileId,
) -> Result<DocSnapshot> {
    let note = m.note(doc).await?;
    let (update, state_vector) = {
        let txn = note.doc.transact();
        (full_state(&note.doc), txn.state_vector().encode_v1())
    };
    Ok(DocSnapshot {
        session,
        file_id: file,
        lineage: note.lineage,
        update,
        state_vector,
    })
}

/// Opens a session: the snapshot and the listener are taken under one model lock.
#[cfg_attr(
    target_family = "wasm",
    allow(clippy::arc_with_non_send_sync, reason = "single-threaded Wasm")
)]
pub(super) async fn open(vault: &Vault, id: FileId) -> Result<(DocSession, DocSnapshot)> {
    let cx = &vault.inner;
    cx.check_open()?;
    let session = SessionId(cx.next_session.fetch_add(1, Ordering::Relaxed));
    let (signals, signal_rx) = async_channel::unbounded();
    let tx = signals.clone();
    let opened = cx
        .run(move |cx| async move {
            let target = {
                let m = cx.lock_model().await;
                let target = ops::resolve_for_doc(&m, id);
                ops::readable(&m, target)?;
                target
            };
            if cx.caps.external_writers {
                // As `read_text` does: an outside change is merged before the editor starts.
                super::scan::merge_with_fetch(&cx, target, super::persist::Source::Disk).await?;
            }
            let mut m = cx.lock_model().await;
            let target = ops::resolve_for_doc(&m, id);
            ops::readable(&m, target)?;
            let file = m.resolve(id);
            let snapshot = snapshot(&mut m, session, file, target).await?;
            m.listeners.entry(target).or_default().push(tx);
            Ok((snapshot, target))
        })
        .await;
    let (snapshot, doc) = opened?;
    let shared = Arc::new(Shared {
        vault: Arc::downgrade(cx),
        session,
        file_id: id,
        binding: Mutex::new(Binding {
            doc,
            file: snapshot.file_id,
            lineage: snapshot.lineage,
        }),
        signals,
        signal_rx,
        buffer: Mutex::new(VecDeque::new()),
        ended: AtomicBool::new(false),
    });
    Ok((
        DocSession {
            vault: vault.clone(),
            id: session,
            file_id: id,
            shared,
            applying: Turns::default(),
            waiting: Mutex::new(Vec::new()),
        },
        snapshot,
    ))
}

/// Appends an update, merged into the last one when that has the same origin.
fn push_update(events: &mut Vec<DocEvent>, file_id: FileId, update: Vec<u8>, origin: Origin) {
    if let Some(DocEvent::Update {
        update: last,
        origin: last_origin,
        ..
    }) = events.last_mut()
        && *last_origin == origin
        && let Ok(merged) = merge([last.as_slice(), update.as_slice()])
    {
        *last = merged;
        return;
    }
    events.push(DocEvent::Update {
        file_id,
        update,
        origin,
    });
}

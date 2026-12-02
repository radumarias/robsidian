//! Document sessions (P1-05a fills them in).

use core::pin::Pin;
use core::task::{Context, Poll};

use futures_core::Stream;

use super::Vault;
use crate::api::{DocEvent, FileId, LineageId, SessionId};
use crate::error::Result;

/// One editor's session on one note. The editor keeps a `yjs` document and the core a
/// `yrs` document; they exchange Yjs v1 updates. Made by [`Vault::open_doc`].
pub struct DocSession {
    vault: Vault,
    id: SessionId,
    file_id: FileId,
    events: async_channel::Receiver<DocEvent>,
}

#[allow(
    clippy::unused_async,
    clippy::unused_async_trait_impl,
    reason = "the signatures are the API; P1-05a fills in the bodies"
)]
impl DocSession {
    /// The session's id, unique in this epoch.
    #[must_use]
    pub fn id(&self) -> SessionId {
        self.id
    }

    /// The note.
    #[must_use]
    pub fn file_id(&self) -> FileId {
        self.file_id
    }

    /// Applies a Yjs v1 update made by this session's editor against `lineage`.
    ///
    /// # Errors
    ///
    /// `conflict`/`lineageChanged` for a stale lineage, after which a
    /// [`DocEvent::Reset`] follows. [`Error::Unsupported`](crate::Error::Unsupported)
    /// until P1-05a.
    pub async fn apply_update(&self, _lineage: LineageId, _update: Vec<u8>) -> Result<()> {
        self.vault.not_yet()
    }

    /// Changes from every other origin. Never dropped.
    #[must_use]
    pub fn events(&self) -> DocEventStream {
        DocEventStream {
            receiver: Box::pin(self.events.clone()),
        }
    }

    /// Ends the session.
    ///
    /// # Errors
    ///
    /// None in the skeleton.
    pub async fn close(self) -> Result<()> {
        self.events.close();
        Ok(())
    }
}

/// The [`DocEvent`]s of one session. Also a [`Stream`].
pub struct DocEventStream {
    // Boxed because `Receiver` is not `Unpin`.
    receiver: Pin<Box<async_channel::Receiver<DocEvent>>>,
}

impl DocEventStream {
    /// The next event; `None` once the session is closed.
    pub async fn next(&self) -> Option<DocEvent> {
        self.receiver.recv().await.ok()
    }
}

impl Stream for DocEventStream {
    type Item = DocEvent;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<DocEvent>> {
        self.receiver.as_mut().poll_next(cx)
    }
}

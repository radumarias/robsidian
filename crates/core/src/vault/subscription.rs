//! A stream of vault events.

use core::pin::Pin;
use core::task::{Context, Poll};

use futures_core::Stream;

use crate::api::Event;

/// One subscription to a vault's [`Event`]s. Also a [`Stream`].
pub struct Subscription {
    // Boxed because `Receiver` is not `Unpin`.
    receiver: Pin<Box<async_channel::Receiver<Event>>>,
}

impl Subscription {
    pub(super) fn new(receiver: async_channel::Receiver<Event>) -> Self {
        Self {
            receiver: Box::pin(receiver),
        }
    }

    /// The next event; `None` after [`Subscription::close`] or once the vault closes.
    pub async fn next(&self) -> Option<Event> {
        self.receiver.recv().await.ok()
    }

    /// The next event if one is queued now, without waiting. The worker protocol uses it
    /// to post the events a request caused before the request's reply.
    #[must_use]
    pub fn try_next(&self) -> Option<Event> {
        self.receiver.try_recv().ok()
    }

    /// Ends the subscription. Events already queued are dropped.
    pub fn close(&self) {
        self.receiver.close();
        while self.receiver.try_recv().is_ok() {}
    }
}

impl Stream for Subscription {
    type Item = Event;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        self.receiver.as_mut().poll_next(cx)
    }
}

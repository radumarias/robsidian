//! The core's side of the worker protocol (`docs/design/worker-protocol.md`): two-stage
//! decoding of a [`ClientMessage`] and the [`Dispatcher`] that answers it.
//!
//! The message types are in [`crate::api::protocol`]. The facades (`core-wasm` now, the
//! desktop bridge in P2-01) own the transport and call [`Dispatcher::decode`] and
//! [`Dispatcher::handle`].
//!
//! A dispatcher made with [`Dispatcher::new`] answers `hello` and `parseMarkdown` only, and
//! every other request with `unsupported`/`capability`. One made with
//! [`Dispatcher::with_host`] also serves vaults (row P1-01c): the registry, `openVault` and
//! `closeVault`, the tree, content, file and folder requests, `metadata`, and
//! subscriptions. Document sessions (P1-05a), ranged reads and uploads (P1-15b) still
//! answer `unsupported`/`capability`.
//!
//! ```
//! use robsidian_core::api::{ClientMessage, Outcome, Reply, Request, RequestId, ServerMessage};
//! use robsidian_core::protocol::Dispatcher;
//! # let epoch = robsidian_core::api::Epoch::parse("0123456789abcdef").unwrap();
//! let core = Dispatcher::new(epoch);
//! let message = ClientMessage::Request {
//!     id: RequestId(1),
//!     request: Request::ParseMarkdown { text: "# Hi\n".into() },
//! };
//! # fn block_on<F: core::future::Future>(future: F) -> F::Output {
//! #     let mut future = core::pin::pin!(future);
//! #     let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
//! #     match future.as_mut().poll(&mut cx) {
//! #         core::task::Poll::Ready(value) => value,
//! #         core::task::Poll::Pending => unreachable!(),
//! #     }
//! # }
//! let answer = block_on(core.handle(message));
//! let Some(ServerMessage::Reply { id, outcome: Outcome::Ok { value } }) = answer else {
//!     panic!("expected a reply");
//! };
//! assert_eq!(id, RequestId(1));
//! let Reply::NoteMetadata { value: meta } = value else { panic!("expected metadata") };
//! assert_eq!(meta.headings[0].text, "Hi");
//! ```

use core::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Deserializer};

use crate::api::{
    ClientMessage, CoreError, Epoch, ErrorCode, Outcome, PROTOCOL_VERSION, Reply, Request,
    RequestId, Role, ServerMessage,
};
use crate::error::{Error, Target};
use crate::markdown::parse_note;

mod host;
#[cfg(any(test, feature = "test-util"))]
pub mod samples;
mod serve;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod vault_tests;

pub use host::{Host, RegistryRow, RegistryStatus};
pub use serve::OPEN_LOCK_WAIT_MS;

/// The core's crate version, sent in [`ServerMessage::Ready`].
pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Stage one of two-stage parsing: the parts of a client message needed to answer it when
/// the whole message does not parse. Unknown fields are ignored.
#[derive(Debug, Deserialize)]
pub struct MessageHead {
    /// The envelope's `type`.
    #[serde(rename = "type")]
    pub kind: String,
    /// The request id, when there is one and it is a number.
    #[serde(default)]
    pub id: Option<RequestId>,
}

#[derive(Deserialize)]
struct RequestProbe {
    request: RequestHead,
}

#[derive(Deserialize)]
struct RequestHead {
    #[serde(rename = "type")]
    kind: String,
}

/// What [`Dispatcher::decode`] made of an incoming value.
#[derive(Debug, Clone, PartialEq)]
pub enum Decoded {
    /// A whole message: pass it to [`Dispatcher::handle`].
    Message(ClientMessage),
    /// The message did not parse but can be answered: post this.
    Answer(ServerMessage),
    /// Nothing can be answered (no readable id, or a malformed `cancel`). Counted.
    Dropped,
}

/// Answers client messages. One per core instance, so one per epoch.
pub struct Dispatcher {
    epoch: Epoch,
    dropped: AtomicU32,
    vaults: Option<serve::Vaults>,
}

impl core::fmt::Debug for Dispatcher {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Dispatcher")
            .field("epoch", &self.epoch)
            .field("dropped", &self.dropped)
            .field("serves_vaults", &self.vaults.is_some())
            .finish()
    }
}

impl Dispatcher {
    /// A dispatcher for the core instance `epoch` names that serves no vault: it answers
    /// `hello` and `parseMarkdown`.
    #[must_use]
    pub fn new(epoch: Epoch) -> Self {
        Self {
            epoch,
            dropped: AtomicU32::new(0),
            vaults: None,
        }
    }

    /// A dispatcher that also serves vaults, on the registry, locks and storage `host`
    /// gives.
    #[must_use]
    pub fn with_host(epoch: Epoch, host: Arc<dyn Host>) -> Self {
        Self {
            epoch,
            dropped: AtomicU32::new(0),
            vaults: Some(serve::Vaults::new(host)),
        }
    }

    /// This core instance's epoch.
    #[must_use]
    pub fn epoch(&self) -> Epoch {
        self.epoch
    }

    /// How many messages were dropped because nothing in them could be answered.
    #[must_use]
    pub fn dropped(&self) -> u32 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Two-stage parsing. `make` gives a fresh deserializer over the same incoming value
    /// each time it is called (a clone of a `JsValue` or of a JSON value).
    ///
    /// 1. The whole message parses: [`Decoded::Message`].
    /// 2. Otherwise `{ type, id }` is read. A `hello` is answered with `reloadRequired`
    ///    (its sender speaks another version). A `request` or an unknown type with an id
    ///    is answered with that id: `unsupported`/`unknownRequest` when the request's
    ///    `type` (or the envelope's) is not one this version knows, `invalid`/`badMessage`
    ///    otherwise.
    /// 3. Nothing else can be answered: no id, an unreadable head, or a malformed
    ///    `cancel` (an answer would be a second reply to the request it names). Dropped
    ///    and counted.
    pub fn decode<'de, D, F>(&self, make: F) -> Decoded
    where
        D: Deserializer<'de>,
        F: Fn() -> D,
    {
        let text = match ClientMessage::deserialize(make()) {
            Ok(message) => return Decoded::Message(message),
            Err(error) => error.to_string(),
        };
        let Ok(head) = MessageHead::deserialize(make()) else {
            return self.drop_message();
        };
        let id = match (head.kind.as_str(), head.id) {
            ("hello", _) => {
                return Decoded::Answer(ServerMessage::ReloadRequired {
                    protocol_version: PROTOCOL_VERSION,
                });
            }
            ("cancel", _) | (_, None) => return self.drop_message(),
            (_, Some(id)) => id,
        };
        let unknown = if head.kind == "request" {
            RequestProbe::deserialize(make())
                .is_ok_and(|probe| !Request::is_known_type(&probe.request.kind))
        } else {
            true
        };
        let error = if unknown {
            Error::Unsupported {
                code: ErrorCode::UnknownRequest,
            }
        } else {
            Error::Invalid {
                code: ErrorCode::BadMessage,
                target: Target::None,
            }
        };
        // The serde text may quote the message, so it goes only into `detail`, which is not
        // safe in an error report.
        let error = CoreError::new(
            error.kind(),
            error.code(),
            error.to_string(),
            error.is_retryable(),
            None,
            None,
            Some(text),
        );
        Decoded::Answer(reply(id, Err(error)))
    }

    /// The answer to [`ClientMessage::Hello`]: `ready` with this core's epoch and
    /// [`Role::Leader`] (a follower's worker answers its own UI's `hello` from the last
    /// leader announcement), or `reloadRequired` when the versions differ.
    #[must_use]
    pub fn hello(&self, protocol_version: u32) -> ServerMessage {
        if protocol_version == PROTOCOL_VERSION {
            ServerMessage::Ready {
                protocol_version: PROTOCOL_VERSION,
                core_version: CORE_VERSION.to_owned(),
                epoch: self.epoch,
                role: Role::Leader,
            }
        } else {
            ServerMessage::ReloadRequired {
                protocol_version: protocol_version.max(PROTOCOL_VERSION),
            }
        }
    }

    /// [`Dispatcher::handle_from`] for a client with no name, which a dispatcher with one
    /// client (a test, the editor host) can use.
    pub async fn handle(&self, message: ClientMessage) -> Option<ServerMessage> {
        self.handle_from("", message).await
    }

    /// Answers one message from `client`: `hello` with [`Dispatcher::hello`], a request
    /// with its one `reply`. The vault events the request caused are posted through the
    /// host before the reply is returned. A `cancel` gets no message of its own; requests
    /// are not cancelled yet, so the request's normal reply follows.
    pub async fn handle_from(&self, client: &str, message: ClientMessage) -> Option<ServerMessage> {
        match message {
            ClientMessage::Hello { protocol_version } => Some(self.hello(protocol_version)),
            ClientMessage::Request { id, request } => {
                let result = self.dispatch_from(client, request).await;
                if let Some(vaults) = &self.vaults {
                    vaults.drain_events();
                }
                Some(reply(id, result))
            }
            ClientMessage::Cancel { .. } => None,
        }
    }

    /// [`Dispatcher::dispatch_from`] for a client with no name.
    ///
    /// # Errors
    ///
    /// The request's error as it crosses a boundary.
    pub async fn dispatch(&self, request: Request) -> Result<Reply, CoreError> {
        self.dispatch_from("", request).await
    }

    /// Runs one request for `client`. `parseMarkdown` always works; the vault requests
    /// work when the dispatcher has a host, and fail with `unsupported`/`capability`
    /// otherwise.
    ///
    /// # Errors
    ///
    /// The request's error as it crosses a boundary.
    pub async fn dispatch_from(&self, client: &str, request: Request) -> Result<Reply, CoreError> {
        match request {
            Request::ParseMarkdown { text } => {
                // Ranges cross as UTF-16 code units (core-api.md, decision 10).
                let mut meta = parse_note(&text);
                meta.to_utf16(&text);
                Ok(Reply::NoteMetadata {
                    value: Box::new(meta),
                })
            }
            request => match &self.vaults {
                Some(vaults) => Ok(vaults.dispatch(client, request).await?),
                None => Err(Error::not_yet().into()),
            },
        }
    }

    /// The client's tab is gone: its subscriptions end, and the open vault closes when no
    /// client is left.
    pub async fn client_gone(&self, client: &str) {
        if let Some(vaults) = &self.vaults {
            vaults.client_gone(client).await;
        }
    }

    fn drop_message(&self) -> Decoded {
        self.dropped.fetch_add(1, Ordering::Relaxed);
        Decoded::Dropped
    }
}

fn reply(id: RequestId, result: Result<Reply, CoreError>) -> ServerMessage {
    ServerMessage::Reply {
        id,
        outcome: Outcome::from(result),
    }
}

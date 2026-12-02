//! The core's side of the worker protocol (`docs/design/worker-protocol.md`): two-stage
//! decoding of a [`ClientMessage`] and the [`Dispatcher`] that answers it.
//!
//! The message types are in [`crate::api::protocol`]. The facades (`core-wasm` now, the
//! desktop bridge in P2-01) own the transport and call [`Dispatcher::decode`] and
//! [`Dispatcher::handle`].
//!
//! A dispatcher made with [`Dispatcher::new`] answers `hello`, `parseMarkdown` and the
//! document requests on a vault a host sets with [`Dispatcher::set_vault`]; every other
//! request gets `unsupported`/`capability`. One made with [`Dispatcher::with_host`] also
//! serves vaults (row P1-01c): the registry, `openVault` and `closeVault`, the tree,
//! content, file and folder requests, `metadata`, and subscriptions. Ranged reads and
//! uploads (P1-15b) still answer `unsupported`/`capability`.
//!
//! Document sessions (P1-05a) belong to the client that opened them. After posting an
//! `openDoc` reply, the facade reads the session's events with [`Dispatcher::doc_events`]
//! and posts each as a `doc` message to that client, which keeps the reply ahead of the
//! session's first event (worker-protocol.md, ordering rule 7).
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
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Deserializer};

use crate::api::{
    ClientMessage, CoreError, Epoch, ErrorCode, Outcome, PROTOCOL_VERSION, Reply, Request,
    RequestId, Role, ServerMessage, SessionId,
};
use crate::error::{Error, Target};
use crate::markdown::parse_note;
use crate::vault::{DocEventStream, DocSession, Vault};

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

/// An open document session and the client it belongs to.
struct OpenSession {
    client: String,
    session: Arc<DocSession>,
}

/// Answers client messages. One per core instance, so one per epoch.
pub struct Dispatcher {
    epoch: Epoch,
    dropped: AtomicU32,
    /// The registry, `openVault` and the vault requests, when the dispatcher has a host.
    vaults: Option<serve::Vaults>,
    /// The open vault, for the document requests: `openVault` and `closeVault` keep it in
    /// step with the host's, and a dispatcher without a host has it set with
    /// [`Dispatcher::set_vault`].
    vault: Mutex<Option<Vault>>,
    /// Document sessions by id. Never held across an `.await`.
    sessions: Mutex<BTreeMap<SessionId, OpenSession>>,
}

impl core::fmt::Debug for Dispatcher {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Dispatcher")
            .field("epoch", &self.epoch)
            .field("dropped", &self.dropped)
            .field("serves_vaults", &self.vaults.is_some())
            .field("vault", &lock(&self.vault).is_some())
            .field("sessions", &lock(&self.sessions).len())
            .finish()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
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
            vault: Mutex::new(None),
            sessions: Mutex::new(BTreeMap::new()),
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
            vault: Mutex::new(None),
            sessions: Mutex::new(BTreeMap::new()),
        }
    }

    /// Sets the vault the document requests go to, ending every document session of the
    /// one before. `openVault` and `closeVault` call it on a dispatcher with a host.
    pub fn set_vault(&self, vault: Option<Vault>) {
        let old = core::mem::take(&mut *lock(&self.sessions));
        *lock(&self.vault) = vault;
        // Dropping a session ends it.
        drop(old);
    }

    /// The open vault, if any.
    #[must_use]
    pub fn vault(&self) -> Option<Vault> {
        lock(&self.vault).clone()
    }

    /// The events of an open session, for the facade to post as `doc` messages to the
    /// session's client. `None` for a session that is not open.
    #[must_use]
    pub fn doc_events(&self, session: SessionId) -> Option<DocEventStream> {
        lock(&self.sessions)
            .get(&session)
            .map(|open| open.session.events())
    }

    /// Whether a session is open. A facade checks it before posting each `doc` message, so
    /// none follows the `closeDoc` reply.
    #[must_use]
    pub fn has_session(&self, session: SessionId) -> bool {
        lock(&self.sessions).contains_key(&session)
    }

    /// Ends `client`'s document sessions.
    fn drop_sessions_of(&self, client: &str) {
        let gone: Vec<OpenSession> = {
            let mut sessions = lock(&self.sessions);
            let ids: Vec<SessionId> = sessions
                .iter()
                .filter(|(_, open)| open.client == client)
                .map(|(id, _)| *id)
                .collect();
            ids.into_iter()
                .filter_map(|id| sessions.remove(&id))
                .collect()
        };
        drop(gone);
    }

    /// After `openVault`, `closeVault` or a client leaving: the document requests follow
    /// the host's open vault. A closed vault ends every session.
    async fn follow_open_vault(&self, vaults: &serve::Vaults) {
        match vaults.current().await {
            Some(vault) => *lock(&self.vault) = Some(vault),
            None => self.set_vault(None),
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

    /// Runs one request for `client`. `parseMarkdown` always works, and the document
    /// requests whenever a vault is open; the other vault requests work when the
    /// dispatcher has a host, and fail with `unsupported`/`capability` otherwise.
    ///
    /// # Errors
    ///
    /// The request's error as it crosses a boundary: `notFound`/`vault` for a document
    /// request with no vault open, `notFound`/`session` for a session this client does not
    /// have open.
    #[cfg_attr(
        target_family = "wasm",
        allow(clippy::arc_with_non_send_sync, reason = "single-threaded Wasm")
    )]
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
            Request::OpenDoc { id } => {
                let vault = self.vault().ok_or_else(no_vault)?;
                let (session, snapshot) = vault.open_doc(id).await?;
                lock(&self.sessions).insert(
                    session.id(),
                    OpenSession {
                        client: client.to_owned(),
                        session: Arc::new(session),
                    },
                );
                Ok(Reply::DocSnapshot { value: snapshot })
            }
            Request::ApplyUpdate {
                session,
                lineage,
                update,
            } => {
                let open = self.session(client, session)?;
                open.apply_update(lineage, update).await?;
                Ok(Reply::Unit)
            }
            Request::CloseDoc { session } => {
                self.session(client, session)?;
                let open = lock(&self.sessions).remove(&session);
                if let Some(open) = open {
                    // Ends it once the last `applyUpdate` in flight is done with it.
                    drop(open);
                }
                Ok(Reply::Unit)
            }
            request => match &self.vaults {
                Some(vaults) => {
                    let opens_or_closes =
                        matches!(request, Request::OpenVault { .. } | Request::CloseVault);
                    if matches!(request, Request::CloseVault) {
                        self.drop_sessions_of(client);
                    }
                    let result = vaults.dispatch(client, request).await;
                    if opens_or_closes {
                        self.follow_open_vault(vaults).await;
                    }
                    Ok(result?)
                }
                None => Err(Error::not_yet().into()),
            },
        }
    }

    /// The session `client` has open as `id`.
    fn session(&self, client: &str, id: SessionId) -> Result<Arc<DocSession>, CoreError> {
        lock(&self.sessions)
            .get(&id)
            .filter(|open| open.client == client)
            .map(|open| Arc::clone(&open.session))
            .ok_or_else(|| {
                Error::NotFound {
                    code: ErrorCode::Session,
                    target: Target::None,
                }
                .into()
            })
    }

    /// The client's tab is gone: its document sessions and subscriptions end, and the open
    /// vault closes when no client is left.
    pub async fn client_gone(&self, client: &str) {
        self.drop_sessions_of(client);
        if let Some(vaults) = &self.vaults {
            vaults.client_gone(client).await;
            self.follow_open_vault(vaults).await;
        }
    }

    fn drop_message(&self) -> Decoded {
        self.dropped.fetch_add(1, Ordering::Relaxed);
        Decoded::Dropped
    }
}

fn no_vault() -> CoreError {
    Error::NotFound {
        code: ErrorCode::Vault,
        target: Target::None,
    }
    .into()
}

fn reply(id: RequestId, result: Result<Reply, CoreError>) -> ServerMessage {
    ServerMessage::Reply {
        id,
        outcome: Outcome::from(result),
    }
}

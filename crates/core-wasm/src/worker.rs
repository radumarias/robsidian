//! [`CoreWorker`]: the `wasm-bindgen` class that runs the core's protocol dispatcher in a
//! Web Worker (`docs/design/core-api.md`, "Wasm facade", and
//! `docs/design/worker-protocol.md`).
//!
//! The JavaScript glue owns the transport (the locks, `postMessage`, the tab channel) and
//! calls [`CoreWorker::receive`], [`CoreWorker::client_gone`], [`CoreWorker::epoch`] and
//! [`CoreWorker::core_version`]. A worker may run several: one for the requests that need
//! no vault, and one for each vault it leads (P1-01d). Replies go back through the `post` function given to
//! [`CoreWorker::new`]. The module is single-threaded: every request runs as a task on the
//! worker's own event loop (`spawn_local`).

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::{Rc, Weak};

use js_sys::{Array, Function, Object, Reflect};
use robsidian_core::Error;
use robsidian_core::api::{
    ClientMessage, CoreError, Epoch, ErrorCode, Outcome, Reply, RequestId, ServerMessage, SessionId,
};
use robsidian_core::protocol::{CORE_VERSION, Decoded, Dispatcher};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast, JsValue};

use crate::codec::{decode, to_js};
use crate::host::JsHost;

/// A new epoch: 8 random bytes as 16 lowercase hex characters.
fn new_epoch() -> Epoch {
    use std::fmt::Write as _;
    let mut bytes = [0u8; 8];
    crate::env::fill_random(&mut bytes);
    let mut text = String::with_capacity(16);
    for byte in bytes {
        write!(text, "{byte:02x}").expect("writing to a String");
    }
    Epoch::parse(&text).expect("16 lowercase hex characters")
}

/// State shared by the class and its tasks. Single-threaded, so `Rc` and `RefCell`.
struct Inner {
    dispatcher: Dispatcher,
    post: Function,
    /// Every client that has sent something and not been told gone.
    clients: RefCell<BTreeSet<String>>,
}

impl Inner {
    fn post(&self, to: &str, message: &ServerMessage) {
        post_message(&self.post, to, message);
    }
}

/// Posts one message to one client: `post(to, message, transfer)`. A message that cannot
/// be converted (a number above 2^53) is replaced by an internal error for its request, so
/// a request never goes unanswered; anything else is logged and dropped.
pub(crate) fn post_message(post: &Function, to: &str, message: &ServerMessage) {
    let value = to_js(message).or_else(|error| match message {
        ServerMessage::Reply { id, .. } => to_js(&internal_reply(*id)),
        _ => Err(error),
    });
    match value {
        Ok(value) => {
            let transfer = Array::new();
            if let Err(error) = post.call3(&JsValue::NULL, &to.into(), &value, &transfer) {
                web_error(&format!("robsidian core: post failed: {error:?}"));
            }
        }
        Err(error) => web_error(&format!(
            "robsidian core: cannot convert a message: {error}"
        )),
    }
}

fn internal_reply(id: RequestId) -> ServerMessage {
    let error = Error::Internal {
        code: ErrorCode::Other,
        source: None,
    };
    ServerMessage::Reply {
        id,
        outcome: Outcome::from(Err::<robsidian_core::api::Reply, CoreError>(error.into())),
    }
}

/// `console.error` without `web-sys`. Nothing to do when there is no console.
pub(crate) fn web_error(text: &str) {
    let _ = Reflect::get(&js_sys::global(), &"console".into()).and_then(|console| {
        let error: Function = Reflect::get(&console, &"error".into())?.dyn_into()?;
        error.call1(&console, &text.into())
    });
}

thread_local! {
    /// The cores of this worker, for the panic hook, which posts `fatal` to their clients.
    /// A panic traps the whole module, so every core in it is gone.
    static LIVE: RefCell<Vec<Weak<Inner>>> = const { RefCell::new(Vec::new()) };
}

fn install_panic_hook() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            console_error_panic_hook::hook(info);
            let message = info.to_string();
            LIVE.with(|live| {
                let Ok(live) = live.try_borrow() else { return };
                let fatal = ServerMessage::Fatal { message };
                for inner in live.iter().filter_map(Weak::upgrade) {
                    let Ok(clients) = inner.clients.try_borrow() else {
                        continue;
                    };
                    for client in clients.iter() {
                        inner.post(client, &fatal);
                    }
                }
            });
        }));
    });
}

/// The core, running in a Web Worker.
///
/// One per worker. Without a host it answers `hello`, `parseMarkdown` and the document
/// requests (which then have no vault); with the glue's host object it also serves vaults
/// (see [`JsHost`]) and posts each open session's events as `doc` messages.
#[wasm_bindgen]
pub struct CoreWorker {
    inner: Rc<Inner>,
}

#[wasm_bindgen]
impl CoreWorker {
    /// `post(to, message, transfer)` delivers one `ServerMessage` to one client. The glue
    /// posts it to its own UI (with the transfer list) or on the tab channel (without).
    /// `host` is the glue's registry and lock object ([`JsHost`]); without it no vault is
    /// served.
    #[wasm_bindgen(constructor)]
    #[must_use]
    #[allow(
        clippy::arc_with_non_send_sync,
        reason = "single-threaded Wasm; the host holds JS values"
    )]
    pub fn new(post: Function, host: Option<Object>) -> CoreWorker {
        install_panic_hook();
        let epoch = new_epoch();
        let dispatcher = match host {
            Some(glue) => {
                Dispatcher::with_host(epoch, std::sync::Arc::new(JsHost::new(glue, post.clone())))
            }
            None => Dispatcher::new(epoch),
        };
        let inner = Rc::new(Inner {
            dispatcher,
            post,
            clients: RefCell::new(BTreeSet::new()),
        });
        LIVE.with(|live| {
            let mut live = live.borrow_mut();
            live.retain(|core| core.strong_count() > 0);
            live.push(Rc::downgrade(&inner));
        });
        CoreWorker { inner }
    }

    /// One `ClientMessage` from one client. Never throws: a message that does not parse is
    /// answered when it has an id and counted otherwise.
    pub fn receive(&self, client: String, message: &JsValue) {
        self.inner.clients.borrow_mut().insert(client.clone());
        match decode(&self.inner.dispatcher, message) {
            Decoded::Message(message) => self.run(client, message),
            Decoded::Answer(answer) => self.inner.post(&client, &answer),
            Decoded::Dropped => {}
        }
    }

    /// The client's tab is gone: drop what the core holds for it. Its subscriptions end,
    /// and the vault closes (flushing its writes and releasing its lock) when it was the
    /// last client.
    pub fn client_gone(&self, client: &str) {
        self.inner.clients.borrow_mut().remove(client);
        let inner = Rc::clone(&self.inner);
        let client = client.to_owned();
        wasm_bindgen_futures::spawn_local(async move {
            inner.dispatcher.client_gone(&client).await;
        });
    }

    /// This core instance's epoch: 16 lowercase hex characters.
    #[must_use]
    pub fn epoch(&self) -> String {
        self.inner.dispatcher.epoch().to_string()
    }

    /// The core crate's version, as `ready` carries it. The glue puts it in the tab
    /// channel's `leader` announcement.
    #[must_use]
    pub fn core_version(&self) -> String {
        CORE_VERSION.to_owned()
    }

    /// How many incoming messages were dropped because nothing in them could be answered.
    #[must_use]
    pub fn dropped(&self) -> u32 {
        self.inner.dispatcher.dropped()
    }
}

impl CoreWorker {
    /// Runs one message as its own task, so one request does not hold up the next. After
    /// an `openDoc` reply, the session's events are posted to its client as `doc` messages
    /// until the session closes.
    fn run(&self, client: String, message: ClientMessage) {
        let inner = Rc::clone(&self.inner);
        wasm_bindgen_futures::spawn_local(async move {
            let Some(answer) = inner.dispatcher.handle_from(&client, message).await else {
                return;
            };
            let opened = match &answer {
                ServerMessage::Reply {
                    outcome:
                        Outcome::Ok {
                            value: Reply::DocSnapshot { value },
                        },
                    ..
                } => Some(value.session),
                _ => None,
            };
            inner.post(&client, &answer);
            if let Some(session) = opened {
                forward_doc_events(inner, client, session);
            }
        });
    }
}

/// Posts a session's events to its client, after its `docSnapshot` reply and until the
/// session is closed (worker-protocol.md, ordering rules 4 and 7).
fn forward_doc_events(inner: Rc<Inner>, client: String, session: SessionId) {
    let Some(events) = inner.dispatcher.doc_events(session) else {
        return;
    };
    wasm_bindgen_futures::spawn_local(async move {
        while let Some(event) = events.next().await {
            if !inner.dispatcher.has_session(session) {
                return;
            }
            inner.post(&client, &ServerMessage::Doc { session, event });
        }
    });
}

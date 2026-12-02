//! [`CoreWorker`]: the `wasm-bindgen` class that runs the core's protocol dispatcher in a
//! Web Worker (`docs/design/core-api.md`, "Wasm facade", and
//! `docs/design/worker-protocol.md`).
//!
//! The JavaScript glue owns the transport (the locks, `postMessage`, the tab channel) and
//! calls three methods: [`CoreWorker::receive`], [`CoreWorker::client_gone`] and
//! [`CoreWorker::epoch`]. Replies go back through the `post` function given to
//! [`CoreWorker::new`]. The module is single-threaded: every request runs as a task on the
//! worker's own event loop (`spawn_local`).

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use js_sys::{Array, Function, Reflect, Uint8Array};
use robsidian_core::Error;
use robsidian_core::api::{
    ClientMessage, CoreError, Epoch, ErrorCode, Outcome, RequestId, ServerMessage,
};
use robsidian_core::protocol::{Decoded, Dispatcher};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast, JsValue};

use crate::codec::{decode, to_js};

/// A random generator over `crypto.getRandomValues`, which a worker and Node both have.
struct WebRandom;

impl WebRandom {
    fn fill(buf: &mut [u8]) {
        let global = js_sys::global();
        let filled = Reflect::get(&global, &"crypto".into())
            .ok()
            .filter(|crypto| !crypto.is_undefined())
            .and_then(|crypto| {
                let get: Function = Reflect::get(&crypto, &"getRandomValues".into())
                    .ok()?
                    .dyn_into()
                    .ok()?;
                let array = Uint8Array::new_with_length(u32::try_from(buf.len()).ok()?);
                get.call1(&crypto, &array).ok()?;
                array.copy_to(buf);
                Some(())
            });
        if filled.is_none() {
            // No Web Crypto: an epoch only has to differ between instances, not be secret.
            for byte in buf {
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a byte of a float in 0..256"
                )]
                {
                    *byte = (js_sys::Math::random() * 256.0) as u8;
                }
            }
        }
    }
}

/// A new epoch: 8 random bytes as 16 lowercase hex characters.
fn new_epoch() -> Epoch {
    use std::fmt::Write as _;
    let mut bytes = [0u8; 8];
    WebRandom::fill(&mut bytes);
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
    /// Posts one message to one client: `post(to, message, transfer)`. A message that
    /// cannot be converted (a number above 2^53) is replaced by an internal error for its
    /// request, so a request never goes unanswered; anything else is logged and dropped.
    fn post(&self, to: &str, message: &ServerMessage) {
        let value = to_js(message).or_else(|error| match message {
            ServerMessage::Reply { id, .. } => to_js(&internal_reply(*id)),
            _ => Err(error),
        });
        match value {
            Ok(value) => {
                let transfer = Array::new();
                if let Err(error) = self
                    .post
                    .call3(&JsValue::NULL, &to.into(), &value, &transfer)
                {
                    web_error(&format!("robsidian core: post failed: {error:?}"));
                }
            }
            Err(error) => web_error(&format!(
                "robsidian core: cannot convert a message: {error}"
            )),
        }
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
fn web_error(text: &str) {
    let _ = Reflect::get(&js_sys::global(), &"console".into()).and_then(|console| {
        let error: Function = Reflect::get(&console, &"error".into())?.dyn_into()?;
        error.call1(&console, &text.into())
    });
}

thread_local! {
    /// The running core, for the panic hook, which posts `fatal` to its clients.
    static LIVE: RefCell<Option<Rc<Inner>>> = const { RefCell::new(None) };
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
                let Some(inner) = live.as_ref() else { return };
                let Ok(clients) = inner.clients.try_borrow() else {
                    return;
                };
                let fatal = ServerMessage::Fatal { message };
                for client in clients.iter() {
                    inner.post(client, &fatal);
                }
            });
        }));
    });
}

/// The core, running in a Web Worker.
///
/// One per worker. It answers `hello` and `parseMarkdown`; every other request is answered
/// `unsupported`/`capability` until the row that wires it lands.
#[wasm_bindgen]
pub struct CoreWorker {
    inner: Rc<Inner>,
}

#[wasm_bindgen]
impl CoreWorker {
    /// `post(to, message, transfer)` delivers one `ServerMessage` to one client. The glue
    /// posts it to its own UI (with the transfer list) or on the tab channel (without).
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new(post: Function) -> CoreWorker {
        install_panic_hook();
        let inner = Rc::new(Inner {
            dispatcher: Dispatcher::new(new_epoch()),
            post,
            clients: RefCell::new(BTreeSet::new()),
        });
        LIVE.with(|live| *live.borrow_mut() = Some(Rc::clone(&inner)));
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

    /// The client's tab is gone: drop what the core holds for it.
    pub fn client_gone(&self, client: &str) {
        self.inner.clients.borrow_mut().remove(client);
    }

    /// This core instance's epoch: 16 lowercase hex characters.
    #[must_use]
    pub fn epoch(&self) -> String {
        self.inner.dispatcher.epoch().to_string()
    }

    /// How many incoming messages were dropped because nothing in them could be answered.
    #[must_use]
    pub fn dropped(&self) -> u32 {
        self.inner.dispatcher.dropped()
    }
}

impl CoreWorker {
    /// Runs one message as its own task, so one request does not hold up the next.
    fn run(&self, client: String, message: ClientMessage) {
        let inner = Rc::clone(&self.inner);
        wasm_bindgen_futures::spawn_local(async move {
            if let Some(answer) = inner.dispatcher.handle(message).await {
                inner.post(&client, &answer);
            }
        });
    }
}

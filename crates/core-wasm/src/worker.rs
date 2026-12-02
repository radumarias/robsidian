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
    ClientMessage, CoreError, Epoch, ErrorCode, Outcome, Reply, RequestId, ServerMessage, SessionId,
};
use robsidian_core::protocol::{Decoded, Dispatcher};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast, JsValue};

use crate::codec::{decode, to_js};

/// A random generator over `crypto.getRandomValues`, which a worker and Node both have.
pub(crate) struct WebRandom;

impl WebRandom {
    pub(crate) fn fill(buf: &mut [u8]) {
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
/// One per worker. It answers what the core's dispatcher answers (`hello`, `parseMarkdown`,
/// the document requests) and posts each open session's events as `doc` messages.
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

    /// The client's tab is gone: drop what the core holds for it (its document sessions).
    pub fn client_gone(&self, client: &str) {
        self.inner.clients.borrow_mut().remove(client);
        self.inner.dispatcher.client_gone(client);
    }

    /// TEMPORARY, for development and the end-to-end tests until `openVault` with the
    /// `memory` spec and `createNote` are wired (P1-01c): opens an in-memory vault, creates
    /// `notes` (an array of `[path, text]` pairs, with their folders) in it, and makes it the
    /// vault every request goes to. Resolves with the created `FileEntry`s, in order. Nothing is stored.
    #[cfg(target_family = "wasm")]
    #[wasm_bindgen(js_name = openScratchVault)]
    pub fn open_scratch_vault(&self, notes: JsValue) -> js_sys::Promise {
        use robsidian_core::api::{VaultOptions, VaultPath};
        use robsidian_core::storage::SqliteVault;
        use robsidian_core::{Vault, VaultConfig};

        let inner = Rc::clone(&self.inner);
        wasm_bindgen_futures::future_to_promise(async move {
            let notes: Vec<(String, String)> = serde_wasm_bindgen::from_value(notes)
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            let failed = |e: Error| JsValue::from_str(&e.to_string());
            let env: std::sync::Arc<dyn robsidian_core::env::Env> =
                std::sync::Arc::new(crate::env::WebEnv);
            let files = SqliteVault::memory(env.clone()).map_err(failed)?;
            let config = VaultConfig::from_sqlite(files, env).with_options(VaultOptions::default());
            let vault = Vault::open(config).await.map_err(failed)?;
            let mut entries = Vec::new();
            for (path, text) in notes {
                let path = VaultPath::new(path).map_err(failed)?;
                let mut parents = Vec::new();
                let mut parent = path.parent();
                while let Some(p) = parent {
                    parent = p.parent();
                    parents.push(p);
                }
                for folder in parents.into_iter().rev() {
                    // A folder made for an earlier note is already there.
                    let _ = vault.create_folder(folder).await;
                }
                entries.push(vault.create_note(path, text).await.map_err(failed)?);
            }
            inner.dispatcher.set_vault(Some(vault));
            to_js(&entries).map_err(|e| JsValue::from_str(&e.to_string()))
        })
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

//! [`WebEnv`]: the core's [`Env`] in a Web Worker (or Node, for the tests), on the JS event
//! loop: tasks are `spawn_local`, time is `Date.now()`, sleeping is `setTimeout`, and random
//! bytes come from `crypto.getRandomValues`.

use core::cell::RefCell;
use core::time::Duration;
use std::collections::VecDeque;
use std::rc::Rc;

use js_sys::{Function, Promise, Reflect, Uint8Array};
use robsidian_core::api::Timestamp;
use robsidian_core::env::{BlockingTask, BoxFuture, Env};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

/// The web's [`Env`]. Single-threaded: blocking work runs inline and then yields.
#[derive(Debug, Default, Clone, Copy)]
pub struct WebEnv;

impl Env for WebEnv {
    fn spawn(&self, task: BoxFuture<'static, ()>) {
        wasm_bindgen_futures::spawn_local(task);
    }

    fn spawn_blocking(&self, work: BlockingTask) -> BoxFuture<'static, ()> {
        work();
        self.yield_now()
    }

    fn now(&self) -> Timestamp {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Date.now() is a whole number of milliseconds, far below 2^63"
        )]
        Timestamp::from_millis(js_sys::Date::now() as i64)
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
        let ms = i32::try_from(duration.as_millis()).unwrap_or(i32::MAX);
        Box::pin(async move {
            let _ = JsFuture::from(timeout(ms)).await;
        })
    }

    /// A macrotask, so queued messages are handled in between: a message on a
    /// `MessageChannel` in a worker, `setTimeout(0)` elsewhere (Node, for the tests).
    ///
    /// Not `setTimeout(0)` in the worker: browsers clamp a timer set from a timer's own
    /// callback, five deep or more, to 4 ms. The core yields after every SQLite call, and
    /// while requests overlap (an editor sends each edit at once) every yield ran inside
    /// another's timer callback, so each cost 4 ms and an `applyUpdate` took tens of
    /// milliseconds of waiting; edits queued in the worker for up to seconds, and a killed
    /// tab lost them (P1-15a).
    fn yield_now(&self) -> BoxFuture<'static, ()> {
        let Some(promise) = YIELDER.with(|y| y.as_ref().map(Yielder::next)) else {
            return self.sleep(Duration::ZERO);
        };
        Box::pin(async move {
            let _ = JsFuture::from(promise).await;
        })
    }

    fn fill_random(&self, buf: &mut [u8]) {
        fill_random(buf);
    }
}

thread_local! {
    /// The worker's one yield channel; `None` outside a browser worker.
    static YIELDER: Option<Yielder> = Yielder::new();
}

/// One `MessageChannel` for every yield: each yield posts a message to itself and waits
/// for it. Its resolvers wait in a queue, answered in order, one per message. Only in a
/// browser worker: in Node an open port with a listener keeps the process alive.
struct Yielder {
    port: JsValue,
    post: Function,
    waiting: Rc<RefCell<VecDeque<Function>>>,
    _deliver: Closure<dyn FnMut()>,
}

impl Yielder {
    fn new() -> Option<Self> {
        let global = js_sys::global();
        let in_worker = Reflect::get(&global, &"WorkerGlobalScope".into())
            .is_ok_and(|scope| scope.is_function());
        if !in_worker {
            return None;
        }
        let class: Function = Reflect::get(&global, &"MessageChannel".into())
            .ok()?
            .dyn_into()
            .ok()?;
        let channel = Reflect::construct(&class, &js_sys::Array::new()).ok()?;
        let receiving = Reflect::get(&channel, &"port1".into()).ok()?;
        let port = Reflect::get(&channel, &"port2".into()).ok()?;
        let send: Function = Reflect::get(&port, &"postMessage".into())
            .ok()?
            .dyn_into()
            .ok()?;
        let waiting: Rc<RefCell<VecDeque<Function>>> = Rc::default();
        let queue = Rc::clone(&waiting);
        let deliver = Closure::<dyn FnMut()>::new(move || {
            let next = queue.borrow_mut().pop_front();
            if let Some(resolve) = next {
                let _ = resolve.call0(&JsValue::NULL);
            }
        });
        Reflect::set(&receiving, &"onmessage".into(), deliver.as_ref()).ok()?;
        Some(Self {
            port,
            post: send,
            waiting,
            _deliver: deliver,
        })
    }

    /// A promise that resolves on the next turn of the event loop.
    fn next(&self) -> Promise {
        Promise::new(&mut |resolve, _reject| {
            self.waiting.borrow_mut().push_back(resolve);
            if self.post.call1(&self.port, &JsValue::NULL).is_err()
                && let Some(resolve) = self.waiting.borrow_mut().pop_back()
            {
                let _ = resolve.call0(&JsValue::NULL);
            }
        })
    }
}

/// A promise that resolves after `ms` milliseconds. Resolves at once when there is no
/// `setTimeout`.
fn timeout(ms: i32) -> Promise {
    Promise::new(&mut |resolve, _reject| {
        let global = js_sys::global();
        let set = Reflect::get(&global, &"setTimeout".into())
            .ok()
            .and_then(|f| f.dyn_into::<Function>().ok());
        let scheduled = set.is_some_and(|set| {
            set.call2(&global, &resolve, &JsValue::from(ms.max(0)))
                .is_ok()
        });
        if !scheduled {
            let _ = resolve.call0(&JsValue::NULL);
        }
    })
}

/// Random bytes from `crypto.getRandomValues`, which a worker and Node both have.
pub(crate) fn fill_random(buf: &mut [u8]) {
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
        // No Web Crypto: ids and epochs only have to differ, not be secret.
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

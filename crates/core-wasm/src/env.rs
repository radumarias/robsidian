//! [`WebEnv`]: the core's [`Env`] in a Web Worker. Tasks run on the worker's event loop
//! (`spawn_local`), blocking work runs inline, sleeps are `setTimeout`, and random bytes
//! come from `crypto.getRandomValues`.

use core::time::Duration;

use js_sys::{Function, Promise, Reflect};
use robsidian_core::api::Timestamp;
use robsidian_core::env::{BlockingTask, BoxFuture, Env};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::worker::WebRandom;

/// The core's host in a Web Worker (and in Node, for tests).
pub struct WebEnv;

/// A promise that resolves after `ms` milliseconds, through the global `setTimeout`.
fn timeout(ms: i32) -> Promise {
    Promise::new(&mut |resolve, reject| {
        let global = js_sys::global();
        let set = Reflect::get(&global, &"setTimeout".into())
            .ok()
            .and_then(|f| f.dyn_into::<Function>().ok());
        let called = set.map(|set| set.call2(&global, &resolve, &JsValue::from(ms)));
        if !matches!(called, Some(Ok(_))) {
            let _ = reject.call1(&JsValue::NULL, &"no setTimeout".into());
        }
    })
}

impl Env for WebEnv {
    fn spawn(&self, task: BoxFuture<'static, ()>) {
        wasm_bindgen_futures::spawn_local(task);
    }

    fn spawn_blocking(&self, work: BlockingTask) -> BoxFuture<'static, ()> {
        work();
        Box::pin(async {})
    }

    fn now(&self) -> Timestamp {
        #[allow(clippy::cast_possible_truncation, reason = "ms since 1970 fit in i64")]
        Timestamp::from_millis(js_sys::Date::now() as i64)
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
        let ms = i32::try_from(duration.as_millis()).unwrap_or(i32::MAX);
        Box::pin(async move {
            let _ = JsFuture::from(timeout(ms)).await;
        })
    }

    fn yield_now(&self) -> BoxFuture<'static, ()> {
        Box::pin(async {
            let _ = JsFuture::from(timeout(0)).await;
        })
    }

    fn fill_random(&self, buf: &mut [u8]) {
        WebRandom::fill(buf);
    }
}

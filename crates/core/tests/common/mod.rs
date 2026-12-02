//! What the browser budget tests share: the worker's `Env` as the web host has it, and the
//! browser clock.

#![allow(dead_code, reason = "each test binary uses part of it")]

use std::sync::Arc;
use std::time::Duration;

use robsidian_core::api::Timestamp;
use robsidian_core::env::{BlockingTask, BoxFuture, Env};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    type MessageChannel;
    #[wasm_bindgen(constructor)]
    fn new() -> MessageChannel;
    #[wasm_bindgen(method, getter)]
    fn port1(this: &MessageChannel) -> MessagePort;
    #[wasm_bindgen(method, getter)]
    fn port2(this: &MessageChannel) -> MessagePort;
    type MessagePort;
    #[wasm_bindgen(method, setter)]
    fn set_onmessage(this: &MessagePort, f: &js_sys::Function);
    #[wasm_bindgen(method, js_name = postMessage)]
    fn post_message(this: &MessagePort, value: &JsValue);
    /// `performance.now()`, in milliseconds.
    #[wasm_bindgen(js_namespace = performance, js_name = now)]
    pub fn performance_now() -> f64;
    #[wasm_bindgen(js_name = setTimeout)]
    fn set_timeout(f: &js_sys::Function, ms: i32);
}

/// The worker's `Env`, as the web host has it: blocking work inline, a yield is a
/// macrotask through a `MessageChannel` (not a clamped `setTimeout`).
pub struct WorkerEnv;

impl Env for WorkerEnv {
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
        let promise = js_sys::Promise::new(&mut |resolve, _| set_timeout(&resolve, ms));
        Box::pin(async move {
            let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
        })
    }

    fn yield_now(&self) -> BoxFuture<'static, ()> {
        let promise = js_sys::Promise::new(&mut |resolve, _| {
            let channel = MessageChannel::new();
            channel.port1().set_onmessage(&resolve);
            channel.port2().post_message(&JsValue::NULL);
        });
        Box::pin(async move {
            let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
        })
    }

    fn fill_random(&self, buf: &mut [u8]) {
        for byte in buf {
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a random value in 0..256"
            )]
            {
                *byte = (js_sys::Math::random() * 256.0) as u8;
            }
        }
    }
}

/// A fresh [`WorkerEnv`].
pub fn env() -> Arc<dyn Env> {
    Arc::new(WorkerEnv)
}

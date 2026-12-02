//! [`JsHost`]: the dispatcher's [`Host`] in a Web Worker.
//!
//! The vault registry (`IndexedDB`) and the vault locks (Web Locks) live in the worker glue,
//! in TypeScript (`apps/web/src/core/vaultHost.ts`), which hands `CoreWorker` an object with
//! these methods:
//!
//! | Method | Returns |
//! |---|---|
//! | `registryList()` | `Promise<RegistryRow[]>` |
//! | `registryPut(row)` | `Promise<void>` |
//! | `registryRemove(vaultId)` | `Promise<void>` |
//! | `lockVault(vaultId, waitMs)` | `Promise<boolean>` |
//! | `unlockVault(vaultId)` | nothing |
//!
//! The storage is the core's own: `SqliteVault::open_browser` on OPFS.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;

use js_sys::{Function, Object, Promise, Reflect};
use robsidian_core::api::{ErrorCode, ServerMessage, VaultId};
use robsidian_core::env::{BoxFuture, Env};
use robsidian_core::error::{Error, Result, Target};
use robsidian_core::protocol::{Host, RegistryRow};
use robsidian_core::storage::SqliteVault;
use robsidian_core::vault::VaultConfig;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::codec::{from_js, to_js};
use crate::env::WebEnv;

/// The dispatcher's host in a worker.
pub struct JsHost {
    glue: Object,
    post: Function,
    env: Arc<dyn Env>,
    /// The storage of each vault opened through [`Host::open_storage`] and not closed yet.
    open: RefCell<BTreeMap<VaultId, SqliteVault>>,
}

/// A failure of the glue (a rejected promise, a missing method), as a storage error.
fn glue_error(what: &str, error: &JsValue) -> Error {
    let detail = Reflect::get(error, &"message".into())
        .ok()
        .and_then(|m| m.as_string())
        .or_else(|| error.as_string())
        .unwrap_or_else(|| format!("{error:?}"));
    Error::Storage {
        code: ErrorCode::Io,
        target: Target::None,
        source: Some(format!("{what}: {detail}").into()),
    }
}

impl JsHost {
    /// A host over the glue object `glue`; `post(to, message, transfer)` delivers vault
    /// events.
    #[must_use]
    #[allow(
        clippy::arc_with_non_send_sync,
        reason = "single-threaded Wasm; `WebEnv` is the only Env here"
    )]
    pub fn new(glue: Object, post: Function) -> Self {
        Self {
            glue,
            post,
            env: Arc::new(WebEnv),
            open: RefCell::new(BTreeMap::new()),
        }
    }

    fn call(&self, method: &str, args: &[JsValue]) -> Result<JsValue> {
        let function: Function = Reflect::get(&self.glue, &method.into())
            .ok()
            .and_then(|f| f.dyn_into().ok())
            .ok_or_else(|| glue_error(method, &"the worker glue has no such method".into()))?;
        let args: js_sys::Array = args.iter().collect();
        function
            .apply(&self.glue, &args)
            .map_err(|e| glue_error(method, &e))
    }

    async fn call_async(&self, method: &str, args: &[JsValue]) -> Result<JsValue> {
        let value = self.call(method, args)?;
        let promise = Promise::resolve(&value);
        JsFuture::from(promise)
            .await
            .map_err(|e| glue_error(method, &e))
    }
}

impl Host for JsHost {
    fn env(&self) -> Arc<dyn Env> {
        Arc::clone(&self.env)
    }

    fn post(&self, client: &str, message: &ServerMessage) {
        crate::worker::post_message(&self.post, client, message);
    }

    fn registry_list(&self) -> BoxFuture<'_, Result<Vec<RegistryRow>>> {
        Box::pin(async move {
            let rows = self.call_async("registryList", &[]).await?;
            from_js(rows).map_err(|e| glue_error("registryList", &e.to_string().into()))
        })
    }

    fn registry_put(&self, row: RegistryRow) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            let value =
                to_js(&row).map_err(|e| glue_error("registryPut", &e.to_string().into()))?;
            self.call_async("registryPut", &[value]).await.map(drop)
        })
    }

    fn registry_remove(&self, vault_id: VaultId) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            self.call_async("registryRemove", &[vault_id.to_string().into()])
                .await
                .map(drop)
        })
    }

    fn lock_vault(&self, vault_id: VaultId, wait_ms: u32) -> BoxFuture<'_, Result<bool>> {
        Box::pin(async move {
            let got = self
                .call_async(
                    "lockVault",
                    &[vault_id.to_string().into(), JsValue::from(wait_ms)],
                )
                .await?;
            Ok(got.as_bool().unwrap_or(false))
        })
    }

    fn unlock_vault(&self, vault_id: VaultId) {
        if let Err(error) = self.call("unlockVault", &[vault_id.to_string().into()]) {
            crate::worker::web_error(&format!("robsidian core: {error}"));
        }
    }

    fn open_storage(&self, vault_id: VaultId) -> BoxFuture<'_, Result<VaultConfig>> {
        Box::pin(async move {
            let vault = SqliteVault::open_browser(vault_id, Arc::clone(&self.env)).await?;
            self.open.borrow_mut().insert(vault_id, vault.clone());
            Ok(VaultConfig::from_sqlite(vault, Arc::clone(&self.env)))
        })
    }

    fn close_storage(&self, vault_id: VaultId) -> Result<()> {
        let vault = self.open.borrow_mut().remove(&vault_id);
        vault.map_or(Ok(()), |vault| vault.close())
    }

    fn delete_storage(&self, vault_id: VaultId) -> BoxFuture<'_, Result<()>> {
        Box::pin(SqliteVault::delete_browser(vault_id))
    }
}

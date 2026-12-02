//! The vault's database in OPFS through the sahpool VFS. Wasm only; runs in a dedicated
//! worker, where OPFS sync access handles exist.

use std::sync::Arc;

use rusqlite::{Connection, OpenFlags};
use sqlite_wasm_rs::WasmOsCallback;
use sqlite_wasm_vfs::sahpool::{OpfsSAHError, OpfsSAHPoolCfgBuilder, install};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use super::db::{self, Db, Flavour};
use crate::api::VaultId;
use crate::env::Env;
use crate::storage::{StorageError, StorageErrorKind};

/// The database's name inside the pool.
const DATABASE: &str = "/vault.sqlite3";
/// The database and its journal need two slots; the rest is headroom.
const POOL_CAPACITY: usize = 6;
/// The OPFS directory that holds one directory per vault.
const ROOT_DIRECTORY: &str = "robsidian";

/// Steps 2 to 4 of "Opening a vault in a tab": install the pool (which fails without
/// sync access handles), open the database, apply the pragmas and check the schema.
pub(super) async fn open(vault_id: VaultId, env: Arc<dyn Env>) -> Result<Db, StorageError> {
    let vfs = format!("rbs-{vault_id}");
    let config = OpfsSAHPoolCfgBuilder::new()
        .vfs_name(&vfs)
        .directory(&format!("{ROOT_DIRECTORY}/{vault_id}"))
        .initial_capacity(POOL_CAPACITY)
        .build();
    let pool = install::<WasmOsCallback>(&config, false)
        .await
        .map_err(|e| map_opfs(&e))?;
    if pool.is_paused() {
        pool.resume().await.map_err(|e| map_opfs(&e))?;
    }
    let opened = Connection::open_with_flags_and_vfs(
        DATABASE,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        vfs.as_str(),
    )
    .map_err(StorageError::from)
    .and_then(|conn| db::init(conn, Flavour::Browser, &*env, Some(vault_id)));
    let opened = match opened {
        Ok(opened) => opened,
        Err(e) => {
            // Leave the pool's handles free for the next attempt or another tab.
            let _ = pool.pause();
            return Err(e);
        }
    };
    let mut db = Db::new(env, Flavour::Browser, opened, None, true);
    db.pool = Some(pool);
    Ok(db)
}

/// The OPFS row of the mapping table in `docs/design/storage.md`.
pub(super) fn map_opfs(error: &OpfsSAHError) -> StorageError {
    let kind = match error {
        OpfsSAHError::NotSupported => StorageErrorKind::Unsupported,
        OpfsSAHError::Opfs { value, .. } => dom_kind(value),
        OpfsSAHError::Busy
        | OpfsSAHError::FileInUse(_)
        | OpfsSAHError::FilesInUse
        | OpfsSAHError::DirectoryInUse(_) => StorageErrorKind::Busy,
        OpfsSAHError::InvalidHeader { .. }
        | OpfsSAHError::DuplicateFilename(_)
        | OpfsSAHError::NeedsRecovery => StorageErrorKind::Corrupt,
        _ => StorageErrorKind::Io,
    };
    // `OpfsSAHError` holds a `JsValue`, which is not `Send`: keep its text.
    StorageError::with_source(kind, error.to_string())
}

fn dom_kind(value: &JsValue) -> StorageErrorKind {
    let name = js_sys::Reflect::get(value, &"name".into())
        .ok()
        .and_then(|name| name.as_string());
    match name.as_deref() {
        Some("NoModificationAllowedError" | "InvalidStateError") => StorageErrorKind::Busy,
        Some("QuotaExceededError") => StorageErrorKind::QuotaExceeded,
        Some("NotAllowedError" | "SecurityError") => StorageErrorKind::PermissionDenied,
        Some("NotFoundError") => StorageErrorKind::NotFound,
        _ => StorageErrorKind::Io,
    }
}

fn js_error(value: &JsValue) -> StorageError {
    let text = js_sys::Reflect::get(value, &"message".into())
        .ok()
        .and_then(|m| m.as_string())
        .unwrap_or_else(|| "OPFS call failed".to_owned());
    StorageError::with_source(dom_kind(value), text)
}

/// Removes `robsidian/<VaultId>/` from OPFS. A missing directory is not an error.
pub(super) async fn delete(vault_id: VaultId) -> Result<(), StorageError> {
    let global: web_sys::WorkerGlobalScope = js_sys::global()
        .dyn_into()
        .map_err(|_| StorageError::new(StorageErrorKind::Unsupported))?;
    let root: web_sys::FileSystemDirectoryHandle =
        JsFuture::from(global.navigator().storage().get_directory())
            .await
            .map_err(|e| js_error(&e))?
            .unchecked_into();
    let parent = match JsFuture::from(root.get_directory_handle(ROOT_DIRECTORY)).await {
        Ok(handle) => handle.unchecked_into::<web_sys::FileSystemDirectoryHandle>(),
        Err(e) if dom_kind(&e) == StorageErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(js_error(&e)),
    };
    let options = web_sys::FileSystemRemoveOptions::new();
    options.set_recursive(true);
    match JsFuture::from(parent.remove_entry_with_options(&vault_id.to_string(), &options)).await {
        Ok(_) => Ok(()),
        Err(e) if dom_kind(&e) == StorageErrorKind::NotFound => Ok(()),
        Err(e) => Err(js_error(&e)),
    }
}

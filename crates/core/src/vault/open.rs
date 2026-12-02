//! `Vault::open`: migrate, load, recover what a crash left, the whole after-change step
//! once, then the scan and the index build in the background.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use super::model::{self, Model};
use super::persist::{self, Loaded};
use super::{Tasks, Vault, VaultConfig, VaultInner};
use crate::api::{ErrorCode, Origin, VaultState};
use crate::error::{Error, Result, Target};
use crate::index::{BasenameResolver, Index};
use crate::model::view::CaseMode;

#[cfg_attr(
    target_family = "wasm",
    allow(
        clippy::arc_with_non_send_sync,
        reason = "on single-threaded Wasm a host backend may hold non-Send values"
    )
)]
pub(crate) async fn open(config: VaultConfig) -> Result<Vault> {
    config.state.migrate(persist::MIGRATIONS).await?;
    let loaded: Loaded = config.state.read(persist::load).await?;
    let caps = config.files.caps();
    let env = Arc::clone(&config.env);
    let vault = model::load_vault(&*env, loaded.vault.as_ref()).map_err(|_| Error::Corrupt {
        code: ErrorCode::PathMap,
        target: Target::None,
        source: None,
    })?;
    let read_only = vault.snapshot.format.is_some_and(|f| f > 1);
    let m = Model {
        env,
        state: config.state.clone(),
        vault,
        notes: HashMap::new(),
        stored: loaded.stored.into_iter().collect(),
        dirty: loaded.dirty.into_iter().collect(),
        files: loaded.files.into_iter().collect(),
        folders: loaded.folders.into_iter().collect(),
        attached: loaded.attached,
        read_only,
        case: CaseMode::of(&caps),
        hints: HashMap::new(),
        listeners: HashMap::new(),
        reported: BTreeSet::new(),
        revived: BTreeSet::new(),
        index_pending: BTreeSet::new(),
        index_built: false,
    };
    let index = Index::memory(Arc::new(BasenameResolver))?;
    let (ready_tx, ready) = async_channel::bounded(1);
    let inner = Arc::new(VaultInner {
        config,
        caps,
        model: async_lock::Mutex::new(m),
        lifecycle: Mutex::new(VaultState::Opening),
        subscribers: Mutex::new(Vec::new()),
        tasks: Mutex::new(Tasks::default()),
        killed: Arc::new(AtomicBool::new(false)),
        ready,
        ready_tx: Mutex::new(Some(ready_tx)),
        fetch: Mutex::new(None),
        index,
    });
    let ops = loaded.ops;
    inner
        .run(move |cx| async move {
            let mut m = cx.model.lock().await;
            if !(cx.config.options.read_only || m.read_only) {
                super::oplog::recover(&cx, &mut m, ops).await?;
            }
            super::after::after_change(&cx, &mut m, Origin::Disk).await
        })
        .await?;
    inner.set_state(VaultState::Scanning);
    let cx = Arc::clone(&inner);
    inner.spawn(async move {
        if let Err(error) = super::scan::scan(&cx).await {
            cx.warn(&error);
        }
        if let Err(error) = super::indexing::build(&cx).await {
            cx.warn(&error);
        }
        if cx.state() == VaultState::Scanning {
            cx.set_state(VaultState::Ready);
        }
        super::lock(&cx.ready_tx).take();
    });
    Ok(Vault::from_inner(inner))
}

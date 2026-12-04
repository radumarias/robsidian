//! `Vault::open`: migrate, load, recover what a crash left, the whole after-change step
//! once, then the scan and the index build in the background.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::{Arc, Mutex};

use super::model::{self, Model};
use super::persist::{self, Loaded};
use super::{Tasks, Vault, VaultConfig, VaultInner};
use crate::api::{ErrorCode, Origin, VaultState};
use crate::error::{Error, Result, Target};
use crate::index::{Index, ObsidianResolver};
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
    let mut track = model::Tracking::default();
    track.proposals = super::proposals::track_of(&loaded.proposals, config.env.now());
    let (remembered, undecodable) = model::decode_remembered(&mut track, &loaded.remembered);
    let vault = model::load_vault(&*env, loaded.vault.as_ref(), &remembered).map_err(|_| {
        Error::Corrupt {
            code: ErrorCode::PathMap,
            target: Target::None,
            source: None,
        }
    })?;
    let read_only = vault
        .snapshot
        .format
        .is_some_and(|f| f > crate::model::vaultdoc::FORMAT);
    let mut m = Model {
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
        aliases: loaded.aliases.into_iter().collect(),
        journal: super::journal::Journal::load(loaded.journal),
        track,
    };
    m.index_records();
    #[cfg(test)]
    m.check_left_out();
    let index = Index::memory(Arc::new(ObsidianResolver))?;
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
        next_session: AtomicU32::new(1),
        index,
    });
    let ops = loaded.ops;
    inner
        .run(move |cx| async move {
            let mut m = cx.lock_model().await;
            if !(cx.config.options.read_only || m.read_only) {
                if undecodable {
                    // Warned about once, and kept no longer: the next open does not warn
                    // again (the advisor's F1 on P1-02p).
                    let bytes = crate::model::vaultdoc::remembered_bytes(&m.vault.remembered);
                    m.commit(vec![persist::Row::SetRemembered(bytes)]).await?;
                }
                super::oplog::recover(&cx, &mut m, ops).await?;
            }
            super::after::after_change(&cx, &mut m, Origin::Disk).await
        })
        .await?;
    inner.set_state(VaultState::Scanning);
    // The scan and the index build hold the vault weakly, between batches too: dropping
    // every handle, or closing, stops them.
    let weak = Arc::downgrade(&inner);
    inner.spawn(async move {
        // The conflict copies a join made, until they are acknowledged: a crash after the
        // join's commit loses its result, not its warning.
        if let Some(cx) = weak.upgrade()
            && let Ok(copies) = cx.config.state.read(persist::join_copies).await
            && let Some((_, first)) = copies.into_iter().next()
        {
            cx.warn(&super::join::copies_warning(first));
        }
        let result = super::scan::scan_weak(&weak).await;
        match (result, weak.upgrade()) {
            (_, None) => return,
            (Ok(()) | Err(Error::Closed), Some(_)) => {}
            (Err(error), Some(cx)) => cx.warn(&error),
        }
        let result = super::indexing::build_weak(&weak).await;
        let Some(cx) = weak.upgrade() else { return };
        match result {
            Ok(()) | Err(Error::Closed) => {}
            Err(error) => cx.warn(&error),
        }
        if cx.state() == VaultState::Scanning {
            cx.set_state(VaultState::Ready);
        }
        super::lock(&cx.ready_tx).take();
    });
    Ok(Vault::from_inner(inner))
}

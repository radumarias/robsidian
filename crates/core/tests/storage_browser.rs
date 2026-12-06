//! The storage conformance suite in a browser: `wasm-bindgen-test` in a dedicated worker,
//! where OPFS sync access handles exist. Runs `MemoryStorage` like the browser,
//! `SqliteStorage` in memory and `SqliteStorage` on sahpool in OPFS, plus the seeded
//! differential test of the OPFS backend against `MemoryStorage`.
//!
//! Run with `scripts/test-wasm-browser.sh` (or `cargo test --target wasm32-unknown-unknown
//! -p robsidian-core --features test-util --test storage_browser` with a runner that
//! drives a browser; see that script).

#![cfg(target_family = "wasm")]

use std::sync::Arc;
use std::time::Duration;

use robsidian_core::api::{StorageCaps, Timestamp, VaultId};
use robsidian_core::env::{BlockingTask, BoxFuture, Env};
use robsidian_core::storage::conformance::{
    BrowserFixture, Fixture, MemoryFixture, SqliteMemoryFixture, differential, hot_paths,
};
use robsidian_core::storage::{SqliteVault, Storage, WriteCondition};
use robsidian_core::storage_conformance;
use wasm_bindgen::JsCast;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_dedicated_worker);

/// A test `Env` for a worker: blocking work inline, the JS clock, `setTimeout` sleeps.
struct WorkerEnv;

fn env() -> Arc<dyn Env> {
    Arc::new(WorkerEnv)
}

fn timeout(ms: i32) -> js_sys::Promise {
    js_sys::Promise::new(&mut |resolve, _| {
        let global: web_sys::WorkerGlobalScope = js_sys::global().unchecked_into();
        let _ = global.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
    })
}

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
        Box::pin(async move {
            let _ = wasm_bindgen_futures::JsFuture::from(timeout(ms)).await;
        })
    }

    fn yield_now(&self) -> BoxFuture<'static, ()> {
        Box::pin(async {
            let _ = wasm_bindgen_futures::JsFuture::from(timeout(0)).await;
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

fn browser_caps() -> StorageCaps {
    SqliteVault::memory(env())
        .expect("an in-memory database")
        .files
        .caps()
}

storage_conformance!(memory_like_browser, async {
    MemoryFixture::like(env(), browser_caps())
});
storage_conformance!(sqlite_memory, async { SqliteMemoryFixture::new(env()) });
storage_conformance!(opfs, BrowserFixture::new(env()));

/// Fewer seeds than natively: every step is a durable commit in OPFS.
const SEEDS: u64 = 50;
const STEPS: usize = 40;

#[wasm_bindgen_test]
async fn differential_opfs() {
    for seed in 0..SEEDS {
        let fixture = BrowserFixture::new(env()).await;
        let result = differential(&fixture, env(), seed, STEPS).await;
        fixture.cleanup().await;
        if let Err(why) = result {
            panic!("{why}");
        }
    }
}

/// The opening sequence: the browser's flags; a vault reopens with its data; deleting it
/// removes its OPFS directory.
#[wasm_bindgen_test]
async fn opfs_vault_reopens_with_its_data() {
    let env = env();
    let vault_id = VaultId::generate(&*env);
    let vault = SqliteVault::open_browser(vault_id, Arc::clone(&env))
        .await
        .unwrap();
    let caps = vault.files.caps();
    assert!(caps.persistent && caps.durable && caps.atomic_batch);
    assert!(caps.case_sensitive && caps.normalization_sensitive && !caps.watch);
    let path = robsidian_core::api::VaultPath::new("Notes/Today.md").unwrap();
    vault
        .files
        .create_dir_all(&path.parent().unwrap())
        .await
        .unwrap();
    let written = vault
        .files
        .write(&path, b"# Today\r\n".to_vec(), WriteCondition::CreateNew)
        .await
        .unwrap();
    vault.close().unwrap();
    vault.close().unwrap();
    assert!(vault.files.read(&path).await.is_err(), "closed");

    let again = SqliteVault::open_browser(vault_id, Arc::clone(&env))
        .await
        .unwrap();
    assert_eq!(again.files.read(&path).await.unwrap(), b"# Today\r\n");
    assert_eq!(again.files.stat(&path).await.unwrap(), Some(written));
    again.close().unwrap();
    assert!(opfs_dir_exists(vault_id).await);
    SqliteVault::delete_browser(vault_id).await.unwrap();
    assert!(
        !opfs_dir_exists(vault_id).await,
        "delete removed the directory"
    );
    SqliteVault::delete_browser(vault_id).await.unwrap();
}

/// Row P5-09h on Wasm: the OPFS storage's hot paths and an index build and its edits, with
/// every statement's `sqlite3_stmt_status(SQLITE_STMTSTATUS_REPREPARE)` read after each of its
/// runs: none is prepared again.
#[wasm_bindgen_test]
async fn sqlite_prepares_each_statement_once() {
    use robsidian_core::api::{FileId, VaultPath};
    use robsidian_core::index::synthetic::synthetic_vault;
    use robsidian_core::index::{Change, Index, ObsidianResolver};

    let fixture = BrowserFixture::new(env()).await;
    let vault = fixture.vault();
    let log = vault.record_statements().unwrap();
    if let Err(why) = hot_paths(&vault.files, 20).await {
        panic!("{why:?}");
    }
    assert_eq!(log.reprepared(), Vec::new());
    assert!(log.repeated_runs() >= 500, "{:#?}", log.statements());
    fixture.cleanup().await;

    let env = env();
    let index = Index::memory(Arc::new(ObsidianResolver)).unwrap();
    // A first run: FTS5 prepares statements of its own while `CREATE VIRTUAL TABLE` runs,
    // and SQLite prepares them again once, in the first writes (see
    // `index::tests::the_index_prepares_each_statement_once`).
    let warm = FileId::generate(&*env);
    for text in [
        "# Warm\n\n会議 [[Note 1]] #tag\n",
        "# Warm\n\n会議 [[Note 2]]\n",
    ] {
        index
            .apply(vec![Change::Put {
                id: warm,
                path: VaultPath::new("Warm.md").unwrap(),
                text: Some(text.to_owned()),
            }])
            .unwrap();
    }
    let log = index.record_statements().unwrap();
    let notes = synthetic_vault(200, 42).notes;
    let ids: Vec<FileId> = notes.iter().map(|_| FileId::generate(&*env)).collect();
    let put = |i: usize, path: &VaultPath, text: Option<String>| Change::Put {
        id: ids[i],
        path: path.clone(),
        text,
    };
    let paths = notes
        .iter()
        .enumerate()
        .map(|(i, (path, _))| put(i, path, None));
    index.apply(paths.collect()).unwrap();
    for batch in notes.chunks(50).enumerate() {
        let (b, batch) = batch;
        let texts = batch
            .iter()
            .enumerate()
            .map(|(i, (path, text))| put(b * 50 + i, path, Some(text.clone())));
        index.apply(texts.collect()).unwrap();
    }
    for (i, (path, text)) in notes.iter().enumerate().take(40) {
        let edited = format!("{text}\n\nEdited #tag{i} [[Note 1]] - [ ] task\n");
        index.apply(vec![put(i, path, Some(edited))]).unwrap();
    }
    assert_eq!(log.reprepared(), Vec::new());
    assert!(log.repeated_runs() >= 1_000, "{:#?}", log.statements());
}

async fn opfs_dir_exists(vault_id: VaultId) -> bool {
    use wasm_bindgen_futures::JsFuture;
    let global: web_sys::WorkerGlobalScope = js_sys::global().unchecked_into();
    let root: web_sys::FileSystemDirectoryHandle =
        JsFuture::from(global.navigator().storage().get_directory())
            .await
            .unwrap()
            .unchecked_into();
    let Ok(parent) = JsFuture::from(root.get_directory_handle("robsidian")).await else {
        return false;
    };
    let parent: web_sys::FileSystemDirectoryHandle = parent.unchecked_into();
    JsFuture::from(parent.get_directory_handle(&vault_id.to_string()))
        .await
        .is_ok()
}

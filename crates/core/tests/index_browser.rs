//! The index's budgets in a browser (docs/design/index.md, "Budgets"): `wasm-bindgen-test`
//! in a dedicated worker, as the core runs on the web.
//!
//! - A 5,000-note synthetic vault indexes within [`BUILD_MS`], and an edit of a 20 KB
//!   note updates the index within [`EDIT_MS`], writing only that note's rows.
//! - The same vault in OPFS, reopened: the scan of the unchanged files takes at most
//!   [`SCAN_MS`] (P1-15a), and the index phase after it (every stored document decoded, the
//!   index built) at most [`REOPEN_INDEX_MS`].
//!
//! Run with `scripts/test-wasm-browser.sh --release --test index_browser -- --nocapture`
//! (see that script).

#![cfg(target_family = "wasm")]
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "tests")]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use robsidian_core::api::{Event, FileId, Timestamp, VaultId, VaultPath, VaultState};
use robsidian_core::env::{BlockingTask, BoxFuture, Env};
use robsidian_core::index::synthetic::{SyntheticVault, synthetic_vault};
use robsidian_core::index::{Change, Index, ObsidianResolver};
use robsidian_core::storage::{BatchOp, SqliteVault, Storage, WriteCondition};
use robsidian_core::{Vault, VaultConfig};
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::{console_log, wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_dedicated_worker);

/// The web budgets of docs/design/index.md. Asserted in optimized builds
/// (`--release`); a debug build checks the rows and reports the times.
const BUILD_MS: f64 = 3_000.0;
const EDIT_MS: f64 = 8.0;
const REOPEN_INDEX_MS: f64 = 5_000.0;
/// The scan of an unchanged 5,000-note vault at open, in OPFS. It took 4.8 to 9.6 s while
/// each statement was its own transaction; with the connection's lock kept (P1-15a), 0.6 to
/// 0.9 s.
const SCAN_MS: f64 = 2_000.0;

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
    #[wasm_bindgen(js_namespace = performance, js_name = now)]
    fn performance_now() -> f64;
    #[wasm_bindgen(js_name = setTimeout)]
    fn set_timeout(f: &js_sys::Function, ms: i32);
}

/// The worker's `Env`, as the web host has it: blocking work inline, a yield is a
/// macrotask through a `MessageChannel` (not a clamped `setTimeout`).
struct WorkerEnv;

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

fn env() -> Arc<dyn Env> {
    Arc::new(WorkerEnv)
}

#[wasm_bindgen_test]
fn five_thousand_notes_index_within_the_budget() {
    let env = env();
    let vault = synthetic_vault(5_000, 42);
    let index = Index::memory(Arc::new(ObsidianResolver)).unwrap();
    let mut ids: BTreeMap<VaultPath, FileId> = BTreeMap::new();
    let mut id = |p: &VaultPath| {
        *ids.entry(p.clone())
            .or_insert_with(|| FileId::generate(&*env))
    };
    let paths: Vec<Change> = vault
        .attachments
        .iter()
        .chain(vault.notes.iter().map(|(p, _)| p))
        .map(|path| Change::Put {
            id: id(path),
            path: path.clone(),
            text: None,
        })
        .collect();
    let texts: Vec<Change> = vault
        .notes
        .iter()
        .map(|(path, text)| Change::Put {
            id: id(path),
            path: path.clone(),
            text: Some(text.clone()),
        })
        .collect();
    let start = performance_now();
    index.apply(paths).unwrap();
    for batch in texts.chunks(200) {
        index.apply(batch.to_vec()).unwrap();
    }
    let build = performance_now() - start;
    let counts = index.counts().unwrap();
    assert_eq!(counts.notes, 5_000);

    // An edit of a 20 KB note in the middle of the vault.
    let (path, _) = &vault.notes[2_500];
    let note = id(path);
    let long = vault.long_text(2_500, 20 * 1024);
    let put = |text: String| Change::Put {
        id: note,
        path: path.clone(),
        text: Some(text),
    };
    index.apply(vec![put(long.clone())]).unwrap();
    index.log_writes().unwrap();
    let edited = SyntheticVault::edit(&long);
    let start = performance_now();
    index.apply(vec![put(edited)]).unwrap();
    let edit = performance_now() - start;
    let writes = index.take_writes().unwrap();
    assert!(!writes.is_empty() && writes.iter().all(|(_, w)| *w == Some(note)));
    console_log!(
        "index (browser): 5,000 notes built in {build:.0} ms; an edit of a {} KB note in \
         {edit:.2} ms; {counts:?}",
        long.len() / 1024
    );
    if !cfg!(debug_assertions) {
        assert!(build <= BUILD_MS, "build took {build} ms");
        assert!(edit <= EDIT_MS, "edit took {edit} ms");
    }
}

#[wasm_bindgen_test]
async fn a_five_thousand_note_vault_reopens_within_the_budget() {
    let env = env();
    let vault_id = VaultId::generate(&*env);
    let sqlite = SqliteVault::open_browser(vault_id, Arc::clone(&env))
        .await
        .unwrap();
    let synthetic = synthetic_vault(5_000, 42);
    for folder in 0..50 {
        let dir = VaultPath::new(format!("Folder {folder}")).unwrap();
        sqlite.files.create_dir_all(&dir).await.unwrap();
    }
    let ops: Vec<BatchOp> = synthetic
        .notes
        .iter()
        .map(|(path, text)| BatchOp::Write {
            path: path.clone(),
            data: text.as_bytes().to_vec(),
            when: WriteCondition::CreateNew,
            modified: None,
        })
        .collect();
    sqlite.files.batch(ops).await.unwrap();

    let start = performance_now();
    let first = Vault::open(VaultConfig::from_sqlite(sqlite.clone(), Arc::clone(&env)))
        .await
        .unwrap();
    first.ready().await.unwrap();
    let import = performance_now() - start;
    first.close().await.unwrap();
    drop(first);

    let start = performance_now();
    let again = Vault::open(VaultConfig::from_sqlite(sqlite.clone(), Arc::clone(&env)))
        .await
        .unwrap();
    let opened = performance_now() - start;
    // The scan's last progress event marks where the index build starts.
    let events = again.subscribe();
    let mut scanned = opened;
    while let Some(event) = events.next().await {
        match event {
            Event::ScanProgress { done, total } if done == total => {
                scanned = performance_now() - start;
            }
            Event::VaultState { state } if state != VaultState::Scanning => break,
            _ => {}
        }
    }
    again.ready().await.unwrap();
    let reopen = performance_now() - start;
    assert_eq!(again.test_index().counts().unwrap().notes, 5_000);
    again.close().await.unwrap();
    drop(again);
    sqlite.close().unwrap();
    SqliteVault::delete_browser(vault_id).await.unwrap();
    console_log!(
        "vault (browser, OPFS): 5,000 notes imported in {import:.0} ms; reopened with the \
         index rebuilt in {reopen:.0} ms (open {opened:.0} ms, scan done at {scanned:.0} ms, \
         index build {:.0} ms)",
        reopen - scanned
    );
    let build = reopen - scanned;
    let scan = scanned - opened;
    if !cfg!(debug_assertions) {
        assert!(scan <= SCAN_MS, "the scan took {scan} ms");
        assert!(build <= REOPEN_INDEX_MS, "the index phase took {build} ms");
    }
}

/// The queries of P1-04b run on the browser's SQLite: backlinks, tags with a nested
/// parent, an outline, a mention and full-text search with FTS5's `snippet()` and
/// `bm25()`, a word of a script without spaces through the trigram table.
#[wasm_bindgen_test]
async fn the_queries_run_in_the_browser() {
    let env = env();
    let sqlite = SqliteVault::memory(Arc::clone(&env)).unwrap();
    let vault = Vault::open(VaultConfig::from_sqlite(sqlite, Arc::clone(&env)))
        .await
        .unwrap();
    let path = |p: &str| VaultPath::new(p).unwrap();
    let target = vault
        .create_note(
            path("Target.md"),
            "---\naliases: [Goal]\n---\n# Target\n\n## Part\n\nCafé #a/b\n".to_owned(),
        )
        .await
        .unwrap();
    vault
        .create_note(
            path("Source.md"),
            "See [[Target#Part]] and the goal. #a/c 東京の会議\n".to_owned(),
        )
        .await
        .unwrap();
    vault.ready().await.unwrap();

    let backlinks = vault.backlinks(target.id).await.unwrap();
    assert_eq!(backlinks.len(), 1);
    assert_eq!(backlinks[0].from_path.as_str(), "Source.md");
    let tags = vault.tags().await.unwrap();
    let tags: Vec<_> = tags.iter().map(|t| (t.name.as_str(), t.count)).collect();
    assert_eq!(tags, [("a", 2), ("a/b", 1), ("a/c", 1)]);
    let outline = vault.outline(target.id).await.unwrap();
    assert_eq!(outline.len(), 2);
    let mentions = vault.unlinked_mentions(target.id).await.unwrap();
    assert_eq!(mentions.len(), 1);
    assert_eq!(mentions[0].name, "Goal");
    let hits = vault.search("cafe".to_owned(), 10).await.unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path.as_str(), "Target.md");
    assert_eq!(hits[0].snippet.marks.len(), 1);
    let hits = vault.search("会議".to_owned(), 10).await.unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path.as_str(), "Source.md");
    assert_eq!(hits[0].snippet.marks.len(), 1);
    vault.close().await.unwrap();
}

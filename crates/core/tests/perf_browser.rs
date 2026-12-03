//! The storage budgets of docs/design/storage.md and the document memory of
//! docs/design/document-model-impl-plan.md, measured in a browser on a 5,000-note vault in
//! OPFS (docs/design/performance.md). `wasm-bindgen-test` in a dedicated worker, as the core
//! runs on the web.
//!
//! Timings are reported, not asserted, except for clear regressions (several times the
//! budget): a container's timings are noisy. The database size and the attachment memory do
//! not depend on the machine, so their budgets are asserted (P1-15c). Run with
//! `scripts/test-wasm-browser.sh --release --test perf_browser -- --nocapture`.
//!
//! Heap numbers come from a counting wrapper around the global allocator: what the Rust
//! code holds, which is what can grow the Wasm memory.

#![cfg(target_family = "wasm")]
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "tests")]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{env, performance_now};
use robsidian_core::api::{FileId, VaultId, VaultPath};
use robsidian_core::index::synthetic::synthetic_vault;
use robsidian_core::storage::{BatchOp, EntryKind, SqliteVault, Storage, WriteCondition};
use robsidian_core::{Vault, VaultConfig};
use wasm_bindgen_test::{console_log, wasm_bindgen_test, wasm_bindgen_test_configure};
use yrs::updates::decoder::Decode;
use yrs::{ClientID, Doc, Options, ReadTxn, Text, Transact, Update};

wasm_bindgen_test_configure!(run_in_dedicated_worker);

/// The system allocator, counting the bytes it holds and the most it held.
struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

#[allow(
    unsafe_code,
    reason = "a counting wrapper around the system allocator, for the memory budgets"
)]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: forwarded unchanged to the system allocator.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            let now = HELD.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: forwarded unchanged to the system allocator.
        unsafe { System.dealloc(ptr, layout) };
        HELD.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: forwarded unchanged to the system allocator.
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            HELD.fetch_sub(layout.size(), Ordering::Relaxed);
            let now = HELD.fetch_add(new_size, Ordering::Relaxed) + new_size;
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        p
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Starts a peak measurement: the bytes held now.
fn idle() -> usize {
    let now = HELD.load(Ordering::Relaxed);
    PEAK.store(now, Ordering::Relaxed);
    now
}

/// The most held above `idle` since [`idle`].
fn peak_above(idle: usize) -> usize {
    PEAK.load(Ordering::Relaxed).saturating_sub(idle)
}

#[allow(clippy::cast_precision_loss, reason = "sizes for a report")]
fn mb(bytes: usize) -> f64 {
    bytes as f64 / 1e6
}

/// `(p50, p95, max)` of `xs` in ms.
fn spread(mut xs: Vec<f64>) -> (f64, f64, f64) {
    xs.sort_by(f64::total_cmp);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "an index into a short list"
    )]
    let at = |q: f64| xs[((q * xs.len() as f64) as usize).min(xs.len() - 1)];
    (at(0.5), at(0.95), xs[xs.len() - 1])
}

fn path(s: &str) -> VaultPath {
    VaultPath::new(s).unwrap()
}

/// The range of one read of an export (`RANGE_BYTES` in `apps/web/src/export/zip.ts`).
const RANGE: u64 = 2 << 20;

/// storage.md's budgets: the database against its files, and the Wasm heap above a warm page
/// cache while an attachment streams.
const SIZE_RATIO: f64 = 1.3;
const STREAM_BYTES: usize = 4 << 20;

/// About 20 KB of the vault's own note text.
fn note_20k() -> String {
    let vault = synthetic_vault(40, 7);
    vault.long_text(0, 20 * 1024)
}

/// The update an editor sends when it types `s` at the end: a document with its own client,
/// built from the snapshot as `yjs` builds it.
fn typed(snapshot_update: &[u8], client: u64, s: &str) -> Vec<u8> {
    let doc = Doc::with_options(Options {
        client_id: ClientID::new(client),
        ..Options::default()
    });
    let text = doc.get_or_insert_text("markdown");
    doc.transact_mut()
        .apply_update(Update::decode_v1(snapshot_update).unwrap())
        .unwrap();
    let before = doc.transact().state_vector();
    {
        let mut txn = doc.transact_mut();
        let len = text.len(&txn);
        text.insert(&mut txn, len, s);
    }
    doc.transact().encode_diff_v1(&before)
}

/// The storage budgets (storage.md, "Budgets"), the Wasm heap while an attachment streams,
/// the database's size, and what open documents cost in memory.
#[wasm_bindgen_test]
#[allow(clippy::too_many_lines, reason = "one measurement after another")]
async fn storage_and_document_budgets_on_opfs() {
    let env = env();
    let vault_id = VaultId::generate(&*env);
    let start = performance_now();
    let sqlite = SqliteVault::open_browser(vault_id, Arc::clone(&env))
        .await
        .unwrap();
    let first_open = performance_now() - start;

    // The 5,000-note vault, written in one batch.
    let synthetic = synthetic_vault(5_000, 42);
    let mut file_bytes: usize = 0;
    for folder in 0..50 {
        sqlite
            .files
            .create_dir_all(&path(&format!("Folder {folder}")))
            .await
            .unwrap();
    }
    let ops: Vec<BatchOp> = synthetic
        .notes
        .iter()
        .map(|(p, text)| {
            file_bytes += text.len();
            BatchOp::Write {
                path: p.clone(),
                data: text.as_bytes().to_vec(),
                when: WriteCondition::CreateNew,
                modified: None,
            }
        })
        .collect();
    sqlite.files.batch(ops).await.unwrap();

    // Import 1,000 notes: one batch, as an import writes a few hundred files per transaction.
    let import: Vec<(VaultPath, String)> = synthetic_vault(1_000, 7)
        .notes
        .into_iter()
        .map(|(p, t)| (path(&format!("Import/{}", p.as_str().replace('/', " "))), t))
        .collect();
    sqlite.files.create_dir_all(&path("Import")).await.unwrap();
    let start = performance_now();
    for chunk in import.chunks(250) {
        let ops = chunk
            .iter()
            .map(|(p, t)| BatchOp::Write {
                path: p.clone(),
                data: t.as_bytes().to_vec(),
                when: WriteCondition::CreateNew,
                modified: None,
            })
            .collect();
        sqlite.files.batch(ops).await.unwrap();
    }
    let import_ms = performance_now() - start;
    file_bytes += import.iter().map(|(_, t)| t.len()).sum::<usize>();

    // Open the stores again (the pool is installed; lock, database, schema check).
    sqlite.close().unwrap();
    let mut opens = Vec::new();
    let mut sqlite = None;
    for _ in 0..5 {
        if let Some(s) = sqlite.take() {
            SqliteVault::close(&s).unwrap();
        }
        let start = performance_now();
        sqlite = Some(
            SqliteVault::open_browser(vault_id, Arc::clone(&env))
                .await
                .unwrap(),
        );
        opens.push(performance_now() - start);
    }
    let sqlite = sqlite.unwrap();
    let files = &sqlite.files;

    // A recursive list of the vault.
    let mut lists = Vec::new();
    let mut listed = 0;
    for _ in 0..10 {
        let start = performance_now();
        listed = files.list(None, true).await.unwrap().len();
        lists.push(performance_now() - start);
    }

    // Read and write one 20 KB note.
    let long = note_20k();
    let long_path = path("Folder 0/Long.md");
    files
        .write(&long_path, long.as_bytes().to_vec(), WriteCondition::Any)
        .await
        .unwrap();
    let mut reads = Vec::new();
    let mut note_writes = Vec::new();
    for i in 0..30 {
        let start = performance_now();
        let got = files.read(&long_path).await.unwrap();
        reads.push(performance_now() - start);
        assert!(got.len() >= long.len());
        let data = format!("{long}{i}").into_bytes();
        let start = performance_now();
        files
            .write(&long_path, data, WriteCondition::Any)
            .await
            .unwrap();
        note_writes.push(performance_now() - start);
    }

    // Rename a folder with 1,000 notes, the storage part.
    let start = performance_now();
    files
        .rename(&path("Import"), &path("Imported"), false)
        .await
        .unwrap();
    let rename_ms = performance_now() - start;

    // Export as the web app does it (`apps/web/src/export`): list the vault, then read every
    // file in ranges of `RANGE` bytes. The worker's half of "export throughput"; the zip is
    // the page's and `apps/web/e2e/perf-5000.mjs` measures the whole.
    let start = performance_now();
    let entries = files.list(None, true).await.unwrap();
    let mut exported: u64 = 0;
    for entry in &entries {
        if entry.stat.kind != EntryKind::File {
            continue;
        }
        let mut offset = 0;
        loop {
            let got = files.read_range(&entry.path, offset, RANGE).await.unwrap();
            let n = u64::try_from(got.len()).unwrap();
            offset += n;
            exported += n;
            if n < RANGE {
                break;
            }
        }
    }
    let export_ms = performance_now() - start;

    // An attachment of 32 MB streamed in and read back in `RANGE` ranges: the heap above a
    // warm page cache (storage.md's budget). A first attachment of the same size, written,
    // read and removed, fills SQLite's page cache, which then holds its size whatever
    // streams through it.
    let size: u64 = 32 << 20;
    let chunk = vec![7u8; 1 << 20];
    let warm = path("warm.bin");
    let mut writer = files
        .create_writer(&warm, WriteCondition::CreateNew, None)
        .await
        .unwrap();
    for _ in 0..(size >> 20) {
        writer.write(&chunk).await.unwrap();
    }
    writer.commit().await.unwrap();
    let mut offset = 0;
    while offset < size {
        let got = files.read_range(&warm, offset, RANGE).await.unwrap();
        offset += u64::try_from(got.len()).unwrap();
    }
    files.remove_file(&warm).await.unwrap();
    let big = path("big.bin");
    let base = idle();
    let start = performance_now();
    let mut writer = files
        .create_writer(&big, WriteCondition::CreateNew, None)
        .await
        .unwrap();
    for _ in 0..(size >> 20) {
        writer.write(&chunk).await.unwrap();
    }
    writer.commit().await.unwrap();
    let write_attachment_ms = performance_now() - start;
    let write_peak = peak_above(base);
    let base = idle();
    let start = performance_now();
    let mut offset = 0;
    while offset < size {
        let got = files.read_range(&big, offset, RANGE).await.unwrap();
        offset += u64::try_from(got.len()).unwrap();
    }
    let read_attachment_ms = performance_now() - start;
    let read_peak = peak_above(base);
    files.remove_file(&big).await.unwrap();

    let db_bytes = sqlite.database_bytes().await.unwrap();

    // The vault on top: what an opened document costs and what a keystroke costs. Its first
    // open imports every note, which stores each note's document next to its file.
    let vault = Vault::open(VaultConfig::from_sqlite(sqlite.clone(), Arc::clone(&env)))
        .await
        .unwrap();
    vault.ready().await.unwrap();
    let db_with_state = sqlite.database_bytes().await.unwrap();
    let ids: Vec<FileId> = {
        let mut ids = Vec::new();
        for (p, _) in synthetic.notes.iter().step_by(10) {
            ids.push(vault.id_for_path(p).await.unwrap().unwrap());
        }
        ids
    };
    let held_before = HELD.load(Ordering::Relaxed);
    let mut doc_opens = Vec::new();
    for id in &ids {
        let start = performance_now();
        let (session, _) = vault.open_doc(*id).await.unwrap();
        doc_opens.push(performance_now() - start);
        session.close().await.unwrap();
    }
    let held_after = HELD.load(Ordering::Relaxed);
    let per_doc = held_after.saturating_sub(held_before) / ids.len();

    // Keystrokes in the 20 KB note: each `apply_update` commits it and re-indexes the note.
    let long_id = vault.id_for_path(&long_path).await.unwrap().unwrap();
    let (session, snapshot) = vault.open_doc(long_id).await.unwrap();
    let mut doc_update = snapshot.update.clone();
    let mut keys = Vec::new();
    for i in 0..40u64 {
        let update = typed(&doc_update, 0x1234_5678 + i, "x");
        let start = performance_now();
        session
            .apply_update(snapshot.lineage, update.clone())
            .await
            .unwrap();
        keys.push(performance_now() - start);
        doc_update = yrs::merge_updates_v1([doc_update.as_slice(), update.as_slice()]).unwrap();
    }
    session.close().await.unwrap();
    vault.close().await.unwrap();
    drop(vault);
    sqlite.close().unwrap();
    SqliteVault::delete_browser(vault_id).await.unwrap();

    let (open_p50, open_p95, _) = spread(opens);
    let (list_p50, list_p95, _) = spread(lists);
    let (read_p50, read_p95, _) = spread(reads);
    let (write_p50, write_p95, _) = spread(note_writes);
    let (doc_p50, doc_p95, _) = spread(doc_opens);
    let (key_p50, key_p95, key_max) = spread(keys);
    #[allow(clippy::cast_precision_loss, reason = "ratios for a report")]
    let (ratio, ratio_with_state, export_mb_s) = (
        db_bytes as f64 / file_bytes as f64,
        db_with_state as f64 / file_bytes as f64,
        exported as f64 / 1e6 / (export_ms / 1e3),
    );
    console_log!(
        "perf (browser, OPFS): first open of the stores {first_open:.0} ms; reopen p50 \
         {open_p50:.1} ms p95 {open_p95:.1} ms; recursive list of {listed} entries p50 \
         {list_p50:.1} ms p95 {list_p95:.1} ms; read of a {} KB note p50 {read_p50:.2} ms \
         p95 {read_p95:.2} ms; durable write of it p50 {write_p50:.2} ms p95 {write_p95:.2} \
         ms; import of 1,000 notes {import_ms:.0} ms; rename of a folder of 1,000 notes \
         {rename_ms:.1} ms; export read of {} files ({:.1} MB) in 2 MB ranges in \
         {export_ms:.0} ms ({export_mb_s:.0} MB/s); above a warm page cache, a 32 MB \
         attachment written in {write_attachment_ms:.0} ms (heap peak +{:.2} MB) and read in \
         2 MB ranges in {read_attachment_ms:.0} ms (heap peak +{:.2} MB); database \
         {:.1} MB for {:.1} MB of files ({ratio:.3}x), {:.1} MB ({ratio_with_state:.2}x) once \
         the vault stored every note's document",
        long.len() / 1024,
        entries
            .iter()
            .filter(|e| e.stat.kind == EntryKind::File)
            .count(),
        mb(usize::try_from(exported).unwrap()),
        mb(write_peak),
        mb(read_peak),
        mb(usize::try_from(db_bytes).unwrap()),
        mb(file_bytes),
        mb(usize::try_from(db_with_state).unwrap()),
    );
    console_log!(
        "perf (browser, OPFS): {} documents opened and closed: open_doc p50 {doc_p50:.1} ms \
         p95 {doc_p95:.1} ms, {:.1} KB kept per document; a keystroke in the 20 KB note \
         (apply_update: commit and re-index) p50 {key_p50:.1} ms p95 {key_p95:.1} ms max \
         {key_max:.1} ms",
        ids.len(),
        mb(per_doc) * 1000.0,
    );
    if !cfg!(debug_assertions) {
        // Clear regressions only, several times the budgets.
        assert!(open_p95 < 1_000.0, "opening the stores took {open_p95} ms");
        assert!(read_p95 < 20.0, "a read took {read_p95} ms");
        assert!(write_p95 < 100.0, "a write took {write_p95} ms");
        assert!(rename_ms < 100.0, "a folder rename took {rename_ms} ms");
    }
    // storage.md's budgets, asserted in every build: neither depends on the machine's speed.
    assert!(
        write_peak <= STREAM_BYTES && read_peak <= STREAM_BYTES,
        "streaming an attachment held {write_peak} bytes writing and {read_peak} reading, \
         above a warm page cache"
    );
    assert!(
        ratio <= SIZE_RATIO,
        "the database is {ratio} times the files"
    );
}

/// `create_note` in a vault that already holds 5,000 notes, as the app's `createNote`
/// request makes a note: the file, its document and its index rows. Natively the time per
/// call grows with the vault (`five_thousand_notes_created_one_by_one`); this is the web's
/// number at that size.
#[wasm_bindgen_test]
async fn create_note_at_five_thousand_notes() {
    let env = env();
    let vault_id = VaultId::generate(&*env);
    let sqlite = SqliteVault::open_browser(vault_id, Arc::clone(&env))
        .await
        .unwrap();
    let synthetic = synthetic_vault(5_000, 42);
    for folder in 0..50 {
        sqlite
            .files
            .create_dir_all(&path(&format!("Folder {folder}")))
            .await
            .unwrap();
    }
    let ops: Vec<BatchOp> = synthetic
        .notes
        .iter()
        .map(|(p, text)| BatchOp::Write {
            path: p.clone(),
            data: text.as_bytes().to_vec(),
            when: WriteCondition::CreateNew,
            modified: None,
        })
        .collect();
    sqlite.files.batch(ops).await.unwrap();
    let vault = Vault::open(VaultConfig::from_sqlite(sqlite.clone(), Arc::clone(&env)))
        .await
        .unwrap();
    vault.ready().await.unwrap();
    vault.create_folder(path("New")).await.unwrap();
    let more = synthetic_vault(50, 9);
    let mut creates = Vec::new();
    for (i, (_, text)) in more.notes.iter().enumerate() {
        let start = performance_now();
        vault
            .create_note(path(&format!("New/Note {i}.md")), text.clone())
            .await
            .unwrap();
        creates.push(performance_now() - start);
    }
    vault.close().await.unwrap();
    drop(vault);
    sqlite.close().unwrap();
    SqliteVault::delete_browser(vault_id).await.unwrap();
    let (p50, p95, max) = spread(creates);
    console_log!(
        "perf (browser, OPFS): create_note in a 5,000-note vault p50 {p50:.1} ms, p95 \
         {p95:.1} ms, max {max:.1} ms"
    );
}

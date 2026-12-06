//! The storage conformance suite, natively: `MemoryStorage` in three flavours and
//! `SqliteStorage` on an in-memory and on a file database, the file also in the layout
//! vaults had before P1-15c. Plus the seeded differential
//! test of each backend against `MemoryStorage` with its flags.
//!
//! The browser run of the same suite is `tests/storage_browser.rs`.

#![cfg(not(target_family = "wasm"))]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use robsidian_core::api::{StorageCaps, Timestamp};
use robsidian_core::env::{BlockingTask, BoxFuture, Env};
use robsidian_core::storage::conformance::{
    Fixture, MemoryFixture, SqliteFileFixture, SqliteMemoryFixture, block_on, differential,
    hot_paths,
};
use robsidian_core::storage::{MemoryOptions, SqliteVault, Storage};
use robsidian_core::storage_conformance;

/// A test `Env`: blocking work on a plain thread, the real clock, no tokio.
struct ThreadEnv {
    rng: Mutex<u64>,
}

static SEED: AtomicU64 = AtomicU64::new(1);

fn env() -> Arc<dyn Env> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seed = u64::try_from(nanos % u128::from(u64::MAX)).unwrap_or(0)
        ^ SEED.fetch_add(0x9E37_79B9, Ordering::SeqCst);
    Arc::new(ThreadEnv {
        rng: Mutex::new(seed),
    })
}

impl Env for ThreadEnv {
    fn spawn(&self, task: BoxFuture<'static, ()>) {
        std::thread::spawn(move || block_on(task));
    }

    fn spawn_blocking(&self, work: BlockingTask) -> BoxFuture<'static, ()> {
        let (tx, rx) = async_channel::bounded::<()>(1);
        std::thread::spawn(move || {
            work();
            let _ = tx.try_send(());
        });
        Box::pin(async move {
            let _ = rx.recv().await;
        })
    }

    fn now(&self) -> Timestamp {
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        Timestamp::from_millis(i64::try_from(ms).unwrap_or(i64::MAX))
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
        self.spawn_blocking(Box::new(move || std::thread::sleep(duration)))
    }

    fn yield_now(&self) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }

    fn fill_random(&self, buf: &mut [u8]) {
        let mut state = self.rng.lock().unwrap_or_else(PoisonError::into_inner);
        for byte in buf {
            *state ^= *state << 13;
            *state ^= *state >> 7;
            *state ^= *state << 17;
            *byte = u8::try_from(*state & 0xFF).unwrap_or(0);
        }
    }
}

fn macos() -> MemoryOptions {
    MemoryOptions {
        case_sensitive: false,
        normalization_sensitive: false,
        ..MemoryOptions::default()
    }
}

fn linux() -> MemoryOptions {
    MemoryOptions {
        watch: true,
        external_writers: true,
        max_path_bytes: 4096,
        ..MemoryOptions::default()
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
storage_conformance!(memory_like_macos, async {
    MemoryFixture::new(env(), macos())
});
storage_conformance!(memory_like_linux, async {
    MemoryFixture::new(env(), linux())
});
storage_conformance!(sqlite_memory, async { SqliteMemoryFixture::new(env()) });
storage_conformance!(sqlite_file, SqliteFileFixture::new(env()));
// A vault made before P1-15c keeps its layout (4 KB pages, `fs_chunk` without rowid).
storage_conformance!(
    sqlite_file_before_p1_15c,
    SqliteFileFixture::with_layout_before_p1_15c(env())
);

/// Seeds per backend natively; the browser runs fewer.
const SEEDS: u64 = 500;
const STEPS: usize = 40;

fn run_differential<F: Fixture>(make: impl Fn() -> F) {
    for seed in 0..SEEDS {
        let fixture = make();
        let result = block_on(differential(&fixture, env(), seed, STEPS));
        block_on(fixture.cleanup());
        if let Err(why) = result {
            panic!("{why}");
        }
    }
}

#[test]
fn differential_sqlite_memory() {
    run_differential(|| SqliteMemoryFixture::new(env()));
}

#[test]
fn differential_memory_like_macos() {
    run_differential(|| MemoryFixture::new(env(), macos()));
}

#[test]
fn differential_sqlite_file_before_p1_15c() {
    for seed in 0..20 {
        let fixture = block_on(SqliteFileFixture::with_layout_before_p1_15c(env()));
        let result = block_on(differential(&fixture, env(), seed, STEPS));
        block_on(fixture.cleanup());
        if let Err(why) = result {
            panic!("{why}");
        }
    }
}

#[test]
fn differential_sqlite_file() {
    // Fewer seeds: every step is a durable commit on disk.
    for seed in 0..50 {
        let fixture = block_on(SqliteFileFixture::new(env()));
        let result = block_on(differential(&fixture, env(), seed, STEPS));
        block_on(fixture.cleanup());
        if let Err(why) = result {
            panic!("{why}");
        }
    }
}

/// Row P5-09h: the storage's hot paths, with every statement's
/// `sqlite3_stmt_status(SQLITE_STMTSTATUS_REPREPARE)` read after each of its runs: none is
/// prepared again.
fn prepared_once(vault: &SqliteVault) {
    let log = vault.record_statements().expect("a trace callback");
    if let Err(why) = block_on(hot_paths(&vault.files, 20)) {
        panic!("{why:?}");
    }
    assert_eq!(log.reprepared(), Vec::new());
    assert!(log.repeated_runs() >= 500, "{:#?}", log.statements());
}

#[test]
fn sqlite_memory_prepares_each_statement_once() {
    prepared_once(&SqliteMemoryFixture::new(env()).vault());
}

#[test]
fn sqlite_file_prepares_each_statement_once() {
    // A file has a writer and a reader connection: both are watched.
    let fixture = block_on(SqliteFileFixture::new(env()));
    prepared_once(&fixture.vault());
    block_on(fixture.cleanup());
}
